//! `abundio pane watch` (ADR-0056) on the Host: a pane's output as it
//! arrives, made into plain lines and tested against the Agent's pattern. The
//! pattern is a Rust `regex`, whose time is linear in the line whatever the
//! pattern, so none needs to be refused for being slow (ADR-0100). What it
//! cannot do, lookaround and backreferences, is refused by name.

use std::sync::Mutex;
use std::time::Duration;

use crossbeam_channel::Receiver;
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};

use crate::control_host::{HostEffects, HostLive};
use crate::control_local::{load_scope, resolve_target, with_effects, CtlError, WaitStop};
use crate::control_protocol::{Caller, Request};
use crate::control_spawn::err;
use crate::host_api::Host;

/// Only the first this many characters of a line are matched.
const TEST_LINE_MAX: usize = 4096;

/// The Agent's pattern, or why it cannot be used.
pub fn compile(pattern: &str, ignore_case: bool) -> Result<Regex, CtlError> {
    RegexBuilder::new(pattern).case_insensitive(ignore_case).build().map_err(|e| {
        let why = match unsupported(pattern) {
            Some(what) => format!("--match uses {what}, which is not supported; match the line without it"),
            None => {
                let text = e.to_string();
                let last = text.lines().last().unwrap_or("").trim().trim_start_matches("error: ").to_string();
                format!("--match is not a valid regular expression: {last}")
            }
        };
        err("invalid_pattern", why)
    })
}

/// What `pattern` uses that Rust's `regex` leaves out, by name.
fn unsupported(pattern: &str) -> Option<&'static str> {
    let mut class = false;
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        if c == '\\' {
            let next = rest[1..].chars().next();
            if !class && (next.is_some_and(|n| ('1'..='9').contains(&n)) || rest.starts_with("\\k<")) {
                return Some("a backreference (\\1 or \\k<name>)");
            }
            rest = &rest[1 + next.map_or(0, char::len_utf8)..];
            continue;
        }
        if class {
            class = c != ']';
        } else if c == '[' {
            class = true;
        } else if rest.starts_with("(?=") || rest.starts_with("(?!") {
            return Some("lookahead ((?=…) or (?!…))");
        } else if rest.starts_with("(?<=") || rest.starts_with("(?<!") {
            return Some("lookbehind ((?<=…) or (?<!…))");
        }
        rest = &rest[c.len_utf8()..];
    }
    None
}

/// A terminal's bytes as text without escape sequences or control characters
/// other than CR, LF and tab. A sequence or a character cut off at the end of
/// a piece is held for the next one.
#[derive(Default)]
struct EscapeStripper {
    held: Vec<u8>,
    /// `held` is a string sequence (OSC, DCS, …) whose end is not in its
    /// first this many bytes. 0: not one. A long one, such as an inline
    /// image, is then read once and not again with every piece.
    searched: usize,
}

/// An unfinished sequence longer than this is dropped: a program that opens
/// one and never ends it must not grow it for ever.
const HELD_MAX: usize = 1024 * 1024;

