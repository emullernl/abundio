//! Provisioning of Agent status hooks.
//!
//! When the user enables "Agent status hooks", Abundio registers a hook in each
//! installed Agent's config so the Agent runs the `abundio-hook` relay on its
//! lifecycle events. The relay POSTs to the loopback `hook_server`.
//!
//! See `docs/adr/0003-agent-hooks-provisioned-globally.md`. Provisioning is
//! global (per-user config dirs), idempotent, and removes only Abundio's own
//! entries on disable. Agents with a standalone hooks file get an Abundio-owned
//! file (deleted on disable); Claude and Gemini/Qwen have no separate hooks
//! file, so their entries are merged into `settings.json` and identified by the
//! relay-script path in the hook `command`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use serde_json::{json, Value};

use crate::error::AbundioError;

/// One-shot guard so startup provisioning runs a single time per process,
/// however many Windows call into it. Managed in `lib.rs` and read by the
/// `agent_hooks_provision_startup` command. See ADR-0003 (Revisited).
#[derive(Default)]
pub struct StartupProvisionGuard(AtomicBool);

impl StartupProvisionGuard {
    /// Returns true exactly once — on the first call this process. Subsequent
    /// calls (e.g. from other Windows' rehydrate) return false.
    pub fn claim(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }
}

/// `$3` = `sign`: the hook of every tool call, sent only for a Subagent's (the
/// payload names it) and at most once a minute for each, in the background,
/// because the Agent may wait for its hooks (ADR-0022). The stamps live beside
/// the script, never in a shared folder such as `/tmp`; where they cannot be
/// written (a container mounts the folder read-only), every one is sent.
///
/// `$3` = `session`: only the payload's session id is sent on (Lumo, whose
/// `session_end` carries the whole conversation). The payload is one line of
/// JSON, where a quote inside a text is escaped, so `"session_id":` is always
/// a key; the payload's own is right after `event`, or the last one.
const RELAY_SH: &str = r#"#!/bin/sh
# Abundio agent status hook relay — auto-generated, do not edit.
# Pure observer: always exits 0 with empty-JSON stdout, never influences the
# agent. No-op when not running inside Abundio.
if [ -z "$ABUNDIO_PTY_ID" ] || [ -z "$ABUNDIO_HOOK_PORT" ]; then
  printf '{}'
  exit 0
fi
post() {
  curl -s -m 2 -X POST \
    -H "X-Abundio-Token: ${ABUNDIO_HOOK_TOKEN}" \
    -H "X-Abundio-Workspace: ${ABUNDIO_WORKSPACE_NAME}" \
    -H "X-Abundio-Window-Label: ${ABUNDIO_WINDOW_LABEL}" \
    --data-binary @- \
    "http://${ABUNDIO_HOOK_HOST:-127.0.0.1}:${ABUNDIO_HOOK_PORT}/hook?event=$1&agent=$2&pty=${ABUNDIO_PTY_ID}" \
    >/dev/null 2>&1 || true
}
if [ "$3" = sign ]; then
  # A subagent is alive: say so at most once a minute.
  body=$(cat)
  id=$(printf '%s' "$body" | LC_ALL=C sed -n 's/.*"agent_\{0,1\}[iI]d" *: *"\([A-Za-z0-9_.-]\{1,100\}\)".*/\1/p' | head -n 1)
  if [ -n "$id" ]; then
    stamp="${0%/*}/signs/${ABUNDIO_PTY_ID}-$id"
    now=$(date +%s)
    last=$(cat "$stamp" 2>/dev/null)
    case "$last" in '' | *[!0-9]*) last=0 ;; esac
    if [ $((now - last)) -ge 60 ] || [ "$now" -lt "$last" ]; then
      { printf '%s' "$now" >"$stamp"; } 2>/dev/null
      printf '%s' "$body" | post "$1" "$2" >/dev/null 2>&1 &
    fi
  fi
elif [ "$3" = session ]; then
  id=$(LC_ALL=C sed -n \
    -e 's/^{"event":"[a-z_]*","session_id":"\([A-Za-z0-9_.-]\{1,100\}\)".*/\1/p' -e t \
    -e 's/.*"session_id" *: *"\([A-Za-z0-9_.-]\{1,100\}\)".*/\1/p' | head -n 1)
  printf '{"session_id":"%s"}' "$id" | post "$1" "$2"
else
  post "$1" "$2"
fi
printf '{}'
exit 0
"#;

/// Sends with `curl.exe` (part of Windows), which starts faster than
/// `Invoke-RestMethod` and takes the payload straight from the Agent: Windows
/// PowerShell reads stdin in the console's code page, which garbles UTF-8. Only
/// `sign` and `session` have to read it, so there both ways are set to UTF-8.
const RELAY_PS1: &str = r#"# Abundio agent status hook relay (PowerShell) — auto-generated, do not edit.
# Pure observer: always exits 0 with empty-JSON stdout (nothing at all for
# `session`: Lumo adds a hook's output to the prompt). No-op outside Abundio.
$say = if ($args[2] -eq 'session') { $null } else { '{}' }
if (-not $env:ABUNDIO_PTY_ID -or -not $env:ABUNDIO_HOOK_PORT) { $say; exit 0 }
$send = @(
  '-s', '-m', '2', '-o', 'NUL', '--noproxy', '127.0.0.1', '-X', 'POST',
  '-H', "X-Abundio-Token: $($env:ABUNDIO_HOOK_TOKEN)",
  '--data-binary', '@-',
  "http://127.0.0.1:$($env:ABUNDIO_HOOK_PORT)/hook?event=$($args[0])&agent=$($args[1])&pty=$($env:ABUNDIO_PTY_ID)"
)
if ($args[2] -eq 'sign' -or $args[2] -eq 'session') {
  $utf8 = New-Object Text.UTF8Encoding $false
  $body = (New-Object IO.StreamReader ([Console]::OpenStandardInput()), $utf8).ReadToEnd()
}
if ($args[2] -eq 'sign') {
  # A subagent is alive: say so at most once a minute.
  if ($body -notmatch '"agent_?id"\s*:\s*"([A-Za-z0-9_.-]{1,100})"') { '{}'; exit 0 }
  try {
    $stamp = Join-Path (Join-Path $PSScriptRoot 'signs') "$($env:ABUNDIO_PTY_ID)-$($Matches[1])"
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $last = 0
    if (Test-Path -LiteralPath $stamp) { $last = [long](Get-Content -LiteralPath $stamp -Raw) }
    if ($now -ge $last -and $now - $last -lt 60) { '{}'; exit 0 }
    Set-Content -LiteralPath $stamp -Value $now -NoNewline -ErrorAction Stop
  } catch { }
  $OutputEncoding = $utf8
  try { $body | curl.exe @send } catch { }
} elseif ($args[2] -eq 'session') {
  $id = ''
  if ($body -match '^\{"event":"[a-z_]*","session_id":"([A-Za-z0-9_.-]{1,100})"') { $id = $Matches[1] }
  elseif ($body -match '.*"session_id"\s*:\s*"([A-Za-z0-9_.-]{1,100})"') { $id = $Matches[1] }
  $OutputEncoding = $utf8
  try { ('{"session_id":"' + $id + '"}') | curl.exe @send } catch { }
} else {
  try { curl.exe @send } catch { }
}
$say
exit 0
"#;

/// Resolved relay script paths for both shells.
struct RelayPaths {
    sh: PathBuf,
    ps1: PathBuf,
}

impl RelayPaths {
    /// The relay script for the current platform.
    fn primary(&self) -> &Path {
        #[cfg(windows)]
        {
            &self.ps1
        }
        #[cfg(not(windows))]
        {
            &self.sh
        }
    }
}

fn io_err(msg: String) -> AbundioError {
    AbundioError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        msg,
    ))
}

/// Directory holding the relay scripts (inside Abundio's own data dir).
fn relay_dir() -> PathBuf {
    // Deliberately SHARED across versions, unlike the database and the shell
    // integration scripts: the relay is version-independent (it reads its port
    // and token from the pane's environment at fire time), and a second copy
    // would mean provisioning the user's global agent config twice.
    crate::app_paths::hooks_dir()
}

/// Compute the relay script paths without writing them. Used by the read-only
/// inspection paths (`config_state`, `agent_hook_status`) which must not have
/// the side effect of (re)writing the scripts.
fn relay_paths() -> RelayPaths {
    let dir = relay_dir();
    RelayPaths {
        sh: dir.join("abundio-hook.sh"),
        ps1: dir.join("abundio-hook.ps1"),
    }
}

/// Refresh the relay scripts on disk to match this binary's `RELAY_SH` /
/// `RELAY_PS1`. Safe to call unconditionally on startup — the scripts are
/// pure functions of the binary, contain no user data, and overwriting them
/// is the only way to roll out a relay change without making users toggle
/// the setting off and on. Does **not** touch user-config hook entries —
/// those stay driven by `provision()` (the toggle path).
pub fn refresh_relay_scripts() -> Result<(), AbundioError> {
    write_relay_scripts().map(|_| ())
}

/// The folder where the relay's `sign` mode notes when it last sent each
/// Subagent's sign of life, without the notes a day old. A failure here only
/// means more signs are sent.
fn tidy_sign_stamps(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    for stamp in fs::read_dir(dir).into_iter().flatten().flatten() {
        let modified = stamp.metadata().and_then(|m| m.modified());
        if modified.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > day)) {
            let _ = fs::remove_file(stamp.path());
        }
    }
}

/// Write both relay scripts; make the shell script executable on Unix.
fn write_relay_scripts() -> Result<RelayPaths, AbundioError> {
    let paths = relay_paths();
    fs::create_dir_all(relay_dir())?;
    tidy_sign_stamps(&relay_dir().join("signs"));
    fs::write(&paths.sh, RELAY_SH)?;
    fs::write(&paths.ps1, RELAY_PS1)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&paths.sh, fs::Permissions::from_mode(0o755))?;
    }
    Ok(paths)
}

fn write_atomic(path: &Path, content: &str) -> Result<(), AbundioError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("abundio-tmp");
    // fsync before rename: without this, a power loss between rename and the
    // kernel's page flush can leave the published file empty or partial,
    // which the next launch sees as unparseable and aborts on. Cost is one
    // fsync per provision (only on toggle changes).
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Hook command string for a command-hook agent (Claude / Gemini / Codex).
fn command_str(relay: &Path, event: &str, agent: &str) -> String {
    let p = relay.to_string_lossy();
    #[cfg(windows)]
    {
        format!(
            "powershell -NoProfile -ExecutionPolicy Bypass -File \"{}\" {} {}",
            p, event, agent
        )
    }
    #[cfg(not(windows))]
    {
        format!("sh \"{}\" {} {}", p, event, agent)
    }
}

/// A single Claude/Gemini-style hook matcher group `{ matcher?, hooks: [...] }`.
fn make_group(matcher: Option<&str>, command: &str, async_hook: bool) -> Value {
    let mut handler = json!({ "type": "command", "command": command });
    if async_hook {
        handler["async"] = json!(true);
    }
    let mut group = json!({ "hooks": [handler] });
    if let Some(m) = matcher {
        group["matcher"] = json!(m);
    }
    group
}

