//! Which session a pane's Agent is in and when its Turns started, from its
//! hooks and status; and the background work that reads a finished Turn's
//! tokens and saves them.

use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use dashmap::DashMap;
use serde::Deserialize;
use serde_json::Value;

use super::{answer, is_measured, needs_mark, parse_answer, Ask, Inside, ModelTokens, SessionRef, SubagentRef, Unknown};
use crate::container::Containers;
use crate::container_files::HostHome;
use crate::hook_apply::now_ms;

/// How many Turn starts of a pane are remembered: a Turn ends one or two
/// after it started, also when its prompts were cancelled.
const STARTS_KEPT: usize = 50;
/// A mark taken later than this may already hold some of the Turn's usage.
const MARK_WITHIN_MS: i64 = 3_000;
/// How long a closed pane's facts stay, for its last Turn.
const CLOSED_KEPT_MS: i64 = 5 * 60_000;

#[derive(Default)]
pub struct PaneTurns {
    panes: DashMap<String, Pane>,
    marker: OnceLock<std::sync::mpsc::Sender<MarkRequest>>,
}

#[derive(Default)]
struct Pane {
    /// The session of the last hook.
    session: Option<SessionRef>,
    starts: VecDeque<Start>,
    closed_at: Option<i64>,
}

/// One Turn start, and what the hooks until the next one said.
struct Start {
    at: i64,
    sessions: Vec<SessionRef>,
    mark: Mark,
}

#[derive(Clone, PartialEq)]
enum Mark {
    None,
    Asked,
    Taken(Value),
    Failed,
}

struct MarkRequest {
    pty_id: String,
    at: i64,
    session: SessionRef,
}

/// The finished Turn the Window saved, in the Host's time.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishedTurn {
    /// When the event that opened the Turn came.
    pub since: i64,
    /// The last Turn start the Turn took in: one whose end was never seen (a
    /// cancelled prompt) goes on with the next prompt.
    pub last_start: i64,
}

impl PaneTurns {
    /// A Turn started in this pane. `by_hook`: a hook said so, and names its
    /// session itself in [`PaneTurns::heard`]; else it is the last one's.
    pub fn started(&self, pty_id: &str, at: i64, by_hook: bool) {
        self.panes.retain(|_, p| p.closed_at.is_none_or(|closed| at - closed < CLOSED_KEPT_MS));
        let mut pane = self.panes.entry(pty_id.to_string()).or_default();
        if pane.starts.back().is_some_and(|s| s.at >= at) {
            return;
        }
        let known = pane.session.clone().filter(|_| !by_hook);
        pane.starts.push_back(Start { at, sessions: Vec::new(), mark: Mark::None });
        if pane.starts.len() > STARTS_KEPT {
            pane.starts.pop_front();
        }
        if let Some(session) = known {
            self.take_part(pty_id, &mut pane, session, at);
        }
    }

