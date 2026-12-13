//! **Program status** (ADR-0090): a status an Agent announces on its PTY with
//! OSC 7501 (`ESC ] 7501 ; state=<state>[:key=value…] ST`), the program status
//! protocol Mistral Vibe 3 writes on every change. Any Agent that writes it is
//! read the same way, built-in or custom; a plain shell's programs are not.
//!
//! It is the Agent's own word, sent the moment its state changes, so once a
//! pane's agent session has shown one, its Title status, the Turn-end grace
//! window, the output heuristic and the Cancel check stand down
//! (`StatusStore::program_status`). Rust only: there is no TypeScript twin.
//!
//! `alacritty_terminal` does not report OSC 7501, so [`Parser`] reads the raw
//! output. Only `state` matters: `kind` (why it is blocked), `app` and `msg`
//! are ignored, and so is the query `ESC ] 7501 ; ? ST`, which is not answered.

use std::sync::Arc;

use crate::event_sink::{Events, EventsExt};
use crate::status_machine::StatusConfig;
use crate::status_store::StatusStore;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const PREFIX: &[u8] = b"]7501;";

/// How much of a report is kept. `msg` carries a base64 text of any length;
/// the state comes before it, so the rest is read past and dropped.
const MAX_PAYLOAD: usize = 16 * 1024;

/// What the Agent says it is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramStatus {
    Working,
    /// It waits for the user (a permission, a question).
    Blocked,
    /// The Turn finished.
    Done,
    /// Nothing runs, and nothing finished: a cancel, or a fresh start.
    Idle,
    /// The Turn failed.
    Error,
}

impl ProgramStatus {
    /// Whether a Turn is under way.
    pub fn busy(self) -> bool {
        matches!(self, ProgramStatus::Working | ProgramStatus::Blocked)
    }
}

/// One report's `key=value` fields, separated by `:`. `None` without a state
/// this version knows.
fn read_payload(payload: &[u8]) -> Option<ProgramStatus> {
    let state = payload.split(|&b| b == b':').find_map(|f| f.strip_prefix(b"state="))?;
    match state {
        b"working" => Some(ProgramStatus::Working),
        b"blocked" => Some(ProgramStatus::Blocked),
        b"done" => Some(ProgramStatus::Done),
        b"idle" => Some(ProgramStatus::Idle),
        b"error" => Some(ProgramStatus::Error),
        _ => None,
    }
}

#[derive(Default)]
enum At {
    #[default]
    Ground,
    /// After an ESC, with this many bytes of `PREFIX` matched.
    Prefix(usize),
    Payload,
    /// An ESC inside the payload: `\` ends the report, anything else breaks
    /// it off.
    PayloadEsc,
}

/// One PTY's reader: it keeps its place between reads, so a report may be
/// split anywhere.
#[derive(Default)]
pub struct Parser {
    at: At,
    payload: Vec<u8>,
}

impl Parser {
    pub fn parse(&mut self, data: &[u8]) -> Vec<ProgramStatus> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < data.len() {
            if matches!(self.at, At::Ground) {
                // The common case: skip straight to the next escape.
                let Some(next) = data[i..].iter().position(|&b| b == ESC) else { break };
                i += next + 1;
                self.at = At::Prefix(0);
                continue;
            }
            self.step(data[i], &mut out);
            i += 1;
        }
        out
    }

    fn step(&mut self, b: u8, out: &mut Vec<ProgramStatus>) {
        self.at = match self.at {
            At::Prefix(n) if b == PREFIX[n] => {
                if n + 1 == PREFIX.len() {
                    self.payload.clear();
                    At::Payload
                } else {
                    At::Prefix(n + 1)
                }
            }
            At::PayloadEsc if b == b'\\' => {
                out.extend(read_payload(&self.payload));
                At::Ground
            }
            // Any other sequence; an ESC starts the next one.
            At::Ground | At::Prefix(_) | At::PayloadEsc => {
                if b == ESC {
                    At::Prefix(0)
                } else if matches!(self.at, At::PayloadEsc) && b == PREFIX[0] {
                    At::Prefix(1)
                } else {
                    At::Ground
                }
            }
            At::Payload => match b {
                BEL => {
                    out.extend(read_payload(&self.payload));
                    At::Ground
                }
                ESC => At::PayloadEsc,
                _ => {
                    // A long message is cut off; the state before it counts.
                    if self.payload.len() < MAX_PAYLOAD {
                        self.payload.push(b);
                    }
                    At::Payload
                }
            },
        };
    }
}

