//! **Progress status** (ADR-0091): what Lumo Code says with the terminal's
//! progress sequence, OSC 9;4 (`ESC ] 9 ; 4 ; <state> ST`), which terminals
//! draw as a taskbar or tab progress bar. Lumo writes `3` (busy) while a Turn
//! runs, `4` (paused) while it waits for the user and `0` (none) when the
//! Turn is over, however it ended.
//!
//! The sequence is shared by all kinds of programs, so it is read only in
//! agent mode and only for an Agent known to mean this by it
//! ([`has_progress_status`]). It cannot say how a Turn ended; Lumo's
//! `turn_end` hook does, which it runs only for a finished reply, just before
//! the `0`. The two are put together in `StatusStore::progress_status` and
//! `StatusStore::progress_turn_end`. Rust only: there is no TypeScript twin.

use std::sync::Arc;
use std::time::Duration;

use crate::event_sink::{Events, EventsExt};
use crate::osc_reader::OscReader;
use crate::status_machine::StatusConfig;
use crate::status_store::{StatusStore, StatusUpdate};

const PREFIX: &[u8] = b"]9;4;";

/// A report is a digit and at most a percentage.
const MAX_PAYLOAD: usize = 16;

/// What the Agent says it is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// A Turn runs.
    Working,
    /// It waits for the user (an approval, a question).
    Waiting,
    /// No Turn runs.
    Over,
}

impl Progress {
    /// Whether a Turn is under way.
    pub fn busy(self) -> bool {
        self != Progress::Over
    }
}

/// Whether this Agent's progress sequence tells its status.
pub fn has_progress_status(agent: &str) -> bool {
    agent == "lumo"
}

/// `<state>` or `<state>;<percent>`. The states Lumo does not use (a
/// percentage, an error) are left alone.
fn read_payload(payload: &[u8]) -> Option<Progress> {
    match payload.split(|&b| b == b';').next()? {
        b"0" => Some(Progress::Over),
        b"3" => Some(Progress::Working),
        b"4" => Some(Progress::Waiting),
        _ => None,
    }
}

/// One PTY's reader (see `osc_reader.rs`).
pub struct Parser(OscReader);

impl Default for Parser {
    fn default() -> Self {
        Self(OscReader::new(PREFIX, MAX_PAYLOAD))
    }
}

impl Parser {
    pub fn parse(&mut self, data: &[u8]) -> Vec<Progress> {
        self.0.parse(data, read_payload)
    }
}

/// Read every PTY's Progress status into `status`, telling each PTY's
/// Windows what changed, and run the grace window after a Turn's end.
pub fn listen(ptys: &crate::pty_manager::PtyManager, status: Arc<StatusStore>, events: Events) {
    ptys.on_progress(Arc::new(move |pty: &str, said: Progress| {
        let config = StatusConfig::default();
        let outcome = status.progress_status(pty, said, crate::hook_apply::now_ms(), &config);
        send(&status, &events, pty, outcome.updates);
        if let Some(grace) = outcome.grace {
            let (status, events, pty) = (status.clone(), events.clone(), pty.to_string());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(crate::title_status::TURN_END_GRACE_MS));
                let update = status.title_grace_ended(&pty, grace, crate::hook_apply::now_ms(), &config);
                send(&status, &events, &pty, update.into_iter().collect());
            });
        }
    }));
}

fn send(status: &StatusStore, events: &Events, pty: &str, updates: Vec<StatusUpdate>) {
    if updates.is_empty() {
        return;
    }
    for watcher in status.watchers(pty) {
        events.to_client(&watcher, "status-updates", updates.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::Progress::*;
    use super::*;

    fn parse(data: &[u8]) -> Vec<Progress> {
        Parser::default().parse(data)
    }

    #[test]
    fn reads_the_states_lumo_writes() {
        for (raw, want) in [("3", Working), ("4", Waiting), ("0", Over), ("3;0", Working), ("4;50", Waiting), ("0;0", Over)] {
            assert_eq!(parse(format!("\x1b]9;4;{raw}\x1b\\").as_bytes()), [want], "{raw} ST");
            assert_eq!(parse(format!("\x1b]9;4;{raw}\x07").as_bytes()), [want], "{raw} BEL");
        }
    }

    #[test]
    fn leaves_other_states_and_other_sequences_alone() {
        for raw in ["", "1;40", "2", "5", "30", "x"] {
            assert_eq!(parse(format!("\x1b]9;4;{raw}\x07").as_bytes()), [], "{raw:?}");
        }
        // OSC 9 alone is a desktop notification; OSC 99 is kitty's.
        assert_eq!(parse(b"\x1b]9;4 tests failed\x07\x1b]9;hello\x07\x1b]99;4;3\x07\x1b]0;9;4;3\x07"), []);
        assert_eq!(parse(b"\x1b]0;Lumo\x07\x1b]9;4;3\x07text\x1b]9;4;0\x07"), [Working, Over]);
    }

    #[test]
    fn a_report_split_at_any_byte_is_still_read() {
        for end in ["\x07", "\x1b\\"] {
            let raw = format!("text\x1b]9;4;4{end}more");
            let raw = raw.as_bytes();
            for cut in 0..=raw.len() {
                let mut p = Parser::default();
                let mut got = p.parse(&raw[..cut]);
                got.extend(p.parse(&raw[cut..]));
                assert_eq!(got, [Waiting], "cut at {cut}");
            }
        }
    }

    #[test]
    fn only_lumo_has_a_progress_status() {
        assert!(has_progress_status("lumo"));
        assert!(!has_progress_status("claude"));
    }
}
