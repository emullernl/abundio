//! Terminals the Host starts itself for Agent control (ADR-0100), with or
//! without an app connected: the pane is written into its Tab's layout and
//! its PTY started under the pane's lock (ADR-0096), and only then are the
//! Clients told. A Client that heard of the pane too early waits for that
//! lock and attaches, so nothing starts twice.

use std::path::Path;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use serde_json::Value;

use crate::agent_defs::AgentDef;
use crate::control_local::{workspace_panes, CtlError, Pane};
use crate::event_sink::{ClientId, EventsExt};
use crate::host_api::Host;
use crate::layout_ops::LayoutOp;
use crate::pty_manager::{PaneSpawn, SpawnDeps, TaskLaunch};
use crate::status_machine::Mode;

/// A new terminal's size when its caller has none to copy.
pub const DEFAULT_SIZE: (u16, u16) = (120, 40);

/// How long a started Agent has to come up.
pub const START_STALL: Duration = Duration::from_secs(30);

/// How long a call that opened a Workspace waits for its Agents to be back.
const RELAUNCH_WAIT: Duration = Duration::from_secs(10);

const POLL: Duration = Duration::from_millis(100);

pub(crate) fn err(code: &'static str, message: impl Into<String>) -> CtlError {
    CtlError { code, message: message.into() }
}

/// The connected Clients showing `profile_id`.
pub fn connected(host: &Host<'_>, profile_id: &str) -> Vec<String> {
    let mut out: Vec<String> = host
        .clients
        .profiles()
        .into_iter()
        .filter(|(c, p)| p == profile_id && host.clients.is_alive(&ClientId::from(c.as_str())))
        .map(|(c, _)| c)
        .collect();
    out.sort();
    out
}

/// Send `event` to every Client showing `profile_id`.
pub fn tell(host: &Host<'_>, profile_id: &str, event: &str, payload: &Value) {
    for client in connected(host, profile_id) {
        host.events.to_client(&ClientId(client), event, payload);
    }
}

/// Which Client a terminal started by the Host counts as: its caller's when
/// still connected, else another showing the Profile. On a Host it only
/// labels the terminal. The desktop app ends its terminals with their
/// Window, so one there needs a Window that is open.
pub fn owner_label(host: &Host<'_>, profile_id: &str, preferred: &str) -> Result<String, CtlError> {
    match host.control.pick_client(&connected(host, profile_id), preferred) {
        Some(client) => Ok(client),
        None if host.clients.ptys_outlive_clients() => Ok(preferred.to_string()),
        None => Err(err("window_gone", "no Window shows this Profile any more")),
    }
}

/// One terminal to start.
pub struct Start<'a> {
    pub workspace_id: &'a str,
    pub pane_id: &'a str,
    /// The pane's own folder; else the Workspace's.
    pub cwd: Option<&'a str>,
    pub size: (u16, u16),
    pub owner: &'a str,
    pub task: Option<TaskLaunch>,
    /// The Agent `task` starts: the pane is in agent mode from the start, as
    /// for a New task.
    pub agent_id: Option<&'a str>,
    /// Typed at the prompt once the shell is up.
    pub typed: Option<String>,
    /// The pane's PTY this start ends and takes the place of (a deliberate
    /// restart, ADR-0096).
    pub replaces: Option<&'a str>,
}

/// The main worktree's Workspace whose injected Environment Bundle one of its
/// linked worktrees falls back to (`inheritSourceWorkspaceId`).
fn inherits_from(host: &Host<'_>, workspace_id: &str, root: &str) -> Option<String> {
    let own = crate::git_libgit2::worktree_summary_bits(root);
    if own.group_key.is_none() || own.is_main_worktree {
        return None;
    }
    main_worktree(host, workspace_id, root)
}

/// The Workspace of `workspace_id`'s Profile on its repository's main
/// worktree: itself when it is that.
pub fn main_worktree(host: &Host<'_>, workspace_id: &str, root: &str) -> Option<String> {
    let own = crate::git_libgit2::worktree_summary_bits(root);
    let key = own.group_key?;
    if own.is_main_worktree {
        return Some(workspace_id.to_string());
    }
    let profile = host.workspaces.profile_of(workspace_id).ok()??;
    host.workspaces
        .list_work(&profile)
        .ok()?
        .into_iter()
        .find(|w| {
            let bits = crate::git_libgit2::worktree_summary_bits(&w.workspace.root_folder);
            bits.is_main_worktree && bits.group_key.as_deref() == Some(key.as_str())
        })
        .map(|w| w.workspace.id)
}