    /// A hook of an Agent in this pane, not one of a Subagent's own.
    pub fn heard(&self, pty_id: &str, agent: &str, event: &str, payload: &Value, now: i64) {
        let text = |keys: &[&str]| {
            keys.iter().find_map(|k| payload.get(*k)?.as_str()).filter(|t| !t.is_empty()).map(str::to_string)
        };
        let event = event.to_ascii_lowercase().replace('_', "");
        // A late one names a session that is over.
        if !is_measured(agent) || event == "sessionend" {
            return;
        }
        let mut pane = self.panes.entry(pty_id.to_string()).or_default();
        // Claude Code and Codex keep a Subagent's work in a file of its own.
        if matches!(agent, "claude" | "codex") && event.starts_with("subagent") {
            // Not at its stop: Claude Code sends one for its own side work
            // too (a suggested prompt), which has no start and no file.
            let child = text(&["agent_id"]).filter(|_| event == "subagentstart");
            let session = pane.starts.back_mut().and_then(|s| s.sessions.last_mut());
            if let (Some(id), Some(session)) = (child, session) {
                if !session.subagents.iter().any(|s| s.id == id) {
                    session.subagents.push(SubagentRef { id });
                }
            }
            return;
        }
        let Some(id) = crate::hook_route::session_id(agent, &event_name(agent, &event), payload) else { return };
        // A Subagent's own hook can name its own file beside its parent's id.
        let transcript = text(&["transcript_path", "transcriptPath"]).filter(|_| text(&["agent_id"]).is_none());
        let before = pane.session.as_ref().filter(|s| s.agent == agent && s.id == id);
        let session = SessionRef {
            agent: agent.to_string(),
            transcript: transcript.or_else(|| before?.transcript.clone()),
            id,
            subagents: Vec::new(),
            prompts: text(&["promptId"]).filter(|_| agent == "grok").into_iter().collect(),
        };
        pane.session = Some(SessionRef { prompts: Vec::new(), ..session.clone() });
        // `/clear` between two prompts opens the next one's session.
        if event != "sessionstart" {
            self.take_part(pty_id, &mut pane, session, now);
        }
    }

    /// `session` was at work in the pane's latest Turn.
    fn take_part(&self, pty_id: &str, pane: &mut Pane, session: SessionRef, now: i64) {
        let Some(start) = pane.starts.back_mut() else { return };
        merge(&mut start.sessions, session);
        if start.mark != Mark::None {
            return;
        }
        let session = start.sessions[0].clone();
        if !needs_mark(&session.agent) {
            return;
        }
        let asked = now - start.at <= MARK_WITHIN_MS
            && self.marker.get().is_some_and(|marker| {
                marker.send(MarkRequest { pty_id: pty_id.to_string(), at: start.at, session }).is_ok()
            });
        start.mark = if asked { Mark::Asked } else { Mark::Failed };
    }

    fn marked(&self, pty_id: &str, at: i64, mark: Option<Value>) {
        if let Some(mut pane) = self.panes.get_mut(pty_id) {
            if let Some(start) = pane.starts.iter_mut().find(|s| s.at == at) {
                start.mark = mark.map_or(Mark::Failed, Mark::Taken);
            }
        }
    }

    /// The PTY is gone; its last Turn may still be read.
    pub fn closed(&self, pty_id: &str, now: i64) {
        if let Some(mut pane) = self.panes.get_mut(pty_id) {
            pane.closed_at = Some(now);
        }
    }

    /// What to ask for a finished Turn. It changes while that is tried: the
    /// next Turn's start sets its end.
    fn question(&self, pty_id: &str, agent: &str, turn: &FinishedTurn, now: i64) -> Result<Ask, Unknown> {
        let pane = self.panes.get(pty_id).ok_or("nothing heard of this pane")?;
        let first = pane.starts.iter().position(|s| s.at == turn.since).ok_or("the Turn's start was not seen")?;
        let parts = pane.starts.iter().skip(first).take_while(|s| s.at <= turn.last_start);
        let mut sessions: Vec<SessionRef> = Vec::new();
        for session in parts.flat_map(|s| s.sessions.iter()) {
            merge(&mut sessions, session.clone());
        }
        // Two: another Agent ran inside this one, or the user changed session
        // within the Turn. Which of them it counts cannot be told.
        let [session] = sessions.as_slice() else {
            return Err(format!("{} sessions in the Turn", sessions.len()));
        };
        if session.agent != agent {
            return Err("another Agent's session".into());
        }
        let taken = |s: &Start| match &s.mark {
            Mark::Taken(v) => Some(v.clone()),
            _ => None,
        };
        let next = pane.starts.iter().find(|s| s.at > turn.last_start);
        if needs_mark(agent) && next.is_some_and(|n| taken(n).is_none()) {
            return Err("the Turn's end was not marked".into());
        }
        Ok(Ask::Read {
            session: session.clone(),
            since_ago: now - turn.since,
            until_ago: next.map(|n| now - n.at),
            mark: taken(&pane.starts[first]),
            until_mark: next.and_then(taken),
        })
    }
}

