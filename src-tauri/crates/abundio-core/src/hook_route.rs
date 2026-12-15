//! From an Agent's hook to the steps its pane's status takes (ADR-0062,
//! docs/plans/remote-hosts.md phase 6d): a port of the Window's
//! `agentHookMap.ts` (`routeHookEvent`, `mapHookEvent`,
//! `subagentRoute`, `mapOpenCodeV2Event`, `openCodeEventKey`,
//! `openCodeCancelGate`, `isTurnStartEvent`) and `agentSessionId.ts`. The
//! reasons for every rule are written there; this file keeps the same order
//! and the same tables, held to them by `fixtures/hookRoute.json`.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::status_machine::StatusEvent;

/// A hook's transition, spelled as the Window spells it (`HookTransition`,
/// where Working is `active`); [`HookTransition::status`] gives the
/// reducer's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookTransition {
    Active,
    Waiting,
    Ready,
    Idle,
    Error,
    ErrorMidTurn,
    Resume,
    Attach,
}

impl HookTransition {
    /// The status machine's transition.
    pub fn status(self) -> crate::status_machine::Transition {
        use crate::status_machine::Transition as T;
        match self {
            HookTransition::Active => T::Working,
            HookTransition::Waiting => T::Waiting,
            HookTransition::Ready => T::Ready,
            HookTransition::Idle => T::Idle,
            HookTransition::Error => T::Error,
            HookTransition::ErrorMidTurn => T::ErrorMidTurn,
            HookTransition::Resume => T::Resume,
            HookTransition::Attach => T::Attach,
        }
    }
}

/// One step a hook drives (`HookStep`). A transition and a Subagent step
/// also prove an Agent runs in the pane; a Session end and a Subagent's sign
/// of life, which can come late, never do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HookStep {
    Transition { transition: HookTransition, turn_start: bool },
    SubagentStarted {
        agent_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        listed: bool,
    },
    SubagentStopped { agent_id: String },
    SubagentsListed {
        agent_ids: Vec<String>,
        adds: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        partial: bool,
    },
    SubagentListMissing,
    SubagentSeen { agent_id: String, failing: bool },
    SubagentFailed,
    /// A session opened: the Agent runs here, and which conversation it is
    /// in. The status does not move.
    SessionStart,
    SessionEnd,
}

impl HookStep {
    /// The status machine's event for a Subagent step, at `now`; `None` for
    /// the others.
    pub fn subagent_event(&self, now: i64) -> Option<StatusEvent> {
        Some(match self.clone() {
            HookStep::SubagentStarted { agent_id, listed } => StatusEvent::SubagentStarted { agent_id, now, listed },
            HookStep::SubagentStopped { agent_id } => StatusEvent::SubagentStopped { agent_id, now },
            HookStep::SubagentsListed { agent_ids, adds, partial } => {
                StatusEvent::SubagentsListed { agent_ids, now, adds, partial }
            }
            HookStep::SubagentListMissing => StatusEvent::SubagentListMissing,
            HookStep::SubagentSeen { agent_id, failing } => StatusEvent::SubagentSeen { agent_id, now, failing },
            HookStep::SubagentFailed => StatusEvent::SubagentFailed,
            HookStep::Transition { .. } | HookStep::SessionStart | HookStep::SessionEnd => return None,
        })
    }
}

/// What routing decided (`HookRoute`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRoute {
    pub steps: Vec<HookStep>,
    pub open_code_cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<String>,
}

/// What a pane knows that routing reads (`HookRouteState`).
pub struct RouteState<'a> {
    pub has_subagent: &'a dyn Fn(&str) -> bool,
    pub subagents_running: bool,
    pub title_status_seen: bool,
    pub open_code_cancelled: bool,
}

/// A mapped transition, or the Session end ("sessionReset").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mapped {
    T(HookTransition),
    SessionReset,
}

use Mapped::{SessionReset, T};
use HookTransition::*;

