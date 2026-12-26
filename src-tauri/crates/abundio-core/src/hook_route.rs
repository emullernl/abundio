//! From an Agent's hook to the steps its pane's status takes
//! (docs/plans/agent-hooks-status-integration.md): which events mean what,
//! per Agent, and why. The only copy of these rules (ADR-0063);
//! `hook_apply.rs` applies the steps where the PTY runs.

use std::sync::LazyLock;

use serde_json::Value;

use crate::status_machine::StatusEvent;
use crate::status_store::BackgroundWork;

/// A hook's transition; [`HookTransition::status`] gives the status
/// machine's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookTransition {
    /// Working.
    Active,
    Waiting,
    Ready,
    /// The user cancelled the Turn (Kimi's `Interrupt`). Not Ready: the user
    /// just acted in the pane, so nothing is unacknowledged, and a cancel is
    /// not a clean finish (GLOSSARY.md, Ready).
    Idle,
    /// A **Turn failure** (ADR-0026): the Turn ended in failure, so
    /// acknowledging the red icon lands on Idle and drops live Subagents.
    Error,
    /// A **Mid-turn failure** (ADR-0026): something inside the Turn failed
    /// and the Agent kept generating, so acknowledging it goes back to
    /// Working or Waiting, and the Turn can still end Ready.
    ErrorMidTurn,
    /// The Agent is provably not blocked (a tool is executing): lifts Waiting
    /// to Working and does nothing otherwise. Unlike `Active` it never resets
    /// the Working window or drops a Subagent-held Stop, so it is safe for
    /// events that come with every tool call.
    Resume,
    /// Hooks are live in this PTY: silences the output heuristic and moves
    /// nothing, for events that fire before any work starts.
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

/// One step a hook drives. A transition and a Subagent step
/// also prove an Agent runs in the pane; a Session end and a Subagent's sign
/// of life, which can come late, never do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookStep {
    Transition { transition: HookTransition, turn_start: bool },
    SubagentStarted {
        agent_id: String,
        listed: bool,
    },
    SubagentStopped { agent_id: String },
    SubagentsListed {
        agent_ids: Vec<String>,
        adds: bool,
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

/// What routing decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRoute {
    pub steps: Vec<HookStep>,
    /// The new OpenCode 1.x cancel flag.
    pub open_code_cancelled: bool,
    /// Why nothing happens, when nothing does (for the debug log).
    pub dropped: Option<String>,
}

/// What a pane knows that routing reads.
pub struct RouteState<'a> {
    /// Whether this Subagent of the pane is live.
    pub has_subagent: &'a dyn Fn(&str) -> bool,
    /// Any Subagent is live.
    pub subagents_running: bool,
    /// The Agent's terminal title has shown a Title status (ADR-0047).
    pub title_status_seen: bool,
    /// OpenCode 1.x: the last Turn was cancelled.
    pub open_code_cancelled: bool,
}

/// A mapped transition, or the **Session end**.
///
/// A Session end means the *session* ended, not the process: Claude Code and
/// Copilot both fire it on `/clear`, which starts a new session in the same
/// process, and Copilot says `reason: "user_exit"` for `/clear` and `/exit`
/// alike, so the payload cannot tell them apart. It closes the open Turn and
/// must never drop agent mode: that belongs to the Agent process exiting, as
/// the pane's shell reports it. Known gap: an Agent run from a nested shell
/// (`nix develop`, a typed `bash`) stays in agent mode until that inner shell
/// exits, since only its exit is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mapped {
    T(HookTransition),
    SessionReset,
}

use Mapped::{SessionReset, T};
use HookTransition::*;

/// OpenCode 1.x. Every name must exist in the 1.x SDK's Event union (a test
/// holds it to that), after four made-up names went unnoticed for months. A
/// name with a `:` is built by [`open_code_event_key`] from the payload; see
/// docs/plans/opencode-event-vocabulary.md. `session.status:idle` is left out,
/// so that `session.idle` alone means Ready, and so is `message.updated`,
/// which fires after the end of a Turn and would bring it back to Working.
const OPENCODE_V1: &[(&str, Mapped)] = &[
    // A Turn start: once per Turn, not once per streamed token.
    ("session.status:busy", T(Active)),
    // A retry between attempts: never blocked on the user.
    ("session.status:retry", T(Resume)),
    // `Permission` has no status field: the event IS "a permission was asked".
    ("permission.updated", T(Waiting)),
    ("permission.replied", T(Active)),
    ("session.idle", T(Ready)),
    // A user cancel is not a failure (as Kimi's `Interrupt`).
    ("session.error:MessageAbortedError", T(Idle)),
    ("session.error", T(Error)),
    ("session.deleted", SessionReset),
];

/// OpenCode 2.x events of the on-screen session; the names a Subagent's
/// events are read by are among them. `session.idle` and `session.status` are
/// left out: `session.execution.*` says how a Turn ended, and neither fired
/// in the live probe. A test holds every name to the 2.x SDK and to what our
/// plugin forwards (`agent_hooks.rs`).
const OPENCODE_V2_SELF: &[(&str, Mapped)] = &[
    ("session.execution.started", T(Active)),
    ("permission.asked", T(Waiting)),
    ("form.created", T(Waiting)),
    ("permission.replied", T(Active)),
    ("form.replied", T(Active)),
    ("form.cancelled", T(Active)),
    ("session.execution.succeeded", T(Ready)),
    ("session.execution.failed", T(Error)),
    ("session.execution.interrupted", T(Idle)),
    ("session.retry.scheduled", T(Resume)),
    ("session.deleted", SessionReset),
];

fn look_up(table: &[(&str, Mapped)], event: &str) -> Option<Mapped> {
    table.iter().find(|(name, _)| *name == event).map(|(_, mapped)| *mapped)
}

/// What each Agent's own event names mean.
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
        // Qwen Code forked from Gemini CLI but took over Claude-style hooks
        // (docs/plans/subagent-aware-status.md).
        "claude" | "qwen" => claude(event),
        "copilot" => match event {
            "userPromptSubmitted" => Some(T(Active)),
            // Provisioned for `permission_prompt` only (agent_hooks.rs), so
            // each one is a real prompt. `permissionRequest` fires for every
            // permission-gated tool, even on autopilot (ADR-0015).
            "notification" => Some(T(Waiting)),
            // No `preToolUse` here: see COPILOT_WAITING_TOOLS.
            "agentStop" => Some(T(Ready)),
            // Copilot reports the failure and keeps generating; an
            // `agentStop` always follows (ADR-0026).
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
        "opencode" => look_up(OPENCODE_V1, event),
        // Claude's vocabulary plus two events Claude lacks: the prompt was
        // answered (likely on a deny too, which the Stop that follows
        // corrects), and the user cancelled the Turn.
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
        // Grok Build has Claude's hook schema, without PermissionRequest
        // (checked in github.com/xai-org/grok-build).
        "grok" => match event {
            // ~100 ms after launch, before the welcome screen's animated logo
            // (8-10 KB redraws) can look like work to the output heuristic.
            "SessionStart" => Some(T(Attach)),
            "UserPromptSubmit" => Some(T(Active)),
            // Provisioned for the two blocking types only (permission_prompt,
            // elicitation_dialog); see `map_hook_event` for the prompts that
            // resolve themselves.
            "Notification" => Some(T(Waiting)),
            // Nothing says a permission was granted. This fires BEFORE the
            // permission gate, so it lifts the previous tool's stale Waiting,
            // never its own.
            "PreToolUse" => Some(T(Resume)),
            // After the deny: the Turn goes on.
            "PermissionDenied" => Some(T(Active)),
            "Stop" => Some(T(Ready)),
            "StopFailure" => Some(T(Error)),
            "SessionEnd" => Some(SessionReset),
            _ => None,
        },
        // For a Vibe that shows no Program status (ADR-0090): Working and
        // Waiting come from its title, and this says the Turn *finished*,
        // which the title cannot tell from a cancel or failure (ADR-0047).
        // Its session hooks are `vibe_session_step`'s.
        "vibe" => match event {
            "post_agent" => Some(T(Ready)),
            _ => None,
        },
        // Antigravity, by `agy_event_key`. No hook fires while an approval
        // prompt waits (that is a Screen status, ADR-0070), and there is no
        // Session end hook.
        "agy" => match event {
            "SessionStart" => Some(T(Attach)),
            "PreInvocation" => Some(T(Active)),
            // Only lifts a stale Waiting.
            "PreInvocation:next" => Some(T(Resume)),
            // Both tool hooks are provisioned for `ask_question` alone: the
            // question opens, and is answered.
            "PreToolUse" => Some(T(Waiting)),
            "PostToolUse" => Some(T(Active)),
            // Every other reason, the `MAX_*` limits included, handed control
            // back.
            "Stop" => Some(T(Ready)),
            "Stop:ERROR" => Some(T(Error)),
            "Stop:USER_CANCELED" => Some(T(Idle)),
            _ => None,
        },
        _ => None,
    }
}

