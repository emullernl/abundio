//! Saves which **Agent** each pane runs, and its latest **Agent session id**,
//! to the pane's layout as they change, with or without a Window (ADR-0063,
//! ABUNDIO-63). A connected Window makes the same edits itself; the same edit
//! twice changes nothing.
//!
//! One thread takes the status store's changes in order, so nothing is
//! written on a PTY's reader thread or under a lock of the status store.
//!
//! An Agent's exit is saved only a while after it, and only while the PTY
//! still runs, no Agent has started in it since and the backend is not
//! stopping. A server that stops, or a machine that reboots, ends the Agents
//! too, and their shells may report it: forgotten then, they would not come
//! back.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;
use serde_json::{Map, Value};

use crate::agent_names::ORCHESTRATOR_HANDLE;
use crate::control_protocol::handle_key;
use crate::error::AbundioError;
use crate::host_api::Host;
use crate::layout_ops::{self, LayoutOp};
use crate::status_store::{PaneAgent, PaneAgentChange, StatusStore};

/// How long after an Agent's exit its pane forgets it.
pub const FORGET_DELAY: Duration = Duration::from_secs(2);

/// Runs a closure on the backend's `Host`.
pub type WithHost = Box<dyn Fn(&mut dyn FnMut(&Host<'_>)) + Send>;

/// An exit not saved yet.
struct Exit {
    /// When to save it. `None`: another Agent has started since, and is about
    /// to be named.
    due: Option<Instant>,
    /// The Agent that exited was known, so the session its pane has is its.
    identified: bool,
}

/// Start saving, for the life of the backend. `stopping` is set as soon as it
/// begins to stop: from then on nothing is forgotten.
pub fn start(status: Arc<StatusStore>, forget_after: Duration, stopping: Arc<AtomicBool>, with_host: WithHost) {
    let (tx, changes) = crossbeam_channel::unbounded();
    status.on_pane_agent_change(tx);
    std::thread::spawn(move || {
        let mut exits: HashMap<String, Exit> = HashMap::new();
        loop {
            let next = match exits.values().filter_map(|e| e.due).min() {
                Some(due) => changes.recv_deadline(due),
                None => changes.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(change) => take(&change, &mut exits, forget_after, &stopping, &with_host),
                Err(RecvTimeoutError::Timeout) => forget_due(&status, &mut exits, &stopping, &with_host),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

fn take(
    change: &PaneAgentChange,
    exits: &mut HashMap<String, Exit>,
    forget_after: Duration,
    stopping: &AtomicBool,
    with_host: &WithHost,
) {
    match &change.after {
        PaneAgent::Unknown => {}
        PaneAgent::Exited => {
            let identified = matches!(change.before, PaneAgent::Running { agent_id: Some(_), .. })
                || exits.get(&change.pty_id).is_some_and(|e| e.identified);
            exits.insert(change.pty_id.clone(), Exit { due: Some(Instant::now() + forget_after), identified });
        }
        // Which one is not known yet: the pane keeps the one it has saved.
        PaneAgent::Running { agent_id: None, .. } => {
            if let Some(exit) = exits.get_mut(&change.pty_id) {
                exit.due = None;
            }
        }
        PaneAgent::Running { agent_id: Some(agent), session_id } => {
            // Started again before its exit was saved: a new conversation.
            // Not after the end of an Agent never named: a relaunch typed with
            // a resume id can hear its shell's own first `command_end`, and
            // the id saved then is the one being resumed.
            let restarted = exits.remove(&change.pty_id).is_some_and(|e| e.identified);
            let fresh = restarted && !stopping.load(Ordering::SeqCst);
            edit_pane(with_host, &change.pty_id, &|node| {
                remember(node, agent, session_id.as_deref(), fresh)
            });
        }
    }
}

fn forget_due(
    status: &StatusStore,
    exits: &mut HashMap<String, Exit>,
    stopping: &AtomicBool,
    with_host: &WithHost,
) {
    let now = Instant::now();
    let due: Vec<String> = exits.iter().filter(|(_, e)| e.due.is_some_and(|due| due <= now)).map(|(pty, _)| pty.clone()).collect();
    for pty in due {
        if matches!(status.pane_agent(&pty), PaneAgent::Running { .. }) {
            // Started just now: its change is on the way.
            if let Some(exit) = exits.get_mut(&pty) {
                exit.due = None;
            }
            continue;
        }
        exits.remove(&pty);
        // Read as late as can be: under the layout's lock, just before the edit.
        edit_pane(with_host, &pty, &|node| {
            let gone = status.pane_agent(&pty) == PaneAgent::Exited && !stopping.load(Ordering::SeqCst);
            gone.then(|| forget(node)).flatten()
        });
    }
}

/// Edit the pane `pty_id` was started for, if that PTY still runs and is
/// still the pane's own.
fn edit_pane(with_host: &WithHost, pty_id: &str, edit: &dyn Fn(&Value) -> Option<LayoutOp>) {
    with_host(&mut |host| {
        let saved = host.ptys.with_current_pane(pty_id, |workspace, pane| {
            let holds = |json: &str| {
                serde_json::from_str::<Value>(json).is_ok_and(|l| layout_ops::terminal(&l, pane).is_some())
            };
            let mut applied = None;
            // The Tab is found before its layout is locked: a pane moved to
            // another Tab in between is looked for once more.
            for _ in 0..2 {
                let tabs = host.workspaces.list_tabs(workspace)?;
                let Some(tab) = tabs.iter().find(|t| holds(&t.layout_json)) else { continue };
                let found = Cell::new(false);
                let ops = |layout: &Value| {
                    let node = layout_ops::terminal(layout, pane);
                    found.set(node.is_some());
                    node.and_then(edit).into_iter().collect()
                };
                applied = Some(host.layouts.edit(host.workspaces, &tab.id, &ops, &|id| host.ptys.is_live(id))?);
                if found.get() {
                    break;
                }
            }
            Ok::<_, AbundioError>(applied)
        });
        // Sent once the pane's lock is free again.
        match saved {
            Some(Ok(Some(applied))) => crate::control_host::send_layout_changed(host, &applied),
            Some(Err(e)) => log::warn!("[agent] cannot save which Agent {pty_id} runs: {e}"),
            _ => {}
        }
    });
}

fn text<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node.get(key).and_then(Value::as_str)
}

/// The edit that makes the terminal `node` remember `agent` and its
/// `session`: the rules of `setAgentId` and `setAgentSessionId`
/// (`paneTree.ts`). `fresh`: its earlier session ended.
fn remember(node: &Value, agent: &str, session: Option<&str>, fresh: bool) -> Option<LayoutOp> {
    let before = text(node, "agentId");
    let mut set = Map::new();
    let mut unset = Vec::new();
    if before != Some(agent) {
        set.insert("agentId".into(), agent.into());
        // A pane with no Agent yet keeps its handle: `agent start` names it
        // before its Agent is known.
        if before.is_some() {
            unset.push("agentHandle");
        }
    }
    match session {
        Some(s) if text(node, "agentSessionId") != Some(s) => {
            set.insert("agentSessionId".into(), s.into());
        }
        None if fresh || before != Some(agent) => unset.push("agentSessionId"),
        _ => {}
    }
    patch(node, set, &unset)
}

/// The edit that makes the terminal `node` forget its Agent.
fn forget(node: &Value) -> Option<LayoutOp> {
    // A handle alone is a name given to a pane whose Agent is still to come.
    text(node, "agentId")?;
    // The Orchestrator's pane is found by its handle, and picking its Agent
    // again resumes its session: a Window that hears of the exit keeps the
    // session itself (`orchestratorSession.ts`), so it is left to one.
    if text(node, "agentHandle").is_some_and(|h| handle_key(h) == handle_key(ORCHESTRATOR_HANDLE)) {
        return None;
    }
    patch(node, Map::new(), &["agentId", "agentSessionId", "agentHandle"])
}

fn patch(node: &Value, set: Map<String, Value>, unset: &[&str]) -> Option<LayoutOp> {
    let unset: Vec<String> = unset.iter().filter(|k| node.get(**k).is_some()).map(|k| k.to_string()).collect();
    if set.is_empty() && unset.is_empty() {
        return None;
    }
    Some(LayoutOp::Patch { id: text(node, "id")?.to_string(), set, unset })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_sink::ClientId;
    use crate::host_api::tests::{host_of, world, World, PID};
    use crate::status_machine::{Mode, StatusConfig, StatusEvent};
    use crate::status_store::StatusOp;
    use serde_json::json;

    /// Short, but far longer than a test's own steps take.
    const DELAY: Duration = Duration::from_millis(150);

    struct Setup {
        world: Arc<World>,
        status: Arc<StatusStore>,
        stopping: Arc<AtomicBool>,
        workspace: String,
        tab: String,
    }

    /// A Workspace with one split of two panes, `a` (running `pty`) and `b`.
    fn setup(a: Value, delay: Duration) -> Setup {
        let world = Arc::new(world());
        let ws = world.workspaces.create("w", "/tmp", PID).unwrap();
        let tab = ws.tabs[0].id.clone();
        let mut first = json!({ "type": "terminal", "id": "a", "ptyId": "" });
        first.as_object_mut().unwrap().extend(a.as_object().unwrap().clone());
        let layout = json!({
            "type": "split", "id": "s", "direction": "vertical", "ratio": 0.5,
            "first": first, "second": { "type": "terminal", "id": "b", "ptyId": "", "agentId": "gemini" }
        });
        world.workspaces.set_tab_layout(&tab, &layout.to_string()).unwrap();
        world.ptys.start_for_test("pty", &ws.workspace.id, "a");
        let (status, stopping) = (Arc::new(StatusStore::new()), Arc::new(AtomicBool::new(false)));
        let host = world.clone();
        start(status.clone(), delay, stopping.clone(), Box::new(move |f| f(&host_of(&host))));
        status.run_op(
            &ClientId::from("gone"),
            StatusOp::Init { pty_id: "pty".into(), mode: Some(Mode::Shell) },
            &StatusConfig::default(),
        );
        Setup { world, status, stopping, workspace: ws.workspace.id, tab }
    }

    impl Setup {
        fn hook(&self, agent: &str, event: &str, payload: Value) {
            crate::hook_apply::apply(&self.status, "pty", agent, event, &payload.to_string(), 10, &StatusConfig::default());
        }
        fn exit(&self) {
            self.status.apply_from_host("pty", StatusEvent::AgentExited, &StatusConfig::default());
            self.status.set_agent("pty", None);
        }
        fn saved(&self) -> Value {
            serde_json::from_str(&self.world.workspaces.tab_layout(&self.tab).unwrap().unwrap().0).unwrap()
        }
        fn pane(&self) -> [Option<String>; 3] {
            let saved = self.saved();
            ["agentId", "agentSessionId", "agentHandle"].map(|k| text(&saved["first"], k).map(str::to_string))
        }
        fn until(&self, want: [Option<&str>; 3]) {
            let start = Instant::now();
            while self.pane().each_ref().map(|v| v.as_deref()) != want {
                assert!(start.elapsed() < Duration::from_secs(10), "{:?}, not {want:?}", self.pane());
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        fn stays(&self, want: [Option<&str>; 3]) {
            std::thread::sleep(DELAY * 3);
            assert_eq!(self.pane().each_ref().map(|v| v.as_deref()), want);
        }
    }

    fn claude() -> Value {
        json!({ "agentId": "claude", "agentSessionId": "s1", "agentHandle": "Claude 1" })
    }

    #[test]
    fn a_new_conversation_and_another_agent_are_saved_with_no_window() {
        let s = setup(claude(), DELAY);
        s.hook("claude", "UserPromptSubmit", json!({ "session_id": "s2" }));
        s.until([Some("claude"), Some("s2"), Some("Claude 1")]);
        // Another Agent has a session and a handle of its own.
        s.hook("claude", "Stop", json!({ "session_id": "s2" }));
        s.hook("codex", "UserPromptSubmit", json!({}));
        s.until([Some("codex"), None, None]);
        assert_eq!(s.saved()["second"]["agentId"], "gemini");
        assert_eq!(s.saved()["first"]["ptyId"], "", "nothing else changes");
    }

    #[test]
    fn a_named_pane_keeps_its_handle_when_its_first_agent_starts() {
        let s = setup(json!({ "agentHandle": "Reviewer" }), DELAY);
        s.hook("claude", "UserPromptSubmit", json!({ "session_id": "s1" }));
        s.until([Some("claude"), Some("s1"), Some("Reviewer")]);
    }

    #[test]
    fn an_exit_is_forgotten_after_the_delay_and_told_to_the_windows() {
        let s = setup(claude(), DELAY);
        s.hook("claude", "UserPromptSubmit", json!({ "session_id": "s1" }));
        s.exit();
        assert_eq!(s.pane()[0].as_deref(), Some("claude"), "not at once");
        s.until([None, None, None]);
        assert!(s.world.sent("layout-changed") >= 1);
    }

    #[test]
    fn nothing_known_and_an_unnamed_agent_change_nothing() {
        let s = setup(claude(), DELAY);
        // Its launch line was typed; which Agent it is has not been seen.
        s.status.apply_from_host("pty", StatusEvent::AgentDetected, &StatusConfig::default());
        s.stays([Some("claude"), Some("s1"), Some("Claude 1")]);
        assert_eq!(s.world.sent("layout-changed"), 0);
    }

    #[test]
    fn nothing_is_forgotten_once_the_backend_stops() {
        // The stop comes after the exit was heard.
        let s = setup(claude(), DELAY);
        s.hook("claude", "UserPromptSubmit", json!({ "session_id": "s1" }));
        s.exit();
        s.stopping.store(true, Ordering::SeqCst);
        s.stays([Some("claude"), Some("s1"), Some("Claude 1")]);
        // And before it.
        s.hook("claude", "UserPromptSubmit", json!({ "session_id": "s1" }));
        s.exit();
        s.stays([Some("claude"), Some("s1"), Some("Claude 1")]);
    }

    #[test]
    fn an_exit_with_its_terminal_is_not_forgotten() {
        let s = setup(claude(), DELAY);
        s.hook("claude", "UserPromptSubmit", json!({ "session_id": "s1" }));
        s.exit();
        s.world.ptys.kill("pty").unwrap();
        s.stays([Some("claude"), Some("s1"), Some("Claude 1")]);
    }

    #[test]
    fn only_the_panes_current_terminal_writes() {
        let s = setup(claude(), DELAY);
        s.world.ptys.start_for_test("next", &s.workspace, "a");
        s.hook("codex", "UserPromptSubmit", json!({}));
        s.stays([Some("claude"), Some("s1"), Some("Claude 1")]);
    }

    #[test]
    fn the_same_agent_started_again_keeps_its_handle_and_starts_a_new_session() {
        // Never due in this test: the start comes first.
        let s = setup(claude(), Duration::from_secs(600));
        s.hook("claude", "UserPromptSubmit", json!({ "session_id": "s1" }));
        s.exit();
        s.status.apply_from_host("pty", StatusEvent::AgentDetected, &StatusConfig::default());
        s.status.set_agent("pty", Some("claude".into()));
        s.until([Some("claude"), None, Some("Claude 1")]);
    }

    #[test]
    fn a_relaunch_whose_shell_reports_an_early_end_keeps_its_session() {
        let s = setup(claude(), Duration::from_secs(600));
        // The line is typed, the prompt's own `command_end` follows, then
        // the Agent's `command_start`.
        s.status.apply_from_host("pty", StatusEvent::AgentDetected, &StatusConfig::default());
        s.exit();
        s.status.set_agent("pty", Some("claude".into()));
        s.stays([Some("claude"), Some("s1"), Some("Claude 1")]);
    }

    #[test]
    fn another_agent_run_by_the_panes_own_in_its_turn_changes_nothing() {
        let s = setup(json!({ "agentHandle": "Reviewer" }), DELAY);
        s.hook("claude", "UserPromptSubmit", json!({ "session_id": "main" }));
        s.until([Some("claude"), Some("main"), Some("Reviewer")]);
        // `codex exec` in its Bash tool.
        s.hook("codex", "UserPromptSubmit", json!({ "session_id": "inner" }));
        s.stays([Some("claude"), Some("main"), Some("Reviewer")]);
        // After its Turn, one started where the exit was not seen is new.
        s.hook("claude", "Stop", json!({ "session_id": "main" }));
        s.hook("codex", "UserPromptSubmit", json!({ "session_id": "own" }));
        s.until([Some("codex"), Some("own"), None]);
    }

    #[test]
    fn the_orchestrator_is_not_forgotten_without_a_window() {
        let node = json!({ "type": "terminal", "id": "a", "agentId": "claude", "agentSessionId": "s", "agentHandle": "Orchestrator" });
        assert_eq!(forget(&node), None);
    }

    #[test]
    fn an_agent_nested_in_the_panes_own_changes_nothing() {
        let s = setup(json!({}), DELAY);
        s.hook("lumo", "session_start", json!({ "session_id": "main" }));
        s.until([Some("lumo"), Some("main"), None]);
        // At work, so a Lumo started now is the Agent's own.
        s.hook("lumo", "user_prompt", json!({ "session_id": "main" }));
        s.hook("lumo", "session_start", json!({ "session_id": "inner" }));
        s.hook("vibe", "session_start", json!({ "session_id": "other", "source": "startup" }));
        s.stays([Some("lumo"), Some("main"), None]);
    }
}