fn table(agent: &str, event: &str) -> Option<Mapped> {
    let claude = |e: &str| match e {
        "UserPromptSubmit" => Some(T(Active)),
        "PermissionRequest" => Some(T(Waiting)),
        "Stop" => Some(T(Ready)),
        "StopFailure" => Some(T(Error)),
        "SessionEnd" => Some(SessionReset),
        _ => None,
    };
    match agent {
        "claude" | "qwen" => claude(event),
        "copilot" => match event {
            "userPromptSubmitted" => Some(T(Active)),
            "notification" => Some(T(Waiting)),
            "agentStop" => Some(T(Ready)),
            "errorOccurred" => Some(T(ErrorMidTurn)),
            "sessionEnd" => Some(SessionReset),
            _ => None,
        },
        "gemini" => match event {
            "BeforeAgent" => Some(T(Active)),
            "AfterAgent" => Some(T(Ready)),
            "Notification" => Some(T(Waiting)),
            "SessionEnd" => Some(SessionReset),
            _ => None,
        },
        "codex" => match event {
            "UserPromptSubmit" => Some(T(Active)),
            "PermissionRequest" => Some(T(Waiting)),
            "Stop" => Some(T(Ready)),
            _ => None,
        },
        "opencode" => match event {
            "session.status:busy" => Some(T(Active)),
            "session.status:retry" => Some(T(Resume)),
            "permission.updated" => Some(T(Waiting)),
            "permission.replied" => Some(T(Active)),
            "session.idle" => Some(T(Ready)),
            "session.error:MessageAbortedError" => Some(T(Idle)),
            "session.error" => Some(T(Error)),
            "session.deleted" => Some(SessionReset),
            _ => None,
        },
        "kimi" => match event {
            "UserPromptSubmit" => Some(T(Active)),
            "PermissionRequest" => Some(T(Waiting)),
            "PermissionResult" => Some(T(Active)),
            "Stop" => Some(T(Ready)),
            "StopFailure" => Some(T(Error)),
            "Interrupt" => Some(T(Idle)),
            "SessionEnd" => Some(SessionReset),
            _ => None,
        },
        "grok" => match event {
            "SessionStart" => Some(T(Attach)),
            "UserPromptSubmit" => Some(T(Active)),
            "Notification" => Some(T(Waiting)),
            "PreToolUse" => Some(T(Resume)),
            "PermissionDenied" => Some(T(Active)),
            "Stop" => Some(T(Ready)),
            "StopFailure" => Some(T(Error)),
            "SessionEnd" => Some(SessionReset),
            _ => None,
        },
        "vibe" => match event {
            "post_agent" => Some(T(Ready)),
            _ => None,
        },
        "agy" => match event {
            "SessionStart" => Some(T(Attach)),
            "PreInvocation" => Some(T(Active)),
            "PreInvocation:next" => Some(T(Resume)),
            "PreToolUse" => Some(T(Waiting)),
            "PostToolUse" => Some(T(Active)),
            "Stop" => Some(T(Ready)),
            "Stop:ERROR" => Some(T(Error)),
            "Stop:USER_CANCELED" => Some(T(Idle)),
            _ => None,
        },
        _ => None,
    }
}

const COPILOT_WAITING_TOOLS: [&str; 2] = ["exit_plan_mode", "ask_user"];
const GROK_BLOCKING_PROMPT_MESSAGES: [&str; 2] = ["Plan approval requested", "Diff review requested"];

/// A payload field, if it is a string (empty included, as `typeof === "string"`).
fn field<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}

/// A non-empty string field (`str()` in the Window).
fn nonempty<'a>(p: Option<&'a Value>, key: &str) -> Option<&'a str> {
    p?.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// `mapHookEvent`.