impl EscapeStripper {
    fn feed(&mut self, bytes: &[u8]) -> String {
        self.held.extend_from_slice(bytes);
        if self.searched > 0 {
            let Some(end) = string_end(&self.held, self.searched) else {
                self.wait_for_end();
                return String::new();
            };
            self.searched = 0;
            self.held.drain(..end);
        }
        let all = std::mem::take(&mut self.held);
        let mut out = Vec::with_capacity(all.len());
        let mut i = 0;
        while i < all.len() {
            let c = all[i];
            if c != 0x1b {
                if (c >= 0x20 && c != 0x7f) || matches!(c, b'\n' | b'\r' | b'\t') {
                    out.push(c);
                }
                i += 1;
                continue;
            }
            match escape_end(&all, i) {
                Some(end) => i = end,
                None => {
                    self.held = all[i..].to_vec();
                    self.wait_for_end();
                    break;
                }
            }
        }
        // A character split between two pieces waits for its rest.
        if self.held.is_empty() {
            if let Err(e) = std::str::from_utf8(&out) {
                if e.error_len().is_none() {
                    self.held = out.split_off(e.valid_up_to());
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// `held` is an unfinished sequence: keep it for the next piece, unless
    /// it has grown too long.
    fn wait_for_end(&mut self) {
        self.searched = 0;
        if self.held.len() > HELD_MAX {
            self.held.clear();
        } else if self.held.get(1).is_some_and(|c| STRING_KINDS.contains(c)) {
            // The last byte may be the first half of its end (`ESC \`).
            self.searched = (self.held.len() - 1).max(2);
        }
    }
}

/// What follows the ESC of a sequence that runs until BEL or `ESC \`.
const STRING_KINDS: &[u8] = b"]P_^X";

/// Just past the end of a string sequence, looked for from `from` on.
fn string_end(s: &[u8], from: usize) -> Option<usize> {
    for j in from..s.len() {
        if s[j] == 0x07 {
            return Some(j + 1);
        }
        if s[j] == 0x1b && *s.get(j + 1)? == b'\\' {
            return Some(j + 2);
        }
    }
    None
}

/// Just past the escape sequence starting at `i`; `None`: not complete yet.
fn escape_end(s: &[u8], i: usize) -> Option<usize> {
    match *s.get(i + 1)? {
        b'[' => (i + 2..s.len()).find(|&j| (0x40..=0x7e).contains(&s[j])).map(|j| j + 1),
        c if STRING_KINDS.contains(&c) => string_end(s, i + 2),
        // A charset designation takes one more byte.
        b'(' | b')' | b'*' | b'+' => (i + 2 < s.len()).then_some(i + 3),
        _ => Some(i + 2),
    }
}

/// Finds the first line matching the pattern in text fed in pieces. CR and
/// LF both end a line (a progress bar rewrites its line with CR). The line
/// not yet ended is tested too, so a prompt that never prints a newline
/// still matches.
struct LineMatcher {
    pattern: Regex,
    tail: String,
}

impl LineMatcher {
    fn feed(&mut self, text: &str) -> Option<String> {
        self.tail.push_str(text);
        while let Some(at) = self.tail.find(['\r', '\n']) {
            let line = self.tail[..at].to_string();
            let end = if self.tail[at..].starts_with("\r\n") { at + 2 } else { at + 1 };
            self.tail.drain(..end);
            if self.matches(&line) {
                return Some(line);
            }
        }
        if !self.tail.is_empty() && self.matches(&self.tail) {
            return Some(self.tail.clone());
        }
        if self.tail.len() > 2 * TEST_LINE_MAX {
            let mut cut = self.tail.len() - TEST_LINE_MAX;
            while !self.tail.is_char_boundary(cut) {
                cut += 1;
            }
            self.tail.drain(..cut);
        }
        None
    }

    fn matches(&self, line: &str) -> bool {
        let end = line.char_indices().nth(TEST_LINE_MAX).map_or(line.len(), |(i, _)| i);
        self.pattern.is_match(&line[..end])
    }
}

/// Wait for the first line of new output that matches. Ends early when the
/// PTY ends, or when the call is interrupted.
#[allow(clippy::too_many_arguments)]
pub fn run(
    host: &Host<'_>,
    live: &HostLive<'_>,
    effects: &HostEffects<'_>,
    caller: &Caller,
    workspace_id: &str,
    request: &Request,
    cancel: &Receiver<Value>,
    limit: Option<Duration>,
) -> Result<Result<Value, CtlError>, WaitStop> {
    let Request::PaneWatch { target, pattern, ignore_case, .. } = request else {
        return Ok(Err(err("internal", "not a watch")));
    };
    let ready = compile(pattern, *ignore_case).and_then(|pattern| {
        let scope = load_scope(live, caller, workspace_id)?;
        let pane = resolve_target(target, &scope.panes, &scope.numbers)?.clone();
        Ok((pattern, scope, pane))
    });
    let (pattern, scope, pane) = match ready {
        Ok(r) => r,
        Err(e) => return Ok(Err(e)),
    };
    let Some(pty) = pane.pty_id() else {
        return Ok(Err(err("state_unknown", "that pane has no running PTY")));
    };
    let exited = || Ok(Err(err("exited", "that pane's PTY has exited")));
    with_effects(effects, &scope, &pane, "read", || {
        let (found, line) = crossbeam_channel::bounded::<Option<String>>(1);
        let reader = Mutex::new((EscapeStripper::default(), LineMatcher { pattern, tail: String::new() }));
        // Lives as long as the wait: once `line` is dropped the tap ends.
        let alive = std::sync::Arc::new(());
        let watching = std::sync::Arc::downgrade(&alive);
        let heard = host.ptys.tap_output(
            pty,
            Box::new(move |bytes| {
                if watching.upgrade().is_none() {
                    return false;
                }
                let Some(bytes) = bytes else {
                    let _ = found.try_send(None);
                    return false;
                };
                let mut r = reader.lock().unwrap_or_else(|e| e.into_inner());
                let text = r.0.feed(bytes);
                match r.1.feed(&text) {
                    Some(line) => {
                        let _ = found.try_send(Some(line));
                        false
                    }
                    None => true,
                }
            }),
        );
        if !heard {
            return exited();
        }
        let timeout = limit.map_or_else(crossbeam_channel::never, crossbeam_channel::after);
        let answer = crossbeam_channel::select! {
            recv(line) -> got => match got {
                Ok(Some(line)) => Ok(Ok(json!({ "line": line }))),
                _ => exited(),
            },
            recv(cancel) -> _ => Err(WaitStop::Cancelled),
            recv(timeout) -> _ => Err(WaitStop::TimedOut),
        };
        drop(alive);
        answer
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matcher(p: &str) -> LineMatcher {
        LineMatcher { pattern: compile(p, false).unwrap(), tail: String::new() }
    }

    #[test]
    fn a_string_sequence_in_many_pieces_is_left_out_wherever_it_is_cut() {
        for end in ["\x07", "\x1b\\"] {
            let all = format!("a\x1b]1337;File=:{}{end}b\x1b[1mc", "QUJD".repeat(50));
            for size in 1..9 {
                let mut s = EscapeStripper::default();
                let out: String = all.as_bytes().chunks(size).map(|p| s.feed(p)).collect();
                assert_eq!(out, "abc", "pieces of {size}, ended by {end:?}");
            }
        }
        let mut s = EscapeStripper::default();
        s.feed(b"\x1b]52;");
        s.feed(&vec![b'A'; HELD_MAX]);
        assert!(s.held.is_empty(), "one that never ends is dropped");
    }

    #[test]
    fn drops_escape_sequences_also_when_cut_in_two() {
        let mut s = EscapeStripper::default();
        assert_eq!(s.feed(b"\x1b[31mred\x1b[0m ok\x07"), "red ok");
        assert_eq!(s.feed(b"a\x1b]0;title"), "a");
        assert_eq!(s.feed(b" more\x07b\x1b(B\x1b"), "b");
        assert_eq!(s.feed(b"[2Kc\x1b]8;;x\x1b\\d"), "cd");
        let snow = "é☃".as_bytes();
        assert_eq!(s.feed(&snow[..3]), "é");
        assert_eq!(s.feed(&snow[3..]), "☃");
    }

    #[test]
    fn matches_a_finished_line_and_an_open_prompt() {
        let mut m = matcher("^done");
        assert_eq!(m.feed("not done\r\ndo"), None);
        assert_eq!(m.feed("ne: 3\r\n"), Some("done: 3".into()));
        let mut m = matcher("ready> $");
        assert_eq!(m.feed("10%\r50%\rready> "), Some("ready> ".into()));
    }

    #[test]
    fn an_endless_line_stays_bounded() {
        let mut m = matcher("zz");
        for _ in 0..50 {
            assert_eq!(m.feed(&"é".repeat(1000)), None);
        }
        assert!(m.tail.len() <= 2 * TEST_LINE_MAX);
    }

    #[test]
    fn names_what_a_pattern_uses_that_is_not_supported() {
        let why = |p: &str| {
            let e = compile(p, false).unwrap_err();
            assert_eq!(e.code, "invalid_pattern");
            e.message
        };
        assert!(why("foo(?=bar)").contains("lookahead"));
        assert!(why("foo(?!bar)").contains("lookahead"));
        assert!(why("(?<!x)foo").contains("lookbehind"));
        assert!(why(r"(a)\1").contains("backreference"));
        assert!(why("(open").contains("not a valid regular expression"));
        // Slow in other engines, fine here.
        assert!(compile("(a+)+$", false).is_ok());
        assert!(compile("ERROR", true).unwrap().is_match("an error"));
        assert!(compile(r"\\1[(?=]", false).is_ok(), "escaped, and in a class");
    }
}