/// The name [`crate::hook_route::session_id`] knows an event by; it looks at
/// these two only.
fn event_name(agent: &str, event: &str) -> String {
    match (agent, event) {
        ("vibe", "sessionstart") => "session_start".into(),
        ("copilot", "pretooluse") => "preToolUse".into(),
        _ => event.to_string(),
    }
}

fn merge(sessions: &mut Vec<SessionRef>, new: SessionRef) {
    let Some(old) = sessions.iter_mut().find(|s| s.agent == new.agent && s.id == new.id) else {
        sessions.push(new);
        return;
    };
    old.transcript = new.transcript.or(old.transcript.take());
    for s in new.subagents {
        if !old.subagents.contains(&s) {
            old.subagents.push(s);
        }
    }
    for p in new.prompts {
        if !old.prompts.contains(&p) {
            old.prompts.push(p);
        }
    }
}

/// Where a pane's Agent keeps its files: here, or in its Workspace's
/// container.
#[derive(Clone)]
pub struct Place {
    pub containers: Containers,
    pub workspace_id: Option<String>,
}

/// A container is asked a moment later than meant (`docker exec` takes a
/// while to start), so its times are set back by about that.
const EXEC_DELAY_MS: i64 = 250;
/// When Docker took longer than this, the Turn's ends are too far off.
const EXEC_LIMIT_MS: i64 = 1_000;

/// The answer out of what a container printed `elapsed` after it was asked.
fn from_container(printed: &str, elapsed: i64, timed: bool) -> Result<Value, Unknown> {
    let inside: Inside = serde_json::from_str(printed).map_err(|e| e.to_string())?;
    if timed && elapsed.saturating_sub(inside.took.max(0)) > EXEC_LIMIT_MS {
        return Err("Docker was too slow to know the Turn's times".into());
    }
    Ok(inside.answer)
}

impl Place {
    fn ask(&self, ask: &Ask) -> Result<Value, Unknown> {
        if let Some(ws) = &self.workspace_id {
            let inside = match ask.clone() {
                Ask::Read { session, since_ago, until_ago, mark, until_mark } => Ask::Read {
                    session,
                    since_ago: since_ago + EXEC_DELAY_MS,
                    until_ago: until_ago.map(|ago| ago + EXEC_DELAY_MS),
                    mark,
                    until_mark,
                },
                mark => mark,
            };
            let text = serde_json::to_string(&inside).map_err(|e| e.to_string())?;
            let asked = std::time::Instant::now();
            if let Some(printed) = self.containers.turn_tokens(ws, &text)? {
                let elapsed = i64::try_from(asked.elapsed().as_millis()).unwrap_or(i64::MAX);
                return from_container(&printed, elapsed, matches!(ask, Ask::Read { .. }));
            }
        }
        answer(ask, &HostHome::for_user(), now_ms())
    }
}

/// Take the marks asked for as Turns start. Each on its own thread, so a slow
/// container never holds up another pane's.
pub fn start_marking(
    turns: Arc<PaneTurns>,
    place_of: impl Fn(&str) -> Place + Send + 'static,
) {
    let (send, requests) = std::sync::mpsc::channel::<MarkRequest>();
    if turns.marker.set(send).is_err() {
        return;
    }
    std::thread::spawn(move || {
        for MarkRequest { pty_id, at, session } in requests {
            let (turns, place) = (turns.clone(), place_of(&pty_id));
            std::thread::spawn(move || {
                let mark = place.ask(&Ask::Mark { session });
                if let Err(why) = &mark {
                    log::debug!("[tokens] no mark for {pty_id}: {why}");
                }
                let in_time = now_ms() - at <= MARK_WITHIN_MS;
                turns.marked(&pty_id, at, mark.ok().filter(|_| in_time));
            });
        }
    });
}

