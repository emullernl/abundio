//! An Agent's hook, applied where the PTY runs (docs/plans/remote-hosts.md
//! phase 6d): routed (`hook_route.rs`), then each step applied to the status
//! store. The Host keeps the status with no Window.
//!
//! What only a Window keeps (which Agent a pane runs, for its icon and the
//! Turn tracker; the Agent and its session id in the layout; a Session end
//! for Turn telemetry) is in the [`HookNotice`], sent to the owning Window
//! before the status updates, as it came before the status change there.

use serde::Serialize;
use serde_json::Value;

use crate::hook_route::{self, HookStep, HookTransition, RouteState};
use crate::status_machine::{Mode, StatusConfig, StatusEvent};
use crate::status_store::{StatusStore, StatusUpdate};

/// What the Window does besides the status (`agent-hook-applied`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookNotice {
    pub pty_id: String,
    pub agent: String,
    /// The hook proves an Agent runs in the pane: record which, and stamp it
    /// (with `session_id`) on the pane.
    pub adopted: bool,
    /// A Session end: Turn telemetry closes the open Turn as one.
    pub session_end: bool,
    pub session_id: Option<String>,
    /// Why nothing happened, when nothing did.
    pub dropped: Option<String>,
}

/// What applying one hook did.
pub struct Applied {
    pub notice: HookNotice,
    pub updates: Vec<StatusUpdate>,
}