/// Copilot tools that ARE a prompt: running one shows a plan or a question and
/// waits. Copilot sends no `notification` for them; its `preToolUse` is
/// provisioned for exactly these.
const COPILOT_WAITING_TOOLS: [&str; 2] = ["exit_plan_mode", "ask_user"];
/// Messages of the Grok prompts sent as a dialog is on screen: they block in
/// every permission mode. The other one, "Tool permission requested", is sent
/// before the permission resolves and often resolves itself.
const GROK_BLOCKING_PROMPT_MESSAGES: [&str; 2] = ["Plan approval requested", "Diff review requested"];

/// A payload field, if it is a string (empty included, as `typeof === "string"`).
fn field<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}

/// A non-empty string field.
fn nonempty<'a>(p: Option<&'a Value>, key: &str) -> Option<&'a str> {
    p?.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// What an event means for the pane itself, or `None` when it drives nothing.
/// `event` may be a compound key (`session.error:APIError`); one with no entry
/// of its own falls back to its base event.
fn map_hook_event(agent: &str, event: &str, p: &Value) -> Option<Mapped> {
    // Grok sends this notification BEFORE the permission resolves, and nothing
    // after an approval, so a prompt that resolves itself would leave the pane
    // Waiting for the whole tool run:
    // - `auto` (a classifier decides) and `bypassPermissions`: nearly all do.
    // - `plan`: reads and searches, most of a planning Turn, always do. Only
    //   when the message confirms it, so an older Grok without one keeps
    //   Waiting.
    // Known trade-off: a real tool prompt in these modes has the same message
    // and shows Working; the idle backstop then flips it to Ready.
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
    // One Stop for a finished, cancelled and failed Turn. After a failure it
    // comes AFTER StopFailure, so Ready would overwrite the Error.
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

/// Whether an event means **a new Turn may begin**. Not "every event that maps
/// to Working": the permission replies (`PermissionResult`, `PermissionDenied`,
/// `permission.replied`) resume a Turn, and counting them would open one timed
/// from an answer (ADR-0027). OpenCode 1.x has no prompt-submitted hook, so its
/// Turn start is its status turning busy; 2.x has its own (`open_code_v2`).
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

/// OpenCode 1.x: the event name with what its payload says folded in
/// (`session.status:<type>`, `session.error:<name>`), so the table stays one of
/// plain names. `APIError` is that error's literal name. After
/// [`subagent_route`], which reads the raw names.
fn open_code_event_key(event: &str, p: &Value) -> String {
    let inner = |outer: &str, key: &str| nonempty(p.get(outer), key).map(str::to_string);
    match event {
        "session.status" => inner("status", "type").map_or(event.to_string(), |t| format!("{event}:{t}")),
        "session.error" => inner("error", "name").map_or(event.to_string(), |n| format!("{event}:{n}")),
        _ => event.to_string(),
    }
}

/// Antigravity's key: `PreInvocation:next` after a Turn's first model call,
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

/// What a hook means for the pane's Subagents.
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

/// States in an Agent's own list that mean the work is over. Any other counts
/// as still to do: Claude Code lists work that is yet to start as well.
const ENDED: &[&str] = &["completed", "failed", "cancelled", "canceled", "killed", "stopped", "paused"];
/// Entries in such a list that never run Subagents themselves.
const RUNS_NO_SUBAGENTS: &[&str] = &["shell", "monitor"];

/// The entries of an Agent's own list that have not ended. `None` when there
/// is no list or it cannot be read.
fn not_ended(list: Option<&Value>) -> Option<Vec<&Value>> {
    let entries = list?.as_array()?;
    if entries.iter().any(|e| nonempty(Some(e), "id").is_none()) {
        return None;
    }
    let ended = |e: &Value| nonempty(Some(e), "status").is_some_and(|s| ENDED.contains(&s));
    Some(entries.iter().filter(|e| !ended(e)).collect())
}

/// An Agent's own list of what still runs, under either name.
fn background_list(p: &Value) -> Option<&Value> {
    present(p, "background_tasks").or_else(|| present(p, "backgroundTasks"))
}

/// What an Agent says of its **Background work** as its Turn ends; `None` for
/// any other hook. A wake-up it scheduled for itself is in a list of its own,
/// and one that is missing says nothing. Qwen Code's list seems to hold
/// Subagents only, so an empty one proves nothing there.
pub fn background_work(agent: &str, event: &str, p: &Value) -> Option<BackgroundWork> {
    let own_turn_end = event == "Stop" && nonempty(Some(p), "subagentType").is_none();
    if !own_turn_end || !matches!(agent, "claude" | "qwen" | "grok") {
        return None;
    }
    let wakes_itself = ["session_crons", "sessionCrons", "crons"]
        .iter()
        .any(|key| p.get(key).and_then(Value::as_array).is_some_and(|list| !list.is_empty()));
    Some(match not_ended(background_list(p)) {
        _ if wakes_itself => BackgroundWork::Runs,
        Some(running) if !running.is_empty() => BackgroundWork::Runs,
        Some(_) if agent != "qwen" => BackgroundWork::Nothing,
        _ => BackgroundWork::Unknown,
    })
}

/// The Subagents an Agent's own list says it runs, and whether it may leave
/// some out, because other work in it can run Subagents the list does not name
/// (a workflow). `None` when there is no list or it cannot be read: that is
/// unknown, never "none".
fn listed_subagents(list: Option<&Value>) -> Option<(Vec<String>, bool)> {
    let mut ids = Vec::new();
    let mut partial = false;
    for entry in not_ended(list)? {
        let entry = Some(entry);
        let id = nonempty(entry, "id")?;
        match nonempty(entry, "type").unwrap_or("subagent") {
            "subagent" => ids.push(id.to_string()),
            other => partial |= !RUNS_NO_SUBAGENTS.contains(&other),
        }
    }
    Some((ids, partial))
}

/// A value that is there and not `null`.
fn present<'a>(p: &'a Value, key: &str) -> Option<&'a Value> {
    p.get(key).filter(|v| !v.is_null())
}

/// Claude Code, Qwen Code and Grok Build: every `Stop` carries the Agent's
/// list of background work, and Claude Code's and Qwen Code's `SubagentStop`
/// too.
fn listing_agent(event: &str, p: &Value) -> Option<SubagentRoute> {
    let id = ["agent_id", "agentId", "subagentId"].iter().find_map(|key| nonempty(Some(p), key));
    let listed = listed_subagents(background_list(p));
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
            // The list still holds the one that is stopping. It only removes:
            // a Subagent that finished a moment ago must not come back.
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
                // Grok Build's last Stop, as its session shuts down, has none.
                None if field(p, "reason") == Some("shutdown") => return None,
                None => HookStep::SubagentListMissing,
            };
            Some(SubagentRoute { steps: vec![step], pass: true })
        }
        _ => None,
    }
}