fn map_hook_event(agent: &str, event: &str, p: &Value) -> Option<Mapped> {
    if agent == "grok" && event == "Notification" && field(p, "notificationType") == Some("permission_prompt") {
        let message = field(p, "message");
        if !message.is_some_and(|m| GROK_BLOCKING_PROMPT_MESSAGES.contains(&m)) {
            let mode = field(p, "permissionMode");
            if matches!(mode, Some("auto" | "bypassPermissions")) {
                return Some(T(Resume));
            }
            if mode == Some("plan") && message == Some("Tool permission requested") {
                return Some(T(Resume));
            }
        }
    }
    if agent == "grok" && event == "Stop" {
        return Some(match field(p, "reason") {
            Some("cancelled") => T(Idle),
            Some("error") => T(Error),
            _ => T(Ready),
        });
    }
    if agent == "copilot"
        && event == "preToolUse"
        && field(p, "toolName").is_some_and(|t| COPILOT_WAITING_TOOLS.contains(&t))
    {
        return Some(T(Waiting));
    }
    table(agent, event).or_else(|| match event.find(':') {
        Some(i) if i > 0 => table(agent, &event[..i]),
        _ => None,
    })
}

/// `isTurnStartEvent`.
fn is_turn_start(agent: &str, event: &str) -> bool {
    match agent {
        "claude" | "qwen" | "kimi" | "codex" | "grok" => event == "UserPromptSubmit",
        "copilot" => event == "userPromptSubmitted",
        "gemini" => event == "BeforeAgent",
        "opencode" => event == "session.status:busy",
        "agy" => event == "PreInvocation",
        _ => false,
    }
}

/// `openCodeEventKey`.
fn open_code_event_key(event: &str, p: &Value) -> String {
    let inner = |outer: &str, key: &str| nonempty(p.get(outer), key).map(str::to_string);
    match event {
        "session.status" => inner("status", "type").map_or(event.to_string(), |t| format!("{event}:{t}")),
        "session.error" => inner("error", "name").map_or(event.to_string(), |n| format!("{event}:{n}")),
        _ => event.to_string(),
    }
}

/// `agyEventKey`: `PreInvocation:next` after a Turn's first model call,
/// `Stop:<terminationReason>` for a Stop that says why.
fn agy_event_key(event: &str, p: &Value) -> String {
    match event {
        "PreInvocation" => match p.get("invocationNum").and_then(Value::as_f64) {
            Some(n) if n > 0.0 => "PreInvocation:next".to_string(),
            _ => event.to_string(),
        },
        "Stop" => match nonempty(Some(p), "terminationReason") {
            Some(reason) => format!("Stop:{reason}"),
            None => event.to_string(),
        },
        _ => event.to_string(),
    }
}

/// An Antigravity Subagent's conversation: its own id under a different
/// `rootConversationId`.
fn agy_subagent_id(p: &Value) -> Option<&str> {
    let own = nonempty(Some(p), "conversationId")?;
    let root = nonempty(Some(p), "rootConversationId")?;
    (own != root).then_some(own)
}

/// What a hook means for the pane's Subagents (`SubagentRoute`).
struct SubagentRoute {
    steps: Vec<HookStep>,
    /// The hook goes on to the pane's own rules after these steps.
    pass: bool,
}

/// These steps are all the hook means; none for a Subagent's own hook that
/// must not drive the pane.
fn only(steps: Vec<HookStep>) -> Option<SubagentRoute> {
    Some(SubagentRoute { steps, pass: false })
}

fn started(id: &str) -> Option<SubagentRoute> {
    only(vec![HookStep::SubagentStarted { agent_id: id.to_string(), listed: false }])
}

fn stopped(id: &str) -> Option<SubagentRoute> {
    only(vec![HookStep::SubagentStopped { agent_id: id.to_string() }])
}

fn seen(id: &str, failing: bool) -> Option<SubagentRoute> {
    only(vec![HookStep::SubagentSeen { agent_id: id.to_string(), failing }])
}