/// Start `s`'s terminal, having first run `place`, which writes the pane into
/// its layout, both under the pane's lock. When the pane already runs one,
/// that one is kept and its id comes back, `place` not run.
pub fn start(host: &Host<'_>, s: Start<'_>, place: impl FnOnce() -> Result<(), CtlError>) -> Result<String, CtlError> {
    let root = host.workspaces.root_folder(s.workspace_id)?.ok_or_else(|| err("not_found", "that Workspace is gone"))?;
    let is_dir = |p: &str| Path::new(p).is_dir();
    let cwd = crate::pty_manager::resolve_spawn_cwd(s.cwd.unwrap_or(&root), Some(&root), is_dir)
        .map_err(|_| err("folder_missing", format!("the Workspace's folder is missing ({root})")))?;
    let shell = crate::host_settings::get(host.workspaces).ok().flatten().and_then(|h| h.shell_path);
    let container = host.containers.exec_target(s.workspace_id).map_err(|e| err("container", e.to_string()))?;
    let name = host.workspaces.workspace_name(s.workspace_id)?.unwrap_or_default();
    let inherit = inherits_from(host, s.workspace_id, &root);
    // Known up front, so its status is there before its first output is.
    let pty_id = uuid::Uuid::new_v4().to_string();
    let mut failed: Option<CtlError> = None;
    let outcome = host.ptys.spawn_once(Some(s.pane_id), s.replaces, || {
        if let Err(e) = place() {
            let why = crate::error::AbundioError::InvalidOperation(e.message.clone());
            failed = Some(e);
            return Err(why);
        }
        host.status.init(&pty_id, s.agent_id.map(|_| Mode::Agent));
        if let Some(agent) = s.agent_id {
            host.status.set_agent(&pty_id, Some(agent.to_string()));
        }
        let started = host.ptys.spawn(
            SpawnDeps {
                events: host.events.clone(),
                hook_env: host.hook_env.clone(),
                env_store: host.env,
                container,
            },
            s.owner,
            &cwd,
            None,
            shell.as_deref(),
            s.size.0,
            s.size.1,
            Some(s.pane_id),
            Some(&pty_id),
            Some(&name),
            Some(s.owner),
            Some(s.workspace_id),
            inherit.as_deref(),
            s.task.as_ref(),
        );
        match started {
            Ok(id) => {
                host.ptys.sizes.applied(&id, s.size);
                Ok(id)
            }
            Err(e) => {
                host.status.remove(&pty_id);
                Err(e)
            }
        }
    });
    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => return Err(failed.unwrap_or_else(|| e.into())),
    };
    if let (PaneSpawn::Spawned(id), Some(line)) = (&outcome, &s.typed) {
        host.ptys.type_when_ready(id, line);
    }
    let pty_id = outcome.pty_id().to_string();
    if s.agent_id.is_some() {
        host.status.started(&pty_id);
    }
    // The Window closed meanwhile, and its terminals with it.
    if !host.clients.ptys_outlive_clients() && !host.clients.is_alive(&ClientId::from(s.owner)) {
        let _ = host.ptys.kill(&pty_id);
        return Err(err("window_gone", "the Window closed while the terminal started"));
    }
    Ok(pty_id)
}

/// Edit a Tab's layout and say nothing yet: the pane's terminal is not there.
pub fn edit_quietly(host: &Host<'_>, tab_id: &str, ops: &dyn Fn(&Value) -> Vec<LayoutOp>) -> Result<bool, CtlError> {
    let applied = host.layouts.edit(host.workspaces, tab_id, ops, &|id| host.ptys.is_live(id))?;
    if !applied.state.applied {
        return Err(err("not_found", "that pane closed meanwhile"));
    }
    Ok(applied.changed)
}

/// Write the running PTY into the pane's layout and tell every Client.
pub fn publish_pty(host: &Host<'_>, tab_id: &str, pane_id: &str, pty_id: &str) -> Result<(), CtlError> {
    let mut set = serde_json::Map::new();
    set.insert("ptyId".into(), Value::String(pty_id.to_string()));
    let op = LayoutOp::Patch { id: pane_id.to_string(), set, unset: vec![] };
    let state = crate::control_host::apply_from_rust(host, tab_id, &[op])?;
    if !state.applied {
        // Closed while it started: nothing shows its terminal, so it ends.
        host.status.remove(pty_id);
        let _ = host.ptys.kill(pty_id);
        return Err(err("not_found", "the new pane closed again"));
    }
    Ok(())
}

