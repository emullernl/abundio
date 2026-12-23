//! The desktop's routing to remote Hosts (docs/plans/remote-hosts.md phase
//! 7c): one connection per Host, shared by every Window on it; each Window
//! bound to at most one Host (its Active profile's), with this computer as
//! the default.
//!
//! A host command from a bound Window goes to its Host as a request under
//! the Window's own Client id; the Host's events come back to that Window
//! under the same names the local backend uses, and an event for every
//! Client of the connection to every Window bound to that Host (never to a
//! Window on another Host or on this computer). PTY output comes once per
//! connection and goes into each bound Window's output channel, framed as
//! local output is. The Window itself never touches the connection.
//!
//! A connection that ends while Windows are on its Host is tried again in
//! the background (phase 7d), with backoff and without ever asking the user
//! anything: a Host that needs a password, a passphrase or a new host key
//! stops the retries and its Windows say "Sign in needed" instead.

use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host_client::{HostClient, HostListener, HostProcess};

/// Where a Window's events and PTY bytes go: the desktop app's Windows.
pub trait WindowSink: Send + Sync + 'static {
    /// An event, under the name the local backend would have used.
    fn emit_to(&self, window: &str, event: &str, payload: Value);
    /// PTY output, already framed (`event_sink::frame_pty_output`).
    fn pty_frame(&self, window: &str, frame: &[u8]);
}

/// How to reach a Host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HostTarget {
    /// The user's own `ssh`: a `~/.ssh/config` alias or `user@host`.
    /// Always the server Host setup manages, `~/.abundio-server/current`: a
    /// path saved by an older build (`server`) is read and ignored, since
    /// connecting anywhere else would reach a server setup never updates.
    Ssh { destination: String },
    /// An `abundio-server` on this computer, reached without SSH (tests and
    /// development).
    Direct { server: String, data_dir: Option<String> },
}

/// How a connect may ask the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectMode {
    /// Never ask (at app start): ssh fails rather than prompt, and the
    /// Windows say "Sign in needed".
    Batch,
    /// Ask in Abundio's dialog: the environment that points ssh at the
    /// prompt helper (`askpass::Askpass::env`).
    Interactive(Vec<(String, String)>),
}

impl HostTarget {
    /// The program that carries the connection.
    pub fn command(&self, mode: &ConnectMode) -> Command {
        match self {
            HostTarget::Ssh { destination } => {
                let mut c = ssh(mode);
                // It may use a connection the user shares, but starts none:
                // one left behind in the background would hold up a login
                // refresh (ADR-0102).
                c.args(["-o", "ControlMaster=no"])
                    .arg("--")
                    .arg(destination)
                    .arg(DEFAULT_SERVER)
                    .arg("connect");
                c
            }
            HostTarget::Direct { server, data_dir } => {
                let mut c = Command::new(server);
                crate::shell_env::no_window(&mut c);
                c.arg("connect");
                if let Some(d) = data_dir {
                    c.args(["--data-dir", d]);
                }
                c
            }
        }
    }

    /// `sh -s` on the Host, a script on its stdin and `words` as its
    /// arguments (Host setup). The words reach the Host's shell, so each
    /// must be a plain word (`host_setup::probe_word`). A `Direct` Host runs
    /// it on this computer.
    pub fn shell(&self, mode: &ConnectMode, words: &[&str]) -> Command {
        debug_assert!(words.iter().all(|w| crate::host_setup::probe_word(w) == Some(*w)));
        let mut c = match self {
            HostTarget::Ssh { destination } => {
                let mut c = ssh(mode);
                c.args(FRESH_LOGIN).arg("--").arg(destination).args(["env", OWN_LOGIN, "sh", "-s", "--"]);
                c
            }
            HostTarget::Direct { .. } => {
                let mut c = Command::new("sh");
                crate::shell_env::no_window(&mut c);
                c.args(["-s", "--"]);
                c
            }
        };
        c.args(words);
        c
    }
}

impl HostTarget {
    /// `sh -c <script> abundio-setup <args…>` on the Host, with whatever
    /// the caller writes on its stdin (Host setup's install: the binary).
    /// Over ssh the Host's login shell reads the command line, so the script
    /// and every argument are quoted.
    pub fn sh_c(&self, mode: &ConnectMode, script: &str, args: &[&str]) -> Command {
        match self {
            HostTarget::Ssh { destination } => {
                let mut line = format!("env {OWN_LOGIN} sh -c {} abundio-setup", crate::host_setup::shell_quote(script));
                for a in args {
                    line.push(' ');
                    line.push_str(&crate::host_setup::shell_quote(a));
                }
                let mut c = ssh(mode);
                c.args(FRESH_LOGIN).arg("--").arg(destination).arg(line);
                c
            }
            HostTarget::Direct { .. } => {
                let mut c = Command::new("sh");
                crate::shell_env::no_window(&mut c);
                c.args(["-c", script, "abundio-setup"]).args(args);
                c
            }
        }
    }
}

/// Host setup's ssh calls never share a connection the user's ssh keeps open
/// (`ControlMaster`): its login may be as old as the server's, and Host Check
/// compares the server's with a new one (`login_session`).
const FRESH_LOGIN: [&str; 4] = ["-o", "ControlMaster=no", "-o", "ControlPath=none"];

/// Tells a Host setup script that it runs in such a login, whose leftovers it
/// may end (`host_setup::TIDY`). Never for a `Direct` Host: that login is the
/// user's own.
const OWN_LOGIN: &str = "ABUNDIO_SETUP_LOGIN=own";

/// Why there is no connection while a Host is kept away from.
const PAUSED: &str = "its Abundio server is being started again with a new login";

/// The server every ssh Host connects to: the one Host setup installs
/// (phase 8c), relative to the home folder ssh starts in.
pub const DEFAULT_SERVER: &str = ".abundio-server/current";