/// How long to wait before each try. An Agent may write its last records a
/// moment after the hook that ends the Turn.
fn waits(agent: &str) -> &'static [u64] {
    match agent {
        // It waits up to two minutes for its Subagents first.
        "grok" => &[1_000, 2_000, 4_000, 8_000, 15_000, 30_000, 30_000, 30_000, 30_000],
        _ => &[700, 1_500, 2_500, 4_000, 6_000, 10_000],
    }
}

/// Seconds between the readings after the first saved one. An Agent may work
/// on after the hook that ended its Turn: Antigravity does when a Subagent it
/// did not wait for is done.
const LATER: &[u64] = &[30, 120, 300];

/// Read the tokens of a Turn just saved and give them to `save`, again when
/// more came in before the next Turn. In the background, unless the app is
/// quitting: then one try, now.
pub fn finish(
    turns: Arc<PaneTurns>,
    place: Place,
    (pty_id, agent): (String, String),
    turn: FinishedTurn,
    quitting: bool,
    save: impl Fn(&[ModelTokens]) + Send + 'static,
) {
    if !is_measured(&agent) {
        return;
    }
    let work = move || measure(&turns, &place, (&pty_id, &agent), &turn, quitting, save);
    if quitting {
        work();
    } else {
        std::thread::spawn(work);
    }
}

fn measure(
    turns: &PaneTurns,
    place: &Place,
    (pty_id, agent): (&str, &str),
    turn: &FinishedTurn,
    quitting: bool,
    save: impl Fn(&[ModelTokens]),
) {
    let waits = waits(agent);
    // Whether the next Turn had begun at the last reading: then it is final.
    let over = std::cell::Cell::new(false);
    let read = || -> Result<Option<Vec<ModelTokens>>, Unknown> {
        let ask = turns.question(pty_id, agent, turn, now_ms())?;
        over.set(matches!(ask, Ask::Read { until_ago: Some(_), .. }));
        parse_answer(&place.ask(&ask)?).map_err(|why| format!("{agent}: {why}"))
    };
    if quitting {
        match read() {
            Ok(Some(models)) => save(&models),
            other => log::debug!("[tokens] not measured at quit: {other:?}"),
        }
        return;
    }
    let saved = match settled(waits, read, std::thread::sleep) {
        Ok(models) => models,
        Err(why) => return log::debug!("[tokens] a Turn was not measured: {why}"),
    };
    save(&saved);
    follow(saved, read, || over.get(), save, std::thread::sleep);
}

/// Read again until the next Turn has begun, and save what changed. A reading
/// that fails keeps the numbers there are.
fn follow(
    mut saved: Vec<ModelTokens>,
    read: impl Fn() -> Result<Option<Vec<ModelTokens>>, Unknown>,
    over: impl Fn() -> bool,
    save: impl Fn(&[ModelTokens]),
    sleep: impl Fn(Duration),
) {
    for wait in LATER {
        if over() {
            return;
        }
        sleep(Duration::from_secs(*wait));
        if let Ok(Some(models)) = read() {
            if models != saved {
                save(&models);
                saved = models;
            }
        }
    }
}

/// Try until two tries in a row agree: then the Agent is done writing.
fn settled(
    waits: &[u64],
    mut read: impl FnMut() -> Result<Option<Vec<ModelTokens>>, Unknown>,
    sleep: impl Fn(Duration),
) -> Result<Vec<ModelTokens>, Unknown> {
    let mut last: Option<Vec<ModelTokens>> = None;
    let mut why = "no records".to_string();
    for wait in waits {
        sleep(Duration::from_millis(*wait));
        match read() {
            Ok(Some(models)) if last.as_ref() == Some(&models) => return Ok(models),
            Ok(Some(models)) => {
                last = Some(models);
                why = "still changing".into();
            }
            Ok(None) => (last, why) = (None, "no records".into()),
            Err(e) => (last, why) = (None, e),
        }
    }
    Err(why)
}

#[cfg(test)]
mod tests;
