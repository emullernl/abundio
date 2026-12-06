//! Loopback HTTP server that receives Agent hook events.
//!
//! Each Agent (Claude Code, Copilot, etc.) is provisioned with a hook that runs
//! the `abundio-hook` relay script; the relay POSTs the hook payload here. This
//! server validates a per-launch token, then hands the event to its
//! [`HookHost`] (in the app: the `agent-hook-{ptyId}` event the Window drives
//! the status indicator from).
//!
//! Bound to `127.0.0.1` only. The relay correlates events to a PTY via the
//! `ABUNDIO_PTY_ID` env var injected at PTY spawn.

use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::thread;
use std::time::Duration;

use std::sync::Arc;

use crate::events::AgentHookEvent;

/// What the hook server needs from the app around it. The desktop app gives
/// it its managed state (`agent_control::AppHookHost`); the headless server
/// will give its own (docs/plans/remote-hosts.md phase 6).
pub trait HookHost: Send + Sync + 'static {
    /// An Agent's hook fired in a PTY.
    fn hook_event(&self, pty_id: &str, event: AgentHookEvent);
    fn ptys(&self) -> Option<&crate::pty_manager::PtyManager>;
    fn env_store(&self) -> Option<&crate::env_vars::EnvVarStore>;
    /// An Agent control call (`/control`): answer an unknown token at once
    /// (returning `None`), or hand back the request to serve.
    fn control_refuse_unknown(&self, request: tiny_http::Request) -> Option<tiny_http::Request>;
    /// Serve one Agent control call; runs on its own thread.
    fn control_serve(&self, request: tiny_http::Request);
    /// An SSH prompt from the helper of an `ssh` the app started
    /// (`askpass.rs`); runs on its own thread, as it waits for the user.
    /// Only the desktop app asks the user anything.
    fn askpass_serve(&self, request: tiny_http::Request) {
        let _ = request.respond(tiny_http::Response::empty(404));
    }
}

pub type Host = Arc<dyn HookHost>;

/// Managed Tauri state. Holds the live port + token so `pty_manager` can inject
/// them into every spawned PTY's environment.
pub struct HookServer {
    pub port: u16,
    pub token: String,
}

impl HookServer {
    /// Bind the server to an ephemeral loopback port and start the accept loop
    /// on a dedicated thread. Returns immediately.
    ///
    /// The accept loop is wrapped in a restart-on-death wrapper: if
    /// `tiny_http`'s internal accept thread terminates (e.g. after macOS sleep
    /// invalidates the listener's accept syscall), we rebind to the **same**
    /// port and resume. The port must stay stable because it's captured in
    /// every running PTY's `ABUNDIO_HOOK_PORT` env var at spawn time.
    pub fn start(app: Host) -> Result<HookServer, String> {
        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = server
            .server_addr()
            .to_ip()
            .map(|addr| addr.port())
            .ok_or_else(|| "hook server bound to a non-IP address".to_string())?;
        let token = uuid::Uuid::new_v4().to_string();

        let token_for_thread = token.clone();
        thread::spawn(move || run_accept_loop(app, token_for_thread, server, port));

        Ok(HookServer { port, token })
    }
}

impl HookServer {
    /// A second listener on `addr`, same token and routes: what containers
    /// on a native Linux Docker reach through its bridge (ADR-0071). Its
    /// port is chosen by the OS.
    pub fn listen_extra(app: Host, token: String, addr: std::net::IpAddr) -> Result<u16, String> {
        let server = tiny_http::Server::http(std::net::SocketAddr::new(addr, 0)).map_err(|e| e.to_string())?;
        let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("not an IP listener")?;
        thread::spawn(move || {
            for request in server.incoming_requests() {
                let _ = catch_unwind(AssertUnwindSafe(|| handle_request(&app, &token, request)));
            }
        });
        Ok(port)
    }
}

