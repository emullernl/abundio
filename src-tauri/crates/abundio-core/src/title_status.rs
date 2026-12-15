//! **Title status** (ADR-0047), read where the PTY runs
//! (docs/plans/remote-hosts.md phase 6d-3): an Agent that announces its state
//! in its terminal title (Mistral Vibe) has the title read from the PTY's
//! Rust screen, so a Host keeps that status with no Window.
//!
//! The only copy of these rules (ADR-0063). The per-PTY state lives in the
//! status store (`StatusStore::title_changed`); [`listen`] connects a PTY
//! manager's titles to it and runs the grace window.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::event_sink::{Events, EventsExt};
use crate::status_machine::{StatusConfig, TitleStatus};
use crate::status_store::StatusStore;

/// How long a Turn end announced by the title waits for the turn-finished
/// hook before it is read as a cancel or failure. The hook travels over
/// loopback HTTP and the title through the PTY, so either may land first.
pub const TURN_END_GRACE_MS: u64 = 1500;

enum Match {
    Prefix,
    Suffix,
}

/// Mistral Vibe (its `textual_notification_adapter.py`): `>> <title>` while a
/// Turn runs, `? <title>` while an approval prompt or question waits, the bare
/// title otherwise. A *blurred* terminal swaps the prefix for a suffix once
/// Vibe has rung its bell: `<title> - Action Required` (waiting) or
/// `<title> - Task Complete` (Turn over, so no rule). Abundio passes focus
/// reports through, so every background Vibe pane shows the suffixes. The
/// prefixes need Vibe's `experimental_enable_tab_status` (on by default).
fn rules(agent: &str) -> Option<&'static [(Match, &'static str, TitleStatus)]> {
    match agent {
        "vibe" => Some(&[
            (Match::Prefix, ">> ", TitleStatus::Working),
            (Match::Prefix, "? ", TitleStatus::Waiting),
            (Match::Suffix, " - Action Required", TitleStatus::Waiting),
        ]),
        _ => None,
    }
}

/// Whether this Agent announces a Title status at all.
pub fn has_title_status(agent: &str) -> bool {
    rules(agent).is_some()
}

/// One title, read: its status, and whether it proves the Agent's tab status
/// is on. Only a prefix does: Vibe writes its suffixes with tab status off too,
/// so a suffix alone must not take a pane off the output heuristic. `None` when
/// the Agent has no rules.
fn read_title(agent: Option<&str>, title: &str) -> Option<(TitleStatus, bool)> {
    for (how, text, status) in rules(agent?)? {
        let hit = match how {
            Match::Prefix => title.starts_with(text),
            Match::Suffix => title.ends_with(text),
        };
        if hit {
            return Some((*status, matches!(how, Match::Prefix)));
        }
    }
    Some((TitleStatus::None, false))
}

/// What one agent session's titles have said so far: the last Title status,
/// whether a prefix proved tab status is on, and, while the grace window runs,
/// the busy status before the title went bare.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleTrack {
    pub status: Option<TitleStatus>,
    pub seen: bool,
    pub busy_before_bare: Option<TitleStatus>,
}

/// The Title status to hand the status machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dispatch {
    pub status: TitleStatus,
    pub starts_turn: bool,
}

/// What one title change asks of the pane. Any `dispatch` cancels a grace
/// window still running; `await_turn_end` starts one, because the title lost
/// its status and so the Turn ended, but not *how*: the Agent's turn-finished
/// hook means Ready, and without one it was cancelled or failed (Idle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleChange {
    pub track: TitleTrack,
    pub dispatch: Option<Dispatch>,
    pub await_turn_end: bool,
}

fn busy(s: Option<TitleStatus>) -> bool {
    matches!(s, Some(TitleStatus::Working | TitleStatus::Waiting))
}