/// States in an Agent's own list that mean the work is over (`ENDED`).
const ENDED: &[&str] = &["completed", "failed", "cancelled", "canceled", "killed", "stopped", "paused"];
/// Entries in such a list that never run Subagents (`RUNS_NO_SUBAGENTS`).
const RUNS_NO_SUBAGENTS: &[&str] = &["shell", "monitor"];

/// The Subagents an Agent's own list says it runs, and whether it may leave
/// some out; `None` when there is none or it cannot be read
/// (`listedSubagents`).
fn listed_subagents(list: Option<&Value>) -> Option<(Vec<String>, bool)> {
    let mut ids = Vec::new();
    let mut partial = false;
    for entry in list?.as_array()? {
        let entry = Some(entry);
        let id = nonempty(entry, "id")?;
        if nonempty(entry, "status").is_some_and(|s| ENDED.contains(&s)) {
            continue;
        }
        match nonempty(entry, "type").unwrap_or("subagent") {
            "subagent" => ids.push(id.to_string()),
            other => partial |= !RUNS_NO_SUBAGENTS.contains(&other),
        }
    }
    Some((ids, partial))
}

/// A value that is there and not `null` (`??` in the Window).
fn present<'a>(p: &'a Value, key: &str) -> Option<&'a Value> {
    p.get(key).filter(|v| !v.is_null())
}

/// `listingAgentRoute`: Claude Code, Qwen Code and Grok Build.
fn listing_agent(event: &str, p: &Value) -> Option<SubagentRoute> {
    let id = ["agent_id", "agentId", "subagentId"].iter().find_map(|key| nonempty(Some(p), key));
    let listed = listed_subagents(present(p, "background_tasks").or_else(|| present(p, "backgroundTasks")));
    match event {
        "SubagentStart" => {
            let agent_id = id?.to_string();
            only(vec![HookStep::SubagentStarted { agent_id, listed: true }])
        }
        "SubagentStop" => {
            let mut steps = Vec::new();
            if let Some(id) = id {
                steps.push(HookStep::SubagentStopped { agent_id: id.to_string() });
            }
            if let Some((mut agent_ids, _)) = listed {
                agent_ids.retain(|other| Some(other.as_str()) != id);
                steps.push(HookStep::SubagentsListed { agent_ids, adds: false, partial: false });
            }
            if steps.is_empty() {
                return None;
            }
            only(steps)
        }
        "Stop" => {
            let step = match listed {
                Some((agent_ids, partial)) => HookStep::SubagentsListed { agent_ids, adds: true, partial },
                None if field(p, "reason") == Some("shutdown") => return None,
                None => HookStep::SubagentListMissing,
            };
            Some(SubagentRoute { steps: vec![step], pass: true })
        }
        _ => None,
    }
}

/// `COPILOT_FAILED_NOTICE`.
static COPILOT_FAILED_NOTICE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"^<system_notification>\s*Agent "[^\n]*" \([^\n]*\) has failed\."#).expect("valid")
});

/// Whose transcript a Kimi Code hook names (`KIMI_TRANSCRIPT`): `main`, or a
/// Subagent's folder.
fn kimi_transcript(p: &Value) -> Option<&str> {
    let mut parts = nonempty(Some(p), "transcript_path")?.rsplit(['/', '\\']);
    let file = parts.next()?;
    let whose = parts.next()?;
    let under_agents = parts.next() == Some("agents") && parts.next().is_some();
    (under_agents && !file.is_empty() && !whose.is_empty()).then_some(whose)
}