/// Outer supervisor for the hook server's accept loop. Each pass drains
/// requests from a live `tiny_http::Server`; if its `incoming_requests`
/// iterator terminates (the internal accept thread died), we log loudly and
/// rebind on the same port before continuing. Runs for the lifetime of the
/// process — Tauri shuts the thread down when the app exits.
fn run_accept_loop(
    app: Host,
    token: String,
    initial_server: tiny_http::Server,
    port: u16,
) {
    let mut server = initial_server;
    loop {
        for request in server.incoming_requests() {
            // A panic inside handle_request (e.g. a slicing bug on a weird
            // payload) would otherwise unwind out of the thread, defeating
            // the rebind logic below. Catching here keeps the supervisor
            // alive across malformed requests.
            if let Err(_) = catch_unwind(AssertUnwindSafe(|| handle_request(&app, &token, request)))
            {
                eprintln!(
                    "[{}] [abundio:hook] handler panicked; continuing accept loop",
                    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z")
                );
            }
        }

        eprintln!(
            "[{}] [abundio:hook] accept loop exited unexpectedly; rebinding 127.0.0.1:{}",
            chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z"),
            port
        );

        server = loop {
            match tiny_http::Server::http(format!("127.0.0.1:{}", port)) {
                Ok(s) => {
                    eprintln!(
                        "[{}] [abundio:hook] rebound 127.0.0.1:{}",
                        chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z"),
                        port
                    );
                    break s;
                }
                Err(e) => {
                    eprintln!(
                        "[{}] [abundio:hook] rebind 127.0.0.1:{} failed: {}; retrying in 1s",
                        chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z"),
                        port,
                        e
                    );
                    thread::sleep(Duration::from_secs(1));
                }
            }
        };
    }
}

/// Parse one query-string value (no percent-decoding needed — the relay only
/// ever sends identifier-like values: event names, agent ids, UUIDs).
fn query_value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let mut kv = pair.splitn(2, '=');
        match (kv.next(), kv.next()) {
            (Some(k), Some(v)) if k == key => Some(v),
            _ => None,
        }
    })
}

/// Constant-time equality for the token comparison. A naive `==` short-circuits
/// on the first mismatching byte, leaking the prefix byte-by-byte to a local
/// attacker who can hammer the loopback port. The listener is already locked
/// down (loopback + UUID token + custom header), but defense-in-depth: a
/// timing leak here would hand a same-user process the token after a few
/// hundred thousand requests, which is enough to drive arbitrary
/// `agent-hook-*` events into the renderer.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Read a header value off a tiny_http request without consuming the request.
/// `name` is `&'static str` because `tiny_http::HeaderField::equiv` requires it.
fn header_value<'a>(request: &'a tiny_http::Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}

/// Max payload size we'll inline in the debug log. Larger payloads get truncated
/// with a marker — we still log the head so toolName/args are visible.
const MAX_LOGGED_PAYLOAD: usize = 8 * 1024;

/// Truncate a `&str` to at most `max_bytes` without splitting a UTF-8 code
/// point. Plain `&s[..max_bytes]` panics when `max_bytes` lands inside a
/// multi-byte char (e.g. `—` is 3 bytes); agent payloads regularly contain
/// such chars right at the 8 KiB boundary.
fn truncate_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Largest hook body read at all. A `PostToolUse` payload carries the tool's
/// whole output, which can be many MB; past this the body is dropped and the
/// event is forwarded with an empty payload (the event name still drives the
/// status transition).
const MAX_HOOK_BODY: u64 = 8 * 1024 * 1024;

/// Longest string value forwarded to the webview. Every field the frontend
/// reads (`toolName`, `reason`, `message`, Subagent ids, OpenCode's `v`) is
/// short; the long strings are tool output and file contents, which nothing
/// reads but which used to be copied several times and eval'd into the webview
/// on every tool call.
const MAX_FORWARDED_STRING: usize = 4 * 1024;

/// Shorten every long string value in `value`, keeping the JSON structure so
/// the frontend can still parse it and read its short fields.
fn shorten_long_strings(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) if s.len() > MAX_FORWARDED_STRING => {
            let total = s.len();
            let head = truncate_at_char_boundary(s, MAX_FORWARDED_STRING).to_string();
            *s = format!("{head}… <truncated, {total} bytes total>");
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(shorten_long_strings),
        serde_json::Value::Object(map) => map.values_mut().for_each(shorten_long_strings),
        _ => {}
    }
}