/// A title in an agent-mode pane running `agent`.
pub fn change(track: TitleTrack, agent: Option<&str>, title: &str) -> TitleChange {
    let unchanged = TitleChange { track, dispatch: None, await_turn_end: false };
    let Some((next, live)) = read_title(agent, title) else { return unchanged };
    let seen = track.seen || live;
    if !seen {
        return unchanged;
    }
    let prev = track.status;
    let (dispatch, await_turn_end) = if prev == Some(next) {
        (None, false)
    } else if next == TitleStatus::None {
        // A first plain title (the Agent's startup title) ends nothing.
        let was_busy = busy(prev);
        (was_busy.then_some(Dispatch { status: next, starts_turn: false }), was_busy)
    } else {
        // A Turn boundary (ADR-0027): Working reached from anything but
        // Waiting, also when a bare title came between (`? t`, `t`, `>> t`).
        let starts_turn = next == TitleStatus::Working
            && prev != Some(TitleStatus::Waiting)
            && track.busy_before_bare != Some(TitleStatus::Waiting);
        (Some(Dispatch { status: next, starts_turn }), false)
    };
    match dispatch {
        None => TitleChange {
            track: TitleTrack { seen, status: Some(next), ..track },
            dispatch: None,
            await_turn_end: false,
        },
        Some(d) => TitleChange {
            track: TitleTrack {
                seen,
                status: Some(next),
                busy_before_bare: if await_turn_end { prev } else { None },
            },
            dispatch: Some(d),
            await_turn_end,
        },
    }
}

/// The grace window ran out with no new Title status.
pub fn grace_ended(track: TitleTrack) -> TitleTrack {
    TitleTrack { busy_before_bare: None, ..track }
}

/// Read every PTY's titles into `status`, telling each PTY's owning Window
/// (if any) what changed, and run the grace window after a Turn end.
pub fn listen(ptys: &crate::pty_manager::PtyManager, status: Arc<StatusStore>, events: Events) {
    ptys.on_title(Arc::new(move |pty: &str, title: &str| {
        let config = StatusConfig::default();
        let outcome = status.title_changed(pty, title, crate::hook_apply::now_ms(), &config);
        send(&status, &events, pty, outcome.update);
        if let Some(grace) = outcome.grace {
            let (status, events, pty) = (status.clone(), events.clone(), pty.to_string());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(TURN_END_GRACE_MS));
                let update = status.title_grace_ended(&pty, grace, crate::hook_apply::now_ms(), &config);
                send(&status, &events, &pty, update);
            });
        }
    }));
}