/// True when a matcher group was installed by Abundio (a handler whose
/// `command` references the relay script).
fn group_is_abundio(group: &Value, relay_marker: &str) -> bool {
    group
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|handlers| {
            handlers.iter().any(|h| {
                h.get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| c.contains(relay_marker))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

/// Events to register for a `settings.json`-merge agent: (event, matcher, async).
fn merge_agent_events(agent: &str) -> Vec<(&'static str, Option<&'static str>, bool)> {
    match agent {
        // SubagentStart/SubagentStop drive the ADR-0022 hold: the pane stays
        // Working past `Stop` while background subagents still run. Qwen forked
        // from Gemini CLI but has since adopted Claude's hook vocabulary
        // (verified against qwen 0.15.6: PascalCase events, no BeforeAgent/
        // AfterAgent), so it registers Claude's set — see
        // docs/plans/subagent-aware-status.md.
        "claude" | "qwen" => vec![
            ("UserPromptSubmit", None, true),
            ("PermissionRequest", None, true),
            ("Stop", None, true),
            ("StopFailure", None, true),
            ("SubagentStart", None, true),
            ("SubagentStop", None, true),
            ("SessionEnd", None, true),
        ],
        // Gemini: `Notification` is its only permission signal. We register it
        // without a matcher (the exact tool-permission matcher token is
        // undocumented; a wrong matcher would fire never). Non-permission
        // notifications also flipping to "waiting" is an accepted limitation.
        // No subagent events exist — Gemini subagents are synchronous tool
        // calls, so AfterAgent cannot fire while one runs.
        "gemini" => vec![
            ("BeforeAgent", None, false),
            ("AfterAgent", None, false),
            ("Notification", None, false),
            ("SessionEnd", None, false),
        ],
        _ => vec![],
    }
}

/// Merge (or strip) Abundio's hook entries in a co-owned `settings.json`.
fn provision_merge_settings(
    path: &Path,
    enabled: bool,
    agent: &str,
    relay: &Path,
) -> Result<(), AbundioError> {
    let relay_marker = relay.to_string_lossy().into_owned();

    let mut root: Value = if path.exists() {
        let text = fs::read_to_string(path)?;
        if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&text).map_err(|e| {
                io_err(format!(
                    "{} is not valid JSON ({}) — skipped hook provisioning",
                    path.display(),
                    e
                ))
            })?
        }
    } else if enabled {
        json!({})
    } else {
        return Ok(()); // nothing to strip
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| io_err(format!("{} is not a JSON object", path.display())))?;

    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    let hooks_obj = hooks
        .as_object_mut()
        .ok_or_else(|| io_err(format!("{} has a non-object `hooks` key", path.display())))?;

    // Always strip prior Abundio entries first — idempotent, and the disable path.
    for value in hooks_obj.values_mut() {
        if let Some(arr) = value.as_array_mut() {
            arr.retain(|group| !group_is_abundio(group, &relay_marker));
        }
    }

    if enabled {
        for (event, matcher, async_hook) in merge_agent_events(agent) {
            let cmd = command_str(relay, event, agent);
            let group = make_group(matcher, &cmd, async_hook);
            if let Some(arr) = hooks_obj
                .entry(event)
                .or_insert_with(|| json!([]))
                .as_array_mut()
            {
                arr.push(group);
            }
        }
    }

    // Tidy: drop emptied event arrays and an emptied `hooks` object.
    hooks_obj.retain(|_, v| v.as_array().map(|a| !a.is_empty()).unwrap_or(true));
    if hooks_obj.is_empty() {
        obj.remove("hooks");
    }

    let serialized =
        serde_json::to_string_pretty(&root).map_err(|e| io_err(e.to_string()))?;
    write_atomic(path, &serialized)?;
    Ok(())
}

/// Merge (or strip) Abundio's `[[hooks]]` entries in a co-owned TOML config
/// (Kimi Code's `config.toml`, Mistral Vibe's `hooks.toml`). Counterpart of `provision_merge_settings` for
/// `ConfigFormat::Toml`; `toml_edit` preserves the user's comments and layout,
/// where a serde rewrite would destroy them. Abundio's entries are recognized
/// by the relay path inside `command` — Kimi's strict loader forbids any
/// marker key (only event/matcher/command/timeout are legal; an unknown key
/// makes kimi reject its whole hooks section, silencing the user's own hooks).
///
/// Several Abundio installs may share Vibe's file (the desktop app and a local
/// Abundio server), and Vibe drops and reports a duplicate `name`. So for Vibe
/// an enable also replaces the other install's entries, whose relay does the
/// same for a PTY of either; a disable strips only this install's own.
fn provision_merge_toml_hooks(
    path: &Path,
    enabled: bool,
    hooks_of: TomlHooks,
    relay: &Path,
) -> Result<(), AbundioError> {
    let relay_marker = relay.to_string_lossy().into_owned();
    let strip = |t: &dyn toml_edit::TableLike| {
        toml_str(t, "command").is_some_and(|c| c.contains(relay_marker.as_str()))
            || (enabled && matches!(hooks_of, TomlHooks::Vibe(_)) && is_abundio_vibe_entry(t))
    };

    let mut doc: toml_edit::DocumentMut = if path.exists() {
        let text = fs::read_to_string(path)?;
        text.parse().map_err(|e| {
            io_err(format!(
                "{} is not valid TOML ({}) — skipped hook provisioning",
                path.display(),
                e
            ))
        })?
    } else if enabled {
        toml_edit::DocumentMut::new()
    } else {
        return Ok(()); // nothing to strip
    };

    // Always strip prior Abundio entries first — idempotent, and the disable
    // path. `hooks` may be either the `[[hooks]]` header form (ArrayOfTables)
    // or the equally-legal inline form `hooks = [{ ... }]` (a Value array of
    // inline tables) — both are handled, keeping whichever form the user wrote.
    if let Some(item) = doc.get_mut("hooks") {
        if let Some(hooks) = item.as_array_of_tables_mut() {
            hooks.retain(|t| !strip(t));
        } else if let Some(arr) = item.as_value_mut().and_then(|v| v.as_array_mut()) {
            arr.retain(|v| !v.as_inline_table().is_some_and(|t| strip(t)));
        }
    }

    if enabled {
        let item = doc
            .entry("hooks")
            .or_insert(toml_edit::Item::ArrayOfTables(Default::default()));
        if let Some(hooks) = item.as_array_of_tables_mut() {
            for event in hooks_of.events() {
                let mut t = toml_edit::Table::new();
                for (key, value) in hooks_of.entry(event, relay) {
                    t[key] = toml_edit::value(value);
                }
                hooks.push(t);
            }
        } else if let Some(arr) = item.as_value_mut().and_then(|v| v.as_array_mut()) {
            // The user keeps their hooks in the inline form — append matching
            // inline tables rather than forcing a format change on their file.
            for event in hooks_of.events() {
                let mut t = toml_edit::InlineTable::new();
                for (key, value) in hooks_of.entry(event, relay) {
                    t.insert(key, value.into());
                }
                arr.push(toml_edit::Value::InlineTable(t));
            }
        } else {
            return Err(io_err(format!(
                "{} has a non-array `hooks` key — skipped hook provisioning",
                path.display()
            )));
        }
    }

    // Tidy: drop an emptied hooks array (either form) so a disable leaves no trace.
    let hooks_emptied = doc
        .get("hooks")
        .map(|item| {
            item.as_array_of_tables()
                .map(|a| a.is_empty())
                .or_else(|| item.as_array().map(|a| a.is_empty()))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if hooks_emptied {
        doc.remove("hooks");
    }

    write_atomic(path, &doc.to_string())?;
    Ok(())
}

/// Write or delete an Abundio-owned config file.
fn provision_own_file(path: &Path, enabled: bool, content: &str) -> Result<(), AbundioError> {
    if enabled {
        write_atomic(path, content)?;
    } else if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Codex's hooks: event, matcher, and whether it is a Subagent's sign of life.
/// `PreToolUse` runs in the background and the relay sends only a Subagent's.
/// A Subagent the main Agent closes sends no `SubagentStop`; the tool that
/// closed it says which (its name has the tool set's in front:
/// `multi_agent_v1close_agent`).
const CODEX_HOOKS: &[(&str, Option<&str>, bool)] = &[
    ("UserPromptSubmit", None, false),
    ("PermissionRequest", None, false),
    ("PreToolUse", None, true),
    ("PostToolUse", Some("^.*close_agent$"), false),
    ("Stop", None, false),
    ("SubagentStart", None, false),
    ("SubagentStop", None, false),
];

/// Codex `hooks.json` (Abundio-owned). Same matcher-group shape as Claude.
fn codex_config(relay: &Path) -> Result<String, AbundioError> {
    let mut hooks = serde_json::Map::new();
    for (event, matcher, sign) in CODEX_HOOKS {
        let mut cmd = command_str(relay, event, "codex");
        if *sign {
            cmd.push_str(" sign");
        }
        hooks.insert(event.to_string(), json!([make_group(*matcher, &cmd, *sign)]));
    }
    serde_json::to_string_pretty(&json!({ "hooks": hooks }))
        .map_err(|e| io_err(e.to_string()))
}

/// How long Copilot and Grok Build let one hook run before they kill it.
const HOOK_TIMEOUT_SEC: u32 = 30;

/// What Copilot's own PowerShell runs for a hook: see [`copilot_config`]. The
/// payload goes from Copilot straight to `curl`, so PowerShell cannot change
/// its encoding.
fn copilot_powershell(event: &str) -> String {
    format!(
        "if ($env:ABUNDIO_PTY_ID -and $env:ABUNDIO_HOOK_PORT) {{ \
         curl.exe -s -m 2 -o NUL --noproxy 127.0.0.1 -X POST -H \"X-Abundio-Token: $env:ABUNDIO_HOOK_TOKEN\" --data-binary '@-' \
         \"http://127.0.0.1:$($env:ABUNDIO_HOOK_PORT)/hook?event={event}&agent=copilot&pty=$($env:ABUNDIO_PTY_ID)\" \
         }}; '{{}}'; exit 0"
    )
}

/// Copilot CLI hook file (Abundio-owned). Copilot wants `bash` + `powershell`
/// keys on the command rather than a single `command`, and supports an optional
/// `matcher` regex on a hook entry — tested against `notification_type` for
/// `notification`, against `toolName` for tool hooks, and anchored as
/// `^(?:pattern)$` by Copilot.
///
/// Waiting is driven by `notification` scoped to `permission_prompt` (the only
/// notification that means a genuine permission block), not the noisy
/// `permissionRequest` (which fired per permission-gated tool even on autopilot
/// and needed a 1500ms debounce). `preToolUse` is kept *only* for the two tools
/// whose execution IS a prompt blocking on the user — `exit_plan_mode` and
/// `ask_user`, which emit no `notification`. See ADR-0015.
///
/// Which Subagents still run is read from Copilot's session file
/// (`copilot_log.rs`, ADR-0022). Where that cannot be read (`signs`: inside a
/// container), a second `preToolUse` hook with no matcher takes a Subagent's
/// tool calls for its signs of life. Copilot waits for its hooks, so nowhere
/// else: on Windows each one starts PowerShell. A container runs the `sh`
/// relay, which answers at once and sends in the background.
///
/// On Windows Copilot runs the `powershell` text in a PowerShell of its own, so
/// it sends with `curl.exe` (part of Windows) right there. Starting the `.ps1`
/// relay from it means a second PowerShell: 4 s in all on a slower machine, and
/// 8 s for three Subagents at once, past the limit at which Copilot kills the
/// hook, so nothing arrived. `HOOK_TIMEOUT_SEC` leaves room for more at
/// once; `curl` itself gives up after 2 s.
fn copilot_config(relay: &RelayPaths, signs: bool) -> Result<String, AbundioError> {
    let bash = |event: &str| format!("sh \"{}\" {} copilot", relay.sh.to_string_lossy(), event);
    let mut hooks = serde_json::Map::new();
    // (event, optional matcher). The matcher is the raw pattern; Copilot anchors
    // it `^(?:pattern)$`.
    // subagentStart/subagentStop drive the ADR-0022 hold. Older versions send
    // neither for the built-in `general-purpose` agent, and only an `agentName`.
    for (event, matcher, mode) in [
        ("userPromptSubmitted", None, ""),
        ("preToolUse", Some("exit_plan_mode|ask_user"), ""),
        ("preToolUse", None, " sign"),
        ("notification", Some("permission_prompt"), ""),
        ("subagentStart", None, ""),
        ("subagentStop", None, ""),
        ("agentStop", None, ""),
        ("errorOccurred", None, ""),
        ("sessionEnd", None, ""),
    ] {
        if mode == " sign" && !signs {
            continue;
        }
        let mut entry = json!({
            "type": "command",
            "bash": bash(event) + mode,
            "powershell": copilot_powershell(event),
            "timeoutSec": HOOK_TIMEOUT_SEC,
        });
        if let Some(m) = matcher {
            entry["matcher"] = json!(m);
        }
        if let Some(entries) = hooks.entry(event).or_insert_with(|| json!([])).as_array_mut() {
            entries.push(entry);
        }
    }
    serde_json::to_string_pretty(&json!({ "version": 1, "hooks": hooks }))
        .map_err(|e| io_err(e.to_string()))
}

/// Grok Build hooks file (Abundio-owned, personal scope `~/.grok/hooks/`).
/// Claude-compatible matcher-group schema, so `make_group` produces the right
/// shape. Grok rejects a matcher on the lifecycle events (SessionStart,
/// SessionEnd, Stop, UserPromptSubmit) — only `Notification` gets one here.
/// `type: "http"` hooks exist but are unusable: the loopback port is
/// per-launch, so the env-driven relay script is used like every other agent.
/// Each gets a limit of its own: the defaults (1.5 s for `SessionEnd`, 5 s for
/// `SubagentStart`) are too short for PowerShell on a slower machine.
/// Hook failures are fail-open on Grok's side and the relay always exits 0,
/// so a dead relay can never block a tool call.
fn grok_config(relay: &Path) -> Result<String, AbundioError> {
    let mut hooks = serde_json::Map::new();
    for event in GROK_EVENTS {
        let cmd = command_str(relay, event, "grok");
        let matcher = (*event == "Notification").then_some(GROK_NOTIFICATION_MATCHER);
        let mut group = make_group(matcher, &cmd, false);
        group["hooks"][0]["timeout"] = json!(HOOK_TIMEOUT_SEC);
        hooks.insert(event.to_string(), json!([group]));
    }
    serde_json::to_string_pretty(&json!({ "hooks": hooks }))
        .map_err(|e| io_err(e.to_string()))
}

/// OpenCode plugin source (Abundio-owned). Forwards lifecycle events directly
/// to the loopback server — OpenCode plugins are JS, so no relay is needed.
fn opencode_plugin() -> String {
    r#"// Abundio agent status hook plugin — auto-generated, do not edit.
// Forwards OpenCode lifecycle events to Abundio's loopback status server.
export const AbundioStatus = async () => {
  const post = (type, properties) => {
    const pty = process.env.ABUNDIO_PTY_ID;
    const port = process.env.ABUNDIO_HOOK_PORT;
    const token = process.env.ABUNDIO_HOOK_TOKEN;
    if (!pty || !port || !type) return;
    // The payload lets Abundio tell child (subagent) sessions apart from the
    // pane's own session (info.parentID / sessionID) — see ADR-0022.
    let body = "{}";
    try {
      body = JSON.stringify(properties ?? {});
    } catch {}
    fetch(
      `http://${process.env.ABUNDIO_HOOK_HOST || "127.0.0.1"}:${port}/hook?event=${encodeURIComponent(type)}` +
        `&agent=opencode&pty=${encodeURIComponent(pty)}`,
      { method: "POST", headers: { "X-Abundio-Token": token ?? "" }, body },
    ).catch(() => {});
  };
  // Subagent sessions, and when Abundio last heard of each. All but a few of a
  // Subagent's events only say that it is alive: one a minute is enough.
  const children = new Map();
  const TOLD = /^(session\.(created|updated|idle|error|deleted)|permission\..*)$/;
  return {
    event: async ({ event }) => {
      const type = event && event.type;
      const p = (event && event.properties) || {};
      const info = p.info || {};
      if (/^session\.(created|updated)$/.test(type) && info.id && info.parentID) {
        children.set(info.id, Date.now());
      }
      const child = p.sessionID || info.sessionID || (p.part && p.part.sessionID);
      if (children.has(child) && !TOLD.test(type)) {
        if (Date.now() - children.get(child) < 60000) return;
        children.set(child, Date.now());
        post(type, { sessionID: child });
        return;
      }
      if (type === "session.deleted") children.delete(child || info.id);
      post(type, event && event.properties);
    },
  };
};
"#
    .to_string()
}

/// First line of every OpenCode 1.x plugin body Abundio has ever written. On
/// 2.x the 1.x file is removed only when it starts with this, so a user's own
/// `plugin/abundio.ts` is never touched.
const OPENCODE_V1_HEADER: &str = "// Abundio agent status hook plugin — auto-generated";

/// OpenCode 2.x TUI plugin source (Abundio-owned). See ADR-0045.
///
/// 2.x runs every TUI against one shared background server, so a *server*
/// plugin sees the server's environment, not the pane's. A TUI plugin runs in
/// the pane's own process: its `ABUNDIO_*` env is the pane's, and only it knows
/// which session is on screen. It classifies each event as the on-screen
/// session (`self`), a Subagent of it (`child`), or foreign (dropped — every
/// TUI on the server receives every session's events), and forwards the raw
/// event name with `{ v: 2, scope, sessionID }`. The name→status table lives in
/// `hook_route.rs` (`OPENCODE_V2_SELF`). A session switch fires no event, so the
/// route is also polled; `abundio.session.shown` reports the switch. The same
/// poll reports which Subagents run (`abundio.subagents`), so one whose stop
/// was missed still goes: on every change, and once a minute while any run or
/// the last change is recent, in case a report was lost.
///
/// Import-free on purpose: bare imports do not resolve for plugins OpenCode
/// discovers on disk. No message content is ever forwarded.
fn opencode_tui_plugin() -> String {
    r#"// Abundio agent status hook plugin (OpenCode 2.x TUI) — auto-generated, do not edit.
// Forwards the on-screen session's lifecycle events to Abundio's loopback
// status server. See Abundio's ADR-0045.
const FORWARDED = new Set([
  "session.created",
  "session.execution.started",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
  "session.retry.scheduled",
  "session.deleted",
  "permission.asked",
  "permission.replied",
  "form.created",
  "form.replied",
  "form.cancelled",
]);

export default {
  id: "abundio.status-tui",
  setup(ctx) {
    const pty = process.env.ABUNDIO_PTY_ID;
    const port = process.env.ABUNDIO_HOOK_PORT;
    const token = process.env.ABUNDIO_HOOK_TOKEN;
    if (!pty || !port) return;

    const post = (type, body) => {
      fetch(
        `http://${process.env.ABUNDIO_HOOK_HOST || "127.0.0.1"}:${port}/hook?event=${encodeURIComponent(type)}` +
          `&agent=opencode&pty=${encodeURIComponent(pty)}`,
        {
          method: "POST",
          headers: { "X-Abundio-Token": token ?? "" },
          body: JSON.stringify({ v: 2, ...body }),
        },
      ).catch(() => {});
    };
    const rootOf = (id) => {
      try {
        return ctx.data.session.root(id) || id;
      } catch {
        return id;
      }
    };
    const onScreen = () => {
      try {
        const route = ctx.ui.router.current();
        if (route && route.type === "session") return rootOf(route.sessionID);
      } catch {}
      return null;
    };

    // The root session on screen (null on the home screen) and the Subagent
    // sessions known to belong to it.
    let shown = null;
    const children = new Set();
    let reported = { ids: "", changedAt: 0, sentAt: 0 };
    // The Subagents of a root session that run now, or null when unknown.
    const runningUnder = (root) => {
      try {
        return (ctx.data.session.family(root) || []).filter(
          (id) => id !== root && ctx.data.session.status(id) === "running",
        );
      } catch {
        return null; // unknown is not "none"
      }
    };
    const asList = (ids) => ids.map((id) => ({ id }));
    const reportSubagents = () => {
      const running = shown && runningUnder(shown);
      if (!running) return;
      const ids = running.join(" ");
      const now = Date.now();
      if (ids !== reported.ids) reported = { ids, changedAt: now, sentAt: 0 };
      const recent = now - reported.changedAt < 300000;
      if ((!ids && !recent) || now - reported.sentAt < 60000) return;
      reported.sentAt = now;
      post("abundio.subagents", { scope: "self", subagents: asList(running) });
    };
    const sync = () => {
      const now = onScreen();
      if (now === shown) return;
      shown = now;
      children.clear();
      const subagents = (now && runningUnder(now)) || [];
      const at = subagents.length > 0 ? Date.now() : 0;
      reported = { ids: subagents.join(" "), changedAt: at, sentAt: at };
      let running = false;
      try {
        running = !!now && ctx.data.session.status(now) === "running";
      } catch {}
      // A session can already be on a permission or question prompt when it
      // comes on screen: that ask fired while it was off screen and was dropped.
      let waiting = false;
      if (running) {
        let family = [now];
        try {
          family = ctx.data.session.family(now) || family;
        } catch {}
        waiting = family.some((id) => {
          try {
            return (
              (ctx.data.session.permission.list(id) || []).length > 0 ||
              (ctx.data.session.form.list(id) || []).length > 0
            );
          } catch {
            return false;
          }
        });
      }
      post("abundio.session.shown", {
        scope: "self",
        sessionID: now,
        running,
        waiting,
        ...(subagents.length > 0 ? { subagents: asList(subagents) } : {}),
      });
    };
    sync();
    const timer = setInterval(() => {
      sync();
      reportSubagents();
    }, 300);

    const off = ctx.data.listen(({ details: event }) => {
      const type = event && event.type;
      if (!type || !FORWARDED.has(type)) return;
      // A new session moves the route before its first event arrives; syncing
      // here reports that before the event itself.
      sync();
      if (!shown) return;
      const data = event.data || {};
      const sid = data.sessionID || (data.form && data.form.sessionID);
      if (!sid) return;
      if (type === "session.created") {
        // root() does not resolve yet inside a child's own session.created.
        const parent = data.parentID;
        if (parent && (parent === shown || children.has(parent) || rootOf(parent) === shown)) {
          children.add(sid);
        }
        return;
      }
      let scope;
      if (sid === shown) scope = "self";
      else if (children.has(sid) || rootOf(sid) === shown) {
        children.add(sid);
        scope = "child";
      } else return;
      post(type, { scope, sessionID: sid });
    });

    return () => {
      clearInterval(timer);
      if (off) off();
    };
  },
};
"#
    .to_string()
}

/// OpenCode's plugin API changed incompatibly between 1.x and 2.x, so Hook
/// provisioning writes a different plugin for each. See ADR-0045.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OpenCodeMajor {
    V1,
    V2,
}

/// The first version number in what a program's `--version` printed, as
/// (major, minor, patch); parts missing or not a number are 0.
fn parse_version(output: &str) -> Option<(u32, u32, u32)> {
    let token = output
        .split_whitespace()
        .map(|t| t.trim_start_matches('v'))
        .find(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut parts = token.split('.').map(|p| {
        let digits = p.len() - p.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        p[..digits].parse::<u32>().ok()
    });
    let major = parts.next()??;
    let mut rest = || parts.next().flatten().unwrap_or(0);
    Some((major, rest(), rest()))
}

/// Parse `opencode --version` output: `opencode v2.0.18` (2.x) or `1.18.21`
/// (1.x). `None` when no version number is found.
pub fn parse_opencode_major(output: &str) -> Option<OpenCodeMajor> {
    let (major, _, _) = parse_version(output)?;
    Some(if major >= 2 {
        OpenCodeMajor::V2
    } else {
        OpenCodeMajor::V1
    })
}

/// What `<name> --version` prints for the installed Agent, or `None` when it
/// is not found or cannot be asked.
///
/// The answer is cached per resolved binary path and modification time: an
/// upgrade replaces the binary and is picked up on the next call. Startup
/// provisioning fills the cache, so the launch path (`ensure_agent_hooks`,
/// capped at 2 s by the frontend) normally hits it. A failed probe (timeout,
/// spawn error, unreadable output) is never cached as an answer, but retried
/// after `RETRY_AFTER` rather than on every call (one provisioning pass asks
/// several times).
#[cfg(not(test))]
fn program_version(name: &'static str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime};

    type Key = (PathBuf, Option<SystemTime>);
    enum Cached {
        Read(String),
        Failed(Instant),
    }
    type Slot = Arc<Mutex<Option<(Key, Cached)>>>;
    static CACHE: Mutex<Option<HashMap<&'static str, Slot>>> = Mutex::new(None);
    const RETRY_AFTER: Duration = Duration::from_secs(60);

    let bin = find_agent_binary(name)?;
    let key: Key = (
        bin.clone(),
        fs::metadata(&bin).and_then(|m| m.modified()).ok(),
    );
    let slot = {
        let mut all = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        all.get_or_insert_default().entry(name).or_default().clone()
    };
    // Held across the probe so concurrent callers for one Agent wait for one
    // run, and those for another do not.
    let mut cached = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_key, answer)) = cached.as_ref() {
        if *cached_key == key {
            match answer {
                Cached::Read(version) => return Some(version.clone()),
                Cached::Failed(at) if at.elapsed() < RETRY_AFTER => return None,
                Cached::Failed(_) => {}
            }
        }
    }

    let probe = || -> Option<String> {
        let mut cmd = std::process::Command::new(&bin);
        crate::shell_env::no_window(&mut cmd);
        cmd.arg("--version")
            .env("PATH", crate::shell_env::shell_path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = cmd.spawn().ok()?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
        let mut out = String::new();
        std::io::Read::read_to_string(child.stdout.as_mut()?, &mut out).ok()?;
        parse_version(&out).is_some().then_some(out)
    };
    let version = probe();
    match &version {
        Some(v) => eprintln!("[abundio] {name} at {} says {:?}", bin.display(), v.trim()),
        None => eprintln!("[abundio] could not read the version of {name} at {}", bin.display()),
    }
    let answer = version.clone().map_or_else(|| Cached::Failed(Instant::now()), Cached::Read);
    *cached = Some((key, answer));
    version
}

/// The Agent's binary to probe. On Windows, npm installs an extensionless
/// shell script next to `opencode.cmd`; Windows cannot run the script, so the
/// runnable forms are tried first.
#[cfg(not(test))]
fn find_agent_binary(name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    for ext in ["exe", "cmd", "bat"] {
        if let Some(path) = crate::shell_env::find_in_path(&format!("{name}.{ext}")) {
            return Some(path);
        }
    }
    crate::shell_env::find_in_path(name)
}

/// The installed OpenCode's major version (`program_version`; its probe takes
/// ~1.8 s on 2.x).
///
/// Without a readable version it keeps the plugin layout already on disk
/// (`opencode_major_on_disk`), whose own default is 2.x: 1.x ignores the 2.x
/// plugin folder, while 2.x rejects the 1.x file with a user-visible error.
/// That includes a binary `shell_path()` cannot find — it may sit on a PATH
/// entry only an interactive shell sets up — and a slow first run on 1.x,
/// which must not delete a working 1.x plugin.
#[cfg(not(test))]
fn opencode_major() -> OpenCodeMajor {
    if let Some(major) = program_version("opencode").as_deref().and_then(parse_opencode_major) {
        return major;
    }
    match dirs::home_dir() {
        Some(home) => opencode_major_on_disk(&home),
        None => OpenCodeMajor::V2,
    }
}

/// What the plugin folder says when `--version` could not be read: 1.x if
/// Abundio's 1.x plugin is in place and its 2.x plugin is not, 2.x otherwise.
/// Keeps whatever layout is already working instead of guessing a change.
pub fn opencode_major_on_disk(home: &Path) -> OpenCodeMajor {
    let v1 = fs::read_to_string(home.join(opencode_v1_rel()))
        .is_ok_and(|t| t.starts_with(OPENCODE_V1_HEADER));
    let v2 = home.join(opencode_v2_dir_rel()).join("tui.ts").exists();
    if v1 && !v2 {
        OpenCodeMajor::V1
    } else {
        OpenCodeMajor::V2
    }
}

#[cfg(test)]
thread_local! {
    static TEST_OPENCODE_MAJOR: std::cell::Cell<OpenCodeMajor> =
        const { std::cell::Cell::new(OpenCodeMajor::V1) };
}

/// Tests never spawn `opencode`; they pick the version per thread.
#[cfg(test)]
fn opencode_major() -> OpenCodeMajor {
    TEST_OPENCODE_MAJOR.with(|m| m.get())
}

/// The 1.x plugin file and the 2.x plugin folder, relative to `$HOME`.
fn opencode_v1_rel() -> PathBuf {
    [".config", "opencode", "plugin", "abundio.ts"].iter().collect()
}
fn opencode_v2_dir_rel() -> PathBuf {
    [".config", "opencode", "plugins", "abundio"].iter().collect()
}

/// Remove the plugin layout that does not belong to `keep` (or both when
/// `keep` is `None`, on disable). Deletes only what Abundio wrote: the 1.x file
/// only when it carries Abundio's header, the 2.x folder only its `tui.ts`
/// (and the folder itself once empty).
fn opencode_remove_other(home: &Path, keep: Option<OpenCodeMajor>) -> Result<(), AbundioError> {
    if keep != Some(OpenCodeMajor::V1) {
        let v1 = home.join(opencode_v1_rel());
        if fs::read_to_string(&v1).is_ok_and(|t| t.starts_with(OPENCODE_V1_HEADER)) {
            fs::remove_file(&v1)?;
        }
    }
    if keep != Some(OpenCodeMajor::V2) {
        let dir = home.join(opencode_v2_dir_rel());
        let file = dir.join("tui.ts");
        if file.exists() {
            fs::remove_file(&file)?;
        }
        // Fails harmlessly when the folder is absent or holds other files.
        let _ = fs::remove_dir(&dir);
    }
    Ok(())
}

/// True when Abundio's plugin for the *other* OpenCode major version is on
/// disk — the state `opencode_remove_other` cleans up.
fn opencode_other_present(home: &Path) -> bool {
    match opencode_major() {
        OpenCodeMajor::V2 => fs::read_to_string(home.join(opencode_v1_rel()))
            .is_ok_and(|t| t.starts_with(OPENCODE_V1_HEADER)),
        OpenCodeMajor::V1 => home.join(opencode_v2_dir_rel()).join("tui.ts").exists(),
    }
}

/// Warning surfaced when `curl` is missing on Unix. Shared by `provision` and
/// `ensure_agent_hooks` so both paths give the same diagnostic instead of
/// scaffolding hooks that can never fire.
#[cfg(not(windows))]
const CURL_MISSING_WARNING: &str = "`curl` was not found on PATH — Agent status \
     hooks were registered but won't fire. Install curl (e.g. `apt install curl`) \
     and toggle the setting off and on again.";

/// True when a callable `curl` is on PATH. The Unix relay script POSTs via
/// curl; without it the script silently no-ops (`|| true`), so the user gets
/// "hooks installed but never fire" with no diagnostic. Several minimal Linux
/// installs (Debian/Ubuntu minimal, Alpine, base Arch) ship without it.
#[cfg(not(windows))]
fn curl_available() -> bool {
    crate::shell_env::no_window(&mut Command::new("sh"))
        .args(["-c", "command -v curl >/dev/null 2>&1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// The agents Abundio can provision hooks for, in display order. Custom user
/// agents (including a converted Aider) are intentionally absent — Abundio has no hook
/// integration for them.
const SUPPORTED_AGENTS: &[&str] = &[
    "claude", "gemini", "qwen", "codex", "copilot", "opencode", "kimi", "grok", "vibe", "agy", "lumo",
];

/// Grok Build (xAI) hook events Abundio registers. Grok's hook system is a
/// Claude-compatible reimplementation (it even loads `.claude/settings.json`),
/// but Abundio provisions a standalone personal-scope file in `~/.grok/hooks/`
/// instead — global hook files there are always trusted (no folder-trust gate,
/// unlike project-scope hooks). PostToolUse/PreCompact/PostCompact are
/// deliberately absent: per-tool noise with no status value.
/// `Notification` is matcher-scoped (the matcher regex tests Grok's
/// `notificationType`) to the two first-party blocking types — plugins can
/// dispatch arbitrary notification types, so an unscoped hook would flip
/// Waiting on non-prompts. Grok has NO permission-granted event (unlike
/// Kimi's PermissionResult), and its permission pipeline runs — emitting the
/// `permission_prompt` notification — even for prompts that resolve without
/// a local keystroke (always-approve mode, the LLM-classifier mode,
/// remembered grants, a mid-prompt Ctrl+O toggle, relay approvals), so
/// Waiting would otherwise wedge until turn end. NOTE the in-tool-call
/// ordering: `PreToolUse` fires BEFORE the permission gate (grok-build
/// tool_calls.rs dispatches it ahead of `permissions.request_*`), so its
/// "resume" mapping (lift Waiting → Working, else a strict no-op —
/// deliberately NOT "active", which would reset the working window on every
/// tool call) can only heal the PREVIOUS tool's stale Waiting. The
/// self-resolving modes are instead told apart by the envelope's
/// `permissionMode` field (auto/bypassPermissions permission_prompts map to
/// "resume", see `map_hook_event` in hook_route.rs).
/// `PermissionDenied` gives
/// the authoritative resume out of Waiting on a deny; `Stop` carries
/// `reason: end_turn|cancelled|error` which `map_hook_event` branches on (a
/// cancelled turn goes to Idle, not Ready).
/// Verified against github.com/xai-org/grok-build (xai-grok-hooks/src/event.rs,
/// xai-grok-shell acp_session_impl) and the bundled user guide.
const GROK_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "Notification",
    "PreToolUse",
    "PermissionDenied",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "SessionEnd",
];

/// Matcher for Grok's `Notification` hook: only the first-party notification
/// types that mean "blocked on the user" (tool/plan permission prompts and
/// free-form user questions). Grok tests this regex against `notificationType`.
const GROK_NOTIFICATION_MATCHER: &str = "permission_prompt|elicitation_dialog";

/// Kimi Code hook events Abundio registers (Claude vocabulary; hooks are Beta).
/// Kimi's `[[hooks]]` entries allow ONLY event/matcher/command/timeout — an
/// extra key makes kimi reject and ignore its ENTIRE hooks section (verified
/// against kimi 0.27.0: "Warning: Ignored invalid config … : hooks"), killing
/// the user's own hooks too — so Abundio's entries are identified by the relay
/// path in `command`, never by a marker field. `PermissionResult`
/// and `Interrupt` have no Claude equivalent: they give an authoritative
/// "prompt answered" resume and a user-cancel that would otherwise strand the
/// pane on Working. The tool hooks follow Subagents (`KIMI_SUBAGENT_TOOLS`):
/// Kimi's own `SubagentStart`/`SubagentStop` do not say which one, and a failed
/// one never stops.
const KIMI_EVENTS: &[&str] = &[
    "UserPromptSubmit",
    "PermissionRequest",
    "PermissionResult",
    "Stop",
    "StopFailure",
    "Interrupt",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "SessionEnd",
];

/// The matcher of Kimi's tool hooks: only the tools that start Subagents. Each
/// call has an id of its own and ends when its Subagent does, also for one in
/// the background.
const KIMI_SUBAGENT_TOOLS: &str = "^(Agent|AgentSwarm)$";

/// Which hooks the installed Mistral Vibe takes. Status needs almost none:
/// Vibe 3 announces it on the terminal (a **Program status**, ADR-0090), and
/// before that its title did (ADR-0047). `post_agent` ("an assistant turn
/// ended without pending tool calls") is for a Vibe that only has the title,
/// which cannot tell a finished Turn from a cancelled or failed one. The
/// session hooks say which conversation the pane is in, for Session resume.
/// The tool, LLM and `pre_agent` hooks are deliberately absent: Vibe awaits
/// each before it continues, so they would slow every step of a Turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VibeHooks {
    /// Before 3.1.1. It has no session hooks and reports their type as an error at startup, and up
    /// to 3.0.0 at least it drops a `post_agent` with a `match`.
    TurnEnd,
    /// 3.1.1 and later.
    Session,
}

impl VibeHooks {
    fn events(self) -> &'static [&'static str] {
        match self {
            VibeHooks::TurnEnd => &["post_agent"],
            VibeHooks::Session => &["post_agent", "session_start", "session_end"],
        }
    }

    /// The hooks already written in this Vibe folder, for a Vibe whose
    /// version cannot be read: one slow start must not take away hooks that
    /// work. `TurnEnd`, which every version accepts, when there are none.
    pub fn on_disk(vibe_home: &Path) -> VibeHooks {
        let doc = fs::read_to_string(vibe_home.join("hooks.toml"))
            .ok()
            .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok());
        let is_session =
            |t: &dyn toml_edit::TableLike| is_abundio_vibe_entry(t) && toml_str(t, "type") == Some("session_start");
        let found = doc.as_ref().and_then(|d| d.get("hooks")).is_some_and(|hooks| {
            hooks.as_array_of_tables().is_some_and(|a| a.iter().any(|t| is_session(t)))
                || hooks
                    .as_array()
                    .is_some_and(|a| a.iter().filter_map(|v| v.as_inline_table()).any(|t| is_session(t)))
        });
        if found {
            VibeHooks::Session
        } else {
            VibeHooks::TurnEnd
        }
    }

    /// From what `vibe --version` printed (`vibe 3.2.3`).
    pub fn for_version(output: &str) -> VibeHooks {
        match parse_version(output) {
            Some(v) if v >= (3, 1, 1) => VibeHooks::Session,
            _ => VibeHooks::TurnEnd,
        }
    }
}

/// The installed Vibe's hooks: `vibe --version` takes about 0.2 s (more on
/// 2.x), and is asked once per binary (`program_version`).
#[cfg(not(test))]
fn vibe_hooks() -> VibeHooks {
    if let Some(version) = program_version("vibe") {
        return VibeHooks::for_version(&version);
    }
    dirs::home_dir().map_or(VibeHooks::TurnEnd, |home| VibeHooks::on_disk(&home.join(vibe_home_rel())))
}

#[cfg(test)]
thread_local! {
    static TEST_VIBE_HOOKS: std::cell::Cell<VibeHooks> = const { std::cell::Cell::new(VibeHooks::Session) };
}

/// Tests never spawn `vibe`; they pick its hooks per thread.
#[cfg(test)]
fn vibe_hooks() -> VibeHooks {
    TEST_VIBE_HOOKS.with(|h| h.get())
}

/// Vibe's own config home — `$VIBE_HOME` when the app process has it as an
/// absolute path, else `~/.vibe`. Unlike the other agents' relocatable homes
/// (KIMI_CODE_HOME, GROK_HOME, …) this one is honoured: an absolute path joined
/// onto `$HOME` replaces it. A `VIBE_HOME` set only in the user's shell rc is
/// not seen by a GUI-launched app, which then provisions the default.
/// Read on every call, so a run that sees a different `VIBE_HOME` from the one
/// that provisioned disables the wrong file and leaves `abundio-post_agent`
/// behind in the other. That entry is harmless: the relay is a no-op when
/// Abundio isn't listening.
fn vibe_home_rel() -> PathBuf {
    moved_home_rel("VIBE_HOME", ".vibe")
}

/// Lumo's own folder: `$LUMO_HOME`, honoured as `VIBE_HOME` is, else
/// `~/.lumo`.
pub fn lumo_home_rel() -> PathBuf {
    moved_home_rel("LUMO_HOME", ".lumo")
}

fn moved_home_rel(var: &str, default: &str) -> PathBuf {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => PathBuf::from(default),
    }
}

/// Lumo Code hook events Abundio registers (ADR-0091). They tell which
/// session the pane is in and that a reply was finished; the rest of its
/// status is on the terminal (a **Progress status**). The tool hooks are
/// deliberately absent: Lumo waits for each.
const LUMO_EVENTS: &[&str] = &["session_start", "user_prompt", "turn_end", "session_end"];

/// Lumo's hook command. Lumo blocks a prompt when its hook exits with 2,
/// which is also what `sh` (dash) exits with when the script is gone, so a
/// hook left behind after Abundio must always end with 0 and say nothing. On
/// Windows, where Lumo runs it in Git's bash or else in PowerShell (which has
/// no `||`), a missing script exits with another code: a warning, not a block.
/// There nothing is redirected, as no one spelling works in both shells, so
/// the PowerShell relay itself prints nothing for `session`: Lumo adds a
/// hook's output to the prompt (`{}` most likely as nothing; not tried).
fn lumo_command(relay: &Path, event: &str) -> String {
    let cmd = format!("{} session", command_str(relay, event, "lumo"));
    if cfg!(windows) {
        cmd
    } else {
        format!("{cmd} >/dev/null 2>&1 || true")
    }
}

/// An event name as Lumo reads it: `sessionStart` and `SessionStart` are
/// `session_start`.
fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// Take Abundio's hooks out of a list of Lumo hooks, also out of a Claude
/// Code matcher group; a group left empty by that goes too.
fn strip_lumo_hooks(list: &mut Vec<Value>, marker: &str) {
    list.retain_mut(|hook| {
        if hook.get("command").and_then(Value::as_str).is_some_and(|c| c.contains(marker)) {
            return false;
        }
        let Some(inner) = hook.get_mut("hooks").and_then(Value::as_array_mut) else { return true };
        let before = inner.len();
        strip_lumo_hooks(inner, marker);
        before == inner.len() || !inner.is_empty()
    });
}

/// Replace Abundio's hooks in `list` by `wanted`. A list that has exactly
/// those already, anywhere between the user's own, keeps its order. Whether
/// it had any is the answer.
fn set_lumo_hooks(list: &mut Vec<Value>, marker: &str, wanted: &[Value]) -> bool {
    let mut users = list.clone();
    strip_lumo_hooks(&mut users, marker);
    let count = list.len() - users.len();
    let mut rest = list.clone();
    rest.retain(|hook| !wanted.contains(hook));
    if count == wanted.len() && wanted.iter().all(|w| list.contains(w)) && rest == users {
        return count > 0;
    }
    users.extend_from_slice(wanted);
    *list = users;
    count > 0
}

/// `root`, the content of Lumo's `hooks.json`, with Abundio's hooks (or
/// without, `enabled` false), in the layout the file has: a list of hooks
/// that each name their `event` (Lumo's own, and a new file's), or an object
/// of lists keyed by event (Cursor's and Claude Code's), whose names Lumo
/// takes in any of three spellings. `Err` for a file Lumo would not read.
fn with_lumo_hooks(root: &Value, enabled: bool, relay: &Path) -> Result<Value, String> {
    let marker = relay.to_string_lossy();
    let mut root = root.clone();
    let obj = root.as_object_mut().ok_or("is not a JSON object")?;
    let mut hooks = obj.get("hooks").cloned().unwrap_or(Value::Null);
    if hooks.is_null() {
        if !enabled {
            return Ok(root);
        }
        hooks = json!([]);
    }
    let nothing_left = match &mut hooks {
        Value::Array(list) => {
            let wanted: Vec<Value> = LUMO_EVENTS
                .iter()
                .filter(|_| enabled)
                .map(|e| json!({ "event": e, "command": lumo_command(relay, e) }))
                .collect();
            set_lumo_hooks(list, &marker, &wanted) && list.is_empty()
        }
        Value::Object(by_event) => {
            // Where each hook goes: the event's first spelling in the file.
            let mut wanted: Vec<(String, Value)> = Vec::new();
            for event in LUMO_EVENTS.iter().filter(|_| enabled) {
                let name = by_event.keys().find(|k| snake_case(k) == *event).cloned();
                let name = name.unwrap_or_else(|| event.to_string());
                by_event.entry(name.clone()).or_insert_with(|| json!([]));
                wanted.push((name, json!({ "command": lumo_command(relay, event) })));
            }
            let mut emptied = Vec::new();
            for (name, list) in by_event.iter_mut() {
                let list = list.as_array_mut().ok_or_else(|| format!("has a `{name}` that is not a list"))?;
                let wanted: Vec<Value> = wanted.iter().filter(|(n, _)| n == name).map(|(_, hook)| hook.clone()).collect();
                if set_lumo_hooks(list, &marker, &wanted) && list.is_empty() {
                    emptied.push(name.clone());
                }
            }
            if enabled {
                false
            } else {
                by_event.retain(|name, _| !emptied.contains(name));
                !emptied.is_empty() && by_event.is_empty()
            }
        }
        _ => return Err("has a `hooks` that is neither a list nor an object".into()),
    };
    if nothing_left {
        obj.remove("hooks");
    } else {
        obj.insert("hooks".into(), hooks);
    }
    Ok(root)
}

/// Merge (or strip) Abundio's hooks in Lumo's `hooks.json`, which the user
/// also writes. A file that would not change is not written.
fn provision_lumo_hooks(path: &Path, enabled: bool, relay: &Path) -> Result<(), AbundioError> {
    let skipped = |why: String| io_err(format!("{} {why} — skipped hook provisioning", path.display()));
    let root: Value = match fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() && enabled => json!({}),
        Ok(text) if text.trim().is_empty() => return Ok(()),
        Ok(text) => serde_json::from_str(&text).map_err(|e| skipped(format!("is not valid JSON ({e})")))?,
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        Err(_) if enabled => json!({}),
        Err(_) => return Ok(()), // nothing to strip
    };
    let merged = with_lumo_hooks(&root, enabled, relay).map_err(skipped)?;
    if merged == root {
        return Ok(());
    }
    let serialized = serde_json::to_string_pretty(&merged).map_err(|e| io_err(e.to_string()))?;
    write_atomic(path, &serialized)
}

