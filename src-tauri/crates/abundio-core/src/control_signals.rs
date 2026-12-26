//! What Agents show the user about their own pane (ADR-0056), kept by the
//! Host (ADR-0100): the **Attention flag** (`abundio notify`) and the
//! **Progress line** (`abundio progress`). They are set with or without an
//! app connected, and every Client showing the Profile hears each change;
//! one that connects later reads them all (`agent_signals_list`). Each Client
//! decides itself whether to show a desktop notification, and reports when
//! the user has seen a flag (`agent_signal_clear`).

use serde_json::{json, Value};

use crate::control_host::HostLive;
use crate::control_local::{load_scope, workspace_panes, CtlError};
use crate::control_protocol::{Caller, Request};
use crate::control_spawn::{connected, err, tell};
use crate::control_state::{Flag, PaneSignals};
use crate::host_api::Host;
use crate::status_machine::Mode;

pub const CHANGED_EVENT: &str = "agent-signals-changed";

pub fn runs_agent(host: &Host<'_>, caller: &Caller) -> bool {
    host.status.view(&caller.pty_id).is_some_and(|v| v.mode == Mode::Agent)
}

/// Refuse a caller whose pane runs no Agent: a plain shell has no Agent to
/// speak for (ADR-0056).
pub fn require_agent(host: &Host<'_>, caller: &Caller) -> Result<(), CtlError> {
    if runs_agent(host, caller) {
        return Ok(());
    }
    Err(err("agents_only", "only an Agent can do this, and your pane is running a plain shell"))
}

/// Tell every Client of the Profile what a pane shows now.
pub fn changed(host: &Host<'_>, profile_id: &str, now: &PaneSignals) {
    tell(host, profile_id, CHANGED_EVENT, &json!(now));
}

/// `notify` and `progress`; `None` when `request` is neither.
pub fn run(host: &Host<'_>, caller: &Caller, request: &Request) -> Option<Result<Value, CtlError>> {
    match request {
        Request::Notify { message } => Some(notify(host, caller, message)),
        Request::Progress { text } => Some(progress(host, caller, text.clone())),
        _ => None,
    }
}

fn profile_of(host: &Host<'_>, caller: &Caller) -> Result<String, CtlError> {
    host.workspaces.profile_of(&caller.workspace_id)?.ok_or_else(|| err("not_found", "your Workspace is gone"))
}

fn notify(host: &Host<'_>, caller: &Caller, message: &str) -> Result<Value, CtlError> {
    let profile = profile_of(host, caller)?;
    let by = load_scope(&HostLive { host }, caller, &caller.workspace_id)?.caller_name;
    let flag = Flag {
        id: uuid::Uuid::new_v4().to_string(),
        message: message.to_string(),
        at: chrono::Utc::now().timestamp_millis(),
        by,
        restart: false,
    };
    if let Some(now) = host.control.set_flag(&caller.pane_id, &caller.workspace_id, flag) {
        changed(host, &profile, &now);
    }
    if connected(host, &profile).is_empty() {
        return Ok(json!({
            "flagged": true, "appConnected": false,
            "note": "no Abundio app is connected now; the user sees this when one connects",
        }));
    }
    Ok(json!({ "flagged": true, "appConnected": true }))
}

fn progress(host: &Host<'_>, caller: &Caller, text: Option<String>) -> Result<Value, CtlError> {
    let profile = profile_of(host, caller)?;
    if let Some(now) = host.control.set_progress(&caller.pane_id, &caller.workspace_id, text.clone()) {
        changed(host, &profile, &now);
    }
    Ok(json!({ "progress": text }))
}

/// Every flag and Progress line of the Profile's panes that still run an
/// Agent. What a pane without one had is dropped here: with no app connected
/// nobody reported that its Agent left.
pub fn list(host: &Host<'_>, profile_id: &str) -> Vec<PaneSignals> {
    let workspaces = host.workspaces.list(profile_id).unwrap_or_default();
    let mut out = host.control.list(|ws| workspaces.iter().any(|w| w.workspace.id == ws));
    out.retain(|s| {
        let there = workspaces
            .iter()
            .filter(|w| w.workspace.id == s.workspace_id)
            .flat_map(|w| workspace_panes(&w.tabs))
            .any(|p| p.id() == s.pane_id);
        // What the server says of a pane needs no Agent running in it.
        let runs = there
            && (s.flag.as_ref().is_some_and(|f| f.restart)
                || host
                    .ptys
                    .pty_of_pane(&s.pane_id)
                    .and_then(|pty| host.status.view(&pty))
                    .is_some_and(|v| v.mode == Mode::Agent));
        if !runs {
            // The other Clients still show it.
            if let Some(now) = host.control.clear_pane(&s.pane_id) {
                changed(host, profile_id, &now);
            }
        }
        runs
    });
    out
}

/// A Client says the user has seen a flag (`flag_id`), or (`None`) that the
/// pane's Agent left: every Client hears it. Nothing for a pane of another
/// Profile than the one named.
pub fn clear(host: &Host<'_>, profile_id: &str, pane_id: &str, flag_id: Option<&str>) {
    let Some(workspace) = host.control.workspace_of(pane_id) else { return };
    if host.workspaces.profile_of(&workspace).ok().flatten().is_some_and(|p| p != profile_id) {
        return;
    }
    let was_restart = host.control.has_restart_flag(pane_id);
    let now = match flag_id {
        Some(id) => host.control.clear_flag(pane_id, Some(id)),
        None => host.control.agent_left(pane_id),
    };
    if let Some(now) = now {
        if was_restart && now.flag.is_none() {
            crate::bring_back::seen(host, pane_id);
        }
        changed(host, profile_id, &now);
    }
}