/// The payload to forward to the webview, plus its `toolName` if any. JSON is
/// slimmed with `shorten_long_strings`; a body that is not JSON is forwarded
/// only if it is short.
fn slim_hook_payload(raw: &str) -> (String, String) {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(mut value) => {
            let tool = value
                .get("toolName")
                .and_then(|t| t.as_str())
                .map(str::to_owned)
                .unwrap_or_default();
            shorten_long_strings(&mut value);
            (value.to_string(), tool)
        }
        Err(_) if raw.len() <= MAX_FORWARDED_STRING => (raw.to_string(), String::new()),
        Err(_) => (String::new(), String::new()),
    }
}

fn handle_request(app: &Host, token: &str, mut request: tiny_http::Request) {
    // Agent control (ADR-0054) carries its own per-pane token, not the shared
    // hook token, and runs on its own thread: this loop is sequential and a
    // wait can last 30 minutes.
    if request.url() == "/control" {
        // An unknown token is answered here, before a thread or its body.
        let Some(request) = app.control_refuse_unknown(request) else {
            return;
        };
        let app = app.clone();
        std::thread::spawn(move || {
            if catch_unwind(AssertUnwindSafe(|| app.control_serve(request))).is_err() {
                eprintln!(
                    "[{}] [abundio:control] handler panicked",
                    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z")
                );
            }
        });
        return;
    }

    // An SSH prompt carries a one-time token of its own (`askpass.rs`), never
    // the hook token every pane has; it waits for the user, so off this loop.
    if request.url() == "/askpass" {
        let app = app.clone();
        std::thread::spawn(move || {
            let _ = catch_unwind(AssertUnwindSafe(|| app.askpass_serve(request)));
        });
        return;
    }

    let token_bytes = token.as_bytes();
    let presented = header_value(&request, "X-Abundio-Token").unwrap_or("").to_string();
    let shared = constant_time_eq(presented.as_bytes(), token_bytes);
    // A container's own token (ADR-0072) reaches only its Workspace's PTYs;
    // checked per route below.
    let container_scope = if shared { None } else { crate::container::workspace_of_hook_token(&presented) };
    if !shared && container_scope.is_none() {
        eprintln!(
            "[{}] [abundio:hook] 403 — rejected request with bad/missing token",
            chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z")
        );
        let _ = request.respond(tiny_http::Response::empty(403));
        return;
    }

    let url = request.url().to_string();
    let path = url.splitn(2, '?').next().unwrap_or("");

    // The `abundio-env` helper rides the same authenticated loopback server as
    // the agent hook relay — same token, same origin restriction. Handled before
    // the hook parsing below because these routes have their own body shape.
    if path == "/env/print" || path == "/env/list" || path == "/env/raw" {
        handle_env_request(app, path, request, container_scope.as_deref());
        return;
    }

    let query = url.splitn(2, '?').nth(1).unwrap_or("");
    let event = query_value(query, "event").unwrap_or("").to_string();
    let agent = query_value(query, "agent").unwrap_or("").to_string();
    let pty = query_value(query, "pty").unwrap_or("").to_string();
    if !container_may_reach(container_scope.as_deref(), pty_workspace(app, &pty).as_deref()) {
        let _ = request.respond(tiny_http::Response::empty(403));
        return;
    }

    let workspace = header_value(&request, "X-Abundio-Workspace")
        .unwrap_or("?")
        .to_string();
    let window = header_value(&request, "X-Abundio-Window-Label")
        .unwrap_or("?")
        .to_string();

    // Read bytes and decide afterwards: `read_to_string` on a body cut at the
    // cap can fail mid-character and leave nothing, hiding that it was too big.
    let mut body = Vec::new();
    let _ = request
        .as_reader()
        .take(MAX_HOOK_BODY + 1)
        .read_to_end(&mut body);
    let oversized = body.len() as u64 > MAX_HOOK_BODY;
    let payload = if oversized {
        String::new()
    } else {
        String::from_utf8_lossy(&body).into_owned()
    };
    drop(body);

    // Always answer the relay so it can exit cleanly.
    let _ = request.respond(tiny_http::Response::from_string("{}"));

    // `toolName` (when the payload carries it) disambiguates tool-scoped events
    // like Copilot's preToolUse — the frontend uses it to special-case tools
    // that block on the user (exit_plan_mode, multiple-choice questions).
    let (forwarded, tool) = if oversized {
        (String::new(), String::new())
    } else {
        slim_hook_payload(&payload)
    };

    let ts = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z");
    let payload_for_log = if payload.len() > MAX_LOGGED_PAYLOAD {
        format!(
            "{}… <truncated, {} bytes total>",
            truncate_at_char_boundary(&payload, MAX_LOGGED_PAYLOAD),
            payload.len()
        )
    } else if oversized {
        format!("<dropped, over {MAX_HOOK_BODY} bytes>")
    } else if payload.is_empty() {
        "<empty>".to_string()
    } else {
        payload.clone()
    };
    eprintln!(
        "[{ts}] [abundio:hook] workspace={workspace:?} window={window} agent={agent} event={event} tool={tool} pty={pty}\n  payload: {payload_for_log}"
    );

    if pty.is_empty() || event.is_empty() {
        eprintln!("[{ts}] [abundio:hook] dropped — empty pty or event");
        return;
    }
    app.hook_event(
        &pty,
        AgentHookEvent {
            agent,
            event,
            payload: forwarded,
        },
    );
}