/// The key Abundio owns in Antigravity's `~/.gemini/config/hooks.json`, whose
/// top level maps a hook name to its events.
const AGY_HOOK_NAME: &str = "abundio";

/// The only tool Antigravity's tool hooks are scoped to: its question tool.
/// Anchored, though Antigravity already matches the whole name (tested on
/// 1.5.23: `read_fil` does not match `read_file`).
/// Not on Windows (see `AGY_EVENTS`).
#[cfg(not(windows))]
const AGY_TOOL_MATCHER: &str = "^ask_question$";

/// Antigravity hook events Abundio registers, as shown in Settings.
/// `PreInvocation` fires before every model call (`invocationNum` 0 starts the
/// Turn); `Stop` carries `terminationReason`. There is no hook while an
/// approval prompt waits: that Waiting is a **Screen status**
/// (screen_status.rs, ADR-0070).
///
/// Not on Windows: the question's tool hooks. A pre-tool hook's reply is a
/// permission decision, and one that fails denies the tool; the reply is
/// tested only with `sh`. The question's screen has the prompt's shape, so
/// the Screen status shows it Waiting there.
#[cfg(not(windows))]
const AGY_EVENTS: &[&str] = &[
    "SessionStart",
    "PreInvocation",
    "PreToolUse (ask_question)",
    "PostToolUse (ask_question)",
    "Stop",
];
#[cfg(windows)]
const AGY_EVENTS: &[&str] = &["SessionStart", "PreInvocation", "Stop"];

/// The pre-tool hook command. Antigravity reads a pre-tool hook's stdout as
/// its decision, and an empty `{}`, a failed command or a missing script
/// denies the tool call (tested on 1.5.21/1.5.23). So the reply is printed
/// here, after the relay, whatever the relay did: a hook left behind after
/// Abundio is gone still lets the question through. `allow` defers to
/// Antigravity's own permission rules; it approves nothing by itself.
#[cfg(not(windows))]
fn agy_pre_tool_command(relay: &Path) -> String {
    let relay_cmd = command_str(relay, "PreToolUse", "agy");
    format!("{relay_cmd} >/dev/null 2>&1; printf '{{\"decision\":\"allow\"}}'")
}