fn send(status: &StatusStore, events: &Events, pty: &str, update: Option<crate::status_store::StatusUpdate>) {
    if let Some(update) = update {
        for watcher in status.watchers(pty) {
            events.to_client(&watcher, "status-updates", vec![update.clone()]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use TitleStatus::{None as Plain, Waiting, Working};

    /// What each of these titles in turn asks of a Vibe pane.
    fn titles(titles: &[&str]) -> Vec<TitleChange> {
        let mut track = TitleTrack::default();
        titles
            .iter()
            .map(|title| {
                let c = change(track, Some("vibe"), title);
                track = c.track;
                c
            })
            .collect()
    }

    /// What the last of these titles hands the status machine.
    fn last(all: &[&str]) -> Option<(TitleStatus, bool)> {
        titles(all).last().unwrap().dispatch.map(|d| (d.status, d.starts_turn))
    }

    #[test]
    fn reads_vibes_prefixes_and_suffixes() {
        for (title, expected) in [
            (">> Fix the parser", (Working, true)),
            ("? Fix the parser", (Waiting, true)),
            ("Fix the parser", (Plain, false)),
            // A suffix does not prove tab status is on: Vibe always writes it.
            ("Fix the parser - Action Required", (Waiting, false)),
            ("Fix the parser - Task Complete", (Plain, false)),
            // The space belongs to the prefix.
            (">>Fix", (Plain, false)),
            ("?Why", (Plain, false)),
        ] {
            assert_eq!(read_title(Some("vibe"), title), Some(expected), "{title}");
        }
    }

    #[test]
    fn a_title_means_nothing_until_a_prefix_proves_tab_status_is_on() {
        for title in ["Vibe", "Vibe - Action Required"] {
            let c = titles(&[title])[0];
            assert_eq!((c.dispatch, c.track), (None, TitleTrack::default()), "{title}");
        }
        assert_eq!(last(&[">> Vibe", "Vibe - Action Required"]), Some((Waiting, false)));
    }

    #[test]
    fn working_from_outside_a_turn_starts_one() {
        assert_eq!(last(&[">> t"]), Some((Working, true)));
        assert_eq!(last(&[">> t", "t", ">> t"]), Some((Working, true)));
    }

    #[test]
    fn an_answered_prompt_resumes_the_same_turn() {
        assert_eq!(last(&[">> t", "? t"]), Some((Waiting, false)));
        assert_eq!(last(&[">> t", "? t", ">> t"]), Some((Working, false)));
        // Also when a bare title came between, inside the grace window.
        assert_eq!(last(&["? t", "t", ">> t"]), Some((Working, false)));
    }

    #[test]
    fn working_after_the_grace_window_ran_out_starts_a_turn() {
        let bare = titles(&["? t", "t"])[1];
        assert!(bare.await_turn_end);
        let c = change(grace_ended(bare.track), Some("vibe"), ">> t");
        assert_eq!(c.dispatch, Some(Dispatch { status: Working, starts_turn: true }));
    }

    #[test]
    fn a_busy_title_gone_plain_waits_to_hear_how_the_turn_ended() {
        for busy in [">> t", "? t"] {
            let c = titles(&[busy, "t"])[1];
            assert_eq!(c.dispatch, Some(Dispatch { status: Plain, starts_turn: false }), "{busy}");
            assert!(c.await_turn_end, "{busy}");
        }
    }

    #[test]
    fn a_title_with_the_same_status_changes_nothing() {
        for same in [[">> t", ">> other"], ["? t", "? other"]] {
            let c = titles(&same)[1];
            assert_eq!((c.dispatch, c.await_turn_end), (None, false));
        }
        let plain = titles(&[">> t", "t", "other"])[2];
        assert_eq!((plain.dispatch, plain.await_turn_end), (None, false));
    }

    #[test]
    fn an_agent_without_title_rules_is_left_alone() {
        for agent in [Some("claude"), None] {
            let c = change(TitleTrack::default(), agent, ">> busy");
            assert_eq!((c.dispatch, c.track), (None, TitleTrack::default()));
        }
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Step {
        Title { title: String, expected: TitleChange },
        Grace {
            #[serde(rename = "graceEnded")]
            _grace: bool,
            expected: GraceExpected,
        },
    }

    #[derive(Deserialize)]
    struct GraceExpected {
        track: TitleTrack,
    }

    #[derive(Deserialize)]
    struct Case {
        agent: Option<String>,
        steps: Vec<Step>,
    }

    #[derive(Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }

    #[test]
    fn replays_the_windows_title_rules() {
        let raw = include_str!("../../../../src/lib/__tests__/fixtures/titleStatus.json");
        let fixture: Fixture = serde_json::from_str(raw).unwrap();
        assert!(fixture.cases.len() > 100);
        for (n, case) in fixture.cases.iter().enumerate() {
            let mut track = TitleTrack::default();
            for (i, step) in case.steps.iter().enumerate() {
                match step {
                    Step::Title { title, expected } => {
                        let got = change(track, case.agent.as_deref(), title);
                        assert_eq!(&got, expected, "case {n} step {i}: {title:?}");
                        track = got.track;
                    }
                    Step::Grace { expected, .. } => {
                        track = grace_ended(track);
                        assert_eq!(track, expected.track, "case {n} step {i}: grace");
                    }
                }
            }
        }
    }

    #[test]
    fn only_vibe_has_title_rules() {
        assert!(has_title_status("vibe"));
        assert!(!has_title_status("claude"));
        assert_eq!(read_title(None, ">> x"), None);
    }
}