/// Apply one hook (`event` from `agent`, `payload` its raw JSON) at `now`.
pub fn apply(
    status: &StatusStore,
    pty_id: &str,
    agent: &str,
    event: &str,
    payload: &str,
    now: i64,
    config: &StatusConfig,
) -> Applied {
    let payload: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
    let live: Vec<String> = status
        .view(pty_id)
        .map(|v| v.active_subagents.iter().map(|s| s.id.clone()).collect())
        .unwrap_or_default();
    let has_subagent = |id: &str| live.iter().any(|l| l == id);
    // Once the Agent announces its own state (ADR-0090), its Title-status
    // hooks only tell which session it is in: a late `post_agent` must not
    // overwrite a newer state.
    let program_seen = status.program_status_seen(pty_id) && crate::title_status::has_title_status(agent);
    let mut route = hook_route::route(
        agent,
        event,
        &payload,
        &RouteState {
            has_subagent: &has_subagent,
            subagents_running: !live.is_empty(),
            title_status_seen: program_seen || status.title_status_seen(pty_id),
            open_code_cancelled: status.open_code_cancelled(pty_id),
        },
    );
    status.set_open_code_cancelled(pty_id, route.open_code_cancelled);
    if program_seen {
        for step in &mut route.steps {
            if matches!(step, HookStep::Transition { .. }) {
                *step = HookStep::SessionStart;
            }
        }
    }
    if agent == "vibe" {
        if let Some(why) = not_the_panes_vibe(status, pty_id, event, &payload, program_seen) {
            route.steps.clear();
            route.dropped = Some(why.to_string());
        } else if event == "session_end" {
            status.set_main_session(pty_id, None);
            if program_seen {
                // It says Idle itself when it stops; this may come late,
                // after the next session has begun to work.
                route.steps.clear();
                route.dropped = Some("program_status".to_string());
            }
        }
    }
    if agent == "lumo" {
        if let Some(why) = not_the_panes_lumo(status, pty_id, event, &payload) {
            route.steps.clear();
            route.dropped = Some(why.to_string());
        }
    }

    let adopted =
        route.steps.iter().any(|s| !matches!(s, HookStep::SessionEnd | HookStep::SubagentSeen { .. }))
            && !status.runs_inside_another(pty_id, agent);
    // Held to the end, so the screen cannot apply between these steps.
    let _gate = (!route.steps.is_empty()).then(|| status.screen_gate());
    if _gate.is_some() {
        status.forget_screen_wait(pty_id);
    }
    let unread = if agent == "lumo" { status.progress_unread(pty_id) } else { None };
    if adopted {
        // The hook proves which Agent runs here; its titles are read by it.
        if program_seen {
            status.name_agent(pty_id, agent);
        } else {
            status.set_agent(pty_id, Some(agent.to_string()));
        }
    }
    let mut updates = Vec::new();
    if let Some(said) = unread.filter(|_| adopted) {
        updates = status.progress_status_gated(pty_id, said, now, config).updates;
    }
    let mut push = |u: Option<StatusUpdate>| updates.extend(u);
    let is_agent = |s: &StatusStore| s.view(pty_id).is_some_and(|v| v.mode == Mode::Agent);
    for step in &route.steps {
        match step {
            HookStep::SessionEnd => {
                // Never adopts: landing just after the Agent exited, it must not
                // bring it back.
                if is_agent(status) {
                    status.session_ending(pty_id);
                    push(status.apply_from_host(pty_id, hook(HookTransition::Idle, now, None), config));
                }
            }
            HookStep::SessionStart => adopt(status, pty_id, config, &mut push),
            HookStep::Transition { transition, turn_start } => {
                adopt(status, pty_id, config, &mut push);
                if status.has(pty_id) {
                    push(status.apply_from_host(pty_id, hook(*transition, now, Some(*turn_start)), config));
                }
            }
            HookStep::SubagentStarted { .. }
            | HookStep::SubagentStopped { .. }
            | HookStep::SubagentsListed { .. }
            | HookStep::SubagentListMissing
            | HookStep::SubagentSeen { .. }
            | HookStep::SubagentFailed => {
                // A late sign of life must not put an exited Agent's pane back
                // into agent mode.
                if !matches!(step, HookStep::SubagentSeen { .. }) {
                    adopt(status, pty_id, config, &mut push);
                }
                if let Some(e) = step.subagent_event(now).filter(|_| status.has(pty_id)) {
                    push(status.apply_from_host(pty_id, e, config));
                }
            }
        }
    }
    if agent == "copilot" && event == "subagentStart" && status.has(pty_id) {
        if let Some(path) = crate::copilot_log::log_path(&payload) {
            status.set_subagent_log(pty_id, path);
        }
    }
    // After the steps: a Turn they started is the one this hook belongs to.
    // A hook that did nothing may still name a session at work here; one that
    // was dropped is another Agent's, inside the pane's own.
    let foreign = route.dropped.as_deref().is_some_and(|why| matches!(why, "nested_session" | "other_agent"));
    if !foreign {
        status.turns().heard(pty_id, agent, event, &payload, now);
    }
    let session_id = if adopted { hook_route::session_id(agent, event, &payload) } else { None };
    if let Some(session) = &session_id {
        status.note_agent_session(pty_id, agent, session);
    }
    // After the session is known: a new one drops what the last one listed.
    if let Some(work) = hook_route::background_work(agent, event, &payload).filter(|_| adopted) {
        status.set_background_work(pty_id, work);
    }
    // Last: entering agent mode above starts the pane's session facts afresh.
    if adopted && agent == "vibe" && event == "session_start" {
        status.set_main_session(pty_id, hook_route::session_id(agent, event, &payload));
    }
    if agent == "lumo" && route.dropped.is_none() {
        if event == "session_end" {
            status.progress_session_end(pty_id);
        } else {
            status.progress_hook(pty_id, hook_route::session_id(agent, event, &payload));
        }
        match event {
            "user_prompt" => {
                status.progress_prompt(pty_id);
                status.progress_hook_turn(pty_id, true);
            }
            "turn_end" => {
                status.progress_hook_turn(pty_id, false);
                push(status.progress_turn_end(pty_id, now, config));
            }
            _ => {}
        }
    }
    Applied {
        notice: HookNotice {
            pty_id: pty_id.to_string(),
            agent: agent.to_string(),
            adopted,
            session_end: route.steps.contains(&HookStep::SessionEnd),
            session_id,
            dropped: route.dropped,
        },
        updates,
    }
}

/// Why a Vibe hook is not from the Vibe the pane runs, if so. A Vibe started
/// by an Agent in its own pane (`vibe -p …`) fires its hooks with that pane's
/// environment.
fn not_the_panes_vibe(
    status: &StatusStore,
    pty_id: &str,
    event: &str,
    payload: &Value,
    program_seen: bool,
) -> Option<&'static str> {
    let text = |key: &str| payload.get(key).and_then(Value::as_str);
    // Inside a Vibe: another session than the pane's. Only a switch of the
    // pane's own Vibe (`/clear`, a resume, a rewind) opens one that is not a
    // `startup`.
    if let (Some(main), Some(id)) = (status.main_session(pty_id), text("session_id")) {
        let switches = event == "session_start" && text("source") != Some("startup");
        if main != id && !switches {
            return Some("nested_session");
        }
    }
    // Inside another Agent. A pane that shows a Program status does run Vibe,
    // whatever it was started as (a custom Agent that wraps it).
    let session_event = matches!(event, "session_start" | "session_end");
    let in_agent_mode = status.view(pty_id).is_some_and(|v| v.mode == Mode::Agent);
    let other = status.agent(pty_id).is_some_and(|a| a != "vibe");
    (session_event && !program_seen && in_agent_mode && other).then_some("other_agent")
}