/// Abundio's entry in Antigravity's `hooks.json`. Non-tool events take the
/// handler directly; tool events take `{matcher, hooks: [...]}`.
fn agy_hook_entry(relay: &Path) -> Value {
    let handler = |cmd: String| json!({ "type": "command", "command": cmd });
    let direct = |event: &str| json!([handler(command_str(relay, event, "agy"))]);
    #[allow(unused_mut)]
    let mut entry = json!({
        "SessionStart": direct("SessionStart"),
        "PreInvocation": direct("PreInvocation"),
        "Stop": direct("Stop"),
    });
    #[cfg(not(windows))]
    {
        entry["PreToolUse"] = json!([{
            "matcher": AGY_TOOL_MATCHER,
            "hooks": [handler(agy_pre_tool_command(relay))],
        }]);
        entry["PostToolUse"] = json!([{
            "matcher": AGY_TOOL_MATCHER,
            "hooks": [handler(command_str(relay, "PostToolUse", "agy"))],
        }]);
    }
    entry
}

/// Merge (or strip) Abundio's named entry in a co-owned JSON file whose top
/// level maps hook names to hooks (Antigravity's `hooks.json`). Only the
/// `abundio` key is ever written or removed; a disable that finds no entry
/// leaves the file untouched.
fn provision_named_json(path: &Path, enabled: bool, entry: Value) -> Result<(), AbundioError> {
    let mut root: Value = match fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => json!({}),
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            io_err(format!("{} is not valid JSON ({}) — skipped hook provisioning", path.display(), e))
        })?,
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        Err(_) if enabled => json!({}),
        Err(_) => return Ok(()), // nothing to strip
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| io_err(format!("{} is not a JSON object", path.display())))?;
    if enabled {
        if obj.get(AGY_HOOK_NAME) == Some(&entry) {
            return Ok(());
        }
        obj.insert(AGY_HOOK_NAME.to_string(), entry);
    } else if obj.remove(AGY_HOOK_NAME).is_none() {
        return Ok(());
    }
    let serialized = serde_json::to_string_pretty(&root).map_err(|e| io_err(e.to_string()))?;
    write_atomic(path, &serialized)
}

/// The `[[hooks]]` entries Abundio writes into a `ConfigFormat::Toml` agent's
/// config. Kimi keys entries by `event`, and its strict loader allows only
/// event/matcher/command/timeout. Vibe keys them by `type`, ignores unknown
/// keys, and needs a `name` unique across its user and project files (a
/// duplicate is dropped, first one wins) — hence the `abundio-` prefix.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TomlHooks {
    Kimi,
    Vibe(VibeHooks),
}

impl TomlHooks {
    fn events(self) -> &'static [&'static str] {
        match self {
            TomlHooks::Kimi => KIMI_EVENTS,
            TomlHooks::Vibe(hooks) => hooks.events(),
        }
    }

    /// Abundio's entry for one event, as ordered key/value pairs.
    fn entry(self, event: &str, relay: &Path) -> Vec<(&'static str, String)> {
        match self {
            TomlHooks::Kimi => {
                let mut entry = vec![("event", event.to_string())];
                if event.contains("ToolUse") {
                    entry.push(("matcher", KIMI_SUBAGENT_TOOLS.to_string()));
                }
                entry.push(("command", command_str(relay, event, "kimi")));
                entry
            }
            TomlHooks::Vibe(hooks) => {
                let mut entry = vec![("name", format!("{VIBE_HOOK_PREFIX}{event}")), ("type", event.to_string())];
                if hooks == VibeHooks::Session && event == "post_agent" {
                    // Subagents run the parent's hooks; this one waits for
                    // the main Agent only.
                    entry.push(("match", "main".to_string()));
                }
                entry.push(("command", command_str(relay, event, "vibe")));
                entry
            }
        }
    }
}

/// What Abundio's entries in Vibe's `hooks.toml` are named, before the event.
const VIBE_HOOK_PREFIX: &str = "abundio-";

fn toml_str<'a>(t: &'a dyn toml_edit::TableLike, key: &str) -> Option<&'a str> {
    t.get(key).and_then(|v| v.as_str())
}

/// Whether a Vibe hook is Abundio's, whichever install wrote it.
fn is_abundio_vibe_entry(t: &dyn toml_edit::TableLike) -> bool {
    toml_str(t, "name").is_some_and(|n| n.starts_with(VIBE_HOOK_PREFIX))
        && toml_str(t, "command").is_some_and(|c| c.contains("abundio-hook."))
}

/// Whether Abundio merges entries into a config the agent also owns, or owns
/// the whole file itself.
#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Ownership {
    /// Entries merged into a file the agent also writes (e.g. `settings.json`).
    Merged,
    /// A file Abundio writes wholesale and deletes on disable.
    Owned,
}

/// On-disk format of a `Merged` config file. Internal routing only — the
/// frontend-facing `Ownership` is unaffected. (`Owned` files ignore this.)
#[derive(Clone, Copy, PartialEq)]
enum ConfigFormat {
    Json,
    Toml,
    /// A JSON object of named hooks, Abundio's under one key (Antigravity).
    NamedJson,
    /// Lumo's `hooks.json`, in any of the layouts it takes.
    LumoJson,
}

/// Static provisioning facts for one supported agent.
struct AgentDescriptor {
    /// Config dir, relative to `$HOME`, whose existence gates startup provisioning.
    dir_rel: PathBuf,
    /// Config file Abundio touches, relative to `$HOME`.
    config_rel: PathBuf,
    ownership: Ownership,
    format: ConfigFormat,
    /// Lifecycle events Abundio hooks (for the Settings footprint display).
    events: Vec<String>,
}

/// Resolve an agent id to its provisioning descriptor, or `None` when Abundio
/// has no hook integration for it (custom user agents).
fn agent_descriptor(agent_id: &str) -> Option<AgentDescriptor> {
    agent_descriptor_in(Machine::Host, agent_id)
}

/// What the Agents in a container are, where it decides which hooks they get.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContainerVersions {
    pub opencode: OpenCodeMajor,
    pub vibe: VibeHooks,
}

/// Whose home folder hooks are written for. A container's answers never come
/// from the Host: it has its own Agents (ADR-0045) and environment.
#[derive(Clone, Copy)]
enum Machine {
    Host,
    Container(ContainerVersions),
}

impl Machine {
    /// The major version of its OpenCode. On the Host this may run
    /// `opencode --version`, so ask only for OpenCode.
    fn opencode(self) -> OpenCodeMajor {
        match self {
            Machine::Host => opencode_major(),
            Machine::Container(inside) => inside.opencode,
        }
    }

    /// The hooks its Vibe takes. On the Host this may run `vibe --version`,
    /// so ask only for Vibe.
    fn vibe_hooks(self) -> VibeHooks {
        match self {
            Machine::Host => vibe_hooks(),
            Machine::Container(inside) => inside.vibe,
        }
    }

    /// The entries of a `ConfigFormat::Toml` agent.
    fn toml_hooks(self, agent_id: &str) -> TomlHooks {
        match agent_id {
            "vibe" => TomlHooks::Vibe(self.vibe_hooks()),
            _ => TomlHooks::Kimi,
        }
    }

    /// Vibe's folder. The Host's `VIBE_HOME` may be absolute, which would
    /// lead out of the folder a container's files are staged in.
    fn vibe_home(self) -> PathBuf {
        match self {
            Machine::Host => vibe_home_rel(),
            Machine::Container(_) => PathBuf::from(".vibe"),
        }
    }

    /// Lumo's folder, under the same rule.
    fn lumo_home(self) -> PathBuf {
        match self {
            Machine::Host => lumo_home_rel(),
            Machine::Container(_) => PathBuf::from(".lumo"),
        }
    }
}

/// `agent_descriptor` on that machine.
fn agent_descriptor_in(machine: Machine, agent_id: &str) -> Option<AgentDescriptor> {
    let merge_events = |a: &str| {
        merge_agent_events(a)
            .into_iter()
            .map(|(e, _, _)| e.to_string())
            .collect::<Vec<_>>()
    };
    let owned_events = |events: &[&str]| events.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match agent_id {
        "claude" => Some(AgentDescriptor {
            dir_rel: PathBuf::from(".claude"),
            config_rel: [".claude", "settings.json"].iter().collect(),
            ownership: Ownership::Merged,
            format: ConfigFormat::Json,
            events: merge_events("claude"),
        }),
        "gemini" => Some(AgentDescriptor {
            dir_rel: PathBuf::from(".gemini"),
            config_rel: [".gemini", "settings.json"].iter().collect(),
            ownership: Ownership::Merged,
            format: ConfigFormat::Json,
            events: merge_events("gemini"),
        }),
        "qwen" => Some(AgentDescriptor {
            dir_rel: PathBuf::from(".qwen"),
            config_rel: [".qwen", "settings.json"].iter().collect(),
            ownership: Ownership::Merged,
            format: ConfigFormat::Json,
            events: merge_events("qwen"),
        }),
        "codex" => Some(AgentDescriptor {
            dir_rel: PathBuf::from(".codex"),
            config_rel: [".codex", "hooks.json"].iter().collect(),
            ownership: Ownership::Owned,
            format: ConfigFormat::Json,
            events: CODEX_HOOKS.iter().map(|(event, ..)| event.to_string()).collect(),
        }),
        "copilot" => Some(AgentDescriptor {
            dir_rel: PathBuf::from(".copilot"),
            config_rel: [".copilot", "hooks", "abundio.json"].iter().collect(),
            ownership: Ownership::Owned,
            format: ConfigFormat::Json,
            events: owned_events(&[
                "userPromptSubmitted",
                "preToolUse",
                "notification",
                "subagentStart",
                "subagentStop",
                "agentStop",
                "errorOccurred",
                "sessionEnd",
            ]),
        }),
        // The plugin location depends on the installed major version: a 1.x
        // server plugin file, or a 2.x TUI plugin folder. See ADR-0045.
        "opencode" => Some(AgentDescriptor {
            dir_rel: [".config", "opencode"].iter().collect(),
            config_rel: match machine.opencode() {
                OpenCodeMajor::V1 => opencode_v1_rel(),
                OpenCodeMajor::V2 => opencode_v2_dir_rel().join("tui.ts"),
            },
            ownership: Ownership::Owned,
            format: ConfigFormat::Json,
            events: vec!["all lifecycle events".to_string()],
        }),
        // Kimi Code's config home is relocatable via KIMI_CODE_HOME; like the
        // other descriptors (CLAUDE_CONFIG_DIR is equally unhonored) only the
        // default location is supported.
        "kimi" => Some(AgentDescriptor {
            dir_rel: PathBuf::from(".kimi-code"),
            config_rel: [".kimi-code", "config.toml"].iter().collect(),
            ownership: Ownership::Merged,
            format: ConfigFormat::Toml,
            events: KIMI_EVENTS.iter().map(|s| s.to_string()).collect(),
        }),
        // Grok Build's config home is relocatable via GROK_HOME; like the other
        // descriptors only the default location is supported. `dir_rel` is
        // `.grok` (not `.grok/hooks`) so the no-litter gate keys off "is grok
        // installed at all" — write_atomic creates the `hooks/` parent.
        "grok" => Some(AgentDescriptor {
            dir_rel: PathBuf::from(".grok"),
            config_rel: [".grok", "hooks", "abundio.json"].iter().collect(),
            ownership: Ownership::Owned,
            format: ConfigFormat::Json,
            events: GROK_EVENTS.iter().map(|s| s.to_string()).collect(),
        }),
        // Vibe's user hooks file is separate from its config.toml, so Abundio
        // never touches the user's settings or API key. Honours VIBE_HOME.
        "vibe" => Some(AgentDescriptor {
            dir_rel: machine.vibe_home(),
            config_rel: machine.vibe_home().join("hooks.toml"),
            ownership: Ownership::Merged,
            format: ConfigFormat::Toml,
            events: owned_events(machine.vibe_hooks().events()),
        }),
        // Antigravity loads global hooks only from `~/.gemini/config/hooks.json`
        // (not its own settings.json). `dir_rel` is its own folder, so a
        // Gemini CLI user, who also has `~/.gemini`, never gets the file;
        // write_atomic creates `config/` when it is missing.
        "agy" => Some(AgentDescriptor {
            dir_rel: [".gemini", "antigravity-cli"].iter().collect(),
            config_rel: [".gemini", "config", "hooks.json"].iter().collect(),
            ownership: Ownership::Merged,
            format: ConfigFormat::NamedJson,
            events: owned_events(AGY_EVENTS),
        }),
        // Lumo's user hooks file, beside its config.toml. Honours LUMO_HOME.
        "lumo" => Some(AgentDescriptor {
            dir_rel: machine.lumo_home(),
            config_rel: machine.lumo_home().join("hooks.json"),
            ownership: Ownership::Merged,
            format: ConfigFormat::LumoJson,
            events: owned_events(LUMO_EVENTS),
        }),
        _ => None,
    }
}

/// Content for an Abundio-owned config file. Errors only on serialization
/// failure (effectively never).
fn owned_content(machine: Machine, agent_id: &str, relay: &RelayPaths) -> Result<String, AbundioError> {
    match agent_id {
        "codex" => codex_config(relay.primary()),
        "copilot" => copilot_config(relay, matches!(machine, Machine::Container(_))),
        "opencode" => Ok(match machine.opencode() {
            OpenCodeMajor::V1 => opencode_plugin(),
            OpenCodeMajor::V2 => opencode_tui_plugin(),
        }),
        "grok" => grok_config(relay.primary()),
        _ => Ok(String::new()),
    }
}

/// The hook config files of these Agents, relative to a home folder: what a
/// **Container workspace**'s provisioning copies out of the container, merges
/// and copies back (ADR-0071). For OpenCode both versions' plugins, so that
/// `provision_container_home` can tell whether the other one is Abundio's.
pub fn container_config_files(agent_ids: &[String]) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = [OpenCodeMajor::V1, OpenCodeMajor::V2]
        .iter()
        .flat_map(|opencode| {
            // Only the paths are used, which do not depend on Vibe's version.
            let machine = Machine::Container(ContainerVersions { opencode: *opencode, vibe: VibeHooks::TurnEnd });
            agent_ids.iter().filter_map(move |id| agent_descriptor_in(machine, id))
        })
        .map(|d| d.config_rel)
        .collect();
    // Two Agents may share one file, and need not be listed side by side.
    files.sort();
    files.dedup();
    files
}