/// `subagentRoute`.
fn subagent_route(agent: &str, event: &str, p: &Value, state: &RouteState) -> Option<SubagentRoute> {
    let text = |key: &str| nonempty(Some(p), key);
    match agent {
        "claude" | "qwen" => listing_agent(event, p),
        "grok" => {
            if matches!(event, "SubagentStart" | "SubagentStop") || text("subagentType").is_none() {
                return listing_agent(event, p);
            }
            match event {
                "Notification" | "PreToolUse" => None,
                "PermissionDenied" => only(transition_steps(T(Resume), false)),
                // A failed Subagent sends no stop. Its session has its id.
                "SessionEnd" => text("sessionId").map_or_else(|| only(vec![]), stopped),
                _ => only(vec![]),
            }
        }
        "codex" => {
            let id = text("agent_id");
            match event {
                "SubagentStart" => started(id?),
                "SubagentStop" => stopped(id?),
                "PostToolUse" if text("tool_name").is_some_and(|t| t.ends_with("close_agent")) => {
                    stopped(nonempty(p.get("tool_input"), "target")?)
                }
                "PermissionRequest" => None,
                // More work for one that had stopped comes with no new start.
                "UserPromptSubmit" => started(id?),
                _ => seen(id?, false),
            }
        }
        "copilot" => {
            let id = text("agentId");
            let named = id.or_else(|| text("agentName"));
            match event {
                "subagentStart" => return started(named?),
                "subagentStop" => return stopped(named?),
                _ => {}
            }
            let Some(id) = id else {
                let notice = event == "userPromptSubmitted"
                    && text("prompt").is_some_and(|t| COPILOT_FAILED_NOTICE.is_match(t));
                return notice.then(|| SubagentRoute { steps: vec![HookStep::SubagentFailed], pass: true });
            };
            let asks = event == "notification"
                || event == "preToolUse" && text("toolName").is_some_and(|t| COPILOT_WAITING_TOOLS.contains(&t));
            if asks {
                return None;
            }
            if event == "userPromptSubmitted" {
                return started(id); // as for Codex
            }
            seen(id, event == "errorOccurred")
        }
        "kimi" => match event {
            "PreToolUse" | "PostToolUse" | "PostToolUseFailure" => {
                let call = text("tool_call_id").filter(|_| matches!(text("tool_name"), Some("Agent" | "AgentSwarm")))?;
                if event == "PreToolUse" {
                    started(call)
                } else {
                    stopped(call)
                }
            }
            "Stop" if kimi_transcript(p).is_some_and(|whose| whose != "main") => only(vec![]),
            "StopFailure" | "Interrupt" if state.subagents_running => only(vec![]),
            _ => None,
        },
        "vibe" => text("parent_session_id").and_then(|_| only(vec![])),
        "agy" => agy_subagent_id(p).and_then(|_| only(vec![])),
        "opencode" => {
            let info = p.get("info");
            if event == "session.created" || event == "session.updated" {
                let id = nonempty(info, "id")?;
                return nonempty(info, "parentID").and_then(|_| started(id));
            }
            let id = text("sessionID").or_else(|| nonempty(info, "id"))?;
            if !(state.has_subagent)(id) {
                return None;
            }
            match event {
                "session.idle" | "session.error" | "session.deleted" => stopped(id),
                "permission.updated" => None,
                "permission.replied" => only(transition_steps(T(Resume), false)),
                _ => seen(id, false),
            }
        }
        _ => None,
    }
}

fn transition_steps(m: Mapped, turn_start: bool) -> Vec<HookStep> {
    match m {
        SessionReset => vec![HookStep::SessionEnd],
        T(transition) => vec![HookStep::Transition { transition, turn_start }],
    }
}

const OPENCODE_V2_SHOWN: &str = "abundio.session.shown";
const OPENCODE_V2_SUBAGENTS: &str = "abundio.subagents";

/// The plugin's list of running Subagents in a 2.x message, if it has one.
fn opencode_list(p: &Value) -> Option<HookStep> {
    let (agent_ids, partial) = listed_subagents(p.get("subagents"))?;
    Some(HookStep::SubagentsListed { agent_ids, adds: true, partial })
}