/// Why a Lumo hook is not from the Lumo the pane runs, if so: one started by
/// an Agent in its own pane fires its hooks with that pane's environment.
fn not_the_panes_lumo(status: &StatusStore, pty_id: &str, event: &str, payload: &Value) -> Option<&'static str> {
    let in_agent_mode = status.view(pty_id).is_some_and(|v| v.mode == Mode::Agent);
    if let Some(other) = status.agent(pty_id).filter(|a| in_agent_mode && a != "lumo") {
        // A custom Agent may wrap Lumo: then the pane itself shows Lumo's
        // progress as a prompt begins. An inner `lumo -p` shows none.
        let custom = !crate::host_settings::BUILTIN_AGENT_IDS.contains(&other.as_str());
        let wraps_lumo = custom && event == "user_prompt" && status.progress_unread(pty_id).is_some();
        return (!wraps_lumo).then_some("other_agent");
    }
    let session = payload.get("session_id").and_then(Value::as_str)?;
    status
        .is_inner_session(pty_id, session, event == "session_start", event == "session_end")
        .then_some("nested_session")
}

fn hook(t: HookTransition, now: i64, starts_turn: Option<bool>) -> StatusEvent {
    StatusEvent::Hook { transition: t.status(), now, starts_turn }
}

/// `setAgentPty`'s status half: a pane with a status that is not yet in
/// agent mode enters it.
fn adopt(status: &StatusStore, pty_id: &str, config: &StatusConfig, push: &mut impl FnMut(Option<StatusUpdate>)) {
    if status.view(pty_id).is_some_and(|v| v.mode != Mode::Agent) {
        push(status.apply_from_host(pty_id, StatusEvent::AgentDetected, config));
    }
}