/// Copilot tells its main Agent in a prompt that a background Subagent failed,
/// by a name the Subagent's own hooks do not carry.
static COPILOT_FAILED_NOTICE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"^<system_notification>\s*Agent "[^\n]*" \([^\n]*\) has failed\."#).expect("valid")
});

/// Whose transcript a Kimi Code hook names: `main`, or a Subagent's folder.
/// Only some hooks name one.
fn kimi_transcript(p: &Value) -> Option<&str> {
    let mut parts = nonempty(Some(p), "transcript_path")?.rsplit(['/', '\\']);
    let file = parts.next()?;
    let whose = parts.next()?;
    let under_agents = parts.next() == Some("agents") && parts.next().is_some();
    (under_agents && !file.is_empty() && !whose.is_empty()).then_some(whose)
}

/// What a hook says about the pane's Subagents (ADR-0022); `None` when that is
/// nothing, and the hook goes on to [`map_hook_event`].
///
/// A Subagent's own hooks reach the pane too, under the names of the main
/// Agent's. They never drive the pane, or a child finishing would flip it Ready
/// mid-Turn: at most they are a sign of life. The exception is a permission
/// request, which blocks on the user whoever asks it, and what lifts it. Each
/// Agent marks them differently (all recorded live in December 2026,
/// `fixtures/subagent_hooks.json`, except OpenCode 1.x):
///
/// - claude / qwen: [`listing_agent`]; no child hook reaches these events.
/// - grok: `subagentType` with no id. Its `SubagentStart`/`Stop` say
///   `subagentId`.
/// - codex: `agent_id`. A closed Subagent sends nothing; the main Agent's
///   `close_agent` tool call names it.
/// - copilot: `agentId`; before that existed, start and stop had only the name.
/// - kimi: `SubagentStart`/`Stop` have no id, so the calls of the `Agent` tool
///   are followed instead, each with its `tool_call_id`.
/// - vibe, agy, lumo: no Subagent start or stop exists, so they are not tracked.
/// - opencode (1.x): child sessions. `session.created`/`updated` with a
///   `parentID` is a start; after that the id in the live set tells a child's
///   events apart. It excludes known children rather than recognising the
///   pane's own session, because a resumed session may never announce its own
///   id. 2.x events are classified by the plugin itself (`open_code_v2`).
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
            // These never say whose they are. While Subagents run, staying busy
            // is the smaller mistake; a user's Esc still settles as a Cancel
            // check.
            "StopFailure" | "Interrupt" if state.subagents_running => only(vec![]),
            _ => None,
        },
        // Its Subagents are child sessions that inherit the parent's hooks, so
        // a child finishing fires `post_agent` too (ADR-0047).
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
                // Not Active, which would restart the Working window.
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

/// The 2.x plugin's own event when the session on screen changes.
const OPENCODE_V2_SHOWN: &str = "abundio.session.shown";
/// Its own list of the on-screen session's running Subagents: sent when it
/// changes, and once a minute while any run.
const OPENCODE_V2_SUBAGENTS: &str = "abundio.subagents";

/// The plugin's list of running Subagents in a 2.x message, if it has one.
fn opencode_list(p: &Value) -> Option<HookStep> {
    let (agent_ids, partial) = listed_subagents(p.get("subagents"))?;
    Some(HookStep::SubagentsListed { agent_ids, adds: true, partial })
}