/// Serve `abundio-env list` / `abundio-env print <bundle>` for one pane.
///
/// The Workspace is resolved from `ptyId` through the PtyManager's spawn-context
/// map rather than taken from the request body, so a caller can name a bundle
/// but not a workspace. That stops a typo or a naive caller reaching another
/// Workspace.
///
/// It is NOT a security boundary between panes, and should not be described as
/// one. The `X-Abundio-Token` header is the process-wide hook token — identical
/// in every pane — and `ABUNDIO_PTY_ID` sits in every pane's environment, which
/// any same-user process can read (`/proc/<pid>/environ`, `ps eww`). The real
/// property is "a process running as you can read any Workspace's on-demand
/// bundles", which is inside the threat model in ADR-0024. What the token does
/// buy is that a process *outside* an Abundio terminal cannot read anything.
/// Whether a PTY was started in this Workspace: a container's token
/// reaches no other (ADR-0072).
fn pty_workspace(app: &Host, pty_id: &str) -> Option<String> {
    app.ptys().and_then(|m| m.spawn_context(pty_id)).map(|ctx| ctx.workspace_id)
}

/// Whether a request with a container's token (`scope`: its Workspace) may
/// touch a PTY or Bundle of `target` (`None`: unknown). The shared token
/// (`scope` `None`) may touch any.
/// A container token (issued to its **Container owner**) reaches the PTYs of
/// every Workspace in that container (ADR-0072, ADR-0084), nothing else.
fn container_may_reach(scope: Option<&str>, target: Option<&str>) -> bool {
    scope.is_none_or(|owner| target.is_some_and(|t| crate::container::container_reaches(owner, t)))
}