/// Write the hooks of these Agents into `home`, a copy of a container's home
/// folder, with `relay_sh` (the relay's path inside the container). Config
/// folders are made when missing: the Agent layer installed these Agents.
/// `inside` is what that container's OpenCode and Vibe are, never the Host's
/// (ADR-0045, ADR-0090); Abundio's OpenCode plugin for the other version is deleted from
/// `home`, and the caller deletes it in the container too.
pub fn provision_container_home(
    home: &Path,
    relay_sh: &Path,
    agent_ids: &[String],
    inside: ContainerVersions,
) -> Result<(), AbundioError> {
    // Inside a container the relay is always the shell one.
    let relay = RelayPaths { sh: relay_sh.to_path_buf(), ps1: relay_sh.to_path_buf() };
    let mut errors = Vec::new();
    for id in agent_ids {
        if let Err(e) = provision_agent_in(Machine::Container(inside), home, &relay, id, true, true) {
            errors.push(format!("{id}: {e}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(io_err(errors.join("; ")))
    }
}

/// Delete Abundio's OpenCode plugins, for both versions, from `home`, a copy
/// of a container's home folder: with Agent hooks off, an update to OpenCode
/// 2 must not leave the 1.x plugin it rejects.
pub fn strip_container_opencode(home: &Path) -> Result<(), AbundioError> {
    opencode_remove_other(home, None)
}

/// Provision (or strip) hooks for a single agent.
///
/// `create_dir` lets the launch path scaffold a missing config dir so a
/// freshly-installed agent gets hooks on its very first run; startup/toggle
/// pass `false` to honor ADR-0003's no-litter rule (skip agents that have no
/// config dir yet). Unsupported agents are a no-op.
fn provision_agent(
    home: &Path,
    relay: &RelayPaths,
    agent_id: &str,
    enabled: bool,
    create_dir: bool,
) -> Result<(), AbundioError> {
    provision_agent_in(Machine::Host, home, relay, agent_id, enabled, create_dir)
}

/// `provision_agent` for a home folder of that machine.
fn provision_agent_in(
    machine: Machine,
    home: &Path,
    relay: &RelayPaths,
    agent_id: &str,
    enabled: bool,
    create_dir: bool,
) -> Result<(), AbundioError> {
    let Some(desc) = agent_descriptor_in(machine, agent_id) else {
        return Ok(());
    };
    let dir = home.join(&desc.dir_rel);
    if !dir.is_dir() {
        if enabled && create_dir {
            fs::create_dir_all(&dir)?;
        } else {
            // No dir: nothing to strip on disable, and don't litter on enable.
            return Ok(());
        }
    }
    let path = home.join(&desc.config_rel);
    // OpenCode: first clear the other version's plugin — on 2.x a leftover 1.x
    // file is rejected with a "Server plugin error" the user sees.
    if agent_id == "opencode" {
        opencode_remove_other(home, enabled.then(|| machine.opencode()))?;
    }
    match desc.ownership {
        Ownership::Merged => match desc.format {
            ConfigFormat::Json => {
                provision_merge_settings(&path, enabled, agent_id, relay.primary())
            }
            ConfigFormat::Toml => {
                provision_merge_toml_hooks(&path, enabled, machine.toml_hooks(agent_id), relay.primary())
            }
            ConfigFormat::NamedJson => {
                provision_named_json(&path, enabled, agy_hook_entry(relay.primary()))
            }
            ConfigFormat::LumoJson => provision_lumo_hooks(&path, enabled, relay.primary()),
        },
        Ownership::Owned => {
            if enabled {
                let content = owned_content(machine, agent_id, relay)?;
                provision_own_file(&path, true, &content)
            } else {
                provision_own_file(&path, false, "")
            }
        }
    }
}

/// True when a parsed merge config carries an Abundio group for EVERY event the
/// current binary registers — not merely "some marker present". Presence-only
/// classification left a config written by an older Abundio (fewer/renamed
/// events) reading as Registered, so `ensure_agent_hooks` never upgraded it at
/// agent launch (the subagent-events rollout tripped exactly this — see
/// docs/plans/subagent-aware-status.md).
fn merge_is_current(root: &Value, marker: &str, agent_id: &str) -> bool {
    let events = merge_agent_events(agent_id);
    if events.is_empty() {
        return false;
    }
    let Some(hooks) = root.get("hooks").and_then(|h| h.as_object()) else {
        return false;
    };
    events.iter().all(|(event, _, _)| {
        hooks
            .get(*event)
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().any(|g| group_is_abundio(g, marker)))
            .unwrap_or(false)
    })
}

/// TOML counterpart of `merge_is_current`, so an older Abundio's event set
/// reads as not-registered and `ensure_agent_hooks` upgrades it at agent
/// launch. Recognizes both the `[[hooks]]` header form and the inline
/// `hooks = [{ ... }]` form, like `provision_merge_toml_hooks`.
///
/// Kimi: every event has an entry with this install's relay. Vibe: Abundio's
/// entries are exactly the ones this binary writes, so an entry too many (a
/// duplicate name, a type an older Vibe rejects) or without its `match` is
/// rewritten too. Another install's entry counts while its relay exists.
fn toml_merge_is_current(doc: &toml_edit::DocumentMut, hooks_of: TomlHooks, relay: &Path) -> bool {
    let Some(item) = doc.get("hooks") else {
        return false;
    };
    let entries: Vec<&dyn toml_edit::TableLike> = if let Some(aot) = item.as_array_of_tables() {
        aot.iter().map(|t| t as &dyn toml_edit::TableLike).collect()
    } else if let Some(arr) = item.as_array() {
        arr.iter()
            .filter_map(|v| v.as_inline_table())
            .map(|t| t as &dyn toml_edit::TableLike)
            .collect()
    } else {
        return false;
    };
    let events = hooks_of.events();
    match hooks_of {
        TomlHooks::Kimi => {
            let marker = relay.to_string_lossy();
            events.iter().all(|event| {
                entries.iter().any(|t| {
                    toml_str(*t, "event") == Some(*event)
                        && toml_str(*t, "command").is_some_and(|c| c.contains(marker.as_ref()))
                })
            })
        }
        TomlHooks::Vibe(_) => {
            let ours: Vec<_> = entries.into_iter().filter(|t| is_abundio_vibe_entry(*t)).collect();
            ours.len() == events.len()
                && events.iter().all(|event| {
                    ours.iter().any(|t| {
                        // The relay an entry runs is the quoted part of its
                        // command (`command_str`).
                        let Some(written) = toml_str(*t, "command").and_then(|c| c.split('"').nth(1)) else {
                            return false;
                        };
                        let written = Path::new(written);
                        let want = hooks_of.entry(event, written);
                        (written == relay || written.is_file())
                            && t.len() == want.len()
                            && want.iter().all(|(key, value)| toml_str(*t, key) == Some(value.as_str()))
                    })
                })
        }
    }
}

/// Per-agent registration state derived purely from on-disk config.
#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
enum HookConfigState {
    /// Abundio's entries are present.
    Registered,
    /// Supported, but Abundio's entries are absent (incl. no config dir/file).
    NotRegistered,
    /// A merge config exists but is unparseable — Abundio won't touch it.
    ConfigError,
}

/// Inspect one agent's config (no writes) and classify it.
fn config_state(home: &Path, relay: &RelayPaths, agent_id: &str) -> HookConfigState {
    let Some(desc) = agent_descriptor(agent_id) else {
        return HookConfigState::NotRegistered;
    };
    let path = home.join(&desc.config_rel);
    match desc.ownership {
        Ownership::Merged => {
            let text = match fs::read_to_string(&path) {
                Ok(t) => t,
                Err(_) => return HookConfigState::NotRegistered, // file absent
            };
            if text.trim().is_empty() {
                return HookConfigState::NotRegistered;
            }
            let marker = relay.primary().to_string_lossy();
            match desc.format {
                ConfigFormat::Json => match serde_json::from_str::<Value>(&text) {
                    Err(_) => HookConfigState::ConfigError,
                    Ok(root) => {
                        if merge_is_current(&root, &marker, agent_id) {
                            HookConfigState::Registered
                        } else {
                            HookConfigState::NotRegistered
                        }
                    }
                },
                // Registered only when the entry is exactly what this binary
                // writes, so a stale relay path or event set gets rewritten.
                ConfigFormat::NamedJson => match serde_json::from_str::<Value>(&text) {
                    Err(_) => HookConfigState::ConfigError,
                    Ok(root) if root.get(AGY_HOOK_NAME) == Some(&agy_hook_entry(relay.primary())) => {
                        HookConfigState::Registered
                    }
                    Ok(_) => HookConfigState::NotRegistered,
                },
                ConfigFormat::LumoJson => match serde_json::from_str::<Value>(&text)
                    .map_err(|e| e.to_string())
                    .and_then(|root| Ok(with_lumo_hooks(&root, true, relay.primary())? == root))
                {
                    Err(_) => HookConfigState::ConfigError,
                    Ok(true) => HookConfigState::Registered,
                    Ok(false) => HookConfigState::NotRegistered,
                },
                ConfigFormat::Toml => match text.parse::<toml_edit::DocumentMut>() {
                    Err(_) => HookConfigState::ConfigError,
                    Ok(doc) => {
                        if toml_merge_is_current(&doc, Machine::Host.toml_hooks(agent_id), relay.primary()) {
                            HookConfigState::Registered
                        } else {
                            HookConfigState::NotRegistered
                        }
                    }
                },
            }
        }
        // Abundio owns the whole file: Registered means the on-disk content
        // equals what this binary would write. Anything else — a stale relay
        // path after a data-dir change, an older event set, an outdated
        // opencode plugin body — reads as not-registered and gets refreshed by
        // the next ensure/provision pass.
        // OpenCode also reads as not-registered while the other version's
        // Abundio plugin is still on disk, so the next pass removes it.
        Ownership::Owned if agent_id == "opencode" && opencode_other_present(home) => {
            HookConfigState::NotRegistered
        }
        Ownership::Owned => match fs::read_to_string(&path) {
            Err(_) => HookConfigState::NotRegistered, // file absent
            Ok(text) => match owned_content(Machine::Host, agent_id, relay) {
                Ok(expected) if text == expected => HookConfigState::Registered,
                _ => HookConfigState::NotRegistered,
            },
        },
    }
}

/// True when this agent's hooks are currently provisioned on disk.
fn is_provisioned(home: &Path, relay: &RelayPaths, agent_id: &str) -> bool {
    config_state(home, relay, agent_id) == HookConfigState::Registered
}

/// Read-only provisioning footprint for one supported agent, for Settings.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHookStatus {
    agent_id: String,
    config_path: String,
    ownership: Ownership,
    events: Vec<String>,
    state: HookConfigState,
}

/// Inspect every supported agent's config and report its footprint. Pure read —
/// never writes relay scripts or config files. Custom agents are absent
/// from the result; the frontend renders those as "not supported".
pub fn agent_hook_status() -> Result<Vec<AgentHookStatus>, AbundioError> {
    let home = dirs::home_dir().ok_or_else(|| io_err("no home directory".into()))?;
    let relay = relay_paths();
    Ok(SUPPORTED_AGENTS
        .iter()
        .filter_map(|&agent_id| {
            let desc = agent_descriptor(agent_id)?;
            Some(AgentHookStatus {
                agent_id: agent_id.to_string(),
                config_path: home.join(&desc.config_rel).to_string_lossy().into_owned(),
                ownership: desc.ownership,
                events: desc.events,
                state: config_state(&home, &relay, agent_id),
            })
        })
        .collect())
}

/// Register hooks for a single agent on demand if they aren't already, creating
/// the agent's config dir if absent. Called when an agent is launched so a
/// mid-session install gets hooks without restarting Abundio. No-op when hooks
/// are disabled, the agent is unsupported, or it's already provisioned. Returns
/// whether it actually provisioned.
pub fn ensure_agent_hooks(agent_id: &str, enabled: bool) -> Result<bool, AbundioError> {
    if !enabled || agent_descriptor(agent_id).is_none() {
        return Ok(false);
    }
    let home = dirs::home_dir().ok_or_else(|| io_err("no home directory".into()))?;
    // Ensure the relay scripts exist before any config references them.
    let relay = write_relay_scripts()?;
    if is_provisioned(&home, &relay, agent_id) {
        return Ok(false);
    }
    provision_agent(&home, &relay, agent_id, true, true)?;
    // We just wrote hook configs. On Unix the relay POSTs via curl; warn (as
    // provision() does) so a curl-less box gets a diagnostic via the caller's
    // .catch instead of silently-installed-but-never-firing hooks. Fires at
    // most once per agent — subsequent launches short-circuit on is_provisioned.
    #[cfg(not(windows))]
    if !curl_available() {
        return Err(io_err(CURL_MISSING_WARNING.to_string()));
    }
    Ok(true)
}

/// Enable or disable Agent status hooks across every supported Agent.
///
/// Provisioning is gated per-agent: an Agent gets hooks only when `enabled` (the
/// global Status Hooks setting) is true AND its id is in `enabled_agents` (its
/// own detection toggle). Every supported Agent not meeting both is stripped, so
/// this also serves as the "an agent was toggled off" path. When `enabled` is
/// false, all are stripped regardless of `enabled_agents`.
///
/// Per-agent failures are collected and reported but do not abort the rest —
/// a corrupt `~/.claude/settings.json` must not prevent provisioning Codex.
/// Startup and toggle both route here; neither scaffolds a missing config dir.
pub fn provision(enabled: bool, enabled_agents: &[String]) -> Result<(), AbundioError> {
    let home = dirs::home_dir().ok_or_else(|| io_err("no home directory".into()))?;
    let relay = write_relay_scripts()?;
    let mut errors: Vec<String> = Vec::new();

    // Surface the missing-curl case once, up front, only when actually enabling.
    // Disable still runs so stale entries get cleaned up even on a system where
    // curl was uninstalled after provisioning.
    #[cfg(not(windows))]
    if enabled && !curl_available() {
        errors.push(CURL_MISSING_WARNING.to_string());
    }

    for &agent_id in SUPPORTED_AGENTS {
        let agent_on = enabled && enabled_agents.iter().any(|a| a == agent_id);
        if let Err(e) = provision_agent(&home, &relay, agent_id, agent_on, false) {
            errors.push(e.to_string());
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(io_err(errors.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn inside(opencode: OpenCodeMajor) -> ContainerVersions {
        ContainerVersions { opencode, vibe: VibeHooks::TurnEnd }
    }

    #[test]
    fn a_containers_vibe_gets_the_hooks_of_its_own_version() {
        // The Host's Vibe (here a current one) has no say.
        for vibe in [VibeHooks::TurnEnd, VibeHooks::Session] {
            let home = tempfile::tempdir().unwrap();
            let versions = ContainerVersions { vibe, ..inside(OpenCodeMajor::V2) };
            provision_container_home(home.path(), &relay(), &["vibe".to_string()], versions).unwrap();
            let doc = toml_doc(&home.path().join(".vibe/hooks.toml"));
            assert!(toml_merge_is_current(&doc, TomlHooks::Vibe(vibe), &relay()), "{vibe:?}");
        }
    }

    /// Its session file cannot be read from outside (`copilot_log.rs`).
    #[test]
    fn only_a_containers_copilot_gets_the_hook_on_every_tool_call() {
        let pre_tool_use = |home: &Path| -> Vec<Value> {
            let text = fs::read_to_string(home.join(".copilot/hooks/abundio.json")).unwrap();
            let v: Value = serde_json::from_str(&text).unwrap();
            v["hooks"]["preToolUse"].as_array().unwrap().clone()
        };
        let container = tempfile::tempdir().unwrap();
        provision_container_home(container.path(), &relay(), &["copilot".to_string()], inside(OpenCodeMajor::V2)).unwrap();
        let pre = pre_tool_use(container.path());
        assert_eq!(pre.len(), 2);
        assert!(pre[1].get("matcher").is_none());
        assert!(pre[1]["bash"].as_str().unwrap().ends_with(" preToolUse copilot sign"));

        let host = tempfile::tempdir().unwrap();
        let paths = RelayPaths { sh: relay(), ps1: relay() };
        provision_agent_in(Machine::Host, host.path(), &paths, "copilot", true, true).unwrap();
        assert_eq!(pre_tool_use(host.path()).len(), 1);
    }

    fn relay() -> PathBuf {
        PathBuf::from("/tmp/abundio/hooks/abundio-hook.sh")
    }

    #[test]
    fn merge_adds_then_strips_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"theme":"dark","hooks":{"Stop":[{"hooks":[{"type":"command","command":"my-own-hook"}]}]}}"#).unwrap();

        // Enable twice — must not duplicate Abundio entries.
        provision_merge_settings(&path, true, "claude", &relay()).unwrap();
        provision_merge_settings(&path, true, "claude", &relay()).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();

        // The user's own key and own Stop hook are preserved.
        assert_eq!(v["theme"], "dark");
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert!(stop.iter().any(|g| group_is_abundio(g, "abundio-hook.sh")));
        let abundio_count = stop
            .iter()
            .filter(|g| group_is_abundio(g, "abundio-hook.sh"))
            .count();
        assert_eq!(abundio_count, 1, "re-provisioning must not duplicate");
        assert_eq!(stop.len(), 2, "user's own Stop hook must survive");

        // Disable — Abundio entries gone, user's key + own hook intact.
        provision_merge_settings(&path, false, "claude", &relay()).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["theme"], "dark");
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 1);
        assert!(!group_is_abundio(&stop[0], "abundio-hook.sh"));
    }

    #[test]
    fn merge_registers_subagent_events_for_claude_and_qwen() {
        // ADR-0022: SubagentStart/SubagentStop drive the Working hold. Qwen
        // registers Claude's vocabulary (it diverged from Gemini CLI).
        for agent in ["claude", "qwen"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            provision_merge_settings(&path, true, agent, &relay()).unwrap();
            let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            for event in ["SubagentStart", "SubagentStop", "Stop", "UserPromptSubmit"] {
                let groups = v["hooks"][event]
                    .as_array()
                    .unwrap_or_else(|| panic!("{agent}: {event} missing"));
                assert!(
                    groups.iter().any(|g| group_is_abundio(g, "abundio-hook.sh")),
                    "{agent}: {event} must carry an Abundio group"
                );
            }
            // Qwen must NOT register the old Gemini-style events.
            if agent == "qwen" {
                assert!(v["hooks"].get("BeforeAgent").is_none());
                assert!(v["hooks"].get("AfterAgent").is_none());
            }
        }
    }

    #[test]
    fn merge_upgrades_old_event_set_without_duplicates() {
        // A settings.json provisioned by an older Abundio (pre-subagent events,
        // and Gemini-style names for qwen) must upgrade in place: stale Abundio
        // groups stripped, the current set added exactly once, user keys kept.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let old_cmd = format!("sh \"{}\" BeforeAgent qwen", relay().to_string_lossy());
        fs::write(
            &path,
            serde_json::to_string(&json!({
                "theme": "dark",
                "hooks": { "BeforeAgent": [ { "hooks": [ { "type": "command", "command": old_cmd } ] } ] }
            }))
            .unwrap(),
        )
        .unwrap();

        provision_merge_settings(&path, true, "qwen", &relay()).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();

        assert_eq!(v["theme"], "dark");
        // The stale Gemini-style Abundio group is gone (empty arrays may remain).
        let stale = v["hooks"]["BeforeAgent"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .any(|g| group_is_abundio(g, "abundio-hook.sh"))
            })
            .unwrap_or(false);
        assert!(!stale, "old-style Abundio group must be stripped");
        // The new events are present exactly once.
        for event in ["SubagentStart", "SubagentStop", "Stop"] {
            let count = v["hooks"][event]
                .as_array()
                .unwrap()
                .iter()
                .filter(|g| group_is_abundio(g, "abundio-hook.sh"))
                .count();
            assert_eq!(count, 1, "{event} must appear exactly once");
        }
    }

    #[test]
    fn stale_event_set_reads_not_registered_so_ensure_upgrades_it() {
        // The self-heal path: is_provisioned must be event-set-aware, so an
        // agent launch (ensure_agent_hooks) upgrades a config written by an
        // older Abundio instead of short-circuiting on marker presence.
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        fs::create_dir_all(home.path().join(".claude")).unwrap();
        let path = home.path().join(".claude").join("settings.json");

        // Simulate the pre-subagent-events footprint: provision, then strip
        // the two new event groups the way an old binary's write would lack them.
        provision_agent(home.path(), &relay, "claude", true, false).unwrap();
        assert!(is_provisioned(home.path(), &relay, "claude"));
        let mut v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let hooks = v["hooks"].as_object_mut().unwrap();
        hooks.remove("SubagentStart");
        hooks.remove("SubagentStop");
        fs::write(&path, serde_json::to_string(&v).unwrap()).unwrap();

        // Presence-only classification would say Registered here; the
        // event-set-aware check must not.
        assert!(
            !is_provisioned(home.path(), &relay, "claude"),
            "a stale event set must read as not-registered"
        );

        // Re-provisioning (what ensure_agent_hooks now does at agent launch)
        // restores the full set without duplicates.
        provision_agent(home.path(), &relay, "claude", true, false).unwrap();
        assert!(is_provisioned(home.path(), &relay, "claude"));
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for event in ["SubagentStart", "SubagentStop", "Stop"] {
            let count = v["hooks"][event]
                .as_array()
                .unwrap()
                .iter()
                .filter(|g| group_is_abundio(g, "abundio-hook.sh"))
                .count();
            assert_eq!(count, 1, "{event} must appear exactly once");
        }
    }

    #[test]
    fn stale_owned_content_reads_not_registered() {
        // Owned files (codex/copilot/opencode) are Registered only when their
        // content matches what this binary writes — an old event set or an
        // outdated opencode plugin body must trigger a refresh.
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        fs::create_dir_all(home.path().join(".codex")).unwrap();
        provision_agent(home.path(), &relay, "codex", true, false).unwrap();
        assert!(is_provisioned(home.path(), &relay, "codex"));

        // An older binary's file: same relay path, fewer events.
        let path = home.path().join(".codex").join("hooks.json");
        let mut v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        v["hooks"].as_object_mut().unwrap().remove("SubagentStart");
        fs::write(&path, serde_json::to_string_pretty(&v).unwrap()).unwrap();
        assert!(
            !is_provisioned(home.path(), &relay, "codex"),
            "stale owned content must read as not-registered"
        );

        // Same for the opencode plugin body (it embeds no relay path).
        let oc_dir = home.path().join(".config").join("opencode");
        fs::create_dir_all(&oc_dir).unwrap();
        provision_agent(home.path(), &relay, "opencode", true, false).unwrap();
        assert!(is_provisioned(home.path(), &relay, "opencode"));
        let oc_path = oc_dir.join("plugin").join("abundio.ts");
        fs::write(&oc_path, "// old plugin body\n").unwrap();
        assert!(
            !is_provisioned(home.path(), &relay, "opencode"),
            "an outdated opencode plugin must read as not-registered"
        );
    }

    #[test]
    fn codex_and_copilot_configs_register_subagent_events() {
        let dir = tempfile::tempdir().unwrap();
        let relay = RelayPaths {
            sh: dir.path().join("abundio-hook.sh"),
            ps1: dir.path().join("abundio-hook.ps1"),
        };
        let codex: Value = serde_json::from_str(&codex_config(relay.primary()).unwrap()).unwrap();
        assert!(codex["hooks"]["SubagentStart"].is_array());
        assert!(codex["hooks"]["SubagentStop"].is_array());
        // Every tool call runs the sign hook, so Codex must not wait for it.
        let sign = &codex["hooks"]["PreToolUse"][0];
        assert_eq!(sign["hooks"][0]["async"], true);
        assert!(sign.get("matcher").is_none());
        assert!(sign["hooks"][0]["command"].as_str().unwrap().ends_with(" PreToolUse codex sign"));
        // Every tool call is compared with this one, which must run for one only.
        let closed = &codex["hooks"]["PostToolUse"][0];
        let matcher = regex::Regex::new(closed["matcher"].as_str().unwrap()).unwrap();
        assert!(matcher.is_match("multi_agent_v1close_agent") && matcher.is_match("close_agent"));
        assert!(!matcher.is_match("Bash"));
        assert!(closed["hooks"][0]["command"].as_str().unwrap().ends_with(" PostToolUse codex"));

        let copilot: Value = serde_json::from_str(&copilot_config(&relay, false).unwrap()).unwrap();
        for event in ["subagentStart", "subagentStop"] {
            assert!(copilot["hooks"][event].is_array(), "{event} missing");
            assert!(copilot["hooks"][event][0].get("matcher").is_none());
        }
    }

    #[test]
    fn grok_config_registers_expected_events() {
        let dir = tempfile::tempdir().unwrap();
        let relay = RelayPaths {
            sh: dir.path().join("abundio-hook.sh"),
            ps1: dir.path().join("abundio-hook.ps1"),
        };
        let v: Value = serde_json::from_str(&grok_config(relay.primary()).unwrap()).unwrap();
        let hooks = v["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), GROK_EVENTS.len());
        for event in GROK_EVENTS {
            let groups = hooks[*event].as_array().unwrap();
            assert_eq!(groups.len(), 1, "{event} must have exactly one group");
            let cmd = groups[0]["hooks"][0]["command"].as_str().unwrap();
            assert!(
                cmd.contains(&format!("{event} grok")),
                "{event} command must pass the event name and agent id"
            );
            assert!(cmd.contains("abundio-hook"), "{event} must use the relay");
            assert_eq!(groups[0]["hooks"][0]["timeout"], HOOK_TIMEOUT_SEC);
        }

        // Notification is matcher-scoped to the two first-party blocking
        // notification types (permission prompts / user questions) — plugins
        // can dispatch arbitrary types, which must not flip Waiting.
        let notif = hooks["Notification"].as_array().unwrap();
        let matcher = notif[0]["matcher"].as_str().unwrap();
        assert_eq!(matcher, GROK_NOTIFICATION_MATCHER);
        let re = regex::Regex::new(&format!("^(?:{matcher})$")).expect("matcher must compile");
        assert!(re.is_match("permission_prompt"));
        assert!(re.is_match("elicitation_dialog"));
        assert!(!re.is_match("task_update"));

        // Grok REJECTS a matcher on lifecycle events (SessionStart/SessionEnd/
        // Stop/UserPromptSubmit) — one there would kill the hook at load time.
        for event in [
            "SessionStart",
            "UserPromptSubmit",
            "Stop",
            "SessionEnd",
            "StopFailure",
        ] {
            assert!(
                hooks[event][0].get("matcher").is_none(),
                "{event} must carry no matcher"
            );
        }
    }

    #[test]
    fn grok_provisioning_owned_lifecycle_and_self_heal() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);

        // No ~/.grok dir → no-litter: nothing written.
        provision_agent(home.path(), &relay, "grok", true, false).unwrap();
        assert!(!home.path().join(".grok").exists());

        // With the dir present, provisioning creates hooks/abundio.json
        // (write_atomic scaffolds the hooks/ parent).
        fs::create_dir_all(home.path().join(".grok")).unwrap();
        provision_agent(home.path(), &relay, "grok", true, false).unwrap();
        let path = home.path().join(".grok").join("hooks").join("abundio.json");
        assert!(path.exists());
        assert!(is_provisioned(home.path(), &relay, "grok"));

        // An older binary's file (fewer events) reads as not-registered and
        // re-provisioning heals it.
        let mut v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        v["hooks"].as_object_mut().unwrap().remove("SubagentStart");
        fs::write(&path, serde_json::to_string_pretty(&v).unwrap()).unwrap();
        assert!(!is_provisioned(home.path(), &relay, "grok"));
        provision_agent(home.path(), &relay, "grok", true, false).unwrap();
        assert!(is_provisioned(home.path(), &relay, "grok"));

        // Disable deletes only Abundio's own file.
        provision_agent(home.path(), &relay, "grok", false, false).unwrap();
        assert!(!path.exists());
        assert!(home.path().join(".grok").exists());
    }

    fn with_opencode_major<T>(major: OpenCodeMajor, f: impl FnOnce() -> T) -> T {
        TEST_OPENCODE_MAJOR.with(|m| m.set(major));
        let out = f();
        TEST_OPENCODE_MAJOR.with(|m| m.set(OpenCodeMajor::V1));
        out
    }

    #[test]
    fn parses_opencode_version_output() {
        assert_eq!(parse_opencode_major("opencode v2.0.18\n"), Some(OpenCodeMajor::V2));
        assert_eq!(parse_opencode_major("1.18.21\n"), Some(OpenCodeMajor::V1));
        assert_eq!(parse_opencode_major("1.19.6"), Some(OpenCodeMajor::V1));
        assert_eq!(parse_opencode_major("v3.1.0"), Some(OpenCodeMajor::V2));
        assert_eq!(parse_opencode_major("PlatformError: Unknown"), None);
        assert_eq!(parse_opencode_major(""), None);
    }

    #[test]
    fn opencode_major_on_disk_keeps_a_working_v1_plugin() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        // Nothing on disk: 2.x, the safe default.
        assert_eq!(opencode_major_on_disk(home.path()), OpenCodeMajor::V2);
        // Abundio's 1.x plugin alone: stay on 1.x.
        provision_agent(home.path(), &relay, "opencode", true, true).unwrap();
        assert_eq!(opencode_major_on_disk(home.path()), OpenCodeMajor::V1);
        // A user's own file of that name is not evidence.
        fs::write(home.path().join(opencode_v1_rel()), "// mine\n").unwrap();
        assert_eq!(opencode_major_on_disk(home.path()), OpenCodeMajor::V2);
        // The 2.x plugin present: 2.x.
        with_opencode_major(OpenCodeMajor::V2, || {
            provision_agent(home.path(), &relay, "opencode", true, false).unwrap();
        });
        assert_eq!(opencode_major_on_disk(home.path()), OpenCodeMajor::V2);
    }

    #[test]
    fn opencode_v1_header_matches_the_v1_body_only() {
        assert!(opencode_plugin().starts_with(OPENCODE_V1_HEADER));
        assert!(!opencode_tui_plugin().starts_with(OPENCODE_V1_HEADER));
    }

    #[test]
    fn opencode_tui_plugin_is_import_free_v2_shape() {
        let src = opencode_tui_plugin();
        // Bare imports do not resolve for plugins OpenCode discovers on disk.
        assert!(!src.lines().any(|l| l.trim_start().starts_with("import ")));
        assert!(src.contains("export default {"));
        assert!(src.contains(r#"id: "abundio.status-tui""#));
        assert!(src.contains("setup(ctx)"));
        assert!(src.contains("ctx.ui.router.current()"));
        assert!(src.contains("v: 2"));
        assert!(src.contains("&agent=opencode"));
    }

    #[test]
    fn opencode_v2_writes_tui_folder_and_removes_abundio_v1_file() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        // A 1.x install left Abundio's plugin behind.
        provision_agent(home.path(), &relay, "opencode", true, true).unwrap();
        let v1 = home.path().join(opencode_v1_rel());
        assert!(v1.exists());

        with_opencode_major(OpenCodeMajor::V2, || {
            // The leftover must read as not-registered so ensure refreshes it.
            assert!(!is_provisioned(home.path(), &relay, "opencode"));
            provision_agent(home.path(), &relay, "opencode", true, false).unwrap();
            assert!(!v1.exists(), "Abundio's 1.x file must be removed on 2.x");
            let tui = home.path().join(opencode_v2_dir_rel()).join("tui.ts");
            assert_eq!(fs::read_to_string(&tui).unwrap(), opencode_tui_plugin());
            assert!(is_provisioned(home.path(), &relay, "opencode"));

            // Disable removes the folder.
            provision_agent(home.path(), &relay, "opencode", false, false).unwrap();
            assert!(!home.path().join(opencode_v2_dir_rel()).exists());
        });
    }

    #[test]
    fn a_containers_opencode_plugin_follows_the_container_not_the_host() {
        let agents = vec!["opencode".to_string()];
        let relay = Path::new("/opt/abundio/hooks/abundio-hook.sh");
        for host in [OpenCodeMajor::V1, OpenCodeMajor::V2] {
            with_opencode_major(host, || {
                let home = tempfile::tempdir().unwrap();
                let v1 = home.path().join(opencode_v1_rel());
                let v2 = home.path().join(opencode_v2_dir_rel()).join("tui.ts");
                provision_container_home(home.path(), relay, &agents, inside(OpenCodeMajor::V1)).unwrap();
                assert_eq!(fs::read_to_string(&v1).unwrap(), opencode_plugin(), "Host {host:?}");
                assert!(!v2.exists());
                provision_container_home(home.path(), relay, &agents, inside(OpenCodeMajor::V2)).unwrap();
                assert!(!v1.exists(), "the 1.x plugin goes, Host {host:?}");
                assert_eq!(fs::read_to_string(&v2).unwrap(), opencode_tui_plugin());
                provision_container_home(home.path(), relay, &agents, inside(OpenCodeMajor::V1)).unwrap();
                assert!(v1.exists() && !v2.exists(), "and back, Host {host:?}");
                // Both are copied out of the container, whichever it runs.
                let files = container_config_files(&agents);
                assert!(files.contains(&opencode_v1_rel()) && files.contains(&opencode_v2_dir_rel().join("tui.ts")));
            });
        }
    }

    #[test]
    fn every_container_config_file_stays_inside_the_home_folder() {
        use std::path::Component;
        let agents: Vec<String> = ["claude", "copilot", "gemini", "codex", "opencode", "qwen", "kimi", "grok", "vibe", "agy", "lumo"]
            .iter()
            .map(|a| a.to_string())
            .collect();
        let files = container_config_files(&agents);
        assert!(files.iter().all(|f| f.components().all(|c| matches!(c, Component::Normal(_)))), "{files:?}");
        // Whatever the Host's VIBE_HOME says.
        assert!(files.contains(&Path::new(".vibe").join("hooks.toml")), "{files:?}");
        assert_eq!(Machine::Container(inside(OpenCodeMajor::V2)).vibe_home(), Path::new(".vibe"));
        assert!(files.contains(&Path::new(".lumo").join("hooks.json")), "{files:?}");
    }

    #[test]
    fn opencode_v2_keeps_a_users_own_v1_named_file() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        let v1 = home.path().join(opencode_v1_rel());
        fs::create_dir_all(v1.parent().unwrap()).unwrap();
        fs::write(&v1, "// my own plugin\n").unwrap();
        with_opencode_major(OpenCodeMajor::V2, || {
            provision_agent(home.path(), &relay, "opencode", true, false).unwrap();
            provision_agent(home.path(), &relay, "opencode", false, false).unwrap();
        });
        assert_eq!(fs::read_to_string(&v1).unwrap(), "// my own plugin\n");
    }

    #[test]
    fn opencode_v1_removes_the_v2_folder_but_not_other_files() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        let dir = home.path().join(opencode_v2_dir_rel());
        with_opencode_major(OpenCodeMajor::V2, || {
            provision_agent(home.path(), &relay, "opencode", true, true).unwrap();
        });
        fs::write(dir.join("notes.md"), "mine").unwrap();
        provision_agent(home.path(), &relay, "opencode", true, false).unwrap();
        assert!(!dir.join("tui.ts").exists());
        assert!(dir.join("notes.md").exists(), "only Abundio's file is removed");
        assert!(home.path().join(opencode_v1_rel()).exists());
    }

    #[test]
    fn opencode_plugin_forwards_event_properties() {
        // The payload lets `hook_route.rs` tell child (subagent) sessions apart
        // from the pane's own session (ADR-0022).
        let src = opencode_plugin();
        assert!(src.contains("event.properties"));
        assert!(src.contains("JSON.stringify"));
    }

    #[test]
    fn merge_aborts_on_unparseable_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "{ this is not json").unwrap();
        let result = provision_merge_settings(&path, true, "claude", &relay());
        assert!(result.is_err());
        // The corrupt file must be left untouched.
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ this is not json");
    }

    #[test]
    fn copilot_config_drives_waiting_from_notification() {
        let dir = tempfile::tempdir().unwrap();
        let relay = RelayPaths {
            sh: dir.path().join("abundio-hook.sh"),
            ps1: dir.path().join("abundio-hook.ps1"),
        };
        let v: Value = serde_json::from_str(&copilot_config(&relay, false).unwrap()).unwrap();
        let hooks = v["hooks"].as_object().unwrap();

        // notification is the permission-block signal, scoped to permission_prompt.
        let notif = hooks["notification"].as_array().unwrap();
        assert_eq!(notif[0]["matcher"], "permission_prompt");
        assert!(notif[0]["bash"]
            .as_str()
            .unwrap()
            .contains("notification copilot"));

        // preToolUse drives the status for the two prompt-tools only: Copilot
        // waits for every hook, so none runs on every tool call.
        let pre = hooks["preToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 1);
        assert_eq!(pre[0]["matcher"], "exit_plan_mode|ask_user");
        assert!(pre[0]["bash"].as_str().unwrap().ends_with(" preToolUse copilot"));

        // The noisy per-tool hooks are gone — Waiting no longer comes from them
        // (see ADR-0015).
        assert!(!hooks.contains_key("permissionRequest"));
        assert!(!hooks.contains_key("postToolUse"));
        assert!(!hooks.contains_key("postToolUseFailure"));

        // Unscoped lifecycle hooks carry no matcher.
        assert!(hooks["userPromptSubmitted"][0].get("matcher").is_none());
        assert!(hooks["agentStop"][0].get("matcher").is_none());
    }

    #[test]
    fn copilot_hooks_start_no_second_powershell() {
        let dir = tempfile::tempdir().unwrap();
        let relay = test_relay(&dir);
        let v: Value = serde_json::from_str(&copilot_config(&relay, false).unwrap()).unwrap();
        for (event, entries) in v["hooks"].as_object().unwrap() {
            for entry in entries.as_array().unwrap() {
                let command = entry["powershell"].as_str().unwrap();
                assert!(!command.contains("powershell") && !command.contains(".ps1"), "{command}");
                assert!(command.contains(&format!("event={event}&agent=copilot&")), "{command}");
                assert_eq!(entry["timeoutSec"], HOOK_TIMEOUT_SEC);
            }
        }
    }

    /// Runs a hook with this PowerShell command line and the payload on its
    /// stdin, as an Agent does: what it sent (URL, token, body), if anything.
    #[cfg(windows)]
    fn run_powershell_hook(args: &[&str], payload: &str) -> Option<(String, String, String)> {
        use std::process::{Command, Stdio};
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass"])
            .args(args)
            .env("ABUNDIO_PTY_ID", "p1")
            .env("ABUNDIO_HOOK_PORT", port.to_string())
            .env("ABUNDIO_HOOK_TOKEN", "secret")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(payload.as_bytes()).unwrap();
        // Answered on a thread, so a hook that sends nothing is not waited for.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Ok(Some(mut request)) = server.recv_timeout(std::time::Duration::from_secs(60)) else { return };
            let token = request.headers().iter().find(|h| h.field.equiv("X-Abundio-Token"));
            let token = token.map(|h| h.value.to_string()).unwrap_or_default();
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            tx.send((request.url().to_string(), token, body)).unwrap();
            let _ = request.respond(tiny_http::Response::from_string("ignored"));
        });
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        // Lumo adds a hook's output to the prompt: for it, nothing at all.
        let said = if args.last() == Some(&"session") { "" } else { "{}" };
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), said, "the Agent reads this as no decision");
        rx.try_recv().ok()
    }

    #[cfg(windows)]
    const UTF8_PAYLOAD: &str = r#"{"agentId":"a1","prompt":"één \"twee\" 三"}"#;

    #[cfg(windows)]
    #[test]
    fn copilot_powershell_hook_sends_the_payload_unchanged() {
        let (url, token, body) =
            run_powershell_hook(&["-Command", &copilot_powershell("subagentStart")], UTF8_PAYLOAD).unwrap();
        assert_eq!(url, "/hook?event=subagentStart&agent=copilot&pty=p1");
        assert_eq!(token, "secret");
        assert_eq!(body, UTF8_PAYLOAD);
    }

    #[cfg(windows)]
    #[test]
    fn the_powershell_relay_sends_the_payload_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        tidy_sign_stamps(&dir.path().join("signs"));
        let relay = dir.path().join("abundio-hook.ps1");
        fs::write(&relay, RELAY_PS1).unwrap();
        let relay = relay.to_str().unwrap();

        let (url, token, body) = run_powershell_hook(&["-File", relay, "Stop", "claude"], UTF8_PAYLOAD).unwrap();
        assert_eq!(url, "/hook?event=Stop&agent=claude&pty=p1");
        assert_eq!(token, "secret");
        assert_eq!(body, UTF8_PAYLOAD);

        // A sign of life: the same, but once a minute, and only a Subagent's.
        let sign = ["-File", relay, "PreToolUse", "codex", "sign"];
        let (url, _, body) = run_powershell_hook(&sign, UTF8_PAYLOAD).unwrap();
        assert_eq!(url, "/hook?event=PreToolUse&agent=codex&pty=p1");
        assert_eq!(body.trim_end(), UTF8_PAYLOAD);
        assert_eq!(run_powershell_hook(&sign, UTF8_PAYLOAD), None);
        assert_eq!(run_powershell_hook(&sign, r#"{"tool_name":"Bash"}"#), None);
    }

    /// Runs the real relay with a fake `curl` first on the PATH, which notes
    /// what it is asked to send.
    #[cfg(unix)]
    struct RelayRun {
        dir: tempfile::TempDir,
    }

    #[cfg(unix)]
    impl RelayRun {
        fn new() -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("abundio-hook.sh"), RELAY_SH).unwrap();
            tidy_sign_stamps(&dir.path().join("signs"));
            let curl = dir.path().join("curl");
            let sent = dir.path().join("sent");
            let script = format!(
                "#!/bin/sh\nfor url; do :; done\n{{ echo \"$url\"; cat; echo; }} >>\"{}\"\n",
                sent.display()
            );
            fs::write(&curl, script).unwrap();
            fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
            Self { dir }
        }

        fn stamp(&self, id: &str) -> PathBuf {
            self.dir.path().join("signs").join(format!("pty-{id}"))
        }

        fn hook(&self, args: &[&str], payload: &str) {
            let path = format!("{}:/usr/bin:/bin", self.dir.path().display());
            let mut child = std::process::Command::new("sh")
                .arg(self.dir.path().join("abundio-hook.sh"))
                .args(args)
                .env("PATH", path)
                .env("ABUNDIO_PTY_ID", "pty")
                .env("ABUNDIO_HOOK_PORT", "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(payload.as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success());
            assert_eq!(String::from_utf8_lossy(&out.stdout), "{}", "the Agent reads this as no decision");
        }

        /// What was sent, once `want` posts have arrived: a sign is sent in the
        /// background.
        fn sent(&self, want: usize) -> Vec<String> {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                let text = fs::read_to_string(self.dir.path().join("sent")).unwrap_or_default();
                let lines: Vec<String> = text.lines().map(String::from).collect();
                if lines.len() >= want * 2 || std::time::Instant::now() > deadline {
                    return lines;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_relay_sends_one_sign_of_life_a_minute_for_each_subagent() {
        let run = RelayRun::new();
        let sign = ["PreToolUse", "codex", "sign"];
        // The main Agent's own tool calls are not sent, whatever they quote.
        run.hook(&sign, r#"{"tool_name":"Bash"}"#);
        run.hook(&sign, r#"{"tool_input":{"text":"say \"agent_id\":\"x\""}}"#);
        assert!(!run.dir.path().join("sent").exists());

        let one = r#"{"agent_id":"01a-b","tool_input":{"command":"printf '%s\\n' $HOME"}}"#;
        run.hook(&sign, one);
        let sent = run.sent(1);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(sent[0].ends_with("/hook?event=PreToolUse&agent=codex&pty=pty"), "{}", sent[0]);
        assert_eq!(sent[1], one, "as it came");
        run.hook(&sign, one);
        run.hook(&["preToolUse", "copilot", "sign"], r#"{"agentId":"other"}"#);
        assert_eq!(run.sent(2).len(), 4, "the second one of the first is kept back");

        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        for (count, stamp) in [(now - 61).to_string(), "garbage".into(), (now + 500).to_string()].iter().enumerate() {
            fs::write(run.stamp("01a-b"), stamp).unwrap();
            run.hook(&sign, one);
            assert_eq!(run.sent(3 + count).len(), 2 * (3 + count), "stamp {stamp}");
        }
        // Without a folder for the stamps (a container's is read-only) it sends.
        fs::remove_dir_all(run.dir.path().join("signs")).unwrap();
        run.hook(&sign, one);
        run.hook(&sign, one);
        assert_eq!(run.sent(7).len(), 14);
    }

    #[cfg(unix)]
    #[test]
    fn the_relay_never_writes_outside_its_own_folder() {
        let run = RelayRun::new();
        run.hook(&["PreToolUse", "codex", "sign"], r#"{"agent_id":"../../evil"}"#);
        run.hook(&["PreToolUse", "codex", "sign"], r#"{"agent_id":"$(touch evil)"}"#);
        assert!(!run.dir.path().join("sent").exists());
        assert_eq!(fs::read_dir(run.dir.path().join("signs")).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn the_relay_sends_every_other_hook_at_once() {
        let run = RelayRun::new();
        run.hook(&["Stop", "claude"], r#"{"background_tasks":[]}"#);
        assert_eq!(run.sent(1)[1], r#"{"background_tasks":[]}"#);
    }

    #[test]
    fn day_old_sign_stamps_are_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let signs = dir.path().join("signs");
        tidy_sign_stamps(&signs);
        let (old, new) = (signs.join("old"), signs.join("new"));
        fs::write(&new, "1").unwrap();
        let file = fs::File::create(&old).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60)).unwrap();
        tidy_sign_stamps(&signs);
        assert!(!old.exists() && new.exists());
    }

    #[test]
    fn copilot_matchers_anchor_to_exactly_the_intended_values() {
        // Copilot wraps a hook's `matcher` as `^(?:pattern)$`. Mirror that here so
        // a future typo in a matcher string (or a pattern that doesn't anchor
        // cleanly) fails at test time rather than silently matching nothing — the
        // "fire-never" risk called out in ADR-0015's alternatives.
        let dir = tempfile::tempdir().unwrap();
        let relay = RelayPaths {
            sh: dir.path().join("abundio-hook.sh"),
            ps1: dir.path().join("abundio-hook.ps1"),
        };
        let v: Value = serde_json::from_str(&copilot_config(&relay, false).unwrap()).unwrap();

        let anchored = |event: &str| -> regex::Regex {
            let m = v["hooks"][event][0]["matcher"].as_str().unwrap();
            regex::Regex::new(&format!("^(?:{m})$")).expect("matcher must compile")
        };

        // notification fires only for the genuine permission prompt — not a
        // renamed/suffixed look-alike.
        let notif = anchored("notification");
        assert!(notif.is_match("permission_prompt"));
        assert!(!notif.is_match("permission_prompt_legacy"));
        assert!(!notif.is_match("xpermission_prompt"));
        assert!(!notif.is_match("permission"));

        // preToolUse fires only for the two prompt-tools, not their look-alikes —
        // proves the unanchored alternation still binds to whole tool names.
        let pre = anchored("preToolUse");
        assert!(pre.is_match("exit_plan_mode"));
        assert!(pre.is_match("ask_user"));
        assert!(!pre.is_match("ask_user_confirm"));
        assert!(!pre.is_match("exit_plan_mode_v2"));
        assert!(!pre.is_match("bash"));
    }

    #[test]
    fn own_file_written_then_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("hooks.json");
        provision_own_file(&path, true, "{\"hooks\":{}}").unwrap();
        assert!(path.exists());
        provision_own_file(&path, false, "").unwrap();
        assert!(!path.exists());
    }

    /// RelayPaths pointing inside a fake home; not written to disk.
    fn test_relay(home: &tempfile::TempDir) -> RelayPaths {
        RelayPaths {
            sh: home.path().join("hooks").join("abundio-hook.sh"),
            ps1: home.path().join("hooks").join("abundio-hook.ps1"),
        }
    }

    #[test]
    fn provision_agent_merge_creates_dir_then_strips() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);

        // create_dir scaffolds ~/.claude and writes settings.json with the marker.
        provision_agent(home.path(), &relay, "claude", true, true).unwrap();
        assert!(home.path().join(".claude").join("settings.json").exists());
        assert!(is_provisioned(home.path(), &relay, "claude"));

        // Disable strips Abundio's entries → no longer registered.
        provision_agent(home.path(), &relay, "claude", false, false).unwrap();
        assert!(!is_provisioned(home.path(), &relay, "claude"));
    }

    #[test]
    fn provision_agent_no_litter_when_dir_absent() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        // create_dir=false (startup/toggle): an absent config dir is left alone.
        provision_agent(home.path(), &relay, "gemini", true, false).unwrap();
        assert!(!home.path().join(".gemini").exists());
        assert!(!is_provisioned(home.path(), &relay, "gemini"));
    }

    #[test]
    fn provision_agent_owned_codex_presence_is_registered() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        provision_agent(home.path(), &relay, "codex", true, true).unwrap();
        assert!(home.path().join(".codex").join("hooks.json").exists());
        assert!(is_provisioned(home.path(), &relay, "codex"));
        provision_agent(home.path(), &relay, "codex", false, false).unwrap();
        assert!(!home.path().join(".codex").join("hooks.json").exists());
        assert!(!is_provisioned(home.path(), &relay, "codex"));
    }

    #[test]
    fn owned_codex_with_stale_relay_path_is_not_registered() {
        let home = tempfile::tempdir().unwrap();
        // Provision against one relay dir, then inspect against a different one
        // (simulating a data-dir change): the embedded path is now stale.
        let old_relay = RelayPaths {
            sh: home.path().join("old").join("abundio-hook.sh"),
            ps1: home.path().join("old").join("abundio-hook.ps1"),
        };
        provision_agent(home.path(), &old_relay, "codex", true, true).unwrap();
        assert!(is_provisioned(home.path(), &old_relay, "codex"));

        let new_relay = RelayPaths {
            sh: home.path().join("new").join("abundio-hook.sh"),
            ps1: home.path().join("new").join("abundio-hook.ps1"),
        };
        assert!(
            !is_provisioned(home.path(), &new_relay, "codex"),
            "a stale embedded relay path must read as not-registered"
        );
    }

    #[test]
    fn owned_opencode_presence_is_registered_regardless_of_relay() {
        let home = tempfile::tempdir().unwrap();
        // OpenCode's plugin embeds no relay path (it uses env vars), so its mere
        // presence means registered even when inspected against another relay.
        let relay_a = test_relay(&home);
        provision_agent(home.path(), &relay_a, "opencode", true, true).unwrap();
        let relay_b = RelayPaths {
            sh: home.path().join("elsewhere").join("abundio-hook.sh"),
            ps1: home.path().join("elsewhere").join("abundio-hook.ps1"),
        };
        assert!(is_provisioned(home.path(), &relay_b, "opencode"));
    }

    #[test]
    fn provision_agent_unsupported_is_noop() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        provision_agent(home.path(), &relay, "aider", true, true).unwrap();
        // No descriptor → nothing scaffolded in the fake home.
        assert!(std::fs::read_dir(home.path()).unwrap().next().is_none());
        assert!(!is_provisioned(home.path(), &relay, "aider"));
    }

    #[test]
    fn config_state_classifies_absent_broken_and_registered() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);

        // Absent file → NotRegistered.
        assert_eq!(
            config_state(home.path(), &relay, "claude"),
            HookConfigState::NotRegistered
        );

        // Unparseable merge config → ConfigError (Abundio won't touch it).
        fs::create_dir_all(home.path().join(".claude")).unwrap();
        fs::write(home.path().join(".claude").join("settings.json"), "{ not json").unwrap();
        assert_eq!(
            config_state(home.path(), &relay, "claude"),
            HookConfigState::ConfigError
        );

        // Valid config + provisioned → Registered.
        fs::write(home.path().join(".claude").join("settings.json"), "{}").unwrap();
        provision_agent(home.path(), &relay, "claude", true, false).unwrap();
        assert_eq!(
            config_state(home.path(), &relay, "claude"),
            HookConfigState::Registered
        );
    }

    // ── Kimi Code: TOML merge into a user-owned config.toml ──

    /// A config.toml the way a real Kimi user might keep it: comments, own
    /// keys, and an own [[hooks]] entry that must all survive Abundio's merge.
    const KIMI_USER_CONFIG: &str = r#"# my kimi setup — do not lose this comment
model = "kimi-k3"

[[hooks]]
# my own safety gate
event = "PreToolUse"
matcher = "Shell"
command = "~/.kimi/hooks/safety-check.sh"
timeout = 10
"#;

    #[test]
    fn kimi_toml_merge_adds_then_strips_preserving_user_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, KIMI_USER_CONFIG).unwrap();

        // Enable twice — must not duplicate Abundio entries.
        provision_merge_toml_hooks(&path, true, TomlHooks::Kimi, &relay()).unwrap();
        provision_merge_toml_hooks(&path, true, TomlHooks::Kimi, &relay()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let doc: toml_edit::DocumentMut = text.parse().unwrap();

        // User comment and own keys survive.
        assert!(text.contains("do not lose this comment"));
        assert!(text.contains("# my own safety gate"));
        assert_eq!(doc["model"].as_str(), Some("kimi-k3"));
        let hooks = doc["hooks"].as_array_of_tables().unwrap();
        let abundio_count = |hooks: &toml_edit::ArrayOfTables| {
            hooks
                .iter()
                .filter(|t| {
                    t.get("command")
                        .and_then(|c| c.as_str())
                        .map(|c| c.contains("abundio-hook.sh"))
                        .unwrap_or(false)
                })
                .count()
        };
        assert_eq!(
            abundio_count(hooks),
            KIMI_EVENTS.len(),
            "re-provisioning must not duplicate"
        );
        assert_eq!(hooks.len(), KIMI_EVENTS.len() + 1, "user's own hook must survive");

        // Disable — byte-identical to the original user file.
        provision_merge_toml_hooks(&path, false, TomlHooks::Kimi, &relay()).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            KIMI_USER_CONFIG,
            "disable must restore the user's file byte-for-byte"
        );
    }

    #[test]
    fn kimi_toml_entries_carry_only_allowed_keys() {
        // Kimi rejects its ENTIRE hooks section on any unknown key in a
        // [[hooks]] entry (verified against kimi 0.27.0) — a future "helpful"
        // extra field would silently kill the user's own hooks along with
        // Abundio's. Exactly `event` + `command`, and a `matcher` on the tool
        // hooks, or every tool call would run one.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        provision_merge_toml_hooks(&path, true, TomlHooks::Kimi, &relay()).unwrap();
        let doc: toml_edit::DocumentMut =
            fs::read_to_string(&path).unwrap().parse().unwrap();
        let hooks = doc["hooks"].as_array_of_tables().unwrap();
        assert_eq!(hooks.len(), KIMI_EVENTS.len());
        for t in hooks.iter() {
            let keys: Vec<&str> = t.iter().map(|(k, _)| k).collect();
            let event = t["event"].as_str().unwrap();
            if ["PreToolUse", "PostToolUse", "PostToolUseFailure"].contains(&event) {
                assert_eq!(keys, ["event", "matcher", "command"]);
                assert_eq!(t["matcher"].as_str(), Some("^(Agent|AgentSwarm)$"));
            } else {
                assert_eq!(keys, ["event", "command"], "only Kimi-legal keys allowed");
            }
            assert!(KIMI_EVENTS.contains(&event));
            let cmd = t["command"].as_str().unwrap();
            assert!(cmd.contains("abundio-hook.sh"));
            assert!(cmd.contains(event), "command must carry its event name");
            assert!(cmd.contains("kimi"), "command must carry the agent id");
        }
    }

    #[test]
    fn kimi_toml_merge_aborts_on_unparseable_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "this = is not [ valid toml").unwrap();
        let result = provision_merge_toml_hooks(&path, true, TomlHooks::Kimi, &relay());
        assert!(result.is_err());
        // The corrupt file must be left untouched.
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "this = is not [ valid toml"
        );
    }

    #[test]
    fn kimi_toml_merge_aborts_on_non_array_hooks_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[hooks]\nfoo = 1\n").unwrap();
        let before = fs::read_to_string(&path).unwrap();
        assert!(provision_merge_toml_hooks(&path, true, TomlHooks::Kimi, &relay()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn kimi_toml_merge_handles_inline_array_hooks_form() {
        // TOML allows `hooks = [{ ... }]` as well as `[[hooks]]` — a user
        // keeping the inline form must still be able to register, self-heal,
        // and strip, without Abundio rewriting their file into header form.
        let user_config = "model = \"kimi-k3\"\nhooks = [{ event = \"PreToolUse\", command = \"my-own-hook\" }]\n";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, user_config).unwrap();

        // Enable twice — no duplicates, user entry kept, inline form kept.
        provision_merge_toml_hooks(&path, true, TomlHooks::Kimi, &relay()).unwrap();
        provision_merge_toml_hooks(&path, true, TomlHooks::Kimi, &relay()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("[[hooks]]"),
            "the user's inline form must not be rewritten to header form"
        );
        let doc: toml_edit::DocumentMut = text.parse().unwrap();
        let arr = doc["hooks"].as_array().unwrap();
        let abundio = arr
            .iter()
            .filter_map(|v| v.as_inline_table())
            .filter(|t| {
                t.get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| c.contains("abundio-hook.sh"))
                    .unwrap_or(false)
            })
            .count();
        assert_eq!(abundio, KIMI_EVENTS.len(), "no duplicates on re-provision");
        assert_eq!(arr.len(), KIMI_EVENTS.len() + 1, "user's own hook survives");
        // The self-heal check must recognize the inline form as registered.
        assert!(toml_merge_is_current(&doc, TomlHooks::Kimi, &relay()));

        // Disable — back to exactly the user's entries.
        provision_merge_toml_hooks(&path, false, TomlHooks::Kimi, &relay()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("abundio-hook.sh"));
        assert!(text.contains("my-own-hook"));
        assert!(text.contains("kimi-k3"));
    }

    #[test]
    fn kimi_toml_disable_removes_emptied_inline_hooks_array() {
        // Fresh file provisioned in inline form (only possible if the user had
        // `hooks = []`): a disable must tidy the emptied array away.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "hooks = []\n").unwrap();
        provision_merge_toml_hooks(&path, true, TomlHooks::Kimi, &relay()).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("abundio-hook.sh"));
        provision_merge_toml_hooks(&path, false, TomlHooks::Kimi, &relay()).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("hooks"));
    }

    #[test]
    fn kimi_stale_event_set_reads_not_registered_so_ensure_upgrades_it() {
        // Same self-heal contract as the JSON agents: a config.toml written by
        // an older Abundio (fewer events) must not read as Registered, and a
        // re-provision restores the full set exactly once per event.
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        fs::create_dir_all(home.path().join(".kimi-code")).unwrap();
        let path = home.path().join(".kimi-code").join("config.toml");

        provision_agent(home.path(), &relay, "kimi", true, false).unwrap();
        assert!(is_provisioned(home.path(), &relay, "kimi"));

        // Simulate an older binary's footprint: drop one event's table.
        let mut doc: toml_edit::DocumentMut =
            fs::read_to_string(&path).unwrap().parse().unwrap();
        doc["hooks"]
            .as_array_of_tables_mut()
            .unwrap()
            .retain(|t| t["event"].as_str() != Some("Interrupt"));
        fs::write(&path, doc.to_string()).unwrap();
        assert!(
            !is_provisioned(home.path(), &relay, "kimi"),
            "a stale event set must read as not-registered"
        );

        provision_agent(home.path(), &relay, "kimi", true, false).unwrap();
        assert!(is_provisioned(home.path(), &relay, "kimi"));
        let doc: toml_edit::DocumentMut =
            fs::read_to_string(&path).unwrap().parse().unwrap();
        assert_eq!(
            doc["hooks"].as_array_of_tables().unwrap().len(),
            KIMI_EVENTS.len(),
            "exactly one entry per event after the upgrade"
        );
    }

    #[test]
    fn kimi_hooks_of_the_last_release_are_replaced() {
        // It followed Subagents by `SubagentStart`/`SubagentStop`.
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        fs::create_dir_all(home.path().join(".kimi-code")).unwrap();
        let path = home.path().join(".kimi-code").join("config.toml");
        let old: String = ["UserPromptSubmit", "Stop", "SubagentStart", "SubagentStop", "SessionEnd"]
            .iter()
            .map(|event| format!("[[hooks]]\nevent = '{event}'\ncommand = '{}'\n", command_str(relay.primary(), event, "kimi")))
            .collect();
        fs::write(&path, old).unwrap();
        assert!(!is_provisioned(home.path(), &relay, "kimi"));
        provision_agent(home.path(), &relay, "kimi", true, false).unwrap();
        assert!(is_provisioned(home.path(), &relay, "kimi"));
        let doc = toml_doc(&path);
        let events: Vec<&str> =
            doc["hooks"].as_array_of_tables().unwrap().iter().map(|t| t["event"].as_str().unwrap()).collect();
        assert_eq!(events, KIMI_EVENTS);
    }

    #[test]
    fn kimi_dir_gating_and_config_state() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);

        // No-litter: absent ~/.kimi-code with create_dir=false is left alone.
        provision_agent(home.path(), &relay, "kimi", true, false).unwrap();
        assert!(!home.path().join(".kimi-code").exists());
        assert_eq!(
            config_state(home.path(), &relay, "kimi"),
            HookConfigState::NotRegistered
        );

        // Unparseable config.toml → ConfigError (Abundio won't touch it).
        fs::create_dir_all(home.path().join(".kimi-code")).unwrap();
        let path = home.path().join(".kimi-code").join("config.toml");
        fs::write(&path, "not [ toml").unwrap();
        assert_eq!(
            config_state(home.path(), &relay, "kimi"),
            HookConfigState::ConfigError
        );

        // Launch path (create_dir=true) provisions a fresh file → Registered;
        // disable strips it back to no hooks at all.
        fs::write(&path, "").unwrap();
        provision_agent(home.path(), &relay, "kimi", true, true).unwrap();
        assert_eq!(
            config_state(home.path(), &relay, "kimi"),
            HookConfigState::Registered
        );
        provision_agent(home.path(), &relay, "kimi", false, false).unwrap();
        assert!(!is_provisioned(home.path(), &relay, "kimi"));
        assert!(!fs::read_to_string(&path).unwrap().contains("abundio-hook"));
    }

    // ── Mistral Vibe: TOML merge into the user's hooks.toml ──

    /// A hooks.toml the way a real Vibe user might keep it (the docs' example).
    const VIBE_USER_HOOKS: &str = r#"# my guard hooks
