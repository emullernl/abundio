use super::*;
use crate::status_machine::StatusConfig;
use crate::status_store::StatusStore;
use serde_json::json;

const CLAUDE_FILE: &str = "/h/projects/w/s1.jsonl";

fn turn(since: i64, last_start: i64) -> FinishedTurn {
    FinishedTurn { since, last_start }
}

fn hook(status: &StatusStore, agent: &str, event: &str, payload: Value, now: i64) {
    crate::hook_apply::apply(status, "p", agent, event, &payload.to_string(), now, &StatusConfig::default());
}

/// A pane known to the status store, as a Window made it.
fn pane() -> StatusStore {
    let status = StatusStore::new();
    let init = crate::status_store::StatusOp::Init { pty_id: "p".into(), mode: None };
    status.run_op(&crate::event_sink::ClientId::from("w"), init, &StatusConfig::default());
    status
}

fn claude(status: &StatusStore, event: &str, session: &str, now: i64) {
    let file = format!("/h/projects/w/{session}.jsonl");
    hook(status, "claude", event, json!({"session_id": session, "transcript_path": file}), now);
}

fn asked(status: &StatusStore, agent: &str, t: FinishedTurn) -> Result<(SessionRef, i64, Option<i64>), Unknown> {
    match status.turns().question("p", agent, &t, 10_000)? {
        Ask::Read { session, since_ago, until_ago, .. } => {
            Ok((session, 10_000 - since_ago, until_ago.map(|u| 10_000 - u)))
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_turn_reaches_from_its_prompt_to_the_next_one() {
    let status = pane();
    claude(&status, "SessionStart", "s1", 500);
    claude(&status, "UserPromptSubmit", "s1", 1000);
    claude(&status, "Stop", "s1", 2000);
    let (session, since, until) = asked(&status, "claude", turn(1000, 1000)).unwrap();
    assert_eq!((session.id.as_str(), session.transcript.as_deref()), ("s1", Some(CLAUDE_FILE)));
    assert_eq!((since, until), (1000, None));
    claude(&status, "UserPromptSubmit", "s1", 3000);
    assert_eq!(asked(&status, "claude", turn(1000, 1000)).unwrap().2, Some(3000));
    // Its end was never seen: it took in the next prompt.
    let (_, since, until) = asked(&status, "claude", turn(1000, 3000)).unwrap();
    assert_eq!((since, until), (1000, None));
    assert!(asked(&status, "claude", turn(1500, 1500)).is_err(), "a start Rust did not see");
}

#[test]
fn two_sessions_in_one_turn_are_unknown() {
    let status = pane();
    claude(&status, "UserPromptSubmit", "s1", 1000);
    // `claude -p` run by the Agent itself.
    claude(&status, "PostToolUse", "s2", 1500);
    claude(&status, "Stop", "s1", 2000);
    assert!(asked(&status, "claude", turn(1000, 1000)).is_err());
    // The next Turn is not affected.
    claude(&status, "UserPromptSubmit", "s1", 3000);
    assert_eq!(asked(&status, "claude", turn(3000, 3000)).unwrap().0.id, "s1");
}

#[test]
fn another_agent_inside_the_panes_own_is_never_counted_as_it() {
    let status = pane();
    claude(&status, "UserPromptSubmit", "s1", 1000);
    hook(&status, "codex", "UserPromptSubmit", json!({"session_id": "c1"}), 1500);
    assert!(asked(&status, "claude", turn(1000, 1000)).is_ok(), "bounded by the inner one's start");
    assert!(asked(&status, "claude", turn(1000, 1500)).is_err());
    assert!(asked(&status, "claude", turn(1500, 1500)).is_err());
}

#[test]
fn a_new_session_between_two_turns_is_fine() {
    let status = pane();
    claude(&status, "UserPromptSubmit", "s1", 1000);
    claude(&status, "Stop", "s1", 2000);
    claude(&status, "SessionEnd", "s1", 2100);
    claude(&status, "SessionStart", "s2", 2200);
    assert_eq!(asked(&status, "claude", turn(1000, 1000)).unwrap().0.id, "s1");
    claude(&status, "UserPromptSubmit", "s2", 3000);
    assert_eq!(asked(&status, "claude", turn(3000, 3000)).unwrap().0.id, "s2");
}

#[test]
fn the_turns_subagents_are_remembered() {
    let status = pane();
    claude(&status, "UserPromptSubmit", "s1", 1000);
    let child = json!({"session_id": "s1", "transcript_path": CLAUDE_FILE, "agent_id": "a1"});
    hook(&status, "claude", "SubagentStart", child.clone(), 1100);
    hook(&status, "claude", "SubagentStop", child, 1200);
    // Claude Code's own side work: no start, and no file.
    hook(&status, "claude", "SubagentStop", json!({"session_id": "s1", "agent_id": "a2"}), 1300);
    claude(&status, "Stop", "s1", 2000);
    let (session, ..) = asked(&status, "claude", turn(1000, 1000)).unwrap();
    assert_eq!(session.subagents, [SubagentRef { id: "a1".into() }]);
}

#[test]
fn a_title_status_turn_belongs_to_the_session_of_the_last_hook() {
    let turns = PaneTurns::default();
    let (send, marks) = std::sync::mpsc::channel();
    turns.marker.set(send).ok().unwrap();
    turns.heard("p", "vibe", "session_start", &json!({"session_id": "v1"}), 500);
    turns.started("p", 1000, false);
    let request = marks.try_recv().unwrap();
    assert_eq!((request.at, request.session.id.as_str()), (1000, "v1"));
    let question = |t| turns.question("p", "vibe", &t, 10_000);
    turns.marked("p", 1000, Some(json!({"v1": [1, 0, 1]})));
    assert!(matches!(question(turn(1000, 1000)), Ok(Ask::Read { mark: Some(_), until_mark: None, .. })));
    // Until the next start is marked, the Turn's end is not known.
    turns.started("p", 2000, false);
    assert!(question(turn(1000, 1000)).is_err());
    turns.marked("p", 2000, Some(json!({"v1": [2, 0, 2]})));
    assert!(matches!(question(turn(1000, 1000)), Ok(Ask::Read { until_mark: Some(_), .. })));
}

#[test]
fn a_session_known_only_later_is_not_marked() {
    let turns = PaneTurns::default();
    let (send, marks) = std::sync::mpsc::channel();
    turns.marker.set(send).ok().unwrap();
    turns.started("p", 1000, false);
    turns.heard("p", "vibe", "post_agent", &json!({"session_id": "v1"}), 9000);
    assert!(marks.try_recv().is_err());
}

#[test]
fn a_closed_pane_is_forgotten_after_a_while() {
    let turns = PaneTurns::default();
    turns.started("p", 1000, true);
    turns.closed("p", 2000);
    turns.started("q", 3000, true);
    assert!(turns.panes.contains_key("p"), "its last Turn may still be read");
    turns.started("q", 2000 + CLOSED_KEPT_MS, true);
    assert!(!turns.panes.contains_key("p"));
}

#[test]
fn a_reading_counts_once_it_stops_changing() {
    let of = |n| vec![ModelTokens { model: "m".into(), input: n, cache_write: 0, cache_read: 0, output: 1 }];
    let run = |answers: Vec<Result<Option<Vec<ModelTokens>>, Unknown>>| {
        let mut answers = answers.into_iter();
        settled(&[1, 2, 3, 4], move || answers.next().unwrap(), |_| {})
    };
    assert_eq!(run(vec![Err("busy".into()), Ok(Some(of(1))), Ok(Some(of(2))), Ok(Some(of(2)))]), Ok(of(2)));
    assert!(run(vec![Ok(Some(of(1))), Ok(None), Ok(Some(of(1))), Err("busy".into())]).is_err());
    assert_eq!(run(vec![Ok(None), Ok(None), Ok(None), Ok(None)]), Err("no records".into()));
}

#[test]
fn work_after_the_turns_end_is_added_until_the_next_turn() {
    use std::cell::{Cell, RefCell};
    let of = |n| vec![ModelTokens { model: "m".into(), input: n, cache_write: 0, cache_read: 0, output: 1 }];
    let run = |answers: Vec<Result<Option<Vec<ModelTokens>>, Unknown>>, over_after: usize| {
        let (tries, saves) = (Cell::new(0), RefCell::new(Vec::new()));
        let read = || {
            tries.set(tries.get() + 1);
            answers[tries.get() - 1].clone()
        };
        let over = || tries.get() >= over_after;
        follow(of(1), read, over, |m| saves.borrow_mut().push(m[0].input), |_| {});
        (tries.get(), saves.into_inner())
    };
    let same = || Ok(Some(of(1)));
    assert_eq!(run(vec![same(), Ok(Some(of(5))), Ok(Some(of(5)))], 9), (3, vec![5]));
    assert_eq!(run(vec![Ok(Some(of(5)))], 1), (1, vec![5]));
    assert_eq!(run(vec![Err("busy".into()), Ok(None), same()], 9), (3, vec![]));
    assert_eq!(run(vec![], 0), (0, vec![]));
}

#[test]
fn a_subagents_own_file_never_replaces_its_parents() {
    let status = pane();
    let file = |id: &str| format!("/h/.codex/sessions/2026/01/05/rollout-x-{id}.jsonl");
    hook(&status, "codex", "UserPromptSubmit", json!({"session_id": "root", "transcript_path": file("root")}), 1000);
    let child = json!({"session_id": "root", "agent_id": "child", "transcript_path": file("child")});
    hook(&status, "codex", "PostToolUse", child, 1500);
    let (session, ..) = asked(&status, "codex", turn(1000, 1000)).unwrap();
    assert_eq!(session.transcript, Some(file("root")));
}

#[test]
fn a_container_that_answers_too_slowly_is_not_believed() {
    let printed = r#"{"answer":[1],"took":4000}"#;
    assert_eq!(from_container(printed, 4300, true), Ok(json!([1])));
    assert!(from_container(printed, 5500, true).is_err(), "1.5 s of it was Docker's");
    assert_eq!(from_container(printed, 5500, false), Ok(json!([1])), "a mark has no times");
    assert!(from_container("null", 10, true).is_err());
}