fn handle_env_request(app: &Host, path: &str, mut request: tiny_http::Request, container_scope: Option<&str>) {
    // Bounded: an authenticated caller should not be able to make the server
    // buffer an arbitrary amount. These bodies are two short JSON fields.
    const MAX_ENV_REQUEST_BODY: u64 = 64 * 1024;
    let mut body = String::new();
    // `as_reader()` hands back a trait object, so `Read::take` needs an
    // explicit `by_ref` to have a sized receiver.
    let reader = request.as_reader();
    if (&mut *reader)
        .take(MAX_ENV_REQUEST_BODY)
        .read_to_string(&mut body)
        .is_err()
    {
        let _ = request.respond(tiny_http::Response::empty(400));
        return;
    }
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let pty_id = parsed.get("ptyId").and_then(|v| v.as_str()).unwrap_or("");
    let bundle = parsed.get("bundle").and_then(|v| v.as_str()).unwrap_or("");

    let ts = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z");

    let Some(ctx) = app.ptys().and_then(|mgr| mgr.spawn_context(pty_id)) else {
        eprintln!("[{ts}] [abundio:env] 404 — unknown pty {pty_id:?}");
        let _ = request.respond(tiny_http::Response::empty(404));
        return;
    };
    if !container_may_reach(container_scope, Some(&ctx.workspace_id)) {
        eprintln!("[{ts}] [abundio:env] 403 — a container's token named another Workspace's pty");
        let _ = request.respond(tiny_http::Response::empty(403));
        return;
    }

    let Some(store) = app.env_store() else {
        let _ = request.respond(tiny_http::Response::empty(503));
        return;
    };

    if path == "/env/list" {
        let names = store
            .bundle_names(&ctx.workspace_id, ctx.inherit_from.as_deref())
            .unwrap_or_default();
        eprintln!("[{ts}] [abundio:env] list — {} bundle(s)", names.len());
        let _ = request.respond(tiny_http::Response::from_string(names.join("\n")));
        return;
    }

    let key = match crate::env_crypto::master_key() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("[{ts}] [abundio:env] 503 — credential store unavailable: {e}");
            let _ = request.respond(tiny_http::Response::empty(503));
            return;
        }
    };

    match store.resolve_bundle(&key, &ctx.workspace_id, ctx.inherit_from.as_deref(), bundle) {
        Ok(pairs) => {
            // Log the bundle name and count only. Never the values — this log
            // goes to stderr and is exactly the sort of thing that ends up in a
            // support paste.
            eprintln!(
                "[{ts}] [abundio:env] {} bundle={bundle:?} — {} variable(s)",
                if path == "/env/raw" { "raw" } else { "print" },
                pairs.len()
            );
            let body = if path == "/env/raw" {
                // NUL-delimited `KEY=VALUE` records for `abundio-env run`. NUL is
                // the one byte that cannot occur in an environment variable, so
                // the reader needs no escaping rules and no `eval` — which
                // matters because these values are arbitrary user data.
                pairs
                    .iter()
                    .map(|(name, value)| format!("{name}={}\0", value.as_str()))
                    .collect::<String>()
            } else {
                pairs
                    .iter()
                    .map(|(name, value)| format!("{name}={}", quote_dotenv_value(value)))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let _ = request.respond(tiny_http::Response::from_string(body));
        }
        Err(e) => {
            eprintln!("[{ts}] [abundio:env] 404 — bundle {bundle:?}: {e}");
            let _ = request.respond(tiny_http::Response::empty(404));
        }
    }
}