/// A failed connect's reason, with what to do about it in front when the
/// Host is merely not set up (not installed, not running, another version).
pub fn explain_connect_failure(reason: &str) -> String {
    let fix = if reason.contains("no Abundio server is running") {
        Some("The Abundio server is not running there: Settings ▸ Hosts ▸ Check, then Start.")
    } else if reason.contains(".abundio-server/current")
        && ["no such file", "not found"].iter().any(|m| reason.to_lowercase().contains(m))
    {
        Some("The Abundio server is not installed there: Settings ▸ Hosts ▸ Check, then Install.")
    } else if reason.contains("this Abundio server is version") {
        Some("The Host runs another version of the server: Settings ▸ Hosts ▸ Check, then Update.")
    } else {
        None
    };
    match fix {
        Some(fix) => format!("{fix} ({reason})"),
        None => reason.to_string(),
    }
}

/// The user's `ssh`, with no terminal, keepalives so a dead link is
/// noticed, and their own config for everything else.
fn ssh(mode: &ConnectMode) -> Command {
    let mut c = Command::new("ssh");
    c.args(["-T", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3", "-o", "ConnectTimeout=10"]);
    match mode {
        ConnectMode::Batch => {
            // Nothing is ever asked, so no console window (ADR-0088).
            crate::shell_env::no_window(&mut c);
            c.args(["-o", "BatchMode=yes"]);
        }
        // Keeps its console on Windows: the askpass helper is a `sh` script
        // Windows cannot run, and Windows' own OpenSSH may ignore
        // SSH_ASKPASS_REQUIRE, so ssh asks there, in its console window.
        ConnectMode::Interactive(env) => {
            c.envs(env.iter().map(|(k, v)| (k, v)));
        }
    }
    c
}

/// Why a call to a Host failed, as the Window sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// The command ran there and failed: its own error.
    Failed(Value),
    /// The Window is bound to a Host that is not connected.
    NotConnected(String),
    /// The connection ended before the answer; the command may have run.
    ConnectionLost,
    /// No answer within the time allowed; the command may still run.
    TimedOut,
}

struct Connection {
    client: Arc<HostClient>,
    _process: HostProcess,
    /// Which connect made it: a connection that ends after a newer one
    /// replaced it removes nothing.
    generation: u64,
}

#[derive(Default)]
struct State {
    connections: HashMap<String, Connection>,
    /// Window → the Host it is bound to.
    windows: HashMap<String, String>,
    /// Window → the Hosts whose Profiles it joined (phase 10): it hears
    /// their events and output too, and sends them the calls about their
    /// Workspaces (`call_on`).
    joins: HashMap<String, HashSet<String>>,
    /// (Window, Agent control request id) → the Host that asked, so the
    /// Window's reply goes back there.
    requests: HashMap<(String, String), String>,
    /// How each Host was last reached, for the retries.
    targets: HashMap<String, HostTarget>,
    /// Hosts being tried again in the background.
    retrying: HashSet<String>,
    /// Host → the Workspaces whose container this computer asked about
    /// (`container_*` calls): the only ones whose ports it forwards.
    shown: HashMap<String, HashSet<String>>,
    generation: u64,
    /// Hosts being kept away from (`pause`), by how many.
    paused: HashMap<String, usize>,
}

/// Every Host connection of this desktop app, and which Window is on which.
pub struct HostRouter {
    state: Mutex<State>,
    /// One connect at a time per Host, so a retry and the user's Sign in
    /// never open two connections.
    connecting: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    backoff: Mutex<Vec<Duration>>,
    sink: Arc<dyn WindowSink>,
    /// Port forwards of remote Hosts' containers, on this computer's
    /// localhost: keyed `<host>\n<workspace id>`.
    forwards: crate::port_forward::PortForwards,
    /// Called after a Host connects, whatever opened it (retry, join,
    /// sign-in): the PR poller refreshes a reconnected Host's PRs.
    connected_hooks: Mutex<Vec<Arc<dyn Fn(&str) + Send + Sync>>>,
    me: Weak<HostRouter>,
}

/// While it lives, this app keeps away from the Host (`HostRouter::pause`).
pub struct Paused {
    router: Arc<HostRouter>,
    host: String,
}

impl Drop for Paused {
    fn drop(&mut self) {
        {
            let mut s = self.router.state.lock().unwrap();
            if let Some(n) = s.paused.get_mut(&self.host) {
                *n -= 1;
                if *n > 0 {
                    return;
                }
            }
            s.paused.remove(&self.host);
        }
        if !self.router.windows_on(&self.host).is_empty() {
            let first = self.router.backoff.lock().unwrap()[0];
            self.router.retry_in_background(&self.host, first);
        }
    }
}

/// How long a Port forward's connection waits for the Host to open its
/// stream into the container.
const STREAM_OPEN_TIMEOUT: Duration = Duration::from_secs(20);

/// Opens a remote Host's Port forward streams over its connection, whichever
/// connection it has at the time.
struct HostStreamOpener {
    router: Weak<HostRouter>,
    host: String,
    workspace_id: String,
}

impl crate::port_forward::StreamOpener for HostStreamOpener {
    fn open(&self, _key: &str, port: u16) -> Result<Box<dyn crate::port_forward::Duplex>, String> {
        let router = self.router.upgrade().ok_or("the app is quitting")?;
        let client = router.client_of(&self.host).ok_or_else(|| format!("{} is not connected", self.host))?;
        client.open_stream(&self.workspace_id, port, STREAM_OPEN_TIMEOUT)
    }
}

/// Told after each failed retry: why, and when the next one is (none when
/// the Host needs the user to sign in).
pub const RECONNECTING_EVENT: &str = "host-reconnecting";

/// The waits between retries; the last one repeats.
pub const BACKOFF: [Duration; 6] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

/// Whether a failed connect needs the user (a password, a passphrase, 2FA,
/// a host key to trust): trying again without asking only fails again, and
/// a server may lock out an address that keeps failing to log in.
pub fn needs_sign_in(reason: &str) -> bool {
    let r = reason.to_lowercase();
    ["permission denied", "host key verification failed", "too many authentication failures", "no more authentication methods"]
        .iter()
        .any(|m| r.contains(m))
}

/// The events an Abundio server sends its Clients, and nothing else: what a
/// Host may tell a Window. Names with an id after them come as a prefix.
const HOST_EVENTS: &[&str] = &[
    "agent-control-cancel",
    "agent-control-effect",
    "agent-control-pane-closed",
    "agent-control-request",
    "agent-hook-applied",
    crate::control_signals::CHANGED_EVENT,
    crate::repeating_runs::CHANGED_EVENT,
    "app-metrics",
    "container-changed",
    "profile-container-changed",
    "profile-container-moved",
    "container-log",
    "container-port-answered",
    "container-port-ask",
    "env-vars-unavailable",
    "fs-change",
    "git-change",
    crate::host_settings::CHANGED_EVENT,
    "layout-changed",
    "note-changed",
    "orchestrator-folder-changed",
    "profiles-changed",
    crate::bring_back::CHANGED_EVENT,
    crate::prompt_actions::PROMPT_ACTIONS_CHANGED,
    "status-updates",
    "tabs-changed",
    crate::turn_tokens::SAVED_EVENT,
    crate::shell_integration::WATCH_OFFER_EVENT,
    crate::shell_integration::WATCH_OFFER_CLOSED_EVENT,
    "workspaces-changed",
    "worktree-removals-changed",
    "worktrees-changed",
];
const HOST_EVENT_PREFIXES: &[&str] = &["pty-status-", "pty-activity-", "git-state-", "search-progress-"];

/// Whether a Host may send `name` to a Window.
pub fn host_event_allowed(name: &str) -> bool {
    HOST_EVENTS.contains(&name)
        || HOST_EVENT_PREFIXES.iter().any(|p| {
            name.strip_prefix(p).is_some_and(|id| {
                !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
        })
}

/// Told when a connection ends, so its Windows can show it.
pub const CONNECTION_LOST_EVENT: &str = "host-connection-lost";

/// Told when a connection opens, so a Window that loaded before it can load
/// again.
pub const CONNECTED_EVENT: &str = "host-connected";

struct Listener {
    host: String,
    router: Weak<HostRouter>,
    generation: u64,
}

impl HostListener for Listener {
    fn event(&self, client: Option<&str>, name: &str, mut payload: Value) {
        let Some(router) = self.router.upgrade() else { return };
        // Only a container this computer shows: a shared Host runs other
        // Profiles' containers too.
        if name == "container-changed" {
            router.forward_shown_container_ports(&self.host, &mut payload);
        }
        // A Host may be shared or less trusted (ADR-0065): only the events a
        // server sends reach a Window, never one the app's own Windows trust
        // from each other (settings, updates, prompts, quit).
        if !host_event_allowed(name) {
            log::warn!("[host] {} sent an event it may not send ({name:?}); dropped", self.host);
            return;
        }
        // Which Host it came from: ids are unique only within one backend
        // (every database seeds the same Default profile id), so a Window
        // showing several backends tells their events apart by this.
        let tag = |map: &mut serde_json::Map<String, Value>| {
            map.insert("fromHost".into(), Value::String(self.host.clone()));
        };
        // Every payload says where it came from: a Window takes one without
        // the tag as its own backend's, so one that cannot be tagged is dropped.
        match &mut payload {
            Value::Object(map) => tag(map),
            // A payload-free event (`profiles-changed`): the tag alone.
            Value::Null => {
                let mut map = serde_json::Map::new();
                tag(&mut map);
                payload = Value::Object(map);
            }
            // A list of records (`status-updates`): each says where it came from.
            Value::Array(items) if items.iter().all(Value::is_object) => {
                for item in items.iter_mut() {
                    if let Value::Object(map) = item {
                        tag(map);
                    }
                }
            }
            _ => {
                log::warn!("[host] {} sent {name:?} with a payload that cannot be tagged; dropped", self.host);
                return;
            }
        }
        match client {
            Some(window) => {
                if router.is_on(window, &self.host) {
                    if name == "agent-control-request" {
                        if let Some(id) = payload.get("id").and_then(Value::as_str) {
                            router
                                .state
                                .lock()
                                .unwrap()
                                .requests
                                .insert((window.to_string(), id.to_string()), self.host.clone());
                        }
                    }
                    router.sink.emit_to(window, name, payload);
                }
            }
            None => {
                for window in router.windows_on(&self.host) {
                    router.sink.emit_to(&window, name, payload.clone());
                }
            }
        }
    }

    fn pty(&self, _client: &str, pty_id: &str, bytes: &[u8]) {
        let Some(router) = self.router.upgrade() else { return };
        if bytes.starts_with(crate::screen_snapshot::RESYNC_MARK) {
            log::info!(
                "[host] {} sent {pty_id}'s screen ({} bytes) to {:?}",
                self.host,
                bytes.len(),
                router.windows_on(&self.host)
            );
        }
        let frame = crate::event_sink::frame_pty_output(pty_id, bytes);
        for window in router.windows_on(&self.host) {
            router.sink.pty_frame(&window, &frame);
        }
    }

    fn closed(&self, why: &str) {
        let Some(router) = self.router.upgrade() else { return };
        log::warn!("[host] the connection to {} ended: {why}", self.host);
        {
            let mut s = router.state.lock().unwrap();
            if s.connections.get(&self.host).is_none_or(|c| c.generation != self.generation) {
                return;
            }
            s.connections.remove(&self.host);
        }
        router.close_host_forwards(&self.host);
        let windows = router.windows_on(&self.host);
        if !windows.is_empty() {
            let first = router.backoff.lock().unwrap()[0];
            router.retry_in_background(&self.host, first);
        }
        for window in windows {
            router.sink.emit_to(
                &window,
                CONNECTION_LOST_EVENT,
                serde_json::json!({ "host": self.host, "reason": why }),
            );
        }
    }
}

fn call_error(e: crate::host_client::RequestError) -> CallError {
    match e {
        crate::host_client::RequestError::Failed(v) => CallError::Failed(v),
        crate::host_client::RequestError::ConnectionLost => CallError::ConnectionLost,
        crate::host_client::RequestError::TimedOut => CallError::TimedOut,
    }
}

impl HostRouter {
    pub fn new(sink: Arc<dyn WindowSink>) -> Arc<Self> {
        Arc::new_cyclic(|me| HostRouter {
            state: Mutex::default(),
            connecting: Mutex::default(),
            backoff: Mutex::new(BACKOFF.to_vec()),
            sink,
            forwards: Default::default(),
            connected_hooks: Mutex::default(),
            me: me.clone(),
        })
    }

    /// Run `hook` after a Host connects.
    pub fn on_connected(&self, hook: Arc<dyn Fn(&str) + Send + Sync>) {
        self.connected_hooks.lock().unwrap().push(hook);
    }

    /// Shorter waits between retries (tests).
    pub fn set_backoff(&self, waits: Vec<Duration>) {
        assert!(!waits.is_empty());
        *self.backoff.lock().unwrap() = waits;
    }

    /// Connect to `host` (named by the caller, e.g. its ssh destination)
    /// unless already connected. Blocks for the handshake: on a password or
    /// 2FA prompt, until it is answered.
    pub fn connect(&self, host: &str, target: &HostTarget, mode: &ConnectMode) -> Result<String, String> {
        let gate = self.connecting.lock().unwrap().entry(host.to_string()).or_default().clone();
        let _one_at_a_time = gate.lock().unwrap();
        let generation = {
            let mut s = self.state.lock().unwrap();
            s.targets.insert(host.to_string(), target.clone());
            if s.paused.contains_key(host) {
                return Err(PAUSED.into());
            }
            if let Some(c) = s.connections.get(host) {
                if !c.client.is_closed() {
                    return Ok(c.client.server_version.clone());
                }
            }
            s.generation += 1;
            s.generation
        };
        let listener = Arc::new(Listener { host: host.to_string(), router: self.me.clone(), generation });
        let (client, process) =
            HostProcess::spawn(target.command(mode), listener).map_err(|e| explain_connect_failure(&e))?;
        let version = client.server_version.clone();
        {
            let mut s = self.state.lock().unwrap();
            // Paused while this one was connecting.
            if s.paused.contains_key(host) {
                drop(s);
                drop(process);
                return Err(PAUSED.into());
            }
            s.connections.insert(host.to_string(), Connection { client, _process: process, generation });
        }
        log::info!("[host] connected to {host} (server {version})");
        for window in self.windows_on(host) {
            self.sink.emit_to(&window, CONNECTED_EVENT, serde_json::json!({ "host": host }));
        }
        let hooks: Vec<_> = self.connected_hooks.lock().unwrap().clone();
        for hook in hooks {
            hook(host);
        }
        Ok(version)
    }

    /// End the connection to `host` and make none, whoever asks, until the
    /// answer is dropped; then its Windows connect again. For a login refresh
    /// (`host_setup::refresh_login`), which every login of this app would hold
    /// up.
    pub fn pause(self: &Arc<Self>, host: &str) -> Paused {
        let connection = {
            let mut s = self.state.lock().unwrap();
            *s.paused.entry(host.to_string()).or_default() += 1;
            s.connections.remove(host)
        };
        let paused = Paused { router: self.clone(), host: host.to_string() };
        // Ended here, so its listener finds it gone and says nothing.
        if connection.is_some() {
            drop(connection);
            self.close_host_forwards(host);
            for window in self.windows_on(host) {
                self.sink.emit_to(
                    &window,
                    CONNECTION_LOST_EVENT,
                    serde_json::json!({ "host": host, "reason": PAUSED }),
                );
            }
        }
        paused
    }

    /// Try `host` again in the background, first after `first_wait`, then
    /// with backoff, until it connects, needs the user to sign in, or has no
    /// Window left. Once per Host at a time. Its Windows hear each failure
    /// (`host-reconnecting`) and the success (`host-connected`).
    pub fn retry_in_background(&self, host: &str, first_wait: Duration) {
        {
            let mut s = self.state.lock().unwrap();
            if !s.targets.contains_key(host) || !s.retrying.insert(host.to_string()) {
                return;
            }
        }
        let (me, host) = (self.me.clone(), host.to_string());
        std::thread::spawn(move || {
            let mut wait = first_wait;
            let mut attempt = 0usize;
            loop {
                // Sleep in short steps, so a Sign in or the last Window
                // closing ends the wait early.
                let until = std::time::Instant::now() + wait;
                loop {
                    let Some(router) = me.upgrade() else { return };
                    if router.is_connected(&host) || router.windows_on(&host).is_empty() {
                        router.state.lock().unwrap().retrying.remove(&host);
                        return;
                    }
                    let paused = router.state.lock().unwrap().paused.contains_key(&host);
                    drop(router);
                    let now = std::time::Instant::now();
                    if now >= until && !paused {
                        break;
                    }
                    if paused {
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                    std::thread::sleep((until - now).min(Duration::from_millis(200)));
                }
                let Some(router) = me.upgrade() else { return };
                let target = router.state.lock().unwrap().targets.get(&host).cloned();
                let Some(target) = target else {
                    router.state.lock().unwrap().retrying.remove(&host);
                    return;
                };
                match router.connect(&host, &target, &ConnectMode::Batch) {
                    Ok(_) => {
                        router.state.lock().unwrap().retrying.remove(&host);
                        return;
                    }
                    Err(reason) => {
                        let sign_in = needs_sign_in(&reason);
                        wait = {
                            let b = router.backoff.lock().unwrap();
                            b[attempt.min(b.len() - 1)]
                        };
                        attempt += 1;
                        log::info!("[host] {host} is still unreachable ({reason})");
                        for window in router.windows_on(&host) {
                            router.sink.emit_to(
                                &window,
                                RECONNECTING_EVENT,
                                serde_json::json!({
                                    "host": host,
                                    "reason": reason,
                                    "signIn": sign_in,
                                    "retryInMs": if sign_in { None } else { Some(wait.as_millis() as u64) },
                                }),
                            );
                        }
                        if sign_in {
                            router.state.lock().unwrap().retrying.remove(&host);
                            return;
                        }
                    }
                }
            }
        });
    }

    /// Whether `host` has a live connection.
    pub fn is_connected(&self, host: &str) -> bool {
        self.state.lock().unwrap().connections.get(host).is_some_and(|c| !c.client.is_closed())
    }

    /// Put `window` on `host` (`None`: back on this computer). A Window
    /// leaving a Host is forgotten there.
    pub fn bind(&self, window: &str, host: Option<&str>) {
        let previous = {
            let mut s = self.state.lock().unwrap();
            match host {
                Some(h) => s.windows.insert(window.to_string(), h.to_string()),
                None => s.windows.remove(window),
            }
        };
        if let Some(prev) = previous.filter(|p| Some(p.as_str()) != host) {
            self.forget_window_on(window, &prev);
        }
    }

    /// The Host `window` is bound to, if any.
    pub fn host_of(&self, window: &str) -> Option<String> {
        self.state.lock().unwrap().windows.get(window).cloned()
    }

    /// The Windows on `host`: bound to it, or joined to one of its Profiles.
    pub fn windows_on(&self, host: &str) -> Vec<String> {
        let s = self.state.lock().unwrap();
        let mut out: Vec<String> = s
            .windows
            .iter()
            .filter(|(_, h)| h.as_str() == host)
            .map(|(w, _)| w.clone())
            .chain(s.joins.iter().filter(|(_, hs)| hs.contains(host)).map(|(w, _)| w.clone()))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Whether `window` is on `host`, bound or joined.
    pub fn is_on(&self, window: &str, host: &str) -> bool {
        let s = self.state.lock().unwrap();
        s.windows.get(window).is_some_and(|h| h == host) || s.joins.get(window).is_some_and(|hs| hs.contains(host))
    }

    /// `window` joined a Profile on `host` (phase 10): it hears the Host and
    /// may send it calls.
    pub fn join(&self, window: &str, host: &str) {
        self.state.lock().unwrap().joins.entry(window.to_string()).or_default().insert(host.to_string());
    }

    /// `window` left every Profile it joined on `host`; the Host forgets it
    /// unless the Window is bound there.
    pub fn leave(&self, window: &str, host: &str) {
        let bound = {
            let mut s = self.state.lock().unwrap();
            if let Some(hs) = s.joins.get_mut(window) {
                hs.remove(host);
            }
            s.windows.get(window).is_some_and(|h| h == host)
        };
        if !bound {
            self.forget_window_on(window, host);
        }
        if self.windows_on(host).is_empty() {
            self.close_host_forwards(host);
        }
    }

    /// The Hosts `window` joined.
    pub fn joined_hosts(&self, window: &str) -> Vec<String> {
        let mut out: Vec<String> =
            self.state.lock().unwrap().joins.get(window).map(|hs| hs.iter().cloned().collect()).unwrap_or_default();
        out.sort();
        out
    }

    /// The Host that sent `window` Agent control request `id`, once: where
    /// the Window's reply goes.
    pub fn request_host(&self, window: &str, id: &str) -> Option<String> {
        self.state.lock().unwrap().requests.remove(&(window.to_string(), id.to_string()))
    }

    fn client_of(&self, host: &str) -> Option<Arc<HostClient>> {
        self.state.lock().unwrap().connections.get(host).map(|c| c.client.clone())
    }

    fn forget_window_on(&self, window: &str, host: &str) {
        if let Some(client) = self.client_of(host) {
            client.client_closed(window);
        }
    }

    /// A Window closed: every Host it was on forgets it (its PTYs keep
    /// running).
    pub fn window_closed(&self, window: &str) {
        let hosts: HashSet<String> = {
            let mut s = self.state.lock().unwrap();
            s.requests.retain(|(w, _), _| w != window);
            s.windows.remove(window).into_iter().chain(s.joins.remove(window).unwrap_or_default()).collect()
        };
        for host in hosts {
            self.forget_window_on(window, &host);
            if self.windows_on(&host).is_empty() {
                self.close_host_forwards(&host);
            }
        }
    }

    /// Run a host command for `window` on `host`, whichever Host the Window
    /// is on (a local Window listing a Host's Profiles before opening one).
    pub fn call_on(&self, host: &str, window: &str, command: &str, args: Value) -> Result<Value, CallError> {
        let Some(client) = self.client_of(host) else {
            return Err(CallError::NotConnected(host.to_string()));
        };
        let mut answer = client.request(window, command, args, None::<Duration>).map_err(call_error);
        if command.starts_with("container_") {
            if let Ok(v) = &mut answer {
                self.forward_container_ports(host, v);
            }
        }
        answer
    }

    /// Run a host command for `window` on `host`, waiting at most `timeout`
    /// for its answer. The PR poller uses it with 30 seconds so one slow
    /// Host cannot hold up the others.
    pub fn call_on_with_timeout(
        &self,
        host: &str,
        window: &str,
        command: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        let Some(client) = self.client_of(host) else {
            return Err(CallError::NotConnected(host.to_string()));
        };
        client.request(window, command, args, Some(timeout)).map_err(call_error)
    }

    /// Run a host command for `window` on its Host. `None` when the Window is
    /// on this computer (the caller runs it locally).
    pub fn call(&self, window: &str, command: &str, args: Value) -> Option<Result<Value, CallError>> {
        let host = self.host_of(window)?;
        let Some(client) = self.client_of(&host) else {
            return Some(Err(CallError::NotConnected(host)));
        };
        // No time limit: Agent control's waits run through here too.
        let mut answer = client.request(window, command, args, None::<Duration>).map_err(call_error);
        // A container's state, asked for: its forwards, on this computer.
        if command.starts_with("container_") {
            if let Ok(v) = &mut answer {
                self.forward_container_ports(&host, v);
            }
        }
        Some(answer)
    }

    /// A remote Host's `ContainerInfo` (a `container-changed` payload, a
    /// `container_*` answer): make its Port forwards on this computer's
    /// localhost, the user's own, and write their local ports into it. A
    /// Host sends `localPort: 0`; a port that cannot be forwarded here stays
    /// `0`. Anything that is not a `ContainerInfo` is left alone.
    pub fn forward_container_ports(&self, host: &str, info: &mut Value) {
        let Some(workspace_id) = info.get("workspaceId").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        if info.get("forwards").is_some() {
            self.state.lock().unwrap().shown.entry(host.to_string()).or_default().insert(workspace_id.clone());
        }
        self.forward_ports(host, workspace_id, info);
    }

    /// A `container-changed` a Host broadcast: forwarded only for a
    /// Workspace this computer asked about.
    fn forward_shown_container_ports(&self, host: &str, info: &mut Value) {
        let Some(workspace_id) = info.get("workspaceId").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        let shown = self.state.lock().unwrap().shown.get(host).is_some_and(|ws| ws.contains(&workspace_id));
        if shown {
            self.forward_ports(host, workspace_id, info);
        }
    }

    /// Close a Host's Port forwards here (its connection ended, or no
    /// Window here shows it any more).
    fn close_host_forwards(&self, host: &str) {
        let ids = self.state.lock().unwrap().shown.remove(host).unwrap_or_default();
        for ws in ids {
            self.forwards.stop(&format!("{host}\n{ws}"));
        }
    }

    fn forward_ports(&self, host: &str, workspace_id: String, info: &mut Value) {
        let Some(forwards) = info.get_mut("forwards").and_then(Value::as_array_mut) else { return };
        let ports: Vec<u16> = forwards
            .iter()
            .filter_map(|f| f.get("containerPort").and_then(Value::as_u64))
            .filter_map(|p| u16::try_from(p).ok())
            .collect();
        let key = format!("{host}\n{workspace_id}");
        let opener = Arc::new(HostStreamOpener { router: self.me.clone(), host: host.to_string(), workspace_id });
        self.forwards.set_ports(&key, ports, opener);
        let local: HashMap<u16, u16> =
            self.forwards.forwards(&key).into_iter().map(|f| (f.container_port, f.local_port)).collect();
        for f in forwards.iter_mut() {
            let port = f.get("containerPort").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok());
            if let (Some(port), Value::Object(map)) = (port, f) {
                map.insert("localPort".into(), Value::from(local.get(&port).copied().unwrap_or(0)));
            }
        }
    }

    /// Close every remote Port forward (the app quits).
    pub fn stop_forwards(&self) {
        self.forwards.stop_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_runs_connect_with_keepalives_and_no_terminal() {
        let t = HostTarget::Ssh { destination: "build-box".into() };
        let ask = ConnectMode::Interactive(vec![("SSH_ASKPASS".into(), "/x/helper".into())]);
        let c = t.command(&ask);
        assert_eq!(c.get_program(), "ssh");
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(
            args,
            [
                "-T",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ControlMaster=no",
                "--",
                "build-box",
                ".abundio-server/current",
                "connect"
            ]
        );
        assert!(c.get_envs().any(|(k, v)| k == "SSH_ASKPASS" && v == Some(std::ffi::OsStr::new("/x/helper"))));
        // At app start ssh never asks.
        let batch = t.command(&ConnectMode::Batch);
        let args: Vec<_> = batch.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
        assert!(batch.get_envs().next().is_none());
        // A destination is never read as an option.
        let evil = HostTarget::Ssh { destination: "-oProxyCommand=x".into() }.command(&ask);
        let args: Vec<_> = evil.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[args.len() - 4], "--");
    }

    #[test]
    fn a_host_not_set_up_says_what_to_do() {
        let e = explain_connect_failure("the connection closed before the server answered: abundio-server: no Abundio server is running here (/h/.abundio-server/data/server.sock: No such file)");
        assert!(e.starts_with("The Abundio server is not running there") && e.contains("Start"), "{e}");
        let e = explain_connect_failure("…: bash: line 1: .abundio-server/current: No such file or directory");
        assert!(e.contains("Install"), "{e}");
        let e = explain_connect_failure("this Abundio server is version 3.0.0 (protocol 1); the app is 3.1.0 (protocol 1)");
        assert!(e.contains("Update") && e.contains("3.0.0"), "{e}");
        assert_eq!(explain_connect_failure("Permission denied (publickey)."), "Permission denied (publickey).");
    }

    #[test]
    fn a_setup_script_runs_in_the_hosts_sh_with_plain_words() {
        let t = HostTarget::Ssh { destination: "build-box".into() };
        let c = t.shell(&ConnectMode::Batch, &["claude", "codex"]);
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(&args[args.len() - 8..], ["build-box", "env", OWN_LOGIN, "sh", "-s", "--", "claude", "codex"]);
        // On this computer the login is the user's own: nothing in it is ended.
        let here = HostTarget::Direct { server: "/x".into(), data_dir: None };
        for c in [here.shell(&ConnectMode::Batch, &[]), here.sh_c(&ConnectMode::Batch, "true", &[])] {
            assert!(!format!("{c:?}").contains("ABUNDIO_SETUP_LOGIN"));
        }
        assert!(args.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
        // A login of its own: never a connection the user's ssh shares.
        assert!(args.windows(2).any(|w| w == ["-o", "ControlPath=none"]));
    }

    #[test]
    fn a_setup_script_and_its_arguments_reach_the_host_quoted() {
        let t = HostTarget::Ssh { destination: "build-box".into() };
        let c = t.sh_c(&ConnectMode::Batch, "echo \"$1\"", &["it's"]);
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(&args[args.len() - 3..], ["--", "build-box", "env ABUNDIO_SETUP_LOGIN=own sh -c 'echo \"$1\"' abundio-setup 'it'\\''s'"]);
        // What the Host's shell makes of that line.
        let out = std::process::Command::new("/bin/sh").args(["-c", &args[args.len() - 1]]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "it's\n");
    }

    #[test]
    fn only_a_failure_the_user_can_fix_stops_the_retries() {
        assert!(needs_sign_in("handshake failed: me@box: Permission denied (publickey,password)."));
        assert!(needs_sign_in("Host key verification failed."));
        assert!(!needs_sign_in("ssh: connect to host box port 22: Operation timed out"));
        assert!(!needs_sign_in("ssh: Could not resolve hostname box: nodename nor servname provided"));
        assert!(!needs_sign_in("handshake failed: the connection ended"));
    }

    #[test]
    fn reads_the_targets_the_window_sends() {
        let t: HostTarget = serde_json::from_str(r#"{"kind":"ssh","destination":"me@box"}"#).unwrap();
        assert_eq!(t, HostTarget::Ssh { destination: "me@box".into() });
        // A server path an older build saved is ignored.
        let old: HostTarget = serde_json::from_str(r#"{"kind":"ssh","destination":"me@box","server":"/opt/x/abundio-server"}"#).unwrap();
        assert_eq!(old, HostTarget::Ssh { destination: "me@box".into() });
        let d: HostTarget = serde_json::from_str(r#"{"kind":"direct","server":"/x/abundio-server","dataDir":"/d"}"#).unwrap();
        assert_eq!(d, HostTarget::Direct { server: "/x/abundio-server".into(), data_dir: Some("/d".into()) });
    }

    struct Nowhere;
    impl WindowSink for Nowhere {
        fn emit_to(&self, _w: &str, _e: &str, _p: Value) {}
        fn pty_frame(&self, _w: &str, _f: &[u8]) {}
    }

    #[test]
    fn a_window_on_this_computer_is_not_routed_and_one_on_a_lost_host_is_told() {
        let router = HostRouter::new(Arc::new(Nowhere));
        assert!(router.call("w", "pty_write", Value::Null).is_none());
        router.bind("w", Some("box"));
        assert_eq!(router.call("w", "pty_write", Value::Null), Some(Err(CallError::NotConnected("box".into()))));
        router.bind("w", None);
        assert!(router.call("w", "pty_write", Value::Null).is_none());
    }

    struct Recorder(Mutex<Vec<(String, String, Value)>>);
    impl WindowSink for Recorder {
        fn emit_to(&self, w: &str, e: &str, p: Value) {
            self.0.lock().unwrap().push((w.into(), e.into(), p));
        }
        fn pty_frame(&self, _w: &str, _f: &[u8]) {}
    }

    /// A Host may send only a server's own events (ADR-0065).
    #[test]
    fn a_host_may_send_only_a_servers_events() {
        for ok in ["workspaces-changed", "agent-signals-changed", "status-updates", "agent-control-request", "container-port-ask", "container-port-answered", "app-metrics", "watch-offer", "watch-offer-closed", "pty-status-3f2a-9c", "git-state-ws_1", "search-progress-abc"] {
            assert!(host_event_allowed(ok), "{ok}");
        }
        for bad in ["settings-store-changed", "ssh-prompt", "update-available", "whats-new", "save-all-before-quit",
            "switch-profile-request", "open-settings", "settings-set-host", "pty-status-", "pty-status-a b", "git-state-x/y"] {
            assert!(!host_event_allowed(bad), "{bad}");
        }
        let sink = Arc::new(Recorder(Mutex::new(Vec::new())));
        let router = HostRouter::new(sink.clone());
        router.join("local", "box");
        let listener = Listener { host: "box".into(), router: Arc::downgrade(&router), generation: 0 };
        listener.event(None, "settings-store-changed", serde_json::json!({ "agents": [] }));
        assert!(sink.0.lock().unwrap().is_empty());

        // A Watch offer and its answer arrive saying whose they are, so an
        // answer on one Host leaves the others' banners alone.
        listener.event(Some("local"), "watch-offer", serde_json::json!({ "ptyId": "p", "agentId": "codex", "kind": "watch" }));
        listener.event(None, "watch-offer-closed", serde_json::json!({ "agentId": "codex", "watched": false, "paneId": "a" }));
        let sent = sink.0.lock().unwrap().clone();
        let names: Vec<&str> = sent.iter().map(|(_, name, _)| name.as_str()).collect();
        assert_eq!(names, ["watch-offer", "watch-offer-closed"]);
        assert!(sent.iter().all(|(window, _, payload)| window == "local" && payload["fromHost"] == "box"));
    }

    #[test]
    fn a_remote_containers_ports_are_forwarded_here_and_written_into_its_state() {
        let sink = Arc::new(Recorder(Mutex::new(Vec::new())));
        let router = HostRouter::new(sink.clone());
        router.join("w", "box");
        let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        let listener = Listener { host: "box".into(), router: Arc::downgrade(&router), generation: 0 };
        // Another Profile's container on the shared Host: nothing here.
        listener.event(
            None,
            "container-changed",
            serde_json::json!({ "workspaceId": "theirs", "forwards": [{ "containerPort": free, "localPort": 0 }] }),
        );
        assert!(router.forwards.forwards("box\ntheirs").is_empty());
        // This computer asked about "ws" (a Window shows it).
        router.forward_container_ports("box", &mut serde_json::json!({ "workspaceId": "ws", "forwards": [] }));
        listener.event(
            None,
            "container-changed",
            serde_json::json!({ "workspaceId": "ws", "phase": "ready",
                "forwards": [{ "containerPort": free, "localPort": 0 }] }),
        );
        let sent = sink.0.lock().unwrap().clone();
        let (_, name, payload) = sent.last().unwrap();
        assert_eq!(name, "container-changed");
        // The same number when free (another test may have taken it since).
        let local = router.forwards.forwards("box\nws")[0].local_port;
        assert_ne!(local, 0);
        assert_eq!(payload["forwards"][0]["localPort"], local);
        assert_eq!(payload["fromHost"], "box");
        // Listening here; with the Host not connected a connection is closed.
        let mut c = std::net::TcpStream::connect(("127.0.0.1", local)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut buf = Vec::new();
        use std::io::Read;
        assert!(c.read_to_end(&mut buf).map(|n| n == 0).unwrap_or(true));
        // The ports went: so did the listener.
        let mut info = serde_json::json!({ "workspaceId": "ws", "forwards": [] });
        router.forward_container_ports("box", &mut info);
        assert!(router.forwards.forwards("box\nws").is_empty());
        // Not a ContainerInfo: untouched.
        let mut other = serde_json::json!({ "forwards": [{ "containerPort": 1 }] });
        router.forward_container_ports("box", &mut other);
        assert_eq!(other["forwards"][0].get("localPort"), None);
    }

    #[test]
    fn leaving_a_host_closes_its_forwards() {
        let sink = Arc::new(Recorder(Mutex::new(Vec::new())));
        let router = HostRouter::new(sink.clone());
        router.join("w", "box");
        let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        let mut info = serde_json::json!({ "workspaceId": "ws", "forwards": [{ "containerPort": free, "localPort": 0 }] });
        router.forward_container_ports("box", &mut info);
        assert_eq!(router.forwards.forwards("box\nws").len(), 1);
        router.leave("w", "box");
        assert!(router.forwards.forwards("box\nws").is_empty());
        // And an event after that opens none again.
        let listener = Listener { host: "box".into(), router: Arc::downgrade(&router), generation: 0 };
        listener.event(None, "container-changed", info);
        assert!(router.forwards.forwards("box\nws").is_empty());
    }

    /// Ids are unique only within one backend: a forwarded event says
    /// which Host sent it.
    #[test]
    fn a_hosts_event_says_which_host_sent_it() {
        let sink = Arc::new(Recorder(Mutex::new(Vec::new())));
        let router = HostRouter::new(sink.clone());
        router.join("local", "box");
        let listener = Listener { host: "box".into(), router: Arc::downgrade(&router), generation: 0 };
        listener.event(None, "workspaces-changed", serde_json::json!({ "profileId": "p" }));
        listener.event(None, "profiles-changed", Value::Null);
        listener.event(None, "status-updates", serde_json::json!([{ "ptyId": "y" }]));
        listener.event(
            None,
            "app-metrics",
            serde_json::json!({ "cpuPercent": 5.0, "memoryUsedBytes": 1, "memoryTotalBytes": 2 }),
        );
        let got = sink.0.lock().unwrap().clone();
        assert_eq!(got[0].2, serde_json::json!({ "profileId": "p", "fromHost": "box" }));
        assert_eq!(got[1].2, serde_json::json!({ "fromHost": "box" }));
        assert_eq!(got[2].2, serde_json::json!([{ "ptyId": "y", "fromHost": "box" }]));
        assert_eq!(
            got[3].2,
            serde_json::json!({ "cpuPercent": 5.0, "memoryUsedBytes": 1, "memoryTotalBytes": 2, "fromHost": "box" })
        );
        // What cannot say where it came from never reaches a Window.
        let before = sink.0.lock().unwrap().len();
        listener.event(None, "profiles-changed", serde_json::json!("text"));
        listener.event(None, "status-updates", serde_json::json!([1, 2]));
        assert_eq!(sink.0.lock().unwrap().len(), before);
    }

    /// Phase 10: a local Window joining Profiles on two Hosts is on both,
    /// stays unrouted for its own calls, and forgets them when it closes.
    #[test]
    fn a_window_joins_hosts_besides_its_own() {
        let router = HostRouter::new(Arc::new(Nowhere));
        router.bind("remote", Some("box"));
        router.join("local", "box");
        router.join("local", "lab");
        assert!(router.call("local", "pty_write", Value::Null).is_none(), "its own calls stay here");
        assert!(router.is_on("local", "lab") && router.is_on("remote", "box") && !router.is_on("remote", "lab"));
        assert_eq!(router.windows_on("box"), ["local", "remote"]);
        assert_eq!(router.joined_hosts("local"), ["box", "lab"]);
        assert_eq!(router.call_on("lab", "local", "x", Value::Null), Err(CallError::NotConnected("lab".into())));
        router.leave("local", "lab");
        assert!(!router.is_on("local", "lab"));
        // A reply finds the Host that asked, once.
        router.state.lock().unwrap().requests.insert(("local".into(), "r1".into()), "box".into());
        assert_eq!(router.request_host("local", "r1").as_deref(), Some("box"));
        assert_eq!(router.request_host("local", "r1"), None);
        router.window_closed("local");
        assert_eq!(router.windows_on("box"), ["remote"]);
        assert!(router.joined_hosts("local").is_empty());
    }
}
