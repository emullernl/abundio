//! The status machine in Rust (ADR-0063, docs/plans/remote-hosts.md phase 3).
//!
//! A line-for-line port of `src/lib/statusReducer.ts`: `reduce(state, event)`
//! is the single home for every transition between the Status-indicator
//! states (Idle / Working / Waiting / Ready / Error). Pure: time arrives on
//! the event, nothing else is read. The TypeScript file holds the reasoning
//! behind each rule (ADR-0009, -0015, -0022, -0026, -0027, -0047); this one
//! keeps the same function names so the two can be read side by side.
//!
//! Parity is checked by `status_parity.json`: random event sequences run
//! through the TypeScript reducer, with every state it produced. The Rust
//! test replays them and must produce the same states.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DotState {
    Idle,
    Working,
    Waiting,
    Ready,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Agent,
    Shell,
}

/// What a pane was doing before a Mid-turn failure (ADR-0026).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreError {
    Working,
    Waiting,
}

impl From<PreError> for DotState {
    fn from(p: PreError) -> Self {
        match p {
            PreError::Working => DotState::Working,
            PreError::Waiting => DotState::Waiting,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Transition {
    Working,
    Waiting,
    Ready,
    Idle,
    Error,
    ErrorMidTurn,
    Resume,
    Attach,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Key {
    /// A **Cancel key**: a bare ESC or a Ctrl+C (`is_cancel_key`).
    Cancel,
    Answer,
    Other,
}

/// Whether the bytes of one input are a **Cancel key** (`isCancelKey`).
pub fn is_cancel_key(data: &[u8]) -> bool {
    data == b"\x1b" || data == b"\x03"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TitleStatus {
    Working,
    Waiting,
    None,
}

/// How an Agent's own list knows a Subagent (`Subagent.list`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Listing {
    /// The Agent sends no list.
    None,
    /// No list has come since it started.
    New,
    Listed,
    /// A list left it out right after its start.
    Missed,
}

/// Whether this session's Agent has sent a list of its running Subagents
/// (`subagentLists`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubagentLists {
    Unseen,
    Sent,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subagent {
    pub id: String,
    pub started_at: i64,
    /// The last sign of life; the silence limit counts from here.
    pub last_seen_at: i64,
    pub list: Listing,
    /// Its last message was an error, which it may still recover from.
    pub failing: bool,
}

impl Subagent {
    pub fn new(id: &str, now: i64, list: Listing) -> Self {
        Self { id: id.to_string(), started_at: now, last_seen_at: now, list, failing: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusState {
    pub state: DotState,
    pub mode: Mode,
    pub hook_driven: bool,
    pub working_since: Option<i64>,
    pub last_activity_at: Option<i64>,
    pub shell_command_running: bool,
    pub bytes_since_idle: i64,
    pub threshold_hit_times: Vec<i64>,
    pub last_input_at: i64,
    pub last_output_chunk_at: Option<i64>,
    /// When the running **Cancel check** began (ADR-0069).
    pub cancel_check_since: Option<i64>,
    pub active_subagents: Vec<Subagent>,
    pub subagent_lists: SubagentLists,
    pub stop_held_for_subagents: bool,
    pub pre_error_state: Option<PreError>,
    pub title_held: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct StatusConfig {
    pub activity_byte_threshold: i64,
}

impl Default for StatusConfig {
    fn default() -> Self {
        Self {
            activity_byte_threshold: 1024,
        }
    }
}

pub const IDLE_THRESHOLD_MS: i64 = 2000;
pub const HOOK_IDLE_BACKSTOP_MS: i64 = 30_000;
pub const INPUT_GATE_MS: i64 = 2000;
pub const INACTIVITY_RESET_MS: i64 = 3000;
/// A **Cancel check**'s quiet window (ADR-0069).
pub const CANCEL_QUIET_MS: i64 = 3000;
/// When a Subagent no list vouches for is dropped, counted from its last sign
/// of life, in every state (ADR-0022).
pub const SUBAGENT_SILENCE_MS: i64 = 2 * 60 * 60_000;
/// The first list that misses a Subagent this young spares it
/// (`statusReducer.ts`).
pub const SUBAGENT_LIST_GRACE_MS: i64 = 10_000;
pub const ACTIVITY_HIT_COUNT: usize = 5;
pub const ACTIVITY_HIT_WINDOW_MS: i64 = 5_000;
pub const SHELL_USER_STOP_CODES: [i64; 2] = [130, 143];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StatusEvent {
    Hook {
        transition: Transition,
        now: i64,
        #[serde(default)]
        starts_turn: Option<bool>,
    },
    AgentDetected,
    AgentExited,
    ShellCommandStarted {
        now: i64,
    },
    ShellCommandEnded {
        #[serde(default)]
        exit: Option<i64>,
    },
    Output {
        bytes: i64,
        now: i64,
    },
    Keystroke {
        key: Key,
        now: i64,
    },
    SubagentStarted {
        agent_id: String,
        now: i64,
        /// Its Agent sends a list of its running Subagents.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        listed: bool,
    },
    SubagentStopped {
        agent_id: String,
        now: i64,
    },
    /// The Agent's own list of the Subagents it runs now. Without `adds` it
    /// only drops those it no longer names.
    SubagentsListed {
        agent_ids: Vec<String>,
        now: i64,
        #[serde(default)]
        adds: bool,
        /// It may leave out Subagents that still run.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        partial: bool,
    },
    /// A Turn ended with no such list, from an Agent that should send one.
    SubagentListMissing,
    /// A sign of life from a Subagent.
    SubagentSeen {
        agent_id: String,
        now: i64,
        #[serde(default)]
        failing: bool,
    },
    /// The Agent says a Subagent failed, without saying which (Copilot).
    SubagentFailed,
    /// The user dropped every tracked Subagent (**Forget running subagents**).
    SubagentsForgotten,
    Title {
        status: TitleStatus,
        now: i64,
        #[serde(default)]
        starts_turn: Option<bool>,
    },
    TitleTurnEnded {
        now: i64,
    },
    PtyExited {
        code: Option<i64>,
    },
    Tick {
        now: i64,
        #[serde(default)]
        rule: Option<String>,
    },
    Focus,
    Click,
    RecordOutput {
        now: i64,
    },
    RecordError,
    RecordExitSuccess,
    ClearError,
    ClearWaiting,
    ClearActive,
}

impl StatusState {
    pub fn initial(mode: Mode) -> Self {
        Self {
            state: DotState::Idle,
            mode,
            hook_driven: false,
            working_since: None,
            last_activity_at: None,
            shell_command_running: false,
            bytes_since_idle: 0,
            threshold_hit_times: Vec::new(),
            last_input_at: 0,
            last_output_chunk_at: None,
            cancel_check_since: None,
            active_subagents: Vec::new(),
            subagent_lists: SubagentLists::Unseen,
            stop_held_for_subagents: false,
            pre_error_state: None,
            title_held: false,
        }
    }
}

/// Whether an event opens a **Turn** (ADR-0027).
pub fn event_starts_turn(e: &StatusEvent) -> bool {
    matches!(
        e,
        StatusEvent::Hook { starts_turn: Some(true), .. }
            | StatusEvent::Title { starts_turn: Some(true), .. }
    )
}

/// Same as `recordThresholdHit` in `activityGate.ts`.
pub fn record_threshold_hit(hit_times: &[i64], now: i64) -> (Vec<i64>, bool) {
    let cutoff = now - ACTIVITY_HIT_WINDOW_MS;
    let mut pruned: Vec<i64> = hit_times.iter().copied().filter(|t| *t >= cutoff).collect();
    pruned.push(now);
    if pruned.len() >= ACTIVITY_HIT_COUNT {
        (Vec::new(), true)
    } else {
        (pruned, false)
    }
}

/// Same as `classifyShellExit` in `activityGate.ts`: true for a failure.
pub fn shell_exit_is_error(code: Option<i64>) -> bool {
    matches!(code, Some(c) if c != 0 && !SHELL_USER_STOP_CODES.contains(&c))
}

// ── Atomic transitions ──

fn record_activity(mut s: StatusState, now: i64) -> StatusState {
    if s.state == DotState::Waiting && s.mode == Mode::Agent {
        s.last_activity_at = Some(now);
        return s;
    }
    if s.state == DotState::Working {
        s.last_activity_at = Some(now);
        return s;
    }
    s.state = DotState::Working;
    s.working_since = Some(now);
    s.last_activity_at = Some(now);
    s.pre_error_state = None;
    s
}

/// The work is over, with the process: its Subagents went with it.
fn record_error(mut s: StatusState) -> StatusState {
    s.state = DotState::Error;
    s.active_subagents = Vec::new();
    s.stop_held_for_subagents = false;
    s.pre_error_state = None;
    s
}

fn record_exit_success(mut s: StatusState) -> StatusState {
    s.state = if s.mode == Mode::Agent {
        DotState::Ready
    } else {
        DotState::Idle
    };
    s.active_subagents = Vec::new();
    s.stop_held_for_subagents = false;
    s.pre_error_state = None;
    s
}

fn mark_idle(mut s: StatusState) -> StatusState {
    if s.state == DotState::Idle || s.state == DotState::Error {
        return s;
    }
    if s.state == DotState::Waiting && s.mode == Mode::Agent {
        return s;
    }
    if s.state == DotState::Working && s.mode == Mode::Agent {
        return s;
    }
    if s.state == DotState::Working && s.shell_command_running {
        return s;
    }
    s.state = DotState::Idle;
    s
}

fn clear_error(mut s: StatusState) -> StatusState {
    if s.state != DotState::Error {
        return s;
    }
    if let Some(pre) = s.pre_error_state {
        s.state = pre.into();
        s.pre_error_state = None;
        return s;
    }
    s.state = DotState::Idle;
    s.pre_error_state = None;
    s.active_subagents = Vec::new();
    s.stop_held_for_subagents = false;
    s
}

fn clear_waiting(mut s: StatusState) -> StatusState {
    if s.state == DotState::Waiting {
        s.state = DotState::Idle;
    }
    s
}

fn clear_active(mut s: StatusState) -> StatusState {
    if s.state == DotState::Working && s.mode == Mode::Agent {
        s.state = DotState::Idle;
        s.active_subagents = Vec::new();
        s.stop_held_for_subagents = false;
    }
    s
}

/// Hooks win: whatever the Agent says ends a running **Cancel check**.
fn apply_hook(s: StatusState, transition: Transition, now: i64, starts_turn: bool) -> StatusState {
    let mut s = apply_hook_inner(s, transition, now, starts_turn);
    s.cancel_check_since = None;
    s
}

fn apply_hook_inner(mut s: StatusState, transition: Transition, now: i64, starts_turn: bool) -> StatusState {
    match transition {
        Transition::Attach => {
            s.hook_driven = true;
            s
        }
        Transition::Resume => {
            if s.state == DotState::Waiting && s.mode == Mode::Agent {
                s.state = DotState::Working;
                s.hook_driven = true;
                s.working_since = Some(now);
                s.last_activity_at = Some(now);
            }
            s
        }
        Transition::Working => {
            s.state = DotState::Working;
            s.hook_driven = true;
            s.working_since = Some(now);
            s.last_activity_at = Some(now);
            // A new prompt clears a held Stop; an answer keeps it (ADR-0022).
            s.stop_held_for_subagents =
                !starts_turn && s.stop_held_for_subagents && !s.active_subagents.is_empty();
            s.pre_error_state = None;
            s
        }
        Transition::Ready if !s.active_subagents.is_empty() => {
            s.state = DotState::Working;
            s.hook_driven = true;
            s.stop_held_for_subagents = true;
            s.pre_error_state = None;
            s
        }
        Transition::ErrorMidTurn => {
            let pre = if s.state == DotState::Error {
                s.pre_error_state
            } else if s.mode != Mode::Agent {
                None
            } else {
                match s.state {
                    DotState::Waiting => Some(PreError::Waiting),
                    DotState::Working | DotState::Ready => Some(PreError::Working),
                    _ => None,
                }
            };
            s.state = DotState::Error;
            s.hook_driven = true;
            s.pre_error_state = pre;
            s
        }
        Transition::Error => {
            s.state = DotState::Error;
            s.hook_driven = true;
            s.stop_held_for_subagents = false;
            s.pre_error_state = None;
            s
        }
        Transition::Idle => {
            s.state = DotState::Idle;
            s.hook_driven = true;
            s.active_subagents = Vec::new();
            s.subagent_lists = SubagentLists::Unseen;
            s.stop_held_for_subagents = false;
            s.pre_error_state = None;
            s
        }
        Transition::Waiting | Transition::Ready => {
            s.state = if transition == Transition::Waiting {
                DotState::Waiting
            } else {
                DotState::Ready
            };
            s.hook_driven = true;
            s.pre_error_state = None;
            s
        }
    }
}

// ── Subagent lifecycle ──

/// A pane whose Subagent set gained one reads busy (`busyWithSubagents`).
fn busy_with_subagents(s: &mut StatusState, now: i64, turn_is_over: bool) {
    s.hook_driven = true;
    match s.state {
        DotState::Working => {
            s.last_activity_at = Some(now);
        }
        DotState::Waiting | DotState::Error => {}
        _ => {
            s.state = DotState::Working;
            s.working_since = Some(now);
            s.last_activity_at = Some(now);
            s.stop_held_for_subagents = turn_is_over;
        }
    }
}

fn subagent_started(mut s: StatusState, id: &str, now: i64, listed: bool) -> StatusState {
    match s.active_subagents.iter_mut().find(|a| a.id == id) {
        Some(known) => {
            known.last_seen_at = now;
            known.failing = false;
        }
        None => {
            let list = if listed { Listing::New } else { Listing::None };
            s.active_subagents.push(Subagent::new(id, now, list));
        }
    }
    // Hooks can overtake each other: on a Ready pane the Turn's end came first.
    let turn_is_over = s.state == DotState::Ready;
    busy_with_subagents(&mut s, now, turn_is_over);
    s
}

/// The Agent's own list: the set becomes it (`subagentsListed`).
fn subagents_listed(mut s: StatusState, ids: &[String], now: i64, adds: bool, partial: bool) -> StatusState {
    s.subagent_lists = SubagentLists::Sent;
    // Such a list speaks only for those an earlier one named.
    let loose = partial || !adds;
    let spared = |a: &Subagent| {
        if loose {
            a.list != Listing::Listed
        } else {
            a.list == Listing::New && now - a.started_at < SUBAGENT_LIST_GRACE_MS
        }
    };
    let mut added: Vec<Subagent> = Vec::new();
    if adds {
        for id in ids {
            if !s.active_subagents.iter().chain(&added).any(|a| a.id == *id) {
                added.push(Subagent::new(id, now, Listing::Listed));
            }
        }
    }
    let named = |a: &Subagent| ids.contains(&a.id);
    if added.is_empty() && !s.active_subagents.iter().any(|a| named(a) || spared(a)) {
        keep_subagents(&mut s, |_| false);
        return s;
    }
    s.active_subagents.retain(|a| named(a) || spared(a));
    for a in &mut s.active_subagents {
        if named(a) {
            a.last_seen_at = now;
            a.list = Listing::Listed;
            a.failing = false;
        } else if !loose {
            a.list = Listing::Missed;
        }
    }
    if !added.is_empty() {
        s.active_subagents.append(&mut added);
        // A pane at rest has no Turn of its own, so it only waits for these.
        busy_with_subagents(&mut s, now, true);
    }
    s
}

/// A sign of life; an unknown id is nothing (`subagentSeen`).
fn subagent_seen(mut s: StatusState, id: &str, now: i64, failing: bool) -> StatusState {
    if let Some(a) = s.active_subagents.iter_mut().find(|a| a.id == id) {
        a.last_seen_at = now;
        a.failing = failing;
    }
    s
}

/// The one whose last message was an error is gone, unless several fit
/// (`subagentFailed`).
fn subagent_failed(mut s: StatusState) -> StatusState {
    if s.active_subagents.iter().filter(|a| a.failing).count() == 1 {
        keep_subagents(&mut s, |a| !a.failing);
    }
    s
}

/// Shrink the Subagent set to those `keep` accepts (`keepSubagents`): a stop,
/// the Agent's list, the silence limit, or the user forgetting them. Emptying
/// it releases a held Stop on a Working pane. Whether anything left the set.
fn keep_subagents(s: &mut StatusState, keep: impl Fn(&Subagent) -> bool) -> bool {
    let before = s.active_subagents.len();
    s.active_subagents.retain(keep);
    if s.active_subagents.len() == before {
        return false;
    }
    if s.active_subagents.is_empty() && s.stop_held_for_subagents && s.state == DotState::Working {
        s.stop_held_for_subagents = false;
        s.state = if s.mode == Mode::Agent { DotState::Ready } else { DotState::Idle };
    }
    true
}

// ── Compound handlers ──

/// Output during a **Cancel check** (`cancelCheckOutput`).
fn cancel_check_output(mut s: StatusState, now: i64) -> StatusState {
    let since = s.cancel_check_since.unwrap_or(now);
    s.last_activity_at = Some(now);
    if now - since < CANCEL_QUIET_MS {
        return s;
    }
    s.cancel_check_since = None;
    if s.state == DotState::Waiting {
        s.state = DotState::Working;
        s.working_since = Some(now);
    }
    s
}

/// A settled **Cancel check** (`settleCancelCheck`): `None` while waiting.
fn settle_cancel_check(s: &StatusState, now: i64) -> Option<StatusState> {
    let since = s.cancel_check_since?;
    if s.title_held {
        return None;
    }
    let quiet_since = since.max(s.last_activity_at.unwrap_or(0));
    if now - quiet_since < CANCEL_QUIET_MS {
        return None;
    }
    let mut s = s.clone();
    s.state = DotState::Idle;
    s.cancel_check_since = None;
    s.active_subagents = Vec::new();
    s.stop_held_for_subagents = false;
    Some(s)
}

fn reduce_output(mut s: StatusState, bytes: i64, now: i64, config: &StatusConfig) -> StatusState {
    if s.mode != Mode::Agent {
        return s;
    }
    if s.cancel_check_since.is_some() {
        // The echo of the user's own typing ends nothing (`reduceOutput`).
        if now - s.last_input_at <= INPUT_GATE_MS {
            return s;
        }
        s = cancel_check_output(s, now);
    }
    if s.hook_driven {
        s.last_activity_at = Some(now);
        return s;
    }
    if now - s.last_input_at <= INPUT_GATE_MS {
        return s;
    }
    let mut bytes_since_idle = s.bytes_since_idle;
    if let Some(last) = s.last_output_chunk_at {
        if now - last > INACTIVITY_RESET_MS {
            bytes_since_idle = 0;
        }
    }
    bytes_since_idle += bytes;

    if s.state == DotState::Working {
        s.bytes_since_idle = bytes_since_idle;
        s.last_output_chunk_at = Some(now);
        s.last_activity_at = Some(now);
        return s;
    }

    if bytes_since_idle >= config.activity_byte_threshold {
        let (hits, fire) = record_threshold_hit(&s.threshold_hit_times, now);
        s.bytes_since_idle = 0;
        s.threshold_hit_times = hits;
        s.last_output_chunk_at = Some(now);
        return if fire { record_activity(s, now) } else { s };
    }
    s.bytes_since_idle = bytes_since_idle;
    s.last_output_chunk_at = Some(now);
    s
}

fn reduce_keystroke(s: StatusState, key: Key, now: i64) -> StatusState {
    let acked = if s.state == DotState::Error && s.pre_error_state.is_some() {
        clear_error(s)
    } else {
        s
    };
    let mut base = acked;
    base.last_input_at = now;
    base.bytes_since_idle = 0;

    let busy_agent = base.mode == Mode::Agent
        && matches!(base.state, DotState::Working | DotState::Waiting);
    if key == Key::Cancel && busy_agent {
        base.cancel_check_since = Some(now);
        return base;
    }

    if base.state == DotState::Waiting && base.mode == Mode::Agent {
        return match key {
            Key::Answer => apply_hook(base, Transition::Working, now, false),
            _ => base,
        };
    }

    if base.state == DotState::Working && base.mode == Mode::Agent {
        return base;
    }

    mark_idle(clear_error(base))
}

fn reduce_tick(mut s: StatusState, now: i64) -> StatusState {
    if let Some(settled) = settle_cancel_check(&s, now) {
        return settled;
    }
    // One no list vouches for ages out in every state (`reduceTick`).
    let lists_count = s.subagent_lists != SubagentLists::Missing;
    if keep_subagents(&mut s, |a| {
        now - a.last_seen_at <= SUBAGENT_SILENCE_MS
            || (lists_count && matches!(a.list, Listing::New | Listing::Listed))
    }) {
        return s;
    }
    // While it runs, the check decides (`reduceTick`).
    if s.cancel_check_since.is_some() {
        return s;
    }
    if s.state != DotState::Working || s.shell_command_running || s.title_held {
        return s;
    }
    if !s.active_subagents.is_empty() {
        return s;
    }
    let Some(last) = s.last_activity_at.or(s.working_since) else {
        return s;
    };
    let threshold = if s.hook_driven {
        HOOK_IDLE_BACKSTOP_MS
    } else {
        IDLE_THRESHOLD_MS
    };
    if now - last > threshold {
        s.state = if s.mode == Mode::Agent {
            DotState::Ready
        } else {
            DotState::Idle
        };
    }
    s
}

fn reduce_title(mut s: StatusState, status: TitleStatus, now: i64) -> StatusState {
    if s.mode != Mode::Agent {
        return s;
    }
    if status != TitleStatus::None {
        s.cancel_check_since = None;
    }
    match status {
        TitleStatus::None => {
            s.title_held = false;
            s
        }
        TitleStatus::Waiting => {
            s.state = DotState::Waiting;
            s.hook_driven = true;
            s.title_held = true;
            s.pre_error_state = None;
            s
        }
        TitleStatus::Working if s.state == DotState::Working => {
            s.hook_driven = true;
            s.title_held = true;
            s.last_activity_at = Some(now);
            s
        }
        TitleStatus::Working => {
            s.state = DotState::Working;
            s.hook_driven = true;
            s.title_held = true;
            s.working_since = Some(now);
            s.last_activity_at = Some(now);
            s.stop_held_for_subagents = false;
            s.pre_error_state = None;
            s
        }
    }
}

/// The status reducer: `statusReducer` in `statusReducer.ts`.
pub fn reduce(s: StatusState, e: &StatusEvent, config: &StatusConfig) -> StatusState {
    let mut after = reduce_event(s, e, config);
    // A Cancel check lives only on a busy Agent.
    if after.cancel_check_since.is_some()
        && (after.mode != Mode::Agent
            || !matches!(after.state, DotState::Working | DotState::Waiting))
    {
        after.cancel_check_since = None;
    }
    after
}

fn reduce_event(s: StatusState, e: &StatusEvent, config: &StatusConfig) -> StatusState {
    match e {
        StatusEvent::Hook { transition, now, starts_turn } => {
            apply_hook(s, *transition, *now, starts_turn.unwrap_or(false))
        }
        StatusEvent::Title { status, now, .. } => reduce_title(s, *status, *now),
        StatusEvent::TitleTurnEnded { now } => {
            if s.mode == Mode::Agent && matches!(s.state, DotState::Working | DotState::Waiting) {
                apply_hook(s, Transition::Idle, *now, false)
            } else {
                s
            }
        }
        StatusEvent::AgentDetected => {
            let mut s = s;
            if s.mode != Mode::Agent {
                s.mode = Mode::Agent;
                s.shell_command_running = false;
            }
            s
        }
        StatusEvent::AgentExited => {
            let mut s = s;
            if s.mode != Mode::Shell {
                s.mode = Mode::Shell;
                s.hook_driven = false;
                s.active_subagents = Vec::new();
                s.subagent_lists = SubagentLists::Unseen;
                s.stop_held_for_subagents = false;
                s.title_held = false;
            }
            s
        }
        StatusEvent::ShellCommandStarted { now } => {
            if s.mode == Mode::Agent {
                return s;
            }
            let mut s = s;
            s.shell_command_running = true;
            record_activity(s, *now)
        }
        StatusEvent::ShellCommandEnded { exit } => {
            if s.mode == Mode::Agent {
                return s;
            }
            let mut s = s;
            s.shell_command_running = false;
            if shell_exit_is_error(*exit) {
                record_error(s)
            } else {
                record_exit_success(s)
            }
        }
        StatusEvent::Output { bytes, now } => reduce_output(s, *bytes, *now, config),
        StatusEvent::Keystroke { key, now } => reduce_keystroke(s, *key, *now),
        StatusEvent::SubagentStarted { agent_id, now, listed } => subagent_started(s, agent_id, *now, *listed),
        StatusEvent::SubagentStopped { agent_id, .. } => {
            let mut s = s;
            keep_subagents(&mut s, |a| a.id != *agent_id);
            s
        }
        StatusEvent::SubagentsListed { agent_ids, now, adds, partial } => {
            subagents_listed(s, agent_ids, *now, *adds, *partial)
        }
        StatusEvent::SubagentListMissing => {
            let mut s = s;
            if s.subagent_lists == SubagentLists::Unseen {
                s.subagent_lists = SubagentLists::Missing;
            }
            s
        }
        StatusEvent::SubagentSeen { agent_id, now, failing } => subagent_seen(s, agent_id, *now, *failing),
        StatusEvent::SubagentFailed => subagent_failed(s),
        StatusEvent::SubagentsForgotten => {
            let mut s = s;
            keep_subagents(&mut s, |_| false);
            s
        }
        StatusEvent::PtyExited { code } => {
            let mut s = s;
            s.active_subagents = Vec::new();
            s.subagent_lists = SubagentLists::Unseen;
            s.stop_held_for_subagents = false;
            s.title_held = false;
            if shell_exit_is_error(*code) {
                record_error(s)
            } else {
                record_exit_success(s)
            }
        }
        StatusEvent::Tick { now, .. } => reduce_tick(s, *now),
        StatusEvent::Focus => mark_idle(s),
        StatusEvent::Click => mark_idle(clear_error(s)),
        StatusEvent::RecordOutput { now } => record_activity(s, *now),
        StatusEvent::RecordError => record_error(s),
        StatusEvent::RecordExitSuccess => record_exit_success(s),
        StatusEvent::ClearError => clear_error(s),
        StatusEvent::ClearWaiting => clear_waiting(s),
        StatusEvent::ClearActive => clear_active(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mode: Mode, events: &[StatusEvent]) -> StatusState {
        events.iter().fold(StatusState::initial(mode), |s, e| {
            reduce(s, e, &StatusConfig::default())
        })
    }

    #[test]
    fn a_turn_runs_working_to_ready() {
        let s = run(
            Mode::Agent,
            &[
                StatusEvent::Hook { transition: Transition::Working, now: 1, starts_turn: Some(true) },
                StatusEvent::Hook { transition: Transition::Ready, now: 2, starts_turn: None },
            ],
        );
        assert_eq!(s.state, DotState::Ready);
        assert!(s.hook_driven);
    }

    #[test]
    fn a_ready_with_live_subagents_is_held_until_they_drain() {
        let s = run(
            Mode::Agent,
            &[
                StatusEvent::Hook { transition: Transition::Working, now: 1, starts_turn: None },
                started("a", 2),
                StatusEvent::Hook { transition: Transition::Ready, now: 3, starts_turn: None },
            ],
        );
        assert_eq!(s.state, DotState::Working);
        assert!(s.stop_held_for_subagents);
        let s = reduce(
            s,
            &StatusEvent::SubagentStopped { agent_id: "a".into(), now: 4 },
            &StatusConfig::default(),
        );
        assert_eq!(s.state, DotState::Ready);
    }

    fn started(id: &str, now: i64) -> StatusEvent {
        StatusEvent::SubagentStarted { agent_id: id.into(), now, listed: false }
    }

    fn listed_start(id: &str, now: i64) -> StatusEvent {
        StatusEvent::SubagentStarted { agent_id: id.into(), now, listed: true }
    }

    fn list(ids: &[&str], now: i64) -> StatusEvent {
        StatusEvent::SubagentsListed { agent_ids: ids.iter().map(|i| i.to_string()).collect(), now, adds: true, partial: false }
    }

    fn seen(id: &str, now: i64, failing: bool) -> StatusEvent {
        StatusEvent::SubagentSeen { agent_id: id.into(), now, failing }
    }

    fn ids(s: &StatusState) -> Vec<&str> {
        s.active_subagents.iter().map(|a| a.id.as_str()).collect()
    }

    const HOUR: i64 = 60 * 60_000;

    #[test]
    fn two_hours_of_silence_drop_a_subagent_in_every_state() {
        assert_eq!(SUBAGENT_SILENCE_MS, 2 * HOUR);
        let c = StatusConfig::default();
        let held = run(Mode::Agent, &[hook(Transition::Working, 0), started("a", 0), hook(Transition::Ready, 1)]);
        let waiting = reduce(held.clone(), &tick(2 * HOUR), &c);
        assert_eq!((waiting.state, waiting.active_subagents.len()), (DotState::Working, 1));
        assert_eq!(reduce(held.clone(), &tick(2 * HOUR + 1), &c).state, DotState::Ready);
        // A sign of life starts the two hours again; one of an unknown
        // Subagent does nothing.
        let s = reduce(held.clone(), &seen("a", HOUR, false), &c);
        assert_eq!((s.state, s.active_subagents[0].started_at), (DotState::Working, 0));
        let s = reduce(s, &tick(3 * HOUR), &c);
        assert_eq!(ids(&s), ["a"]);
        assert_eq!(reduce(s, &tick(3 * HOUR + 1), &c).state, DotState::Ready);
        assert_eq!(reduce(held.clone(), &seen("z", HOUR, false), &c), held);
        for (t, state) in [(Transition::Waiting, DotState::Waiting), (Transition::Error, DotState::Error)] {
            let s = run(Mode::Agent, &[hook(Transition::Working, 0), started("a", 0), hook(t, 1), tick(2 * HOUR + 1)]);
            assert_eq!(s.state, state);
            assert!(s.active_subagents.is_empty());
        }
    }

    #[test]
    fn the_agents_own_list_decides_with_no_limit() {
        let c = StatusConfig::default();
        let held = run(
            Mode::Agent,
            &[
                hook(Transition::Working, 0),
                listed_start("a", 0),
                listed_start("b", 0),
                list(&["a", "b", "new"], 1),
                hook(Transition::Ready, 1),
            ],
        );
        assert_eq!(ids(&held), ["a", "b", "new"]);
        let held = reduce(held, &tick(50 * HOUR), &c);
        assert_eq!((held.state, held.active_subagents.len()), (DotState::Working, 3));
        let one = reduce(held, &list(&["b"], 50 * HOUR), &c);
        assert_eq!((ids(&one), one.active_subagents[0].started_at), (vec!["b"], 0));
        let only_removes = StatusEvent::SubagentsListed { agent_ids: vec!["b".into(), "z".into()], now: 1, adds: false, partial: false };
        assert_eq!(ids(&reduce(one.clone(), &only_removes, &c)), ["b"]);
        assert_eq!(reduce(one, &list(&[], 51 * HOUR), &c).state, DotState::Ready);
    }

    #[test]
    fn an_agent_that_turns_out_to_send_no_list_falls_under_the_limit() {
        let begin = [hook(Transition::Working, 0), listed_start("a", 0)];
        let missing = StatusEvent::SubagentListMissing;
        let c = StatusConfig::default();
        let s = run(Mode::Agent, &[begin.to_vec(), vec![missing.clone(), hook(Transition::Ready, 1)]].concat());
        assert_eq!((s.state, ids(&s)), (DotState::Working, vec!["a"]), "a missing list drops nothing");
        assert_eq!(reduce(s, &tick(2 * HOUR + 1), &c).state, DotState::Ready);
        // Once a list was seen, one without it changes nothing.
        let s = run(Mode::Agent, &[begin.to_vec(), vec![list(&["a"], 1), missing]].concat());
        assert_eq!(ids(&reduce(s, &tick(9 * HOUR), &c)), ["a"]);
    }

    #[test]
    fn a_list_may_miss_a_subagent_that_has_only_just_started_once() {
        let c = StatusConfig::default();
        let s = run(
            Mode::Agent,
            &[hook(Transition::Working, 0), listed_start("a", 0), list(&[], 1000), hook(Transition::Ready, 1000)],
        );
        assert_eq!((s.state, ids(&s)), (DotState::Working, vec!["a"]));
        assert_eq!(reduce(s.clone(), &list(&[], 2000), &c).state, DotState::Ready, "spared once");
        assert_eq!(reduce(s.clone(), &tick(2 * HOUR + 1), &c).state, DotState::Ready, "and under the limit");
        let s = reduce(reduce(s, &list(&["a"], 2000), &c), &tick(9 * HOUR), &c);
        assert_eq!(ids(&s), ["a"], "named after all");
        let late = [hook(Transition::Working, 0), listed_start("a", 0), list(&[], SUBAGENT_LIST_GRACE_MS)];
        assert!(run(Mode::Agent, &late).active_subagents.is_empty());
    }

    #[test]
    fn a_list_that_may_leave_some_out_drops_only_those_it_named_before() {
        let c = StatusConfig::default();
        let s = run(
            Mode::Agent,
            &[hook(Transition::Working, 0), listed_start("named", 0), list(&["named"], 1), listed_start("fore", 2)],
        );
        for (adds, partial) in [(false, false), (true, true)] {
            let e = StatusEvent::SubagentsListed { agent_ids: vec![], now: HOUR, adds, partial };
            assert_eq!(ids(&reduce(s.clone(), &e, &c)), ["fore"]);
        }
        assert!(reduce(s, &list(&[], HOUR), &c).active_subagents.is_empty());
    }

    #[test]
    fn a_start_that_comes_after_the_turns_end_still_ends_in_ready() {
        // Codex and Copilot were seen to send them in that order.
        let late = run(Mode::Agent, &[hook(Transition::Ready, 0), started("a", 1)]);
        assert_eq!((late.state, late.stop_held_for_subagents), (DotState::Working, true));
        let stop = StatusEvent::SubagentStopped { agent_id: "a".into(), now: 5 };
        assert_eq!(reduce(late, &stop, &StatusConfig::default()).state, DotState::Ready);
        let listed = run(Mode::Agent, &[list(&["a"], 1), list(&[], 20_000)]);
        assert_eq!(listed.state, DotState::Ready);
    }

    #[test]
    fn a_failure_notice_drops_the_one_subagent_that_was_failing() {
        let both = [started("a", 0), started("b", 0), seen("a", 1, true)];
        let s = run(Mode::Agent, &[both.to_vec(), vec![StatusEvent::SubagentFailed]].concat());
        assert_eq!(ids(&s), ["b"]);
        let s = run(Mode::Agent, &[both.to_vec(), vec![seen("b", 2, true), StatusEvent::SubagentFailed]].concat());
        assert_eq!(ids(&s), ["a", "b"], "two fit: neither is dropped");
        let s = run(Mode::Agent, &[both.to_vec(), vec![seen("a", 2, false), StatusEvent::SubagentFailed]].concat());
        assert_eq!(ids(&s), ["a", "b"], "it recovered");
    }

    #[test]
    fn forgetting_subagents_releases_a_held_stop_only() {
        let forget = StatusEvent::SubagentsForgotten;
        let held = [hook(Transition::Working, 0), started("a", 0), started("b", 0), hook(Transition::Ready, 1)];
        let s = reduce(run(Mode::Agent, &held), &forget, &StatusConfig::default());
        assert_eq!(s.state, DotState::Ready);
        assert!(s.active_subagents.is_empty() && !s.stop_held_for_subagents);
        let s = run(Mode::Agent, &[hook(Transition::Working, 0), started("a", 0), forget.clone()]);
        assert_eq!(s.state, DotState::Working, "the Agent itself is still at work");
        let s = run(Mode::Agent, &[hook(Transition::Working, 0)]);
        assert_eq!(reduce(s.clone(), &forget, &StatusConfig::default()), s);
    }

    #[test]
    fn an_exit_takes_the_subagents_with_it() {
        for exit in [StatusEvent::RecordError, StatusEvent::RecordExitSuccess] {
            let s = run(Mode::Agent, &[hook(Transition::Working, 0), started("a", 0), hook(Transition::Ready, 1), exit]);
            assert!(s.active_subagents.is_empty() && !s.stop_held_for_subagents);
        }
    }

    #[test]
    fn an_answer_keeps_the_hold_and_a_new_prompt_clears_it() {
        let asked = run(
            Mode::Agent,
            &[hook(Transition::Working, 0), started("a", 0), hook(Transition::Ready, 1), hook(Transition::Waiting, 2)],
        );
        let c = StatusConfig::default();
        let s = reduce(asked.clone(), &StatusEvent::Keystroke { key: Key::Answer, now: 3 }, &c);
        assert_eq!(s.state, DotState::Working);
        assert!(s.stop_held_for_subagents);
        let prompt = StatusEvent::Hook { transition: Transition::Working, now: 3, starts_turn: Some(true) };
        assert!(!reduce(asked, &prompt, &c).stop_held_for_subagents);
    }

    #[test]
    fn a_mid_turn_failure_returns_to_working_when_acknowledged() {
        let s = run(
            Mode::Agent,
            &[
                StatusEvent::Hook { transition: Transition::Working, now: 1, starts_turn: None },
                StatusEvent::Hook { transition: Transition::ErrorMidTurn, now: 2, starts_turn: None },
                StatusEvent::Click,
            ],
        );
        assert_eq!(s.state, DotState::Working);
    }

    #[test]
    fn shells_skip_ready() {
        let s = run(
            Mode::Shell,
            &[
                StatusEvent::ShellCommandStarted { now: 1 },
                StatusEvent::ShellCommandEnded { exit: Some(0) },
            ],
        );
        assert_eq!(s.state, DotState::Idle);
        let s = run(
            Mode::Shell,
            &[
                StatusEvent::ShellCommandStarted { now: 1 },
                StatusEvent::ShellCommandEnded { exit: Some(130) },
            ],
        );
        assert_eq!(s.state, DotState::Idle, "Ctrl+C is not a failure");
    }

    #[test]
    fn events_read_the_typescript_json_shape() {
        let e: StatusEvent = serde_json::from_str(
            r#"{"kind":"keystroke","key":"cancel","now":5}"#,
        )
        .unwrap();
        assert_eq!(e, StatusEvent::Keystroke { key: Key::Cancel, now: 5 });
        let e: StatusEvent =
            serde_json::from_str(r#"{"kind":"shellCommandEnded"}"#).unwrap();
        assert_eq!(e, StatusEvent::ShellCommandEnded { exit: None });
    }

    fn hook(t: Transition, now: i64) -> StatusEvent {
        StatusEvent::Hook { transition: t, now, starts_turn: None }
    }
    fn cancel(now: i64) -> StatusEvent {
        StatusEvent::Keystroke { key: Key::Cancel, now }
    }
    fn tick(now: i64) -> StatusEvent {
        StatusEvent::Tick { now, rule: None }
    }
    fn output(now: i64) -> StatusEvent {
        StatusEvent::Output { bytes: 40, now }
    }

    #[test]
    fn a_cancel_key_starts_a_check_that_settles_to_idle_after_quiet() {
        let armed = run(
            Mode::Agent,
            &[
                hook(Transition::Working, 0),
                started("a", 1),
                cancel(1000),
                output(1500),
            ],
        );
        assert_eq!(armed.state, DotState::Working);
        assert_eq!(armed.cancel_check_since, Some(1000));
        let c = StatusConfig::default();
        // Output inside the input gate (the popup redraw) holds nothing back.
        assert_eq!(reduce(armed.clone(), &tick(3999), &c).state, DotState::Working);
        let settled = reduce(armed, &tick(4000), &c);
        assert_eq!(settled.state, DotState::Idle);
        assert!(settled.active_subagents.is_empty());
        assert_eq!(settled.cancel_check_since, None);
    }

    #[test]
    fn output_three_seconds_after_the_key_means_the_agent_carried_on() {
        let s = run(Mode::Agent, &[hook(Transition::Working, 0), cancel(1000), output(4000)]);
        assert_eq!(s.state, DotState::Working);
        assert_eq!(s.cancel_check_since, None);
        let w = run(Mode::Agent, &[hook(Transition::Waiting, 0), cancel(1000), output(4200)]);
        assert_eq!(w.state, DotState::Working);
        assert_eq!(w.working_since, Some(4200));
    }

    #[test]
    fn a_hook_during_the_check_wins() {
        let s = run(Mode::Agent, &[hook(Transition::Working, 0), cancel(1000), hook(Transition::Ready, 1200)]);
        assert_eq!(s.state, DotState::Ready);
        assert_eq!(s.cancel_check_since, None);
        let s = run(Mode::Agent, &[hook(Transition::Working, 0), cancel(1000), hook(Transition::Waiting, 1200), tick(9000)]);
        assert_eq!(s.state, DotState::Waiting);
    }

    #[test]
    fn an_agent_with_no_hooks_settles_to_idle_not_ready() {
        let c = StatusConfig::default();
        let mut s = StatusState::initial(Mode::Agent);
        s.state = DotState::Working;
        s.working_since = Some(0);
        s.last_activity_at = Some(900);
        let s = reduce(s, &cancel(1000), &c);
        assert_eq!(reduce(s.clone(), &tick(3100), &c).state, DotState::Working);
        assert_eq!(reduce(s, &tick(4000), &c).state, DotState::Idle);
    }

    #[test]
    fn a_busy_title_holds_the_check_off() {
        let s = run(
            Mode::Agent,
            &[
                StatusEvent::Title { status: TitleStatus::Working, now: 0, starts_turn: None },
                cancel(1000),
                tick(60_000),
            ],
        );
        assert_eq!(s.state, DotState::Working);
    }

    #[test]
    fn cancel_keys_are_a_bare_esc_or_ctrl_c() {
        assert!(is_cancel_key(b"\x1b"));
        assert!(is_cancel_key(b"\x03"));
        assert!(!is_cancel_key(b"\x1b[A"));
        assert!(!is_cancel_key(b"\x1b[I"));
    }

    /// Random event sequences recorded from the TypeScript reducer
    /// (`statusParity.test.ts` writes and checks the file): every state after
    /// every event must match.
    #[test]
    fn matches_the_typescript_reducer() {
        let raw = include_str!("../../../../src/lib/__tests__/fixtures/statusParity.json");
        let doc: serde_json::Value = serde_json::from_str(raw).unwrap();
        let mut checked = 0;
        for (i, run) in doc["runs"].as_array().unwrap().iter().enumerate() {
            let mode: Mode = serde_json::from_value(run["mode"].clone()).unwrap();
            let config = StatusConfig {
                activity_byte_threshold: run["threshold"].as_i64().unwrap(),
            };
            let mut s = StatusState::initial(mode);
            for (j, step) in run["steps"].as_array().unwrap().iter().enumerate() {
                let e: StatusEvent = serde_json::from_value(step["event"].clone())
                    .unwrap_or_else(|err| panic!("run {i} step {j}: {err}: {}", step["event"]));
                s = reduce(s, &e, &config);
                let want: StatusState = serde_json::from_value(step["state"].clone())
                    .unwrap_or_else(|err| panic!("run {i} step {j} state: {err}"));
                assert_eq!(s, want, "run {i} step {j} after {}", step["event"]);
                assert_eq!(
                    event_starts_turn(&e),
                    step["startsTurn"].as_bool().unwrap(),
                    "run {i} step {j}"
                );
                checked += 1;
            }
        }
        assert!(checked > 1000, "only {checked} steps checked");
    }
}