/// Read every PTY's Program status into `status`, telling each PTY's Windows
/// what changed.
pub fn listen(ptys: &crate::pty_manager::PtyManager, status: Arc<StatusStore>, events: Events) {
    ptys.on_program_status(Arc::new(move |pty: &str, said: ProgramStatus| {
        let updates = status.program_status(pty, said, crate::hook_apply::now_ms(), &StatusConfig::default());
        if updates.is_empty() {
            return;
        }
        for watcher in status.watchers(pty) {
            events.to_client(&watcher, "status-updates", updates.clone());
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::ProgramStatus::*;
    use super::*;

    fn parse(data: &[u8]) -> Vec<ProgramStatus> {
        Parser::default().parse(data)
    }

    #[test]
    fn reads_every_state_vibe_writes() {
        // As recorded from Vibe 3.2.3.
        for (raw, want) in [
            ("state=working:app=vibe:msg=VmliZQ==", Working),
            ("state=blocked:kind=permission:app=vibe:msg=UnVubmluZyBjb21tYW5k", Blocked),
            ("state=blocked:kind=question:app=vibe", Blocked),
            ("state=done:app=vibe:msg=SGVsbG8gdGhlcmUu", Done),
            ("state=idle:app=vibe", Idle),
            ("state=error:app=vibe:msg=Q2xpZW50IGVycm9y", Error),
            ("app=other:state=working", Working),
        ] {
            assert_eq!(parse(format!("\x1b]7501;{raw}\x1b\\").as_bytes()), [want], "{raw} ST");
            assert_eq!(parse(format!("\x1b]7501;{raw}\x07").as_bytes()), [want], "{raw} BEL");
        }
    }

    #[test]
    fn ignores_the_query_and_what_it_does_not_know() {
        for raw in ["?", "", "state=", "state=paused", "state", "kind=permission", "mystate=done"] {
            assert_eq!(parse(format!("\x1b]7501;{raw}\x1b\\").as_bytes()), [], "{raw:?}");
        }
        assert_eq!(parse(b"\x1b]7501;state=done:new=1:x\x07"), [Done]);
    }

    #[test]
    fn a_report_split_at_any_byte_is_still_read() {
        for end in ["\x07", "\x1b\\"] {
            let raw = format!("text\x1b]7501;state=blocked:kind=question:app=vibe{end}more");
            let raw = raw.as_bytes();
            for cut in 0..=raw.len() {
                let mut p = Parser::default();
                let mut got = p.parse(&raw[..cut]);
                got.extend(p.parse(&raw[cut..]));
                assert_eq!(got, [Blocked], "cut at {cut}");
            }
            let mut p = Parser::default();
            let got: Vec<_> = raw.iter().flat_map(|b| p.parse(&[*b])).collect();
            assert_eq!(got, [Blocked], "byte by byte");
        }
    }

    #[test]
    fn reads_it_between_other_output_and_sequences() {
        let raw = b"\x1b[2J\x1b]0;>> Vibe\x07\x1b]7501;state=working\x1b\\hi\x1b]7770;cwd;/x\x07\x1b\x1b]7501;state=done\x07\x1b]75;state=idle\x07";
        assert_eq!(parse(raw), [Working, Done]);
    }

    #[test]
    fn a_report_broken_off_does_not_swallow_the_next() {
        assert_eq!(parse(b"\x1b]7501;state=work\x1b]7501;state=done\x07"), [Done]);
        assert_eq!(parse(b"\x1b]7501;state=work\x1b[0m\x07\x1b]7501;state=idle\x07"), [Idle]);
    }

    #[test]
    fn a_long_message_does_not_lose_the_state() {
        let mut long = b"\x1b]7501;state=working:msg=".to_vec();
        long.extend(vec![b'A'; MAX_PAYLOAD + 1]);
        long.extend(b"\x07\x1b]7501;state=done\x07");
        assert_eq!(parse(&long), [Working, Done]);
    }
}