/// Quote a value for `.env` output.
///
/// The consumer is a `--env-file` parser, not a shell, so this is dotenv
/// escaping rather than shell escaping. Must round-trip through
/// `parseDotenv` in `src/lib/dotenvParse.ts` — a certificate's newlines have to
/// survive both directions.
///
/// Public because the in-app **Export** writes the same format: one quoting
/// rule for both doors, so an exported file and `abundio-env print` agree.
pub fn quote_dotenv_value(value: &str) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR-0072: a container's token touches only its own Workspace's PTYs
    /// and Bundles; the shared token, any.
    #[test]
    fn a_container_token_reaches_only_its_own_workspace() {
        assert!(container_may_reach(Some("w1"), Some("w1")));
        assert!(!container_may_reach(Some("w1"), Some("w2")), "another Workspace's PTY or Bundle");
        assert!(!container_may_reach(Some("w1"), None), "an unknown PTY");
        assert!(container_may_reach(None, Some("w2")));
        assert!(container_may_reach(None, None));
    }

    #[test]
    fn slim_hook_payload_keeps_short_fields_and_shortens_tool_output() {
        let big = "x".repeat(MAX_FORWARDED_STRING * 10);
        let raw = serde_json::json!({
            "toolName": "Read",
            "reason": "end_turn",
            "v": 2,
            "tool_response": { "content": big, "lines": [big.clone(), "ok"] },
        })
        .to_string();

        let (forwarded, tool) = slim_hook_payload(&raw);
        assert_eq!(tool, "Read");
        assert!(forwarded.len() < raw.len() / 3);

        let v: serde_json::Value = serde_json::from_str(&forwarded).unwrap();
        assert_eq!(v["toolName"], "Read");
        assert_eq!(v["reason"], "end_turn");
        assert_eq!(v["v"], 2);
        let content = v["tool_response"]["content"].as_str().unwrap();
        assert!(content.ends_with(&format!("<truncated, {} bytes total>", big.len())));
        assert_eq!(v["tool_response"]["lines"][1], "ok");
    }

    #[test]
    fn slim_hook_payload_does_not_split_multibyte_chars() {
        // `—` is 3 bytes, so a byte cut at MAX_FORWARDED_STRING lands inside one.
        let raw = serde_json::json!({ "message": "—".repeat(MAX_FORWARDED_STRING) }).to_string();
        let (forwarded, _) = slim_hook_payload(&raw);
        assert!(serde_json::from_str::<serde_json::Value>(&forwarded).is_ok());
    }

    #[test]
    fn slim_hook_payload_drops_long_non_json() {
        assert_eq!(slim_hook_payload("not json").0, "not json");
        let long = "y".repeat(MAX_FORWARDED_STRING + 1);
        assert_eq!(slim_hook_payload(&long).0, "");
    }

    /// The output of `abundio-env print` is consumed by a `--env-file` parser
    /// and by `parseDotenv` in the import dialog. These assertions are the
    /// contract between the two — in particular that a certificate's newlines
    /// survive, since that is the whole point of storing one.
    #[test]
    fn quote_dotenv_value_escapes_for_a_dotenv_reader() {
        assert_eq!(quote_dotenv_value("simple"), "\"simple\"");
        assert_eq!(quote_dotenv_value(""), "\"\"");
        assert_eq!(quote_dotenv_value("has space"), "\"has space\"");
        assert_eq!(quote_dotenv_value("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote_dotenv_value("a\\b"), "\"a\\\\b\"");
        assert_eq!(quote_dotenv_value("line1\nline2"), "\"line1\\nline2\"");
        assert_eq!(quote_dotenv_value("a\tb"), "\"a\\tb\"");
    }

    /// A backslash must be escaped BEFORE the newline, or `\` + `n` in the
    /// source would come back as a real newline.
    #[test]
    fn quote_dotenv_value_does_not_double_unescape() {
        // Literal backslash-n in the value, not a newline.
        assert_eq!(quote_dotenv_value("a\\nb"), "\"a\\\\nb\"");
    }

    #[test]
    fn quote_dotenv_value_handles_a_certificate() {
        let pem = "-----BEGIN CERTIFICATE-----\nMIIDdz\n-----END CERTIFICATE-----\n";
        let quoted = quote_dotenv_value(pem);
        assert!(quoted.starts_with('"') && quoted.ends_with('"'));
        assert!(!quoted[1..quoted.len() - 1].contains('\n'), "raw newlines would break KEY=value lines");
        assert!(quoted.contains("\\n"));
    }

    #[test]
    fn query_value_extracts_keys() {
        let q = "event=Stop&agent=claude&pty=abc-123";
        assert_eq!(query_value(q, "event"), Some("Stop"));
        assert_eq!(query_value(q, "agent"), Some("claude"));
        assert_eq!(query_value(q, "pty"), Some("abc-123"));
        assert_eq!(query_value(q, "missing"), None);
    }

    #[test]
    fn query_value_handles_empty() {
        assert_eq!(query_value("", "event"), None);
    }

    #[test]
    fn truncate_at_char_boundary_preserves_utf8() {
        // Em-dash `—` is 3 bytes (E2 80 94). Slicing inside it must not panic.
        let mut s = "a".repeat(8191);
        s.push('—'); // bytes 8191..8194
        s.push_str("trailing");
        let truncated = truncate_at_char_boundary(&s, 8192);
        // 8192 lands inside the em-dash → step back to byte 8191.
        assert_eq!(truncated.len(), 8191);
        // Result is a valid &str.
        assert!(std::str::from_utf8(truncated.as_bytes()).is_ok());
    }

    #[test]
    fn truncate_at_char_boundary_passthrough_when_short() {
        assert_eq!(truncate_at_char_boundary("hello", 8192), "hello");
        assert_eq!(truncate_at_char_boundary("", 8192), "");
    }

    #[test]
    fn truncate_at_char_boundary_on_ascii_is_exact() {
        let s = "x".repeat(10_000);
        assert_eq!(truncate_at_char_boundary(&s, 8192).len(), 8192);
    }

    #[test]
    fn constant_time_eq_matches_only_on_full_byte_equality() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(constant_time_eq(b"", b""));
    }
}