/// Wait until `ready` answers. Ends early when the call is interrupted.
pub fn wait_until<T>(
    limit: Duration,
    cancel: &Receiver<Value>,
    mut ready: impl FnMut() -> Result<Option<T>, CtlError>,
) -> Result<Option<T>, CtlError> {
    let started = Instant::now();
    loop {
        if let Some(v) = ready()? {
            return Ok(Some(v));
        }
        let Some(left) = limit.checked_sub(started.elapsed()).filter(|l| !l.is_zero()) else {
            return Ok(None);
        };
        match cancel.recv_timeout(left.min(POLL)) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return Err(err("cancelled", "the call was interrupted")),
        }
    }
}

/// Wait for the Agent in `pty_id` to run.
pub fn await_agent(host: &Host<'_>, pty_id: &str, cancel: &Receiver<Value>) -> Result<(), CtlError> {
    let up = wait_until(START_STALL, cancel, || {
        Ok((host.status.view(pty_id).is_some_and(|v| v.mode == Mode::Agent)).then_some(()))
    })?;
    up.ok_or_else(|| {
        err(
            "stalled",
            "the pane opened, but its Agent did not start within 30 seconds; read the pane to see why",
        )
    })
}

/// A Container workspace's container, started and ready; nothing to do for
/// any other Workspace. One that runs already is prepared too: that is what
/// counts this Workspace as open in a Shared container (ADR-0084), so closing
/// another member does not stop it.
pub fn await_container(
    host: &Host<'_>,
    workspace_id: &str,
    limit: Duration,
    cancel: &Receiver<Value>,
) -> Result<(), CtlError> {
    use crate::container::Phase;
    if !host.workspaces.container_enabled(workspace_id)? {
        return Ok(());
    }
    let info = host.containers.prepare(workspace_id).map_err(|e| err("container", e.to_string()))?;
    if host.containers.exec_target(workspace_id).is_ok() {
        return Ok(());
    }
    if info.needs_restart {
        return Err(err(
            "container",
            "its shared container does not see this folder yet; ask the user to restart that container",
        ));
    }
    let ready = wait_until(limit, cancel, || {
        let info = host.containers.info(workspace_id);
        match info.phase {
            Phase::Ready => host
                .containers
                .exec_target(workspace_id)
                .map(|_| Some(()))
                .map_err(|e| err("container", e.to_string())),
            Phase::Preparing | Phase::Stopped => Ok(None),
            _ => Err(err(
                "container",
                format!("its container did not start: {}", info.message.unwrap_or_else(|| "the build failed".into())),
            )),
        }
    })?;
    ready.ok_or_else(|| err("container", "its container is still being prepared; try again in a moment"))
}

/// Whether the shell new panes start can launch an Agent (ADR-0042).
pub fn check_shell(host: &Host<'_>) -> Result<(), CtlError> {
    let shell = crate::host_settings::get(host.workspaces)
        .ok()
        .flatten()
        .and_then(|s| s.shell_path)
        .unwrap_or_else(crate::shell_env::default_shell);
    let base = shell.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    if shell.is_empty() || base.contains("zsh") || base.contains("bash") {
        return Ok(());
    }
    Err(err(
        "unsupported_shell",
        "agents can only be started in zsh or bash panes; change the shell in Settings",
    ))
}

/// The Agent `kind` and the argv that starts it.
pub fn agent_argv(
    host: &Host<'_>,
    kind: &str,
    prompt: Option<&str>,
    extra: &[String],
) -> Result<(AgentDef, Vec<String>), CtlError> {
    let settings = crate::host_settings::get(host.workspaces).map_err(CtlError::from)?;
    let agents = crate::agent_defs::of_host(settings.as_ref());
    let Some(agent) = agents.iter().find(|a| a.id == kind && a.enabled) else {
        let on: Vec<&str> = agents.iter().filter(|a| a.enabled).map(|a| a.id.as_str()).collect();
        let known = if on.is_empty() { "(none)".to_string() } else { on.join(", ") };
        return Err(err("not_found", format!("no Agent \"{kind}\" is switched on; use one of: {known}")));
    };
    let argv = agent.start_argv(prompt, extra).ok_or_else(|| {
        err(
            "unsupported",
            format!(
                "{} cannot be started with a prompt; start it without --prompt, then use `abundio agent prompt`",
                agent.name
            ),
        )
    })?;
    Ok((agent.clone(), argv))
}