/// The time now, in the milliseconds the status machine counts in.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_sink::ClientId;
    use crate::status_machine::DotState;
    use crate::status_store::StatusOp;

    fn store_with(mode: Mode) -> StatusStore {
        let s = StatusStore::new();
        s.run_op(&ClientId::from("w"), StatusOp::Init { pty_id: "p".into(), mode: Some(mode) }, &StatusConfig::default());
        s
    }

    fn hook_in(s: &StatusStore, agent: &str, event: &str, payload: &str, now: i64) -> Applied {
        apply(s, "p", agent, event, payload, now, &StatusConfig::default())
    }

    #[test]
    fn a_prompt_adopts_the_agent_and_starts_its_turn() {
        let s = store_with(Mode::Shell);
        let a = hook_in(&s, "claude", "UserPromptSubmit", r#"{"session_id":"abc"}"#, 10);
        assert_eq!(
            a.notice,
            HookNotice {
                pty_id: "p".into(),
                agent: "claude".into(),
                adopted: true,
                session_end: false,
                session_id: Some("abc".into()),
                dropped: None,
            }
        );
        let v = s.view("p").unwrap();
        assert_eq!((v.mode, v.state, v.hook_driven), (Mode::Agent, DotState::Working, true));
        let causes: Vec<_> = a.updates.iter().filter_map(|u| u.change.as_ref().map(|c| c.cause.clone())).collect();
        assert_eq!(causes[0], StatusEvent::AgentDetected);
        assert!(matches!(causes.last(), Some(StatusEvent::Hook { starts_turn: Some(true), .. })));
    }

    #[test]
    fn a_session_end_never_adopts_and_idles_only_an_agent() {
        let shell = store_with(Mode::Shell);
        let a = hook_in(&shell, "claude", "SessionEnd", "{}", 10);
        assert!(!a.notice.adopted && a.notice.session_end);
        assert_eq!(shell.view("p").unwrap().mode, Mode::Shell);
        assert!(a.updates.is_empty());

        let agent = store_with(Mode::Agent);
        hook_in(&agent, "claude", "UserPromptSubmit", "{}", 10);
        let a = hook_in(&agent, "claude", "SessionEnd", "{}", 20);
        assert!(a.notice.session_end);
        // Still in agent mode: `/clear` fires it too.
        let v = agent.view("p").unwrap();
        assert_eq!((v.mode, v.state), (Mode::Agent, DotState::Idle));
    }

    #[test]
    fn subagents_hold_the_stop_until_they_finish() {
        let s = store_with(Mode::Agent);
        hook_in(&s, "claude", "UserPromptSubmit", "{}", 10);
        hook_in(&s, "claude", "SubagentStart", r#"{"agent_id":"x"}"#, 11);
        hook_in(&s, "claude", "Stop", "{}", 12);
        assert_eq!(s.view("p").unwrap().state, DotState::Working);
        hook_in(&s, "claude", "SubagentStop", r#"{"agent_id":"x"}"#, 13);
        assert_eq!(s.view("p").unwrap().state, DotState::Ready);
    }

    #[test]
    fn the_agents_own_list_releases_a_subagent_whose_stop_was_lost() {
        let s = store_with(Mode::Agent);
        let running = |ids: &[&str]| {
            let tasks: Vec<_> = ids.iter().map(|id| serde_json::json!({ "id": id, "type": "subagent" })).collect();
            serde_json::json!({ "background_tasks": tasks }).to_string()
        };
        hook_in(&s, "claude", "UserPromptSubmit", "{}", 0);
        hook_in(&s, "claude", "SubagentStart", r#"{"agent_id":"x"}"#, 1);
        hook_in(&s, "claude", "Stop", &running(&["x"]), 2);
        let held = s.view("p").unwrap();
        assert_eq!((held.state, held.active_subagents.len()), (DotState::Working, 1));
        hook_in(&s, "claude", "UserPromptSubmit", "{}", 20_000);
        let last = hook_in(&s, "claude", "Stop", &running(&[]), 30_000);
        assert_eq!(last.updates.last().unwrap().view.as_ref().unwrap().state, DotState::Ready);
    }

    #[test]
    fn what_a_turn_end_lists_is_kept_until_the_next_or_until_the_agent_ends() {
        use crate::status_store::BackgroundWork::{Nothing, Runs, Unknown};
        const SHELL: &str = r#"{"session_id":"a","background_tasks":[{"id":"x","type":"shell","status":"running"}]}"#;
        let s = store_with(Mode::Agent);
        let work = || s.background_work("p");
        assert_eq!(work(), Unknown);
        hook_in(&s, "claude", "UserPromptSubmit", r#"{"session_id":"a"}"#, 0);
        hook_in(&s, "claude", "Stop", SHELL, 1);
        // The pane is Ready all the same.
        assert_eq!((work(), s.view("p").unwrap().state), (Runs, DotState::Ready));
        hook_in(&s, "claude", "UserPromptSubmit", r#"{"session_id":"a"}"#, 2);
        // Another Agent inside the pane says nothing of the pane's own.
        hook_in(&s, "qwen", "Stop", r#"{"session_id":"q","background_tasks":[]}"#, 3);
        assert_eq!(work(), Runs);
        hook_in(&s, "claude", "Stop", r#"{"session_id":"a","background_tasks":[]}"#, 4);
        assert_eq!(work(), Nothing);
        hook_in(&s, "claude", "Stop", r#"{"session_id":"a"}"#, 5);
        assert_eq!(work(), Unknown);

        let ends: [&dyn Fn(); 4] = [
            &|| drop(hook_in(&s, "claude", "SessionEnd", r#"{"session_id":"a"}"#, 7)),
            &|| drop(hook_in(&s, "claude", "UserPromptSubmit", r#"{"session_id":"b"}"#, 7)),
            &|| drop(s.apply_from_host("p", StatusEvent::AgentExited, &StatusConfig::default())),
            &|| s.remove("p"),
        ];
        for (i, end) in ends.iter().enumerate() {
            hook_in(&s, "claude", "Stop", SHELL, 6);
            assert_eq!(work(), Runs, "{i}");
            end();
            assert_eq!(work(), Unknown, "{i}");
        }
    }

    #[test]
    fn a_late_sign_of_life_never_adopts_an_agent() {
        let s = store_with(Mode::Shell);
        let seen = hook_in(&s, "codex", "PreToolUse", r#"{"agent_id":"x"}"#, 5);
        assert!(!seen.notice.adopted && seen.updates.is_empty());
        assert_eq!(s.view("p").unwrap().mode, Mode::Shell);
    }

    #[test]
    fn a_grok_subagents_end_leaves_the_pane_and_its_session() {
        let s = store_with(Mode::Agent);
        hook_in(&s, "grok", "UserPromptSubmit", r#"{"sessionId":"main"}"#, 0);
        let end = hook_in(&s, "grok", "SessionEnd", r#"{"sessionId":"child","subagentType":"explore"}"#, 1);
        assert_eq!(end.notice.session_id, None);
        assert_eq!(s.view("p").unwrap().state, DotState::Working);
    }

    #[test]
    fn a_title_status_agents_hook_waits_for_its_title() {
        let s = store_with(Mode::Agent);
        let a = hook_in(&s, "vibe", "post_agent", "{}", 10);
        assert_eq!(a.notice.dropped.as_deref(), Some("no_title_status"));
        s.set_agent("p", Some("vibe".into()));
        s.title_changed("p", ">> Vibe", 10, &StatusConfig::default());
        let a = hook_in(&s, "vibe", "post_agent", "{}", 11);
        assert_eq!(a.notice.dropped, None);
    }

    #[test]
    fn opencode_keeps_a_cancelled_turn_idle() {
        let s = store_with(Mode::Agent);
        hook_in(&s, "opencode", "session.status", r#"{"status":{"type":"busy"}}"#, 10);
        hook_in(&s, "opencode", "session.error", r#"{"error":{"name":"MessageAbortedError"}}"#, 11);
        let a = hook_in(&s, "opencode", "session.idle", "{}", 12);
        assert_eq!(a.notice.dropped.as_deref(), Some("cancel_gate"));
        assert_eq!(s.view("p").unwrap().state, DotState::Idle);
    }

    #[test]
    fn a_pty_with_no_status_yet_is_only_noticed() {
        let s = StatusStore::new();
        let a = hook_in(&s, "claude", "UserPromptSubmit", "not json", 10);
        assert!(a.notice.adopted);
        assert!(a.updates.is_empty());
        assert!(s.view("p").is_none());
    }

    const START: &str = r#"{"session_id":"s1","source":"startup"}"#;

    #[test]
    fn a_vibe_session_start_gives_the_session_and_leaves_the_status() {
        let s = store_with(Mode::Shell);
        let a = hook_in(&s, "vibe", "session_start", START, 10);
        assert!(a.notice.adopted && a.notice.dropped.is_none());
        assert_eq!(a.notice.session_id.as_deref(), Some("s1"));
        let v = s.view("p").unwrap();
        // With tab status off there is no other status, so the output
        // heuristic must stay on.
        assert_eq!((v.mode, v.state, v.hook_driven), (Mode::Agent, DotState::Idle, false));
        // Kept although this hook itself put the pane in agent mode.
        assert_eq!(s.main_session("p").as_deref(), Some("s1"));
        let a = hook_in(&s, "vibe", "post_agent", r#"{"session_id":"s1"}"#, 11);
        assert_eq!(a.notice.dropped.as_deref(), Some("no_title_status"));
        // `/clear`: the old session ends without a word, the new one follows.
        let a = hook_in(&s, "vibe", "session_end", r#"{"session_id":"s1","reason":"clear"}"#, 12);
        assert!(!a.notice.session_end && a.updates.is_empty());
        let a = hook_in(&s, "vibe", "session_start", r#"{"session_id":"s2","source":"clear"}"#, 13);
        assert_eq!(a.notice.session_id.as_deref(), Some("s2"));
        // A rewound session names the one it came from as its parent.
        let fork = r#"{"session_id":"s3","parent_session_id":"s2","source":"fork"}"#;
        assert_eq!(hook_in(&s, "vibe", "session_start", fork, 14).notice.session_id.as_deref(), Some("s3"));
        assert!(hook_in(&s, "vibe", "session_end", r#"{"reason":"exit"}"#, 15).notice.session_end);
    }

    #[test]
    fn a_late_vibe_post_agent_never_overwrites_its_program_status() {
        use crate::program_status::ProgramStatus;
        let s = store_with(Mode::Agent);
        s.set_agent("p", Some("vibe".into()));
        let c = StatusConfig::default();
        s.program_status("p", ProgramStatus::Working, 10, &c);
        let a = hook_in(&s, "vibe", "post_agent", r#"{"session_id":"s1"}"#, 11);
        assert_eq!(s.view("p").unwrap().state, DotState::Working);
        // Vibe 3.0 has no session_start: the session id still comes from here.
        assert_eq!(a.notice.session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn a_vibe_run_inside_another_agents_pane_does_not_take_it_over() {
        let s = store_with(Mode::Shell);
        hook_in(&s, "claude", "UserPromptSubmit", "{}", 10);
        let a = hook_in(&s, "vibe", "session_start", START, 11);
        assert!(!a.notice.adopted);
        assert_eq!(a.notice.dropped.as_deref(), Some("other_agent"));
        let a = hook_in(&s, "vibe", "session_end", r#"{"reason":"exit"}"#, 12);
        assert!(!a.notice.session_end);
        assert_eq!(s.view("p").unwrap().state, DotState::Working);
        assert_eq!(s.agent("p").as_deref(), Some("claude"));
    }

    #[test]
    fn a_vibe_run_inside_vibe_leaves_the_panes_session_and_status() {
        use crate::program_status::ProgramStatus;
        let c = StatusConfig::default();
        for program in [true, false] {
            let s = store_with(Mode::Agent);
            s.set_agent("p", Some("vibe".into()));
            hook_in(&s, "vibe", "session_start", START, 10);
            if program {
                s.program_status("p", ProgramStatus::Working, 11, &c);
            } else {
                s.title_changed("p", ">> Vibe", 11, &c);
            }
            for (event, payload) in [
                ("session_start", r#"{"session_id":"in","source":"startup"}"#),
                ("post_agent", r#"{"session_id":"in"}"#),
                ("session_end", r#"{"session_id":"in","reason":"exit"}"#),
            ] {
                let a = hook_in(&s, "vibe", event, payload, 12);
                assert_eq!(a.notice.dropped.as_deref(), Some("nested_session"), "{event}");
                assert!(a.notice.session_id.is_none() && a.updates.is_empty());
            }
            assert_eq!(s.view("p").unwrap().state, DotState::Working);
            // Its own hooks still count.
            let a = hook_in(&s, "vibe", "post_agent", r#"{"session_id":"s1"}"#, 13);
            assert_eq!(a.notice.session_id.as_deref(), Some("s1"));
            let resumed = r#"{"session_id":"s9","source":"resume"}"#;
            let a = hook_in(&s, "vibe", "session_start", resumed, 14);
            assert_eq!(a.notice.session_id.as_deref(), Some("s9"));
            // After it quit, the next Vibe starts up as usual.
            hook_in(&s, "vibe", "session_end", r#"{"session_id":"s9","reason":"exit"}"#, 15);
            assert_eq!(hook_in(&s, "vibe", "session_start", START, 16).notice.session_id.as_deref(), Some("s1"));
        }
    }

    #[test]
    fn a_late_session_end_never_overwrites_a_program_status() {
        use crate::program_status::ProgramStatus;
        let s = store_with(Mode::Agent);
        s.set_agent("p", Some("vibe".into()));
        hook_in(&s, "vibe", "session_start", START, 10);
        s.program_status("p", ProgramStatus::Working, 11, &StatusConfig::default());
        let a = hook_in(&s, "vibe", "session_end", r#"{"session_id":"s1","reason":"exit"}"#, 12);
        assert!(a.updates.is_empty() && !a.notice.session_end);
        assert_eq!(s.view("p").unwrap().state, DotState::Working);
    }

    #[test]
    fn a_custom_agent_that_wraps_vibe_gets_its_session() {
        use crate::program_status::ProgramStatus;
        let s = store_with(Mode::Agent);
        s.set_agent("p", Some("my-vibe".into()));
        s.program_status("p", ProgramStatus::Idle, 10, &StatusConfig::default());
        assert_eq!(hook_in(&s, "vibe", "session_start", START, 11).notice.session_id.as_deref(), Some("s1"));
        // The Window says it too, once it took the hook.
        s.set_agent("p", Some("vibe".into()));
        assert!(s.program_status_seen("p"), "the same Vibe still says its state");
        assert_eq!(s.main_session("p").as_deref(), Some("s1"));
    }

    use crate::progress_status::Progress;

    fn lumo(s: &StatusStore, event: &str, id: &str, now: i64) -> Applied {
        hook_in(s, "lumo", event, &format!(r#"{{"session_id":"{id}"}}"#), now)
    }

    fn progress(s: &StatusStore, said: Progress, now: i64) -> DotState {
        s.progress_status("p", said, now, &StatusConfig::default());
        s.view("p").unwrap().state
    }

    #[test]
    fn a_lumo_turn_as_recorded() {
        let s = store_with(Mode::Shell);
        let a = lumo(&s, "session_start", "a", 1);
        assert!(a.notice.adopted);
        assert_eq!(a.notice.session_id.as_deref(), Some("a"));
        let v = s.view("p").unwrap();
        // Without the progress sequence the output heuristic stays on.
        assert_eq!((v.mode, v.state, v.hook_driven), (Mode::Agent, DotState::Idle, false));
        assert_eq!(progress(&s, Progress::Working, 2), DotState::Working);
        lumo(&s, "user_prompt", "a", 3);
        assert_eq!(progress(&s, Progress::Waiting, 4), DotState::Waiting);
        assert_eq!(progress(&s, Progress::Working, 5), DotState::Working);
        assert!(lumo(&s, "turn_end", "a", 6).updates.is_empty());
        assert_eq!(progress(&s, Progress::Over, 7), DotState::Ready);
        // It quits: the end is said once more.
        let end = lumo(&s, "session_end", "a", 8);
        assert!(end.notice.session_end && !end.notice.adopted);
        assert_eq!(progress(&s, Progress::Over, 9), DotState::Idle);
    }

    #[test]
    fn a_lumo_with_a_queued_message_stays_working_between_replies() {
        let s = store_with(Mode::Shell);
        lumo(&s, "session_start", "a", 1);
        progress(&s, Progress::Working, 2);
        for (event, now) in [("user_prompt", 3), ("turn_end", 4), ("user_prompt", 5), ("turn_end", 6)] {
            lumo(&s, event, "a", now);
            assert_eq!(s.view("p").unwrap().state, DotState::Working, "{event} {now}");
        }
        assert_eq!(progress(&s, Progress::Over, 7), DotState::Ready);
    }

    #[test]
    fn a_lumo_turn_end_without_a_progress_status_moves_nothing() {
        let s = store_with(Mode::Shell);
        lumo(&s, "session_start", "a", 1);
        assert!(lumo(&s, "turn_end", "a", 2).updates.is_empty());
        assert!(!s.view("p").unwrap().hook_driven);
    }

    #[test]
    fn a_lumo_run_inside_the_panes_lumo_is_ignored() {
        let s = store_with(Mode::Shell);
        lumo(&s, "session_start", "a", 1);
        progress(&s, Progress::Working, 2);
        lumo(&s, "user_prompt", "a", 3);
        for event in ["session_start", "user_prompt", "turn_end", "session_end"] {
            let a = lumo(&s, event, "inner", 4);
            assert_eq!(a.notice.dropped.as_deref(), Some("nested_session"), "{event}");
            assert!(!a.notice.adopted && !a.notice.session_end && a.updates.is_empty());
        }
        assert_eq!(s.main_session("p").as_deref(), Some("a"));
        // The pane's own Turn is cancelled: the inner `turn_end` did not finish it.
        assert!(s.progress_status("p", Progress::Over, 5, &StatusConfig::default()).grace.is_some());
    }

    #[test]
    fn a_custom_agent_that_wraps_lumo_becomes_one_at_its_first_prompt() {
        let s = store_with(Mode::Agent);
        s.set_agent("p", Some("my-lumo".into()));
        assert_eq!(lumo(&s, "session_start", "a", 1).notice.dropped.as_deref(), Some("other_agent"));
        // A prompt with no progress in the pane is an inner Lumo's.
        assert_eq!(lumo(&s, "user_prompt", "x", 2).notice.dropped.as_deref(), Some("other_agent"));
        progress(&s, Progress::Working, 3);
        let a = lumo(&s, "user_prompt", "a", 4);
        assert_eq!((a.notice.adopted, a.notice.session_id.as_deref()), (true, Some("a")));
        assert_eq!(s.view("p").unwrap().state, DotState::Working);
        assert_eq!(progress(&s, Progress::Waiting, 5), DotState::Waiting);
        lumo(&s, "turn_end", "a", 6);
        assert_eq!(progress(&s, Progress::Over, 7), DotState::Ready);
        // A built-in Agent never does, whatever it draws.
        let s = store_with(Mode::Agent);
        s.set_agent("p", Some("claude".into()));
        progress(&s, Progress::Working, 1);
        assert_eq!(lumo(&s, "user_prompt", "a", 2).notice.dropped.as_deref(), Some("other_agent"));
    }

    #[test]
    fn a_new_lumo_after_a_lost_session_end_is_the_panes_own() {
        let s = store_with(Mode::Shell);
        lumo(&s, "session_start", "a", 1);
        progress(&s, Progress::Working, 2);
        lumo(&s, "turn_end", "a", 3);
        progress(&s, Progress::Over, 4);
        let a = lumo(&s, "session_start", "b", 5);
        assert_eq!((a.notice.dropped, a.notice.session_id.as_deref()), (None, Some("b")));
        progress(&s, Progress::Working, 6);
        lumo(&s, "turn_end", "b", 7);
        assert_eq!(progress(&s, Progress::Over, 8), DotState::Ready);
    }

    #[test]
    fn without_a_progress_status_the_panes_own_hooks_tell_an_inner_lumo() {
        let s = store_with(Mode::Shell);
        lumo(&s, "session_start", "a", 1);
        // Its Turn at work: a Lumo started now is the Agent's.
        lumo(&s, "user_prompt", "a", 2);
        assert_eq!(lumo(&s, "session_start", "inner", 3).notice.dropped.as_deref(), Some("nested_session"));
        lumo(&s, "turn_end", "a", 4);
        // Its Turn over, the end of `a` lost: a new Lumo is the pane's own.
        let b = lumo(&s, "session_start", "b", 5);
        assert_eq!((b.notice.dropped, b.notice.session_id.as_deref()), (None, Some("b")));
        assert_eq!(s.main_session("p").as_deref(), Some("b"));
    }

    #[test]
    fn the_panes_own_session_end_forgets_its_inner_lumos() {
        let s = store_with(Mode::Shell);
        lumo(&s, "session_start", "a", 1);
        progress(&s, Progress::Working, 2);
        lumo(&s, "session_start", "inner", 3);
        assert!(s.is_inner_session("p", "inner", false, false));
        // The inner run's end was lost: the pane's own end forgets it.
        lumo(&s, "session_end", "a", 4);
        assert!(!s.is_inner_session("p", "inner", false, false));
    }

    #[test]
    fn a_turn_sent_on_by_the_users_own_hook_is_not_finished_when_cancelled() {
        for asks in [false, true] {
            let s = store_with(Mode::Shell);
            lumo(&s, "session_start", "a", 1);
            progress(&s, Progress::Working, 2);
            lumo(&s, "turn_end", "a", 3);
            if asks {
                progress(&s, Progress::Waiting, 4);
            } else {
                s.input("p", b"\x1b", 4);
            }
            assert!(s.progress_status("p", Progress::Over, 5, &StatusConfig::default()).grace.is_some(), "{asks}");
        }
    }

    #[test]
    fn a_forked_or_rewound_lumo_session_is_the_panes_own() {
        let s = store_with(Mode::Shell);
        lumo(&s, "session_start", "a", 1);
        let a = lumo(&s, "user_prompt", "b", 2);
        assert_eq!(a.notice.session_id.as_deref(), Some("b"));
        assert_eq!(s.main_session("p").as_deref(), Some("b"));
        assert!(lumo(&s, "session_end", "b", 3).notice.session_end);
        // The next Lumo in the same pane starts anew.
        assert!(lumo(&s, "session_start", "c", 4).notice.adopted);
    }

    #[test]
    fn a_lumo_hook_in_another_agents_pane_does_not_take_it() {
        let s = store_with(Mode::Shell);
        hook_in(&s, "claude", "UserPromptSubmit", r#"{"session_id":"c"}"#, 1);
        for event in ["session_start", "user_prompt", "turn_end", "session_end"] {
            let a = lumo(&s, event, "a", 2);
            assert_eq!(a.notice.dropped.as_deref(), Some("other_agent"), "{event}");
            assert!(a.updates.is_empty());
        }
        assert_eq!(s.agent("p").as_deref(), Some("claude"));
        assert_eq!(s.view("p").unwrap().state, DotState::Working);
    }
}
