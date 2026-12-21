//! Which of Copilot CLI's **Subagents** still run, read from the file it
//! keeps of each session (`~/.copilot/session-state/<id>/events.jsonl`, one
//! JSON object per line; ADR-0022).
//!
//! Its hooks tell of a start and of a normal end, but not of a Subagent that
//! failed or that the user stopped, and a hook on every tool call (the other
//! way to know that one still runs) makes Copilot wait, for a PowerShell start
//! on Windows. The file has all of it. It is not an official interface, so it
//! only ever ends a Subagent a hook told of, or vouches for one; when it is
//! missing or says nothing, the limit on silence applies as elsewhere.
//!
//! The path comes with the `subagentStart` hook ([`log_path`]). Inside a
//! container it means nothing here, so there the hook on every tool call stays
//! (`agent_hooks.rs`). Only ids and times are kept from what is read.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use serde_json::Value;

use crate::status_machine::{StatusConfig, StatusEvent, SUBAGENT_LIST_GRACE_MS};
use crate::status_store::{StatusStore, StatusUpdate};

/// How often the files of panes with running Subagents are read.
const POLL_MS: u64 = 2000;
/// How much of a file is read at once when it is new here, or has grown by
/// more: a long session's file is large, and only its end matters.
const TAIL_BYTES: u64 = 4 * 1024 * 1024;
/// A Subagent the file says still runs gets a sign of life this often.
const SIGN_EVERY_MS: i64 = 60_000;