/// `mapOpenCodeV2Event`, as steps; `None` when it maps to nothing.
fn open_code_v2(event: &str, p: &Value) -> Option<Vec<HookStep>> {
    if event == OPENCODE_V2_SHOWN {
        let running = p.get("running") == Some(&Value::Bool(true));
        let waiting = running && p.get("waiting") == Some(&Value::Bool(true));
        let mut steps = vec![HookStep::SessionEnd];
        if running {
            steps.extend(transition_steps(T(Active), false));
        }
        if waiting {
            steps.extend(transition_steps(T(Waiting), false));
        }
        // In one message with the switch, or the switch could wipe it.
        steps.extend(opencode_list(p));
        return Some(steps);
    }
    if event == OPENCODE_V2_SUBAGENTS {
        return opencode_list(p).map(|step| vec![step]);
    }
    let scope = field(p, "scope");
    if scope == Some("self") {
        let m = match event {
            "session.execution.started" => T(Active),
            "permission.asked" | "form.created" => T(Waiting),
            "permission.replied" | "form.replied" | "form.cancelled" => T(Active),
            "session.execution.succeeded" => T(Ready),
            "session.execution.failed" => T(Error),
            "session.execution.interrupted" => T(Idle),
            "session.retry.scheduled" => T(Resume),
            "session.deleted" => SessionReset,
            _ => return None,
        };
        return Some(transition_steps(m, event == "session.execution.started"));
    }
    if scope != Some("child") {
        return None;
    }
    let id = nonempty(Some(p), "sessionID")?.to_string();
    match event {
        "session.execution.started" => Some(vec![HookStep::SubagentStarted { agent_id: id, listed: true }]),
        "session.execution.succeeded"
        | "session.execution.failed"
        | "session.execution.interrupted"
        | "session.deleted" => Some(vec![HookStep::SubagentStopped { agent_id: id }]),
        "permission.asked" | "form.created" => Some(transition_steps(T(Waiting), false)),
        "permission.replied" | "form.replied" | "form.cancelled" => Some(transition_steps(T(Resume), false)),
        _ => None,
    }
}

/// Agents whose Working and Waiting come from their terminal title
/// (`hasTitleStatus`, ADR-0047).
fn has_title_status(agent: &str) -> bool {
    crate::title_status::has_title_status(agent)
}

/// `vibeSessionStep`: Vibe's session hooks, which only a main session fires.
fn vibe_session_step(event: &str, p: &Value) -> Option<HookStep> {
    match event {
        "session_start" => Some(HookStep::SessionStart),
        "session_end" if field(p, "reason") == Some("exit") => Some(HookStep::SessionEnd),
        _ => None,
    }
}

/// `lumoStep`: Lumo's hooks only tell which session the pane is in. Its
/// status comes from its Progress status; what `turn_end` adds to that is
/// decided where both are heard (`hook_apply.rs`, ADR-0091).
fn lumo_step(event: &str) -> Option<HookStep> {
    match event {
        "session_start" | "user_prompt" | "turn_end" => Some(HookStep::SessionStart),
        "session_end" => Some(HookStep::SessionEnd),
        _ => None,
    }
}