/// The steps of an OpenCode 2.x hook (ADR-0045,
/// docs/plans/opencode-v2-status.md); `None` when it means nothing.
///
/// It comes from a TUI plugin in the pane's own process, which has dropped
/// other panes' sessions and tagged the rest `self` or `child`. A Subagent
/// (`child`) opens and closes its hold on the Turn with its own execution
/// events; the plugin's list settles what those missed. Its permission and
/// question requests do put the pane in Waiting, because the user must answer
/// them either way; its answers only resume. The rest of a child's is dropped.
fn open_code_v2(event: &str, p: &Value) -> Option<Vec<HookStep>> {
    if event == OPENCODE_V2_SHOWN {
        // A different session on screen: close out the old one, then pick up
        // the new one where it is.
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
        let m = look_up(OPENCODE_V2_SELF, event)?;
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

/// Vibe's session hooks. Only a main session fires them, so a
/// `parent_session_id` here is the session a rewind came from, never a
/// Subagent's parent. Not Attach: with tab status off, Vibe has no status of
/// its own and the output heuristic must stay on. `/clear` (`reason: "clear"`)
/// ends nothing: the `session_start` after it brings the new session's id.
fn vibe_session_step(event: &str, p: &Value) -> Option<HookStep> {
    match event {
        "session_start" => Some(HookStep::SessionStart),
        "session_end" if field(p, "reason") == Some("exit") => Some(HookStep::SessionEnd),
        _ => None,
    }
}

/// Lumo's hooks only tell which session the pane is in. Its
/// status comes from its Progress status; what `turn_end` adds to that is
/// decided where both are heard (`hook_apply.rs`, ADR-0091).
fn lumo_step(event: &str) -> Option<HookStep> {
    match event {
        "session_start" | "user_prompt" | "turn_end" => Some(HookStep::SessionStart),
        "session_end" => Some(HookStep::SessionEnd),
        _ => None,
    }
}

/// Every rule between an Agent's hook arriving and its pane's status, in the
/// order they apply: OpenCode 2.x, Vibe's session hooks, Lumo's hooks,
/// Subagents, a Title-status Agent's hooks before its title is live, then the
/// per-Agent table with OpenCode 1.x's cancel gate. `payload` is the parsed
/// hook JSON (`Null` when it was not JSON).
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
    // With tab status off it stays on the output heuristic.
    if crate::title_status::has_title_status(agent) && !state.title_status_seen {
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
        // After an abort, 1.x's cleanup can send `session.idle` (Ready) right
        // behind the cancel (Idle): drop that one. The next Turn's start
        // forgets the cancel.
        if key == "session.error:MessageAbortedError" {
            cancelled = true;
        } else if key == "session.idle" && keep {
            return done(vec![], false, Some("cancel_gate"));
        } else if key == "session.status:busy" {
            cancelled = false;
        }
    }
    // After what the Agent says of its Subagents, or an emptied set would leave
    // the pane held.
    steps.extend(transition_steps(mapped, is_turn_start(agent, &key)));
    done(steps, cancelled, None)
}

/// The **Agent session id** a hook reports for the pane's own conversation:
/// what a **Session resume** reopens (ADR-0050). `None` when it carries none,
/// or a Subagent's. Field names were read from each Agent's source and docs;
/// Claude Code and Copilot were also confirmed live
/// (docs/plans/session-resume.md).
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
        // Older versions do so on `preToolUse` without an `agentId`.
        "copilot" if event == "preToolUse" || nonempty(p, "agentId").is_some() => None,
        "grok" if nonempty(p, "subagentType").is_some() => None,
        "copilot" | "grok" => nonempty(p, "sessionId"),
        "agy" => match agy_subagent_id(payload) {
            Some(_) => None,
            None => nonempty(p, "conversationId"),
        },
        // The session on screen. 1.x is skipped: its payloads mix the pane's
        // session with child sessions, and one event cannot tell them apart.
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
    use serde_json::json;

    /// Route one hook with these Subagents live, its title status seen.
    fn routed(agent: &str, event: &str, payload: &Value, live: &[&str], cancelled: bool) -> HookRoute {
        let has = |id: &str| live.contains(&id);
        let state = RouteState {
            has_subagent: &has,
            subagents_running: !live.is_empty(),
            title_status_seen: true,
            open_code_cancelled: cancelled,
        };
        route(agent, event, payload, &state)
    }

    fn with_live(agent: &str, event: &str, payload: Value, live: &[&str]) -> Vec<HookStep> {
        routed(agent, event, &payload, live, false).steps
    }

    fn steps(agent: &str, event: &str, payload: Value) -> Vec<HookStep> {
        with_live(agent, event, payload, &[])
    }

    fn go(transition: HookTransition) -> HookStep {
        HookStep::Transition { transition, turn_start: false }
    }
    const TURN: HookStep = HookStep::Transition { transition: Active, turn_start: true };
    const END: HookStep = HookStep::SessionEnd;
    const MISSING: HookStep = HookStep::SubagentListMissing;

    fn begun(id: &str) -> HookStep {
        HookStep::SubagentStarted { agent_id: id.into(), listed: false }
    }
    fn begun_listed(id: &str) -> HookStep {
        HookStep::SubagentStarted { agent_id: id.into(), listed: true }
    }
    fn ended(id: &str) -> HookStep {
        HookStep::SubagentStopped { agent_id: id.into() }
    }
    fn alive(id: &str) -> HookStep {
        HookStep::SubagentSeen { agent_id: id.into(), failing: false }
    }
    fn list(ids: &[&str], adds: bool, partial: bool) -> HookStep {
        HookStep::SubagentsListed { agent_ids: ids.iter().map(|s| s.to_string()).collect(), adds, partial }
    }

    /// Each event, with no payload, gives exactly this step.
    fn maps(agent: &str, expected: &[(&str, HookStep)]) {
        for (event, step) in expected {
            // A list of Subagents is told apart from the Turn's end elsewhere.
            let got: Vec<_> = steps(agent, event, json!({})).into_iter().filter(|s| *s != MISSING).collect();
            assert_eq!(got, [step.clone()], "{agent} {event}");
        }
    }

    /// Each event drives nothing.
    fn unmapped(agent: &str, events: &[&str]) {
        for event in events {
            let got = routed(agent, event, &json!({}), &[], false);
            assert_eq!((got.steps, got.dropped.as_deref()), (vec![], Some("unmapped")), "{agent} {event}");
        }
    }

    // ── Each Agent's own events ──

    #[test]
    fn claude_code_lifecycle_events() {
        maps(
            "claude",
            &[
                ("UserPromptSubmit", TURN),
                ("PermissionRequest", go(Waiting)),
                ("Stop", go(Ready)),
                ("StopFailure", go(Error)),
                ("SessionEnd", END),
            ],
        );
        unmapped("claude", &["PreToolUse", "SessionStart"]);
    }

    #[test]
    fn qwen_code_speaks_claudes_hooks_not_geminis() {
        maps(
            "qwen",
            &[("UserPromptSubmit", TURN), ("Stop", go(Ready)), ("StopFailure", go(Error)), ("SessionEnd", END)],
        );
        unmapped("qwen", &["BeforeAgent", "AfterAgent"]);
    }

    #[test]
    fn gemini_events() {
        maps(
            "gemini",
            &[("BeforeAgent", TURN), ("AfterAgent", go(Ready)), ("Notification", go(Waiting)), ("SessionEnd", END)],
        );
    }

    #[test]
    fn codex_events() {
        maps("codex", &[("UserPromptSubmit", TURN), ("PermissionRequest", go(Waiting)), ("Stop", go(Ready))]);
    }

    #[test]
    fn unknown_agents_and_events_drive_nothing() {
        unmapped("aider", &["Stop", "UserPromptSubmit"]);
        unmapped("totally-unknown", &["whatever"]);
    }

    #[test]
    fn a_session_end_is_never_read_as_an_exit_whatever_its_reason() {
        // Copilot says `user_exit` for `/clear` and `/exit` alike.
        for reason in ["clear", "user_exit", "logout", "prompt_input_exit", "complete", "other"] {
            assert_eq!(steps("claude", "SessionEnd", json!({ "reason": reason })), [END], "{reason}");
            assert_eq!(steps("copilot", "sessionEnd", json!({ "reason": reason })), [END], "{reason}");
        }
    }

    #[test]
    fn copilot_waits_on_its_notification_not_on_permission_request() {
        maps(
            "copilot",
            &[
                ("userPromptSubmitted", TURN),
                ("notification", go(Waiting)),
                ("agentStop", go(Ready)),
                ("sessionEnd", END),
            ],
        );
        // The per-tool hooks ADR-0015 retired.
        unmapped("copilot", &["permissionRequest", "postToolUse", "postToolUseFailure", "preToolUse"]);
        assert_eq!(steps("copilot", "preToolUse", json!({ "toolName": "bash" })), []);
    }

    #[test]
    fn copilot_waits_while_a_plan_or_a_question_is_open() {
        for tool in ["exit_plan_mode", "ask_user"] {
            assert_eq!(steps("copilot", "preToolUse", json!({ "toolName": tool })), [go(Waiting)], "{tool}");
        }
        assert_eq!(steps("claude", "preToolUse", json!({ "toolName": "ask_user" })), []);
    }

    #[test]
    fn only_copilots_failure_leaves_the_turn_running() {
        maps("copilot", &[("errorOccurred", go(ErrorMidTurn))]);
        for agent in ["claude", "qwen", "kimi", "grok"] {
            maps(agent, &[("StopFailure", go(Error))]);
        }
        maps("opencode", &[("session.error", go(Error))]);
    }

    #[test]
    fn kimi_code_events() {
        maps(
            "kimi",
            &[
                ("UserPromptSubmit", TURN),
                ("PermissionRequest", go(Waiting)),
                // The prompt was answered: the same Turn goes on.
                ("PermissionResult", go(Active)),
                ("Stop", go(Ready)),
                ("StopFailure", go(Error)),
                // A user cancel, never Ready.
                ("Interrupt", go(Idle)),
                ("SessionEnd", END),
            ],
        );
        unmapped("kimi", &["PreToolUse", "Notification"]);
    }

    #[test]
    fn grok_build_events() {
        maps(
            "grok",
            &[
                ("SessionStart", go(Attach)),
                ("UserPromptSubmit", TURN),
                ("Notification", go(Waiting)),
                ("PermissionDenied", go(Active)),
                ("PreToolUse", go(Resume)),
                ("StopFailure", go(Error)),
                ("SessionEnd", END),
            ],
        );
        unmapped("grok", &["PostToolUse", "PostToolUseFailure", "PreCompact", "PostCompact"]);
    }

    fn grok_prompt(mode: &str, message: Option<&str>) -> Vec<HookStep> {
        let payload =
            json!({ "notificationType": "permission_prompt", "permissionMode": mode, "message": message });
        steps("grok", "Notification", payload)
    }

    #[test]
    fn a_grok_prompt_that_resolves_itself_does_not_wait() {
        let gate = Some("Tool permission requested");
        for mode in ["auto", "bypassPermissions"] {
            assert_eq!(grok_prompt(mode, None), [go(Resume)], "{mode}");
            assert_eq!(grok_prompt(mode, gate), [go(Resume)], "{mode}");
        }
        // In plan mode only when the message confirms it: an older Grok sends
        // none, and keeps Waiting.
        assert_eq!(grok_prompt("plan", gate), [go(Resume)]);
        assert_eq!(grok_prompt("plan", None), [go(Waiting)]);
        for message in [None, gate] {
            assert_eq!(grok_prompt("default", message), [go(Waiting)]);
        }
    }

    #[test]
    fn a_grok_dialog_on_screen_waits_in_every_mode() {
        for mode in ["default", "plan", "auto", "bypassPermissions"] {
            for message in ["Plan approval requested", "Diff review requested"] {
                assert_eq!(grok_prompt(mode, Some(message)), [go(Waiting)], "{mode} {message}");
            }
            let dialog = json!({ "notificationType": "elicitation_dialog", "permissionMode": mode });
            assert_eq!(steps("grok", "Notification", dialog), [go(Waiting)], "{mode}");
        }
        // Copilot's notification is only ever sent for a real prompt.
        let payload = json!({ "notificationType": "permission_prompt", "permissionMode": "auto" });
        assert_eq!(steps("copilot", "notification", payload), [go(Waiting)]);
    }

    #[test]
    fn groks_stop_says_how_the_turn_ended() {
        for (reason, end) in
            [("end_turn", Ready), ("cancelled", Idle), ("error", Error), ("future_reason", Ready)]
        {
            assert_eq!(steps("grok", "Stop", json!({ "reason": reason })), [MISSING, go(end)], "{reason}");
        }
        assert_eq!(steps("grok", "Stop", json!({})), [MISSING, go(Ready)]);
        assert_eq!(steps("claude", "Stop", json!({ "reason": "cancelled" })), [MISSING, go(Ready)]);
    }

    #[test]
    fn vibes_post_agent_is_ready_once_its_title_status_was_seen() {
        maps("vibe", &[("post_agent", go(Ready))]);
        unmapped("vibe", &["pre_tool", "post_tool"]);
        let none = |_: &str| false;
        let unseen = RouteState {
            has_subagent: &none,
            subagents_running: false,
            title_status_seen: false,
            open_code_cancelled: false,
        };
        let got = route("vibe", "post_agent", &json!({}), &unseen);
        assert_eq!((got.steps, got.dropped.as_deref()), (vec![], Some("no_title_status")));
    }

    #[test]
    fn vibes_session_hooks_open_and_close_a_session() {
        for source in ["startup", "resume", "clear"] {
            assert_eq!(steps("vibe", "session_start", json!({ "source": source })), [HookStep::SessionStart]);
        }
        // The parent of a rewound session is the one it came from.
        let fork = json!({ "parent_session_id": "p", "source": "fork" });
        assert_eq!(steps("vibe", "session_start", fork), [HookStep::SessionStart]);
        assert_eq!(steps("vibe", "session_end", json!({ "reason": "exit" })), [END]);
        // `/clear` ends nothing.
        assert_eq!(steps("vibe", "session_end", json!({ "reason": "clear" })), []);
    }

    #[test]
    fn lumos_hooks_only_tell_its_session() {
        for event in ["session_start", "user_prompt", "turn_end"] {
            maps("lumo", &[(event, HookStep::SessionStart)]);
        }
        maps("lumo", &[("session_end", END)]);
        unmapped("lumo", &["pre_tool", "post_tool", "turn_start"]);
    }

    #[test]
    fn antigravity_starts_a_turn_on_its_first_model_call_only() {
        assert_eq!(steps("agy", "PreInvocation", json!({ "invocationNum": 0 })), [TURN]);
        assert_eq!(steps("agy", "PreInvocation", json!({ "invocationNum": 2 })), [go(Resume)]);
        assert_eq!(steps("agy", "SessionStart", json!({})), [go(Attach)]);
        unmapped("agy", &["PostInvocation"]);
    }

    #[test]
    fn antigravity_waits_while_its_question_is_open() {
        let question = json!({ "toolCall": { "name": "ask_question" } });
        assert_eq!(steps("agy", "PreToolUse", question.clone()), [go(Waiting)]);
        assert_eq!(steps("agy", "PostToolUse", question), [go(Active)]);
    }

    #[test]
    fn antigravitys_stop_says_how_the_turn_ended() {
        for (reason, end) in [
            ("NO_TOOL_CALL", Ready),
            ("MAX_INVOCATIONS", Ready),
            ("ERROR", Error),
            ("USER_CANCELED", Idle),
        ] {
            for idle in [true, false] {
                let payload = json!({ "terminationReason": reason, "fullyIdle": idle });
                assert_eq!(steps("agy", "Stop", payload), [go(end)], "{reason}");
            }
        }
    }

    // ── Subagents (ADR-0022) ──

    fn recorded_hook(agent: &str, note: &str) -> (String, Value) {
        let all: Value = serde_json::from_str(include_str!("../fixtures/subagent_hooks.json")).unwrap();
        let hooks = all["agents"][agent].as_array().unwrap();
        let hook = hooks.iter().find(|h| h["note"] == note).unwrap_or_else(|| panic!("no {agent} hook {note:?}"));
        (hook["event"].as_str().unwrap().to_string(), hook["payload"].clone())
    }

    /// The steps of a hook recorded from the real Agent, by its note.
    fn real(agent: &str, note: &str) -> Vec<HookStep> {
        let (event, payload) = recorded_hook(agent, note);
        steps(agent, &event, payload)
    }

    #[test]
    fn follows_claude_codes_own_list_of_what_runs() {
        assert_eq!(real("claude", "start"), [begun_listed("ac331631d2ef74d87")]);
        let one = [list(&["ac331631d2ef74d87"], true, false), go(Ready)];
        assert_eq!(real("claude", "turn over, one runs"), one);
        // Before the end of the Turn, or the emptied set would hold it.
        assert_eq!(real("claude", "turn over, none runs"), [list(&[], true, false), go(Ready)]);
        let still_there = [ended("aaef3e1c850d897bb"), list(&["a7169a33170e13380"], false, false)];
        assert_eq!(real("claude", "stop, its list still has it"), still_there);
    }

    #[test]
    fn leaves_out_what_qwen_codes_list_says_is_over() {
        assert_eq!(real("qwen", "start"), [begun_listed("general-purpose-call_9ba47439")]);
        let running = [
            "general-purpose-call_25683f6f",
            "general-purpose-call_9ba47439",
            "general-purpose-call_33073d8f",
        ];
        assert_eq!(real("qwen", "turn over, two run"), [list(&running, true, false), go(Ready)]);
        let stop = [
            ended("general-purpose-call_33073d8f"),
            list(&["general-purpose-call_9ba47439"], false, false),
        ];
        assert_eq!(real("qwen", "stop, its list has finished ones"), stop);
    }

    #[test]
    fn a_turn_end_says_whether_background_work_runs() {
        use BackgroundWork::*;
        let recorded = |agent: &str, note: &str| {
            let (event, payload) = recorded_hook(agent, note);
            background_work(agent, &event, &payload)
        };
        assert_eq!(recorded("claude", "turn over, a shell runs"), Some(Runs));
        assert_eq!(recorded("claude", "turn over, the shell ended"), Some(Nothing));
        assert_eq!(recorded("claude", "turn over, one runs"), Some(Runs));
        assert_eq!(recorded("claude", "stop, its list still has it"), None, "a Subagent's own");
        assert_eq!(recorded("qwen", "turn over, two run"), Some(Runs));
        assert_eq!(recorded("grok", "turn over, some run"), Some(Runs));
        assert_eq!(recorded("grok", "the last Stop has no list"), Some(Unknown));
        // Neither moves the Subagents of the pane.
        assert_eq!(real("claude", "turn over, a shell runs"), [list(&[], true, false), go(Ready)]);

        let says = |agent: &str, p: Value| background_work(agent, "Stop", &p);
        for kind in ["shell", "monitor", "workflow", "one yet to come"] {
            let one = |status: &str| json!({ "background_tasks": [{ "id": "x", "type": kind, "status": status }] });
            assert_eq!(says("claude", one("running")), Some(Runs), "{kind}");
            assert_eq!(says("claude", one("pending")), Some(Runs), "{kind}");
            for over in ENDED {
                assert_eq!(says("claude", one(over)), Some(Nothing), "{kind} {over}");
                assert_eq!(says("qwen", one(over)), Some(Unknown), "{kind} {over}");
            }
        }
        for (agent, tasks, wakes, empty) in [
            ("claude", "background_tasks", "session_crons", Nothing),
            ("grok", "backgroundTasks", "sessionCrons", Nothing),
            ("qwen", "background_tasks", "crons", Unknown),
        ] {
            assert_eq!(says(agent, json!({ tasks: [] })), Some(empty), "{agent}");
            assert_eq!(says(agent, json!({ tasks: [], wakes: [] })), Some(empty), "{agent}");
            assert_eq!(says(agent, json!({ tasks: [], wakes: [{ "id": "w" }] })), Some(Runs), "{agent}");
            assert_eq!(says(agent, json!({ tasks: "?", wakes: [{}] })), Some(Runs), "{agent}");
            for unreadable in [Value::Null, json!("none"), json!([{ "type": "shell" }]), json!([null])] {
                assert_eq!(says(agent, json!({ tasks: unreadable, wakes: [] })), Some(Unknown), "{agent}");
            }
            assert_eq!(says(agent, json!({})), Some(Unknown), "{agent}");
        }
        assert_eq!(says("grok", json!({ "backgroundTasks": [], "subagentType": "explore" })), None);
        assert_eq!(says("codex", json!({ "background_tasks": [] })), None);
        assert_eq!(background_work("claude", "StopFailure", &json!({ "background_tasks": [] })), None);
    }

    fn claude_list(background_tasks: Value) -> HookStep {
        let got = steps("claude", "Stop", json!({ "background_tasks": background_tasks }));
        assert_eq!(got[1..], [go(Ready)]);
        got[0].clone()
    }

    #[test]
    fn a_list_counts_subagents_that_run_or_are_yet_to_start_only() {
        let got = claude_list(json!([
            { "id": "sh", "type": "shell", "status": "running" },
            { "id": "mon", "type": "monitor", "status": "running" },
            { "id": "a", "type": "subagent", "status": "running" },
            { "id": "b", "type": "subagent", "status": "pending" },
            { "id": "c", "type": "subagent", "status": "completed" },
        ]));
        assert_eq!(got, list(&["a", "b"], true, false));
    }

    #[test]
    fn a_list_with_a_running_workflow_may_leave_some_out() {
        let workflow = |status: &str| json!([{ "id": "w", "type": "workflow", "status": status }]);
        assert_eq!(claude_list(workflow("running")), list(&[], true, true));
        assert_eq!(claude_list(workflow("completed")), list(&[], true, false));
    }

    #[test]
    fn a_missing_or_unreadable_list_is_unknown_never_none() {
        for tasks in [Value::Null, json!("none"), json!([{ "type": "subagent" }]), json!([null])] {
            for agent in ["claude", "qwen", "grok"] {
                let got = steps(agent, "Stop", json!({ "background_tasks": tasks }));
                assert_eq!(got, [MISSING, go(Ready)], "{agent} {tasks}");
            }
            let stop = json!({ "agent_id": "a", "background_tasks": tasks });
            assert_eq!(steps("claude", "SubagentStop", stop), [ended("a")], "{tasks}");
        }
        assert_eq!(steps("claude", "Stop", json!({})), [MISSING, go(Ready)]);
    }

    #[test]
    fn a_grok_subagents_own_hooks_never_drive_the_pane() {
        assert_eq!(real("grok", "start"), [begun_listed("01a26ff6-84db-7181-8385-e7f84d9440d4")]);
        let over = real("grok", "turn over, some run");
        assert!(matches!(&over[..], [HookStep::SubagentsListed { adds: true, .. }, end] if *end == go(Ready)));
        assert_eq!(real("grok", "stop, no list"), [ended("01a26ff6-84db-7181-8385-e7f84d9440d4")]);
        assert_eq!(real("grok", "a subagent's prompt"), []);
        assert_eq!(real("grok", "a subagent failed"), []);
        // It used to reset the whole pane. A failed one sends no other stop.
        assert_eq!(real("grok", "a subagent's session ended"), [ended("01a26ff6-84db-7181-8385-e801f503aa9c")]);
        assert_eq!(real("grok", "the last Stop has no list"), [go(Ready)]);
        for reason in ["error", "cancelled", "end_turn"] {
            assert_eq!(steps("grok", "Stop", json!({ "reason": reason, "subagentType": "explore" })), []);
        }
    }

    #[test]
    fn a_grok_subagents_permission_prompt_waits_and_what_follows_resumes() {
        let ask = json!({ "subagentType": "explore", "notificationType": "permission_prompt" });
        assert_eq!(steps("grok", "Notification", ask), [go(Waiting)]);
        for event in ["PreToolUse", "PermissionDenied"] {
            assert_eq!(steps("grok", event, json!({ "subagentType": "explore" })), [go(Resume)], "{event}");
        }
    }

    #[test]
    fn a_codex_subagents_hooks_are_signs_of_life() {
        let id = "01a26ff7-f0b8-7911-9b3f-88b579498840";
        assert_eq!(real("codex", "start"), [begun(id)]);
        // Also how one that had stopped goes on.
        assert_eq!(real("codex", "a subagent's prompt"), [begun(id)]);
        assert_eq!(real("codex", "a subagent's tool"), [alive(id)]);
        assert_eq!(real("codex", "closed by the main agent"), [ended(id)]);
        assert_eq!(real("codex", "turn over"), [go(Ready)]);
        assert_eq!(steps("codex", "PermissionRequest", json!({ "agent_id": id })), [go(Waiting)]);
        assert_eq!(steps("codex", "PreToolUse", json!({ "tool_name": "Bash" })), []);
    }

    #[test]
    fn a_copilot_subagents_hooks_are_signs_of_life() {
        let id = "df67528c-b665-4bf5-9916-a68f0b5fb8e5";
        assert_eq!(real("copilot", "start"), [begun(id)]);
        assert_eq!(real("copilot", "a subagent's prompt"), [begun(id)]);
        assert_eq!(real("copilot", "a subagent's tool"), [alive(id)]);
        let failing = HookStep::SubagentSeen { agent_id: id.into(), failing: true };
        assert_eq!(real("copilot", "a subagent's error"), [failing]);
        assert_eq!(real("copilot", "a subagent's own end"), [alive(id)]);
        assert_eq!(real("copilot", "stop"), [ended(id)]);
        assert_eq!(real("copilot", "turn over"), [go(Ready)]);
        let question = json!({ "toolName": "ask_user", "agentId": id });
        assert_eq!(steps("copilot", "preToolUse", question), [go(Waiting)]);
        let prompt = json!({ "notification_type": "permission_prompt", "agentId": id });
        assert_eq!(steps("copilot", "notification", prompt), [go(Waiting)]);
    }

    #[test]
    fn an_older_copilot_names_its_subagents() {
        assert_eq!(steps("copilot", "subagentStart", json!({ "agentName": "rev" })), [begun("rev")]);
        assert_eq!(steps("copilot", "subagentStop", json!({ "agentName": "rev" })), [ended("rev")]);
    }

    #[test]
    fn copilots_failure_notice_is_read_only_as_copilot_writes_it() {
        assert_eq!(real("copilot", "told that one failed"), [HookStep::SubagentFailed, TURN]);
        for prompt in [
            "Why does it say Agent \"x\" (explore) has failed.",
            "<system_notification>\nAgent \"x\" (explore) has finished processing.",
        ] {
            assert_eq!(steps("copilot", "userPromptSubmitted", json!({ "prompt": prompt })), [TURN], "{prompt}");
        }
    }

    #[test]
    fn kimi_codes_subagents_are_told_apart_by_their_tool_call() {
        assert_eq!(real("kimi", "start"), [begun("call_606c8cd0")]);
        assert_eq!(real("kimi", "failed"), [ended("call_9cd77f60")]);
        assert_eq!(real("kimi", "turn over"), [go(Ready)]);
        // Two of the same type are two.
        for id in ["c1", "c2"] {
            let call = json!({ "tool_name": "Agent", "tool_call_id": id, "tool_input": { "subagent_type": "coder" } });
            assert_eq!(steps("kimi", "PreToolUse", call.clone()), [begun(id)]);
            assert_eq!(steps("kimi", "PostToolUse", call), [ended(id)]);
        }
        let swarm = json!({ "tool_name": "AgentSwarm", "tool_call_id": "c3" });
        assert_eq!(steps("kimi", "PreToolUse", swarm), [begun("c3")]);
        assert_eq!(steps("kimi", "PreToolUse", json!({ "tool_name": "Bash", "tool_call_id": "c4" })), []);
    }

    #[test]
    fn what_may_be_a_kimi_subagents_end_is_ignored_while_any_run() {
        for path in ["/w/agents/agent-1/wire.jsonl", "C:\\w\\agents\\agent-1\\wire.jsonl"] {
            assert_eq!(steps("kimi", "Stop", json!({ "transcript_path": path })), [], "{path}");
        }
        let main = json!({ "transcript_path": "/w/agents/main/wire.jsonl" });
        assert_eq!(steps("kimi", "Stop", main), [go(Ready)]);
        for (event, alone) in [("StopFailure", Error), ("Interrupt", Idle)] {
            assert_eq!(with_live("kimi", event, json!({}), &["c1"]), [], "{event}");
            assert_eq!(steps("kimi", event, json!({})), [go(alone)], "{event}");
        }
        // Esc on the main Agent looks the same; the Cancel check settles it.
        let (event, payload) = recorded_hook("kimi", "the user's Esc");
        assert_eq!(with_live("kimi", &event, payload, &["c1"]), []);
    }

    #[test]
    fn a_vibe_child_sessions_post_agent_is_dropped() {
        let child = json!({ "session_id": "c1", "parent_session_id": "p1" });
        assert_eq!(steps("vibe", "post_agent", child), []);
        let own = json!({ "session_id": "p1", "parent_session_id": null });
        assert_eq!(steps("vibe", "post_agent", own), [go(Ready)]);
    }

    #[test]
    fn an_antigravity_subagents_events_are_dropped() {
        let child = json!({
            "conversationId": "child", "rootConversationId": "root", "terminationReason": "NO_TOOL_CALL"
        });
        assert_eq!(steps("agy", "Stop", child), []);
    }

    #[test]
    fn a_subagent_hook_without_an_id_tracks_nothing() {
        for payload in [Value::Null, json!({}), json!({ "agent_id": "" }), json!({ "agent_id": 3 })] {
            for (agent, event) in [
                ("claude", "SubagentStart"),
                ("codex", "SubagentStop"),
                ("copilot", "subagentStart"),
                ("kimi", "PreToolUse"),
            ] {
                assert_eq!(steps(agent, event, payload.clone()), [], "{agent} {payload}");
            }
        }
    }

    // ── OpenCode 1.x ──

    fn status(kind: &str) -> Value {
        json!({ "status": { "type": kind } })
    }

    fn failure(name: &str) -> Value {
        json!({ "error": { "name": name } })
    }

    #[test]
    fn opencode_1_events() {
        // It has no prompt hook: its status turning busy starts the Turn.
        assert_eq!(steps("opencode", "session.status", status("busy")), [TURN]);
        assert_eq!(steps("opencode", "session.status", status("retry")), [go(Resume)]);
        // `session.idle` alone means Ready.
        assert_eq!(steps("opencode", "session.status", status("idle")), []);
        maps(
            "opencode",
            &[
                ("permission.updated", go(Waiting)),
                ("permission.replied", go(Active)),
                ("session.idle", go(Ready)),
                ("session.deleted", END),
            ],
        );
        // `message.updated` fires after the end of a Turn.
        unmapped("opencode", &["message.updated", "session.status"]);
    }

    #[test]
    fn a_cancelled_opencode_1_turn_is_idle_and_any_other_error_an_error() {
        assert_eq!(steps("opencode", "session.error", failure("MessageAbortedError")), [go(Idle)]);
        assert_eq!(steps("opencode", "session.error", failure("APIError")), [go(Error)]);
        assert_eq!(steps("opencode", "session.error", json!({})), [go(Error)]);
    }

    #[test]
    fn an_opencode_1_cancel_drops_only_the_idle_right_after_it() {
        let idle = |cancelled| routed("opencode", "session.idle", &json!({}), &[], cancelled);
        let cancel = routed("opencode", "session.error", &failure("MessageAbortedError"), &[], false);
        assert!(cancel.open_code_cancelled);
        let dropped = idle(true);
        assert_eq!((dropped.steps, dropped.dropped.as_deref()), (vec![], Some("cancel_gate")));
        assert!(!dropped.open_code_cancelled);
        // The next Turn forgets the cancel, and reaches Ready again.
        assert!(!routed("opencode", "session.status", &status("busy"), &[], true).open_code_cancelled);
        assert_eq!(idle(false).steps, [go(Ready)]);
        // A plain error is not a cancel; other events leave the flag.
        assert!(!routed("opencode", "session.error", &failure("APIError"), &[], false).open_code_cancelled);
        assert!(routed("opencode", "permission.updated", &json!({}), &[], true).open_code_cancelled);
    }

    #[test]
    fn an_opencode_1_child_session_is_a_subagent_until_it_idles() {
        let child = json!({ "info": { "id": "ses_child", "parentID": "ses_root" } });
        for event in ["session.created", "session.updated"] {
            assert_eq!(steps("opencode", event, child.clone()), [begun("ses_child")], "{event}");
        }
        assert_eq!(steps("opencode", "session.created", json!({ "info": { "id": "ses_root" } })), []);
        let own = json!({ "sessionID": "ses_child" });
        for event in ["session.idle", "session.error", "session.deleted"] {
            assert_eq!(with_live("opencode", event, own.clone(), &["ses_child"]), [ended("ses_child")], "{event}");
        }
        assert_eq!(steps("opencode", "session.idle", json!({ "sessionID": "s" })), [go(Ready)]);
    }

    #[test]
    fn an_opencode_1_subagents_request_waits_and_its_reply_only_resumes() {
        let asked = json!({ "sessionID": "ses_child", "id": "per_1" });
        let got = |event| with_live("opencode", event, asked.clone(), &["ses_child"]);
        assert_eq!(got("permission.updated"), [go(Waiting)]);
        assert_eq!(got("permission.replied"), [go(Resume)]);
    }

    #[test]
    fn any_other_event_of_a_live_opencode_1_subagent_is_a_sign_of_life() {
        // A child going idle would flash the pane Ready mid-Turn.
        for (event, kind) in [("session.status", "idle"), ("session.status", "busy"), ("message.updated", "")] {
            let payload = json!({ "sessionID": "ses_child", "status": { "type": kind } });
            assert_eq!(with_live("opencode", event, payload, &["ses_child"]), [alive("ses_child")], "{event} {kind}");
        }
    }

    // ── OpenCode 2.x (ADR-0045) ──

    fn v2(event: &str, scope: &str, session: &str) -> Vec<HookStep> {
        steps("opencode", event, json!({ "v": 2, "scope": scope, "sessionID": session }))
    }

    #[test]
    fn the_opencode_2_session_on_screen() {
        for (event, step) in [
            ("session.execution.started", TURN),
            ("permission.asked", go(Waiting)),
            ("form.created", go(Waiting)),
            ("permission.replied", go(Active)),
            ("form.replied", go(Active)),
            ("form.cancelled", go(Active)),
            ("session.execution.succeeded", go(Ready)),
            ("session.execution.failed", go(Error)),
            ("session.execution.interrupted", go(Idle)),
            ("session.retry.scheduled", go(Resume)),
            ("session.deleted", END),
        ] {
            assert_eq!(v2(event, "self", "ses_main"), [step], "{event}");
        }
        for event in ["session.idle", "session.status"] {
            assert_eq!(v2(event, "self", "ses_main"), [], "{event}");
        }
    }

    #[test]
    fn an_opencode_2_subagents_execution_holds_the_turn() {
        assert_eq!(v2("session.execution.started", "child", "c"), [begun_listed("c")]);
        for event in [
            "session.execution.succeeded",
            "session.execution.failed",
            "session.execution.interrupted",
            "session.deleted",
        ] {
            assert_eq!(v2(event, "child", "c"), [ended("c")], "{event}");
        }
    }

    #[test]
    fn an_opencode_2_subagents_question_waits_and_its_answer_only_resumes() {
        for event in ["permission.asked", "form.created"] {
            assert_eq!(v2(event, "child", "c"), [go(Waiting)], "{event}");
        }
        for event in ["permission.replied", "form.replied", "form.cancelled"] {
            assert_eq!(v2(event, "child", "c"), [go(Resume)], "{event}");
        }
        assert_eq!(v2("session.retry.scheduled", "child", "c"), []);
    }

    #[test]
    fn an_opencode_2_session_switch_ends_one_and_shows_where_the_other_is() {
        let shown = |extra: Value| {
            let mut payload = json!({ "v": 2, "scope": "self", "sessionID": "ses_other" });
            payload.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            steps("opencode", OPENCODE_V2_SHOWN, payload)
        };
        assert_eq!(shown(json!({ "running": true })), [END, go(Active)]);
        assert_eq!(shown(json!({ "running": true, "waiting": true })), [END, go(Active), go(Waiting)]);
        // A session that does not run cannot wait on the user.
        assert_eq!(shown(json!({ "running": false, "waiting": true })), [END]);
        assert_eq!(shown(json!({ "sessionID": null })), [END]);
        assert_eq!(shown(json!({ "subagents": [{ "id": "a" }] })), [END, list(&["a"], true, false)]);
    }

    #[test]
    fn the_opencode_2_plugin_lists_the_subagents_that_run() {
        let listed = |subagents: Value| {
            steps("opencode", OPENCODE_V2_SUBAGENTS, json!({ "v": 2, "subagents": subagents }))
        };
        assert_eq!(listed(json!([{ "id": "a" }, { "id": "b" }])), [list(&["a", "b"], true, false)]);
        assert_eq!(listed(json!([])), [list(&[], true, false)]);
        assert_eq!(listed(Value::Null), []);
    }

    #[test]
    fn opencode_2_events_without_a_known_scope_are_dropped() {
        for payload in [json!({ "v": 2 }), json!({ "v": 2, "scope": "child" }), json!({ "v": 2, "scope": "other" })] {
            let got = routed("opencode", "session.execution.started", &payload, &[], false);
            assert_eq!((got.steps, got.dropped.as_deref()), (vec![], Some("unmapped")), "{payload}");
        }
    }

    #[test]
    fn only_names_in_opencodes_sdks_are_mapped() {
        let sdk: Value = serde_json::from_str(include_str!("../fixtures/opencode_events.json")).unwrap();
        let has = |names: &Value, name: &str| names.as_array().unwrap().iter().any(|n| n == name);
        for (key, _) in OPENCODE_V1 {
            let (base, suffix) = key.split_once(':').map_or((*key, None), |(b, s)| (b, Some(s)));
            assert!(has(&sdk["v1"], base), "{key}");
            assert!(suffix.is_none_or(|s| has(&sdk["v1Compound"][base], s)), "{key}");
        }
        for (name, _) in OPENCODE_V2_SELF {
            assert!(has(&sdk["v2"], name), "{name}");
        }
    }

    #[test]
    fn the_opencode_2_plugin_forwards_every_mapped_name() {
        let source = include_str!("agent_hooks.rs");
        let (_, rest) = source.split_once("const FORWARDED = new Set([").expect("the plugin's FORWARDED set");
        let (forwarded, _) = rest.split_once("]);").unwrap();
        for (name, _) in OPENCODE_V2_SELF {
            assert!(forwarded.contains(&format!("\"{name}\"")), "{name}");
        }
    }

    // ── The Agent session id (ADR-0050) ──

    const ID: &str = "46f60052-b165-4f82-ba51-c42baebb9d3a";

    fn id_in(agent: &str, event: &str, payload: Value) -> Option<String> {
        session_id(agent, event, &payload)
    }

    #[test]
    fn each_agents_hooks_carry_its_session_id() {
        for agent in ["claude", "gemini", "codex", "qwen", "kimi", "vibe", "lumo"] {
            assert_eq!(id_in(agent, "Stop", json!({ "session_id": ID })).as_deref(), Some(ID), "{agent}");
        }
        for (agent, event) in [("copilot", "userPromptSubmitted"), ("copilot", "agentStop"), ("grok", "Stop")] {
            assert_eq!(id_in(agent, event, json!({ "sessionId": ID })).as_deref(), Some(ID), "{agent} {event}");
        }
    }

    #[test]
    fn a_subagents_own_session_is_never_the_panes() {
        // An older Copilot's `preToolUse` can carry one without saying so.
        assert_eq!(id_in("copilot", "preToolUse", json!({ "sessionId": "child" })), None);
        let child = json!({ "sessionId": "child", "agentId": "child", "parentAgentId": ID });
        assert_eq!(id_in("copilot", "userPromptSubmitted", child), None);
        for event in ["SubagentStop", "SessionEnd"] {
            let child = json!({ "sessionId": "child", "subagentType": "explore" });
            assert_eq!(id_in("grok", event, child), None, "{event}");
        }
        let child = json!({ "session_id": "child", "parent_session_id": ID });
        assert_eq!(id_in("vibe", "post_agent", child), None);
        let own = json!({ "session_id": ID, "parent_session_id": null });
        assert_eq!(id_in("vibe", "post_agent", own).as_deref(), Some(ID));
    }

    #[test]
    fn a_vibe_session_is_read_as_it_opens_a_rewound_one_too() {
        for parent in [Value::Null, json!("the-session-before")] {
            let payload = json!({ "session_id": ID, "parent_session_id": parent });
            assert_eq!(id_in("vibe", "session_start", payload).as_deref(), Some(ID));
        }
    }

    #[test]
    fn antigravitys_session_is_its_conversation() {
        let own = json!({ "conversationId": ID, "rootConversationId": ID });
        assert_eq!(id_in("agy", "PreInvocation", own).as_deref(), Some(ID));
        assert_eq!(id_in("agy", "Stop", json!({ "conversationId": ID })).as_deref(), Some(ID));
        let child = json!({ "conversationId": "child", "rootConversationId": ID });
        assert_eq!(id_in("agy", "Stop", child), None);
        assert_eq!(id_in("agy", "Stop", json!({ "session_id": ID })), None);
    }

    #[test]
    fn only_opencode_2s_session_on_screen_gives_an_id() {
        let of = |scope| json!({ "v": 2, "scope": scope, "sessionID": "ses_abc" });
        assert_eq!(id_in("opencode", "session.execution.started", of("self")).as_deref(), Some("ses_abc"));
        assert_eq!(id_in("opencode", "session.execution.started", of("child")), None);
        assert_eq!(id_in("opencode", "session.idle", json!({ "sessionID": "ses_1x" })), None);
    }

    #[test]
    fn a_payload_without_a_usable_id_gives_none() {
        for payload in [json!({}), json!({ "session_id": "" }), json!({ "session_id": 42 }), Value::Null, json!("text")] {
            assert_eq!(id_in("claude", "Stop", payload.clone()), None, "{payload}");
        }
        assert_eq!(id_in("custom", "Stop", json!({ "session_id": ID })), None);
    }
}