/// The session file a `subagentStart` hook names, if it looks like one. The
/// payload is not trusted further than that: no network path (opening one on
/// Windows sends the user's credentials to its server).
pub fn log_path(payload: &Value) -> Option<PathBuf> {
    let text = |key: &str| payload.get(key).and_then(Value::as_str).filter(|t| !t.is_empty());
    let path = text("transcriptPath")?;
    if path.starts_with("\\\\") || path.starts_with("//") {
        return None;
    }
    let path = PathBuf::from(path);
    let named = path.file_name()?.to_str()? == "events.jsonl" && path.parent()?.file_name()?.to_str()? == text("sessionId")?;
    (named && path.is_absolute()).then_some(path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Running,
    /// Ended at this time (ms).
    Ended(i64),
}

/// One session file, read as it grows.
struct Log {
    path: PathBuf,
    /// Where the next unread line starts.
    offset: u64,
    /// The offset is inside a line: skip to the next one.
    mid_line: bool,
    subagents: HashMap<String, Seen>,
}

impl Log {
    fn new(path: PathBuf) -> Self {
        Self { path, offset: 0, mid_line: false, subagents: HashMap::new() }
    }

    /// Read what was added. `false` when the file cannot be read.
    fn read(&mut self) -> bool {
        self.read_up_to(TAIL_BYTES).is_ok()
    }

    fn read_up_to(&mut self, tail: u64) -> std::io::Result<()> {
        // Looked at before it is opened: opening a pipe would hang.
        if !std::fs::metadata(&self.path)?.is_file() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let mut file = std::fs::File::open(&self.path)?;
        let len = file.metadata()?.len();
        if len < self.offset || len - self.offset > tail {
            // Rewritten, or too far behind: only its end counts.
            self.subagents.clear();
            self.offset = len.saturating_sub(tail);
            self.mid_line = self.offset > 0;
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut added = Vec::new();
        file.take(tail).read_to_end(&mut added)?;
        let Some(end) = added.iter().rposition(|b| *b == b'\n') else {
            // One line longer than all that is read at once is passed over.
            if added.len() as u64 >= tail {
                self.offset += added.len() as u64;
                self.mid_line = true;
            }
            return Ok(());
        };
        self.offset += end as u64 + 1;
        let mut lines = added[..end].split(|b| *b == b'\n');
        if std::mem::take(&mut self.mid_line) {
            lines.next();
        }
        for line in lines {
            self.line(line);
        }
        Ok(())
    }

    fn line(&mut self, line: &[u8]) {
        let has = |what: &[u8]| line.windows(what.len()).any(|w| w == what);
        if !has(b"\"agentId\"") && !has(b"\"session.") {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        let Some(kind) = v.get("type").and_then(Value::as_str) else { return };
        let at = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map_or(0, |t| t.timestamp_millis());
        let hook = (kind == "hook.start").then(|| v.pointer("/data/hookType").and_then(Value::as_str)).flatten();
        let agent = match hook {
            Some(_) => v.pointer("/data/input/agentId"),
            None => v.get("agentId"),
        };
        let seen = match (kind, hook) {
            // The Agent itself ended, or was started again on this file: no
            // Subagent outlives it.
            ("session.start" | "session.resume" | "session.shutdown", _) if v.get("agentId").is_none() => {
                for s in self.subagents.values_mut().filter(|s| **s == Seen::Running) {
                    *s = Seen::Ended(at);
                }
                return;
            }
            ("subagent.completed" | "subagent.failed", _) => Seen::Ended(at),
            // One that got more work and finished again has only this line.
            (_, Some("subagentStop")) => Seen::Ended(at),
            ("subagent.started" | "user.message" | "assistant.turn_start" | "tool.execution_start", _)
            | (_, Some("userPromptSubmitted")) => Seen::Running,
            _ => return,
        };
        let Some(id) = agent.and_then(Value::as_str) else { return };
        match (self.subagents.get_mut(id), seen) {
            // `subagentStop` and then `subagent.completed`: the first counts.
            (Some(Seen::Ended(_)), Seen::Ended(_)) => {}
            (Some(known), seen) => *known = seen,
            (None, seen) => {
                self.subagents.insert(id.to_string(), seen);
            }
        }
    }
}

/// The session files being read, by pane.
#[derive(Default)]
pub struct CopilotLogs {
    by_pty: HashMap<String, Log>,
}

impl CopilotLogs {
    /// Read the files of the panes with running Subagents and apply what they
    /// say: what each PTY's Windows should take.
    pub fn poll(&mut self, status: &StatusStore, now: i64, config: &StatusConfig) -> Vec<(String, Vec<StatusUpdate>)> {
        let paths = status.subagent_logs();
        self.by_pty.retain(|pty, log| paths.iter().any(|(p, path)| p == pty && *path == log.path));
        let mut out = Vec::new();
        for (pty, path) in paths {
            let runs_some = || status.view(&pty).is_some_and(|v| !v.active_subagents.is_empty());
            if !runs_some() {
                continue;
            }
            let log = self.by_pty.entry(pty.clone()).or_insert_with(|| Log::new(path));
            if !log.read() {
                continue;
            }
            // A hook that lands now waits, so it is not answered with a list
            // of Subagents from before it.
            let _gate = status.screen_gate();
            let live = status.view(&pty).map(|v| v.active_subagents).unwrap_or_default();
            let events = live.iter().filter_map(|s| {
                let id = || s.id.clone();
                match log.subagents.get(&s.id)? {
                    // An end from before the start Abundio knows of: either
                    // hooks came late, or it was given more work since and the
                    // file does not say so yet.
                    Seen::Ended(at) if *at < s.started_at && now - s.started_at < SUBAGENT_LIST_GRACE_MS => None,
                    Seen::Ended(_) => Some(StatusEvent::SubagentStopped { agent_id: id(), now }),
                    Seen::Running if now - s.last_seen_at < SIGN_EVERY_MS => None,
                    Seen::Running => Some(StatusEvent::SubagentSeen { agent_id: id(), now, failing: s.failing }),
                }
            });
            let updates: Vec<_> = events.filter_map(|e| status.apply_from_host(&pty, e, config)).collect();
            if !updates.is_empty() {
                out.push((pty.clone(), updates));
            }
        }
        out
    }
}

/// Poll on a thread of its own for the life of the app (a file may be on a
/// slow disk), telling each PTY's Windows what changed.
pub fn start(status: std::sync::Arc<StatusStore>, events: crate::event_sink::Events) {
    use crate::event_sink::EventsExt;
    std::thread::spawn(move || {
        let mut logs = CopilotLogs::default();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(POLL_MS));
            for (pty, updates) in logs.poll(&status, crate::hook_apply::now_ms(), &StatusConfig::default()) {
                for watcher in status.watchers(&pty) {
                    events.to_client(&watcher, "status-updates", updates.clone());
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_sink::ClientId;
    use crate::status_machine::{DotState, Mode, SUBAGENT_SILENCE_MS};
    use crate::status_store::StatusOp;
    use serde_json::json;
    use std::io::Write;

    // Recorded from Copilot CLI 1.0.125, cut down to types, ids and times.
    /// 02 finishes, gets more work and finishes again; 03 runs in the
    /// foreground and then goes to the background.
    const SECOND_ROUND: &str = include_str!("fixtures/copilot-log-second-round.jsonl");
    /// 05 finishes, gets more work and fails; the user stops 06 in `/tasks`
    /// (Copilot sends no hook for either); 07 runs until Copilot quits.
    const FAILED_AND_KILLED: &str = include_str!("fixtures/copilot-log-failed-and-killed.jsonl");

    fn id(n: u32) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }

    fn at(time: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(&format!("2026-12-13T{time}Z")).unwrap().timestamp_millis()
    }

    /// A pane that runs Copilot, and its session file.
    struct Pane {
        status: StatusStore,
        logs: CopilotLogs,
        _dir: tempfile::TempDir,
        path: PathBuf,
    }

    impl Pane {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("session").join("events.jsonl");
            std::fs::create_dir(path.parent().unwrap()).unwrap();
            let status = StatusStore::new();
            let init = StatusOp::Init { pty_id: "p".into(), mode: Some(Mode::Agent) };
            status.run_op(&ClientId::from("w"), init, &StatusConfig::default());
            Self { status, logs: CopilotLogs::default(), _dir: dir, path }
        }
        fn hook(&self, event: &str, payload: Value, now: i64) {
            crate::hook_apply::apply(&self.status, "p", "copilot", event, &payload.to_string(), now, &StatusConfig::default());
        }
        fn start(&self, agent: &str, now: i64) {
            let path = self.path.to_str().unwrap();
            self.hook("subagentStart", json!({"sessionId": "session", "transcriptPath": path, "agentId": agent}), now);
        }
        fn append(&self, text: &str) {
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path).unwrap();
            f.write_all(text.as_bytes()).unwrap();
        }
        /// The file as it was at `time`.
        fn recorded(&self, log: &str, time: &str) {
            let lines = log.lines().filter(|l| {
                let v: Value = serde_json::from_str(l).unwrap();
                let t = v["timestamp"].as_str().unwrap();
                chrono::DateTime::parse_from_rfc3339(t).unwrap().timestamp_millis() <= at(time)
            });
            let text: String = lines.flat_map(|l| [l, "\n"]).collect();
            std::fs::write(&self.path, text).unwrap();
        }
        fn poll(&mut self, now: i64) -> usize {
            self.logs.poll(&self.status, now, &StatusConfig::default()).len()
        }
        fn running(&self) -> Vec<String> {
            self.status.view("p").unwrap().active_subagents.into_iter().map(|s| s.id).collect()
        }
    }

    fn line(kind: &str, agent: &str, time: &str) -> String {
        format!("{}\n", json!({"type": kind, "data": {}, "agentId": agent, "timestamp": format!("2026-12-13T{time}Z")}))
    }

    #[test]
    fn a_failed_and_a_killed_subagent_end_with_no_hook() {
        let mut p = Pane::new();
        p.hook("userPromptSubmitted", json!({"sessionId": "session", "prompt": "go"}), at("20:03:36.000"));
        // The second round's start comes as a prompt of its own.
        p.start(&id(5), at("20:03:49.150"));
        p.start(&id(6), at("20:04:04.400"));
        p.start(&id(7), at("20:04:04.400"));
        p.hook("agentStop", json!({"sessionId": "session"}), at("20:04:04.500"));

        p.recorded(FAILED_AND_KILLED, "20:04:06.000");
        assert_eq!(p.poll(at("20:04:06.000")), 0);
        assert_eq!(p.running(), [id(5), id(6), id(7)]);

        p.recorded(FAILED_AND_KILLED, "20:04:08.000");
        assert_eq!(p.poll(at("20:04:08.000")), 1);
        assert_eq!(p.running(), [id(6), id(7)]);

        p.recorded(FAILED_AND_KILLED, "20:04:14.000");
        p.poll(at("20:04:14.000"));
        assert_eq!(p.running(), [id(7)]);
        assert_eq!(p.status.view("p").unwrap().state, DotState::Working);

        // Copilot quit: the last one went with it, and the pane was held for it.
        p.recorded(FAILED_AND_KILLED, "20:05:00.000");
        p.poll(at("20:05:00.000"));
        assert!(p.running().is_empty());
        assert_eq!(p.status.view("p").unwrap().state, DotState::Ready);
    }

    #[test]
    fn a_second_round_counts_until_its_own_end() {
        let mut p = Pane::new();
        p.start(&id(2), at("20:02:17.450"));
        // The message came first: the file still shows the first round's end.
        p.recorded(SECOND_ROUND, "20:02:10.000");
        p.poll(at("20:02:17.460"));
        assert_eq!(p.running(), [id(2)]);
        p.recorded(SECOND_ROUND, "20:02:18.000");
        p.poll(at("20:02:18.000"));
        assert_eq!(p.running(), [id(2)]);
        // This round ends with no `subagent.completed`. Its stop hook was lost.
        p.recorded(SECOND_ROUND, "20:02:21.000");
        p.poll(at("20:02:21.000"));
        assert!(p.running().is_empty());
    }

    #[test]
    fn a_start_that_comes_after_the_end_is_dropped_after_the_grace() {
        let mut p = Pane::new();
        p.append(&line("subagent.started", "a", "10:00:00.000"));
        p.append(&line("subagent.failed", "a", "10:00:00.050"));
        let start = at("10:00:00.300");
        p.start("a", start);
        p.poll(start + 2_000);
        assert_eq!(p.running(), ["a"]);
        p.poll(start + SUBAGENT_LIST_GRACE_MS);
        assert!(p.running().is_empty());
    }

    #[test]
    fn the_file_vouches_for_a_long_running_one_and_without_it_the_limit_applies() {
        let start = at("10:00:00.000");
        for has_file in [true, false] {
            let mut p = Pane::new();
            if has_file {
                p.append(&line("subagent.started", "a", "10:00:00.000"));
            }
            p.start("a", start);
            assert_eq!(p.poll(start + 2_000), 0, "not a message for every poll");
            for minute in 1..=150 {
                let now = start + minute * SIGN_EVERY_MS;
                p.poll(now);
                p.status.tick(now, &StatusConfig::default());
            }
            assert!(150 * SIGN_EVERY_MS > SUBAGENT_SILENCE_MS);
            assert_eq!(p.running().len(), usize::from(has_file));
        }
    }

    #[test]
    fn one_the_file_does_not_name_is_left_alone() {
        let mut p = Pane::new();
        p.append("not json \"agentId\"\n");
        p.append(&line("subagent.completed", "other", "10:00:01.000"));
        p.start("a", at("10:00:00.000"));
        assert_eq!(p.poll(at("10:05:00.000")), 0);
        assert_eq!(p.running(), ["a"]);
    }

    #[test]
    fn reads_only_what_was_added_and_waits_for_a_whole_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let mut log = Log::new(path.clone());
        assert!(!log.read());
        assert!(!Log::new(dir.path().to_path_buf()).read(), "a folder");

        let done = line("subagent.completed", "a", "10:00:01.000");
        let (first, rest) = done.split_at(20);
        let started = line("subagent.started", "a", "10:00:00.000");
        std::fs::write(&path, format!("{started}{first}")).unwrap();
        assert!(log.read());
        assert_eq!(log.subagents["a"], Seen::Running);
        assert_eq!(log.offset, started.len() as u64);
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(rest.as_bytes()).unwrap();
        assert!(log.read());
        assert_eq!(log.subagents["a"], Seen::Ended(at("10:00:01.000")));

        // Rewritten shorter: read again from its start.
        std::fs::write(&path, line("subagent.started", "b", "10:00:02.000")).unwrap();
        assert!(log.read());
        assert_eq!(log.subagents.keys().collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn reads_only_the_end_of_a_large_file_and_passes_over_a_huge_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let (a, b) = (line("subagent.started", "a", "10:00:00.000"), line("subagent.started", "b", "10:00:00.000"));
        std::fs::write(&path, format!("{a}{b}")).unwrap();
        let tail = b.len() as u64 + 5;
        let mut log = Log::new(path.clone());
        log.read_up_to(tail).unwrap();
        assert_eq!(log.subagents.keys().collect::<Vec<_>>(), ["b"]);

        // Exactly as much as is read at once, with no end of line in it yet.
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(&vec![b'x'; tail as usize]).unwrap();
        log.read_up_to(tail).unwrap();
        assert!(log.mid_line);
        f.write_all(b"\"agentId\"\n").unwrap();
        log.read_up_to(tail).unwrap();
        f.write_all(line("subagent.failed", "b", "10:00:03.000").as_bytes()).unwrap();
        log.read_up_to(tail).unwrap();
        assert_eq!(log.subagents["b"], Seen::Ended(at("10:00:03.000")));
    }

    #[test]
    fn takes_only_a_session_file_on_this_machine() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let path = |p: &str| log_path(&json!({"sessionId": "s1", "transcriptPath": p}));
        let good = format!("{root}h/.copilot/session-state/s1/events.jsonl");
        assert_eq!(path(&good), Some(PathBuf::from(&good)));
        for bad in [
            format!("{root}h/.copilot/session-state/other/events.jsonl"),
            format!("{root}h/s1/secrets.txt"),
            "s1/events.jsonl".to_string(),
            "//server/share/s1/events.jsonl".to_string(),
            "\\\\server\\share\\s1\\events.jsonl".to_string(),
            String::new(),
        ] {
            assert_eq!(path(&bad), None, "{bad}");
        }
        assert_eq!(log_path(&json!({"transcriptPath": good})), None);
    }
}