/// `routeHookEvent`. `payload` is the parsed hook JSON (`Null` when it was
/// not JSON).
pub fn route(agent: &str, event: &str, payload: &Value, state: &RouteState) -> HookRoute {
    let keep = state.open_code_cancelled;
    let done = |steps: Vec<HookStep>, cancelled: bool, dropped: Option<&str>| HookRoute {
        steps,
        open_code_cancelled: cancelled,
        dropped: dropped.map(str::to_string),
    };
    if agent == "opencode" && payload.get("v") == Some(&Value::from(2)) {
        return match open_code_v2(event, payload) {
            Some(steps) => done(steps, keep, None),
            None => done(vec![], keep, Some("unmapped")),
        };
    }
    if agent == "vibe" {
        if let Some(step) = vibe_session_step(event, payload) {
            return done(vec![step], keep, None);
        }
    }
    if agent == "lumo" {
        return match lumo_step(event) {
            Some(step) => done(vec![step], keep, None),
            None => done(vec![], keep, Some("unmapped")),
        };
    }
    let mut steps = match subagent_route(agent, event, payload, state) {
        Some(route) if !route.pass => return done(route.steps, keep, None),
        Some(route) => route.steps,
        None => vec![],
    };
    if has_title_status(agent) && !state.title_status_seen {
        return done(vec![], keep, Some("no_title_status"));
    }
    let key = match agent {
        "opencode" => open_code_event_key(event, payload),
        "agy" => agy_event_key(event, payload),
        _ => event.to_string(),
    };
    let Some(mapped) = map_hook_event(agent, &key, payload) else {
        return done(vec![], keep, Some("unmapped"));
    };
    let mut cancelled = keep;
    if agent == "opencode" {
        // `openCodeCancelGate`.
        if key == "session.error:MessageAbortedError" {
            cancelled = true;
        } else if key == "session.idle" && keep {
            return done(vec![], false, Some("cancel_gate"));
        } else if key == "session.status:busy" {
            cancelled = false;
        }
    }
    steps.extend(transition_steps(mapped, is_turn_start(agent, &key)));
    done(steps, cancelled, None)
}

/// The Agent's own id for its conversation, from a hook payload
/// (`agentSessionIdFrom`): what a Session resume reopens (ADR-0050).
pub fn session_id(agent: &str, event: &str, payload: &Value) -> Option<String> {
    if !payload.is_object() {
        return None;
    }
    let p = Some(payload);
    let id = match agent {
        "claude" | "gemini" | "codex" | "qwen" | "kimi" | "lumo" => nonempty(p, "session_id"),
        // A rewound session has a parent too, but no Subagent fires this one.
        "vibe" if event == "session_start" => nonempty(p, "session_id"),
        "vibe" => match nonempty(p, "parent_session_id") {
            Some(_) => None,
            None => nonempty(p, "session_id"),
        },
        // A Subagent's own hooks carry its own session here.
        "copilot" if event == "preToolUse" || nonempty(p, "agentId").is_some() => None,
        "grok" if nonempty(p, "subagentType").is_some() => None,
        "copilot" | "grok" => nonempty(p, "sessionId"),
        "agy" => match agy_subagent_id(payload) {
            Some(_) => None,
            None => nonempty(p, "conversationId"),
        },
        "opencode" if payload.get("v") == Some(&Value::from(2)) && field(payload, "scope") == Some("self") => {
            nonempty(p, "sessionID")
        }
        _ => None,
    };
    id.map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Expected {
        #[serde(flatten)]
        route: HookRoute,
        session_id: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        agent: String,
        event: String,
        payload: Value,
        live: Vec<String>,
        title_status_seen: bool,
        open_code_cancelled: bool,
        expected: Expected,
    }

    #[derive(Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }

    #[test]
    fn routes_every_case_as_the_window_does() {
        let raw = include_str!("../../../../src/lib/__tests__/fixtures/hookRoute.json");
        let fixture: Fixture = serde_json::from_str(raw).unwrap();
        assert!(fixture.cases.len() > 2000);
        for c in &fixture.cases {
            let live = |id: &str| c.live.iter().any(|l| l == id);
            let got = route(
                &c.agent,
                &c.event,
                &c.payload,
                &RouteState {
                    has_subagent: &live,
                    subagents_running: !c.live.is_empty(),
                    title_status_seen: c.title_status_seen,
                    open_code_cancelled: c.open_code_cancelled,
                },
            );
            let what = format!("{} {} {}", c.agent, c.event, c.payload);
            assert_eq!(got, c.expected.route, "{what}");
            assert_eq!(session_id(&c.agent, &c.event, &c.payload), c.expected.session_id, "{what}");
        }
    }
}