/// Register the Agent's hooks before it starts, for at most two seconds.
pub fn ensure_hooks(host: &Host<'_>, agent_id: &str) {
    let on = crate::host_settings::get(host.workspaces).ok().flatten().is_none_or(|s| s.agent_hooks_enabled);
    if !on || !crate::host_settings::BUILTIN_AGENT_IDS.contains(&agent_id) {
        return;
    }
    let (tx, rx) = crossbeam_channel::bounded(1);
    let id = agent_id.to_string();
    std::thread::spawn(move || {
        if let Err(e) = crate::agent_hooks::ensure_agent_hooks(&id, true) {
            log::warn!("[control] cannot register {id}'s hooks: {e}");
        }
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(Duration::from_secs(2));
}

/// Open a Workspace that is Opened nowhere, in the background (ADR-0055):
/// the Agents its panes remember are relaunched in every Tab, and every
/// connected Client opens it too (none is fine). Plain shells wait until
/// they are shown.
pub fn open_workspace(
    host: &Host<'_>,
    profile_id: &str,
    workspace_id: &str,
    owner: &str,
    size: (u16, u16),
    cancel: &Receiver<Value>,
) -> Result<(), CtlError> {
    await_container(host, workspace_id, START_STALL, cancel)?;
    let relaunched = relaunch_agents(host, workspace_id, owner, size);
    announce_open(host, profile_id, workspace_id)?;
    // The call that opened it may be for one of them: give their lines time
    // to be typed and run. One that is slower is no reason to fail the call.
    if check_shell(host).is_ok() {
        let up = |pty: &String| host.status.view(pty).is_none_or(|v| v.mode == Mode::Agent);
        wait_until(RELAUNCH_WAIT, cancel, || Ok(relaunched.iter().all(up).then_some(())))?;
    }
    Ok(())
}

/// A Workspace is Opened: it goes on its Profile's restore list, and every
/// connected Client opens it in the background and counts as having it open.
pub fn announce_open(host: &Host<'_>, profile_id: &str, workspace_id: &str) -> Result<(), CtlError> {
    host.workspaces.set_restore_opened(workspace_id, true)?;
    for client in connected(host, profile_id) {
        host.holders.hold(&host.clients.holder_key(&ClientId::from(client.as_str())), workspace_id);
    }
    tell(
        host,
        profile_id,
        "workspaces-changed",
        &serde_json::json!({ "profileId": profile_id, "opened": [workspace_id] }),
    );
    Ok(())
}

/// Relaunch each remembered **Watched** Agent whose pane runs nothing. Their
/// PTYs.
fn relaunch_agents(host: &Host<'_>, workspace_id: &str, owner: &str, size: (u16, u16)) -> Vec<String> {
    let mut started = Vec::new();
    let settings = crate::host_settings::get(host.workspaces).ok().flatten();
    let resume = settings.as_ref().is_none_or(|s| s.resumes_sessions());
    let agents = crate::agent_defs::of_host(settings.as_ref());
    for pane in workspace_panes(&host.workspaces.list_tabs(workspace_id).unwrap_or_default()) {
        if pane.pty_id().is_some_and(|p| host.ptys.is_live(p)) {
            continue;
        }
        // One the server is bringing back after a restart is its to start.
        let waited = host.bring_back.map(|b| b.wait_for(pane.id()));
        if waited.is_some_and(|w| w != crate::bring_back::Waited::NotPlanned) {
            started.extend(host.ptys.pty_of_pane(pane.id()));
            continue;
        }
        let Some(def) = pane.str("agentId").and_then(|id| agents.iter().find(|a| a.id == id && a.enabled)) else {
            continue;
        };
        let start_it = Start {
            workspace_id,
            pane_id: pane.id(),
            cwd: pane.str("cwd"),
            size,
            owner,
            task: None,
            agent_id: None,
            typed: Some(crate::control_local::one_line(&def.relaunch_line(pane.str("agentSessionId"), resume))),
            replaces: None,
        };
        let done = start(host, start_it, || Ok(()))
            .and_then(|pty| publish_pty(host, &pane.tab_id, pane.id(), &pty).map(|()| pty));
        match done {
            Ok(pty) => started.push(pty),
            Err(e) => log::warn!("[control] {}: its Agent was not relaunched: {}", pane.id(), e.message),
        }
    }
    started
}

/// The pane `id` of a Workspace as it is now.
pub fn find_pane(host: &Host<'_>, workspace_id: &str, id: &str) -> Option<Pane> {
    workspace_panes(&host.workspaces.list_tabs(workspace_id).ok()?).into_iter().find(|p| p.id() == id)
}