[[hooks]]
name = "deny-rm-rf"
type = "pre_tool"
match = "bash"
command = "uv run python /path/to/guard-bash"
"#;

    const VIBE_OLD: TomlHooks = TomlHooks::Vibe(VibeHooks::TurnEnd);
    const VIBE: TomlHooks = TomlHooks::Vibe(VibeHooks::Session);

    fn toml_doc(path: &Path) -> toml_edit::DocumentMut {
        fs::read_to_string(path).unwrap().parse().unwrap()
    }

    /// (name, match, command) of every entry of a `[[hooks]]` file.
    fn vibe_entries(path: &Path) -> Vec<(String, Option<String>, String)> {
        let text = |t: &toml_edit::Table, k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
        toml_doc(path)["hooks"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .map(|t| (text(t, "name").unwrap(), text(t, "match"), text(t, "command").unwrap()))
            .collect()
    }

    #[test]
    fn vibe_toml_merge_adds_named_entries_then_strips() {
        for (hooks, names) in [
            (VIBE_OLD, &["abundio-post_agent"][..]),
            (VIBE, &["abundio-post_agent", "abundio-session_start", "abundio-session_end"][..]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("hooks.toml");
            fs::write(&path, VIBE_USER_HOOKS).unwrap();

            provision_merge_toml_hooks(&path, true, hooks, &relay()).unwrap();
            provision_merge_toml_hooks(&path, true, hooks, &relay()).unwrap();
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains("# my guard hooks"), "user comment survives");
            let entries = vibe_entries(&path);
            assert_eq!(entries[0].0, "deny-rm-rf");
            let ours: Vec<&str> = entries[1..].iter().map(|e| e.0.as_str()).collect();
            assert_eq!(ours, names);
            // An older Vibe rejects a `match` on post_agent: never for it.
            let on_post_agent = (hooks == VIBE).then(|| "main".to_string());
            assert_eq!(entries[1].1, on_post_agent);
            assert!(entries[2..].iter().all(|e| e.1.is_none()));
            assert!(entries[1].2.contains("abundio-hook.sh") && entries[1].2.contains("post_agent vibe"));
            let doc = toml_doc(&path);
            assert!(toml_merge_is_current(&doc, hooks, &relay()));
            // Keyed by `type`, so Kimi's `event` reading must not count it.
            assert!(!toml_merge_is_current(&doc, TomlHooks::Kimi, &relay()));

            provision_merge_toml_hooks(&path, false, hooks, &relay()).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), VIBE_USER_HOOKS);
        }
    }

    #[test]
    fn vibe_entries_follow_an_upgrade_and_a_downgrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.toml");
        for (from, to) in [(VIBE_OLD, VIBE), (VIBE, VIBE_OLD)] {
            provision_merge_toml_hooks(&path, true, from, &relay()).unwrap();
            assert!(!toml_merge_is_current(&toml_doc(&path), to, &relay()), "{from:?} is stale for {to:?}");
            provision_merge_toml_hooks(&path, true, to, &relay()).unwrap();
            assert_eq!(vibe_entries(&path).len(), to.events().len());
            // What a Vibe that does not say its version keeps.
            assert_eq!(TomlHooks::Vibe(VibeHooks::on_disk(dir.path())), to);
        }
    }

    #[test]
    fn two_installs_share_one_set_of_vibe_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.toml");
        let install = |name: &str| {
            let relay = dir.path().join(name).join("abundio-hook.sh");
            fs::create_dir_all(relay.parent().unwrap()).unwrap();
            fs::write(&relay, "").unwrap();
            relay
        };
        let (app, server) = (install("app"), install("server"));
        // A user's hook may look like ours by name only.
        let mine = "[[hooks]]\nname = \"abundio-mine\"\ntype = \"post_agent\"\ncommand = \"say done\"\n";
        // What both installs left before: the same name twice.
        let old = |relay: &Path| {
            format!("[[hooks]]\nname = \"abundio-post_agent\"\ntype = \"post_agent\"\ncommand = '{}'\n", command_str(relay, "post_agent", "vibe"))
        };
        fs::write(&path, format!("{mine}\n{}\n{}", old(&server), old(&app))).unwrap();
        assert!(!toml_merge_is_current(&toml_doc(&path), VIBE, &app));

        provision_merge_toml_hooks(&path, true, VIBE, &app).unwrap();
        let entries = vibe_entries(&path);
        assert_eq!(entries.len(), 4, "{entries:?}");
        assert_eq!(entries[0].0, "abundio-mine");
        // The server finds them working and leaves them; its own disable
        // does not take them from the app.
        assert!(toml_merge_is_current(&toml_doc(&path), VIBE, &server));
        provision_merge_toml_hooks(&path, false, VIBE, &server).unwrap();
        assert_eq!(vibe_entries(&path), entries);
        // The app is gone, its relay with it: the server writes its own.
        fs::remove_file(&app).unwrap();
        assert!(!toml_merge_is_current(&toml_doc(&path), VIBE, &server));
        provision_merge_toml_hooks(&path, true, VIBE, &server).unwrap();
        let entries = vibe_entries(&path);
        assert_eq!(entries.len(), 4);
        assert!(entries[1..].iter().all(|e| e.2.contains(&*server.to_string_lossy())));
    }

    #[test]
    fn vibe_hooks_depend_on_its_version() {
        for (out, want) in [
            ("vibe 3.2.3\n", VibeHooks::Session),
            ("vibe 3.1.1", VibeHooks::Session),
            ("vibe 4.0", VibeHooks::Session),
            ("vibe 3.1.0", VibeHooks::TurnEnd),
            ("vibe 2.26.0", VibeHooks::TurnEnd),
            ("", VibeHooks::TurnEnd),
        ] {
            assert_eq!(VibeHooks::for_version(out), want, "{out:?}");
        }
        assert_eq!(parse_version("opencode v2.0.18-beta.1"), Some((2, 0, 18)));
        assert_eq!(parse_version("3.2rc1"), Some((3, 2, 0)));
        assert_eq!(parse_version("no version"), None);
    }

    #[test]
    fn agy_no_litter_then_named_entry_merge_and_strip() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        let gemini = home.path().join(".gemini");
        let hooks = gemini.join("config").join("hooks.json");

        // A Gemini CLI user (only ~/.gemini) never gets Antigravity's file.
        fs::create_dir_all(&gemini).unwrap();
        provision_agent(home.path(), &relay, "agy", true, false).unwrap();
        assert!(!hooks.exists());
        assert_eq!(config_state(home.path(), &relay, "agy"), HookConfigState::NotRegistered);

        // Once agy has run, `config/` is created and the user's own named
        // hooks stay as they are.
        fs::create_dir_all(gemini.join("antigravity-cli")).unwrap();
        fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        let mine = json!({ "lint": { "PostToolUse": [{ "matcher": "run_command", "hooks": [{ "command": "./lint.sh" }] }] } });
        fs::write(&hooks, mine.to_string()).unwrap();
        provision_agent(home.path(), &relay, "agy", true, false).unwrap();
        let root: Value = serde_json::from_str(&fs::read_to_string(&hooks).unwrap()).unwrap();
        assert_eq!(root["lint"], mine["lint"]);
        assert_eq!(root[AGY_HOOK_NAME], agy_hook_entry(relay.primary()));
        assert_eq!(config_state(home.path(), &relay, "agy"), HookConfigState::Registered);

        // A stale entry (another relay path) reads as not registered.
        let other = RelayPaths { sh: PathBuf::from("/elsewhere/abundio-hook.sh"), ps1: relay.ps1.clone() };
        assert_eq!(config_state(home.path(), &other, "agy"), HookConfigState::NotRegistered);

        provision_agent(home.path(), &relay, "agy", false, false).unwrap();
        let root: Value = serde_json::from_str(&fs::read_to_string(&hooks).unwrap()).unwrap();
        assert_eq!(root, mine);
        // Nothing of Abundio's left: a second disable writes nothing.
        let before = fs::metadata(&hooks).unwrap().modified().unwrap();
        provision_agent(home.path(), &relay, "agy", false, false).unwrap();
        assert_eq!(fs::metadata(&hooks).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn agy_hooks_scope_tools_to_the_question_and_always_allow() {
        let entry = agy_hook_entry(&relay());
        for event in ["SessionStart", "PreInvocation", "Stop"] {
            let cmd = entry[event][0]["command"].as_str().unwrap();
            assert!(cmd.contains("abundio-hook") && cmd.contains(event) && cmd.ends_with(" agy"), "{cmd}");
        }
        assert!(entry.get("PostInvocation").is_none());
        #[cfg(windows)]
        assert!(entry.get("PreToolUse").is_none() && entry.get("PostToolUse").is_none());
        #[cfg(not(windows))]
        {
            for event in ["PreToolUse", "PostToolUse"] {
                assert_eq!(entry[event].as_array().unwrap().len(), 1);
                assert_eq!(entry[event][0]["matcher"], "^ask_question$");
            }
            let pre = entry["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap();
            assert!(pre.ends_with(r#">/dev/null 2>&1; printf '{"decision":"allow"}'"#), "{pre}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn agy_pre_tool_hook_allows_even_with_no_relay() {
        // A hook left behind after Abundio is gone must not deny the tool:
        // run the real command against a relay path that does not exist.
        let cmd = agy_pre_tool_command(Path::new("/nonexistent/abundio-hook.sh"));
        let out = std::process::Command::new("sh").arg("-c").arg(&cmd).output().unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), r#"{"decision":"allow"}"#);
    }

    #[test]
    fn agy_merge_aborts_on_unparseable_file() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        fs::create_dir_all(home.path().join(".gemini").join("antigravity-cli")).unwrap();
        let hooks = home.path().join(".gemini").join("config").join("hooks.json");
        fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        fs::write(&hooks, "{ not json").unwrap();
        assert!(provision_agent(home.path(), &relay, "agy", true, false).is_err());
        assert_eq!(fs::read_to_string(&hooks).unwrap(), "{ not json");
        assert_eq!(config_state(home.path(), &relay, "agy"), HookConfigState::ConfigError);
    }

    #[cfg(unix)]
    #[test]
    fn agy_merge_never_overwrites_a_file_it_cannot_read() {
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        fs::create_dir_all(home.path().join(".gemini").join("antigravity-cli")).unwrap();
        let hooks = home.path().join(".gemini").join("config").join("hooks.json");
        fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        // Not UTF-8: read_to_string fails with InvalidData, not NotFound.
        fs::write(&hooks, b"{\"lint\": \"\xff\"}").unwrap();
        assert!(provision_agent(home.path(), &relay, "agy", true, false).is_err());
        assert_eq!(fs::read(&hooks).unwrap(), b"{\"lint\": \"\xff\"}");
    }

    /// A home with Lumo's folder, or `None` where `LUMO_HOME` points the
    /// descriptor elsewhere.
    fn lumo_home() -> Option<(tempfile::TempDir, RelayPaths, PathBuf)> {
        if std::env::var_os("LUMO_HOME").is_some() {
            return None;
        }
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);
        let hooks = home.path().join(".lumo").join("hooks.json");
        fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        Some((home, relay, hooks))
    }

    fn json_file(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn lumo_gets_a_list_of_hooks_and_loses_only_abundios() {
        let Some((home, relay, hooks)) = lumo_home() else { return };
        provision_agent(home.path(), &relay, "lumo", true, false).unwrap();
        let root = json_file(&hooks);
        let list = root["hooks"].as_array().unwrap();
        assert_eq!(list.iter().map(|h| h["event"].as_str().unwrap()).collect::<Vec<_>>(), LUMO_EVENTS);
        assert_eq!(list[2]["command"], lumo_command(relay.primary(), "turn_end"));
        assert_eq!(config_state(home.path(), &relay, "lumo"), HookConfigState::Registered);
        provision_agent(home.path(), &relay, "lumo", false, false).unwrap();
        assert_eq!(json_file(&hooks), json!({}));
        assert_eq!(config_state(home.path(), &relay, "lumo"), HookConfigState::NotRegistered);
    }

    #[test]
    fn lumo_hooks_keep_the_layout_and_the_hooks_of_the_user() {
        let Some((home, relay, hooks)) = lumo_home() else { return };
        for mine in [
            json!({ "hooks": [{ "event": "turn_end", "command": "say done", "timeout_ms": 500 }], "other": 1 }),
            // Cursor's and Claude Code's layouts, with their own spelling.
            json!({ "version": 1, "hooks": { "sessionStart": [{ "command": "./a.sh", "timeout": 3 }], "afterFileEdit": [] } }),
            json!({ "hooks": { "TurnEnd": [{ "matcher": "*", "hooks": [{ "type": "command", "command": "b" }] }] } }),
        ] {
            fs::write(&hooks, mine.to_string()).unwrap();
            provision_agent(home.path(), &relay, "lumo", true, false).unwrap();
            let root = json_file(&hooks);
            assert_eq!(config_state(home.path(), &relay, "lumo"), HookConfigState::Registered, "{root}");
            let text = root.to_string();
            assert_eq!(text.matches("abundio-hook").count(), LUMO_EVENTS.len(), "{text}");
            if let Some(by_event) = root["hooks"].as_object() {
                let names: Vec<String> = by_event.keys().map(|k| snake_case(k)).collect();
                for event in LUMO_EVENTS {
                    assert_eq!(names.iter().filter(|n| n == event).count(), 1, "{event} in {text}");
                }
            }
            // Again: no second set, and nothing written.
            let before = fs::metadata(&hooks).unwrap().modified().unwrap();
            provision_agent(home.path(), &relay, "lumo", true, false).unwrap();
            assert_eq!(fs::metadata(&hooks).unwrap().modified().unwrap(), before);
            provision_agent(home.path(), &relay, "lumo", false, false).unwrap();
            assert_eq!(json_file(&hooks), mine);
        }
    }

    #[test]
    fn a_lumo_hook_added_after_abundios_changes_nothing() {
        let Some((home, relay, hooks)) = lumo_home() else { return };
        for mine in [json!({ "hooks": [] }), json!({ "hooks": { "turnEnd": [] } })] {
            fs::write(&hooks, mine.to_string()).unwrap();
            provision_agent(home.path(), &relay, "lumo", true, false).unwrap();
            let mut root = json_file(&hooks);
            match &mut root["hooks"] {
                Value::Array(list) => list.push(json!({ "event": "turn_end", "command": "say done" })),
                by_event => by_event["turnEnd"].as_array_mut().unwrap().push(json!({ "command": "say done" })),
            }
            fs::write(&hooks, root.to_string()).unwrap();
            assert_eq!(config_state(home.path(), &relay, "lumo"), HookConfigState::Registered, "{root}");
            provision_agent(home.path(), &relay, "lumo", true, false).unwrap();
            assert_eq!(fs::read_to_string(&hooks).unwrap(), root.to_string(), "not written again");
            // Twice the same hook is not what Abundio writes.
            if let Value::Array(list) = &mut root["hooks"] {
                list.push(list[0].clone());
                fs::write(&hooks, root.to_string()).unwrap();
                assert_eq!(config_state(home.path(), &relay, "lumo"), HookConfigState::NotRegistered);
            }
        }
    }

    #[test]
    fn an_old_lumo_hook_is_written_again_and_one_moved_into_a_group_is_found() {
        let Some((home, relay, hooks)) = lumo_home() else { return };
        let marker = relay.primary().to_string_lossy().into_owned();
        let old = json!({ "hooks": { "Stop": [], "turnEnd": [{ "hooks": [{ "command": format!("sh \"{marker}\" old lumo") }, { "command": "mine" }] }] } });
        fs::write(&hooks, old.to_string()).unwrap();
        assert_eq!(config_state(home.path(), &relay, "lumo"), HookConfigState::NotRegistered);
        provision_agent(home.path(), &relay, "lumo", true, false).unwrap();
        let root = json_file(&hooks);
        assert_eq!(root["hooks"]["turnEnd"][0], json!({ "hooks": [{ "command": "mine" }] }));
        assert_eq!(root["hooks"]["turnEnd"][1]["command"], lumo_command(relay.primary(), "turn_end"));
    }

    #[test]
    fn a_lumo_hooks_file_abundio_cannot_read_is_left_alone() {
        let Some((home, relay, hooks)) = lumo_home() else { return };
        for bad in ["{ not json", "[]", r#"{"hooks":"x"}"#, r#"{"hooks":{"turn_end":{}}}"#] {
            fs::write(&hooks, bad).unwrap();
            for enabled in [true, false] {
                assert!(provision_agent(home.path(), &relay, "lumo", enabled, false).is_err(), "{bad}");
            }
            assert_eq!(fs::read_to_string(&hooks).unwrap(), bad);
            assert_eq!(config_state(home.path(), &relay, "lumo"), HookConfigState::ConfigError, "{bad}");
        }
        fs::write(&hooks, b"{\"hooks\": \"\xff\"}").unwrap();
        assert!(provision_agent(home.path(), &relay, "lumo", true, false).is_err());
    }

    #[test]
    fn lumo_without_its_folder_gets_nothing() {
        if std::env::var_os("LUMO_HOME").is_some() {
            return;
        }
        let home = tempfile::tempdir().unwrap();
        provision_agent(home.path(), &test_relay(&home), "lumo", true, false).unwrap();
        assert!(!home.path().join(".lumo").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_lumo_hook_with_no_relay_never_blocks_a_prompt() {
        for shell in ["sh", "bash", "dash"] {
            let cmd = lumo_command(Path::new("/nonexistent/abundio-hook.sh"), "user_prompt");
            let Ok(out) = std::process::Command::new(shell).arg("-c").arg(&cmd).output() else { continue };
            assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(), "{shell}");
        }
    }

    /// A conversation that talks about session ids: in a text, and as an
    /// argument of a tool call.
    const LUMO_SESSION_ENDS: [&str; 3] = [
        r#"{"event":"session_end","messages":[{"content":"say \"session_id\":\"wrong\""},{"args":{"session_id":"wrong"}}],"session_id":"right-1","session_path":"/x"}"#,
        r#"{"event":"session_end","session_id":"right-1","messages":[{"args":{"session_id":"wrong"}}]}"#,
        r#"{"event":"session_end","messages":["été"],"session_id":"right-1"}"#,
    ];

    #[cfg(unix)]
    #[test]
    fn the_relay_sends_only_the_session_id_of_a_lumo_hook() {
        let run = RelayRun::new();
        for (i, payload) in LUMO_SESSION_ENDS.iter().enumerate() {
            run.hook(&["session_end", "lumo", "session"], payload);
            let sent = run.sent(i + 1);
            assert_eq!(sent[i * 2 + 1], r#"{"session_id":"right-1"}"#, "{payload}");
            assert!(sent[i * 2].contains("event=session_end&agent=lumo&"));
        }
        // One it cannot read sends no id, and nothing of the payload.
        run.hook(&["turn_end", "lumo", "session"], r#"{"session_id":"$(touch evil)","last_message":"x"}"#);
        assert_eq!(run.sent(4)[7], r#"{"session_id":""}"#);
    }

    #[cfg(windows)]
    #[test]
    fn the_powershell_relay_sends_only_the_session_id_of_a_lumo_hook() {
        let dir = tempfile::tempdir().unwrap();
        let relay = dir.path().join("abundio-hook.ps1");
        fs::write(&relay, RELAY_PS1).unwrap();
        for payload in LUMO_SESSION_ENDS {
            let args = ["-File", relay.to_str().unwrap(), "session_end", "lumo", "session"];
            let (url, _, body) = run_powershell_hook(&args, payload).unwrap();
            assert_eq!(url, "/hook?event=session_end&agent=lumo&pty=p1");
            assert_eq!(body.trim_end(), r#"{"session_id":"right-1"}"#);
        }
    }

    #[test]
    fn vibe_dir_gating_and_config_state() {
        if std::env::var_os("VIBE_HOME").is_some() {
            return; // the descriptor would point outside the temp home
        }
        let home = tempfile::tempdir().unwrap();
        let relay = test_relay(&home);

        // No-litter: absent ~/.vibe with create_dir=false is left alone.
        provision_agent(home.path(), &relay, "vibe", true, false).unwrap();
        assert!(!home.path().join(".vibe").exists());

        // Launch path creates hooks.toml next to (never inside) config.toml.
        provision_agent(home.path(), &relay, "vibe", true, true).unwrap();
        let path = home.path().join(".vibe").join("hooks.toml");
        assert!(path.exists());
        assert!(!home.path().join(".vibe").join("config.toml").exists());
        assert_eq!(
            config_state(home.path(), &relay, "vibe"),
            HookConfigState::Registered
        );

        provision_agent(home.path(), &relay, "vibe", false, false).unwrap();
        assert!(!is_provisioned(home.path(), &relay, "vibe"));
        assert!(!fs::read_to_string(&path).unwrap().contains("abundio-hook"));
    }
}
