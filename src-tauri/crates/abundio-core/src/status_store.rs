//! Every PTY's status, kept in Rust (ADR-0063, docs/plans/remote-hosts.md
//! phase 3).
//!
//! The same semantics as the frontend's `ptyActivityStore`, which today is the
//! authority: it runs the reducer on store-level events with the byte
//! heuristic and ESC fields reset each time (`hydrate` there), creates and
//! drops entries outside the reducer (`initPty`, `removePty`), records a
//! running shell command outside it (`setShellCommandRunning`), bumps the
//! activity time outside it (`touchLastOutput`, even for a PTY with no entry
//! yet, which a later fresh entry then picks up), and runs the idle scan as a
//! `tick` over every PTY.
//!
//! Since phase 3c this store is the authority: Windows still apply each change
//! at once (a prediction) and send it here (`status_apply`); Rust's answer
//! wins, and the idle scan runs only here (`start_ticker`). The shadow-mode
//! replay (`shadow`) remains as the test that the two agree.

use dashmap::DashMap;
use serde::{Deserialize, Serialize};

use crate::status_machine::{
    reduce, DotState, Mode, PreError, StatusConfig, StatusEvent, StatusState, Subagent,
};

#[derive(Default)]
pub struct StatusStore {
    by_pty: DashMap<String, StatusState>,
    /// Activity times for PTYs with no entry yet (`touchLastOutput` first).
    touched: DashMap<String, i64>,
    /// The Clients (Windows) each PTY's status updates go to: every Window
    /// that shows it (phase 9: two apps on one Host), the one that started
    /// it first.
    owners: DashMap<String, Vec<crate::event_sink::ClientId>>,
    /// Per-PTY update counter, so a Client never applies an older update
    /// over a newer one (command replies and tick events can interleave).
    seqs: DashMap<String, u64>,
    /// Each PTY's Agent, as its Window or a hook said, and what its terminal
    /// titles have said this agent session (**Title status**, ADR-0047,
    /// `title_status.rs`). Before a title has shown a status, a
    /// Title-status Agent's hooks are dropped.
    titles: DashMap<String, TitleEntry>,
    /// What the Host knows of each PTY's Agent ([`PaneAgent`]). `titles`
    /// cannot tell an Agent that exited from one never heard of.
    pane_agents: DashMap<String, PaneAgent>,
    /// Where changes of `pane_agents` go, in order (`pane_agent_saver.rs`).
    pane_agent_changes: std::sync::OnceLock<crossbeam_channel::Sender<PaneAgentChange>>,
    /// Where every change of what an Agent is at goes (`interrupted.rs`).
    work_signals: std::sync::OnceLock<crossbeam_channel::Sender<WorkSignal>>,
    state_changes: std::sync::OnceLock<crossbeam_channel::Sender<StateChange>>,
    /// PTYs whose resume found nothing, so the plain start in its spawn
    /// script ran instead (the Orchestrator, ADR-0057).
    resume_failed: dashmap::DashSet<String>,
    /// OpenCode 1.x: PTYs whose last turn was cancelled (`openCodeCancelGate`).
    open_code_cancelled: dashmap::DashSet<String>,
    /// The latest change Rust made by itself (a hook, an exit, a title, the
    /// idle scan) per PTY: its update's seq and cause. Every update names
    /// it, so a Window can tell a change it has not heard of yet from a
    /// wrong prediction of its own.
    host: DashMap<String, (u64, StatusEvent)>,
    /// PTYs whose shell started a command (not an Agent) that has not ended:
    /// only such a command's end counts. A shell reports an end at every
    /// prompt, the first one too, with the exit code of whatever ran last
    /// (its startup files, the command before an empty Enter).
    shell_started: dashmap::DashSet<String>,
    /// Each PTY's output heuristic (phase 6d-5): what `reduce_output` keeps
    /// between reads (bytes since idle, threshold crossings, the last read
    /// and the last input). Only output carries it into the reducer.
    gates: DashMap<String, OutputGate>,
    /// The **Activity byte threshold** setting; 0 means the default.
    byte_threshold: std::sync::atomic::AtomicI64,
    /// **Screen status** (ADR-0070, `screen_status.rs`): the PTYs of a
    /// Screen-status Agent whose output has not been read off the screen
    /// yet: when the first and the last of it came.
    screen_dirty: DashMap<String, (i64, i64)>,
    /// PTYs whose Waiting a prompt on the screen set, and only the screen
    /// may lift.
    screen_waits: dashmap::DashSet<String>,
    /// The session file Copilot keeps in each PTY, as its last Subagent start
    /// named it (`copilot_log.rs`).
    subagent_logs: DashMap<String, std::path::PathBuf>,
    /// What each PTY's Agent listed as **Background work** when its last Turn
    /// ended. No part of the status: the pane is Ready while it runs.
    background: DashMap<String, BackgroundWork>,
    /// Each pane's sessions and Turn starts, to read a Turn's tokens by.
    turns: std::sync::Arc<crate::turn_tokens::PaneTurns>,
    /// Held while the screen checks a pane's state and applies its change,
    /// and while a hook is applied (`hook_apply::apply`), so a hook that
    /// lands between the two (a `Stop`) is never overwritten by the screen.
    screen_gate: std::sync::Mutex<()>,
}

/// Whether an Agent still has **Background work** going after its Turn ended
/// (a shell, a monitor, a workflow, a wake-up it scheduled), as it says itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BackgroundWork {
    Runs,
    Nothing,
    /// It did not say, or what it said proves nothing.
    #[default]
    Unknown,
}

/// What the Host knows of the Agent in a PTY (ADR-0063, ABUNDIO-63). Only a
/// known exit may make a pane forget its Agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PaneAgent {
    /// Nothing heard of one.
    #[default]
    Unknown,
    /// One runs: which (`None`: not known yet) and its latest **Agent
    /// session id**, once a hook named it.
    Running { agent_id: Option<String>, session_id: Option<String> },
    /// One ran here and exited, and none started since.
    Exited,
}

/// What an Agent is in the middle of, as an Abundio server saves it
/// (ADR-0101).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Working,
    Waiting,
}

/// What a status says its Agent is in the middle of.
fn work_in(s: &StatusState) -> Option<Work> {
    match (s.mode, s.state) {
        (Mode::Agent, DotState::Working) => Some(Work::Working),
        (Mode::Agent, DotState::Waiting) => Some(Work::Waiting),
        _ => None,
    }
}

/// Something about the work of one PTY's Agent changed: read it afresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkSignal {
    pub pty_id: String,
    pub what: WorkEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkEvent {
    Changed,
    /// Its Agent, session or terminal ended: what the server's own stop does
    /// too, so it is not believed at once.
    Ended,
    TurnStarted,
}

/// A PTY's status moved from one state to another, whoever caused it and
/// whether or not a Window watches it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateChange {
    pub pty_id: String,
    pub from: DotState,
    pub to: DotState,
}

/// One PTY's [`PaneAgent`] changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneAgentChange {
    pub pty_id: String,
    pub before: PaneAgent,
    pub after: PaneAgent,
}

#[derive(Debug, Clone, Default)]
struct OutputGate {
    bytes_since_idle: i64,
    threshold_hit_times: Vec<i64>,
    last_input_at: i64,
    last_output_chunk_at: Option<i64>,
}

#[derive(Default)]
struct TitleEntry {
    agent: Option<String>,
    track: crate::title_status::TitleTrack,
    /// The last **Program status** (ADR-0090) of this agent session. Once
    /// there is one, its titles, the output heuristic and the Cancel check
    /// no longer move the pane.
    program: Option<crate::program_status::ProgramStatus>,
    /// What Lumo's progress sequence and hooks have said this agent session.
    progress: ProgressTrack,
    /// The main session Vibe or Lumo said it opened (`session_start`), until
    /// it ends.
    session: Option<String>,
    /// Bumped whenever a grace window must no longer end the Turn.
    grace: u64,
}

/// One agent session's **Progress status** (ADR-0091).
#[derive(Default)]
struct ProgressTrack {
    /// The last one announced. Once there is one, the output heuristic and
    /// the Cancel check no longer move the pane.
    last: Option<crate::progress_status::Progress>,
    /// Whether any of its hooks arrived: only then does a Turn's end without
    /// a `turn_end` mean a cancel or a failure.
    hooks_heard: bool,
    /// `turn_end` came while the Turn still showed as running: its end means
    /// Ready. A queued message starts the next Turn with no end between.
    finished: bool,
    /// The Turn's end came without a `turn_end`: the grace window runs.
    awaiting: bool,
    /// Sessions of Lumos started inside the pane's own one.
    inner: Vec<String>,
    /// The pane's own Lumo sent `user_prompt` and no `turn_end` since: what
    /// tells a Turn at work when there is no Progress status
    /// (`LUMO_NO_PROGRESS`).
    hook_turn: bool,
    /// The pane's Agent is not known to mean its status by this, but said it
    /// is busy: kept for when a hook shows that it is one that does (a custom
    /// Agent that wraps Lumo).
    unread: Option<crate::progress_status::Progress>,
}

impl TitleEntry {
    fn reset(&mut self) {
        self.track = Default::default();
        self.program = None;
        self.progress = Default::default();
        self.session = None;
        self.grace += 1;
    }
}

/// What a title did (`StatusStore::title_changed`).
#[derive(Debug, Default)]
pub struct TitleOutcome {
    pub update: Option<StatusUpdate>,
    /// A grace window to run: call `title_grace_ended` with this after
    /// `title_status::TURN_END_GRACE_MS`.
    pub grace: Option<u64>,
}

/// What a Progress status did (`StatusStore::progress_status`).
#[derive(Debug, Default)]
pub struct ProgressOutcome {
    pub updates: Vec<StatusUpdate>,
    /// A grace window to run, as in `TitleOutcome`.
    pub grace: Option<u64>,
}

/// What the frontend store keeps of a PTY's status: its entry plus the
/// out-of-band maps. The fields compared in shadow mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreView {
    pub state: DotState,
    pub mode: Mode,
    pub hook_driven: bool,
    pub shell_command_running: bool,
    pub working_since: Option<i64>,
    pub last_activity_at: Option<i64>,
    pub active_subagents: Vec<Subagent>,
    pub stop_held_for_subagents: bool,
    pub pre_error_state: Option<PreError>,
    pub title_held: bool,
}

impl From<&StatusState> for StoreView {
    fn from(s: &StatusState) -> Self {
        Self {
            state: s.state,
            mode: s.mode,
            hook_driven: s.hook_driven,
            shell_command_running: s.shell_command_running,
            working_since: s.working_since,
            last_activity_at: s.last_activity_at,
            active_subagents: s.active_subagents.clone(),
            stop_held_for_subagents: s.stop_held_for_subagents,
            pre_error_state: s.pre_error_state,
            title_held: s.title_held,
        }
    }
}

/// The frontend's `hydrate`: the heuristic fields never survive between
/// store-level events (`gates` keeps them for output). A Cancel check does.
fn hydrate(s: Option<StatusState>, touched: Option<i64>) -> StatusState {
    let mut s = s.unwrap_or_else(|| {
        let mut fresh = StatusState::initial(Mode::Shell);
        fresh.last_activity_at = touched;
        fresh
    });
    s.bytes_since_idle = 0;
    s.threshold_hit_times = Vec::new();
    s.last_input_at = 0;
    s.last_output_chunk_at = None;
    s
}

impl StatusStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `initPty`: a fresh Idle entry, or only the mode changed on an existing
    /// one.
    pub fn init(&self, pty_id: &str, mode: Option<Mode>) {
        if let Some(mut existing) = self.by_pty.get_mut(pty_id) {
            if let Some(m) = mode {
                existing.mode = m;
            }
            return;
        }
        let mut fresh = StatusState::initial(mode.unwrap_or(Mode::Shell));
        // The frontend's activity map outlives entries: a time recorded
        // before the entry existed is read by the fresh one.
        fresh.last_activity_at = self.touched.remove(pty_id).map(|(_, t)| t);
        self.by_pty.insert(pty_id.to_string(), fresh);
    }

    /// `touchLastOutput`: output was seen; only the activity time moves.
    pub fn touch(&self, pty_id: &str, now: i64) {
        match self.by_pty.get_mut(pty_id) {
            Some(mut s) => s.last_activity_at = Some(now),
            None => {
                self.touched.insert(pty_id.to_string(), now);
            }
        }
    }

    /// `setShellCommandRunning`: records the flag only, on an existing entry.
    pub fn set_shell_command_running(&self, pty_id: &str, running: bool) {
        if let Some(mut s) = self.by_pty.get_mut(pty_id) {
            s.shell_command_running = running;
        }
    }

    /// One store-level event (`applyStatusEvent`). An absent PTY starts as an
    /// Idle shell, as the frontend's `hydrate(undefined)` does.
    pub fn apply(&self, pty_id: &str, event: &StatusEvent, config: &StatusConfig) -> StoreView {
        let touched = self.touched.remove(pty_id).map(|(_, t)| t);
        let mut before = hydrate(self.by_pty.get(pty_id).map(|s| s.clone()), touched);
        let output = matches!(event, StatusEvent::Output { .. });
        if output {
            if let Some(g) = self.gates.get(pty_id) {
                before.bytes_since_idle = g.bytes_since_idle;
                before.threshold_hit_times = g.threshold_hit_times.clone();
                before.last_input_at = g.last_input_at;
                before.last_output_chunk_at = g.last_output_chunk_at;
            }
        }
        let (worked, was) = (work_in(&before), before.state);
        let after = reduce(before, event, config);
        self.state_change(pty_id, was, after.state);
        if output {
            self.gates.insert(
                pty_id.to_string(),
                OutputGate {
                    bytes_since_idle: after.bytes_since_idle,
                    threshold_hit_times: after.threshold_hit_times.clone(),
                    last_input_at: after.last_input_at,
                    last_output_chunk_at: after.last_output_chunk_at,
                },
            );
        }
        let view = StoreView::from(&after);
        let changed = worked != work_in(&after);
        self.by_pty.insert(pty_id.to_string(), after);
        if crate::status_machine::event_starts_turn(event) {
            self.work_signal(pty_id, WorkEvent::TurnStarted);
        }
        match event {
            StatusEvent::AgentExited | StatusEvent::RecordError | StatusEvent::RecordExitSuccess => {
                self.work_signal(pty_id, WorkEvent::Ended)
            }
            _ if changed => self.work_signal(pty_id, WorkEvent::Changed),
            _ => {}
        }
        view
    }

    /// Hear of every change of what an Agent is at. Once, before any PTY
    /// starts. Sending never blocks: locks of the store may be held.
    pub fn on_work_signal(&self, signals: crossbeam_channel::Sender<WorkSignal>) {
        let _ = self.work_signals.set(signals);
    }

    /// Hear of every change of state, the idle scan's of a PTY no Window
    /// watches included. Once, at startup. Sending never blocks.
    pub fn on_state_change(&self, changes: crossbeam_channel::Sender<StateChange>) {
        let _ = self.state_changes.set(changes);
    }

    fn state_change(&self, pty_id: &str, from: DotState, to: DotState) {
        if let Some(tx) = self.state_changes.get().filter(|_| from != to) {
            let _ = tx.send(StateChange { pty_id: pty_id.to_string(), from, to });
        }
    }

    fn work_signal(&self, pty_id: &str, what: WorkEvent) {
        if let Some(tx) = self.work_signals.get() {
            let _ = tx.send(WorkSignal { pty_id: pty_id.to_string(), what });
        }
    }

    /// The PTY's Agent says its session is over: what it reports next may be
    /// the server's own stop.
    pub fn session_ending(&self, pty_id: &str) {
        self.background.remove(pty_id);
        self.work_signal(pty_id, WorkEvent::Ended);
    }

    /// Read the PTY's Agent afresh: its terminal is there only now.
    pub fn started(&self, pty_id: &str) {
        self.work_signal(pty_id, WorkEvent::Changed);
    }

    /// What the PTY's Agent is in the middle of, and since when.
    pub fn work(&self, pty_id: &str) -> Option<(Work, Option<i64>)> {
        let s = self.by_pty.get(pty_id)?;
        work_in(&s).map(|w| (w, s.working_since))
    }

    /// Whether the PTY's resume found no conversation (see `resume_failed`).
    pub fn resume_failed(&self, pty_id: &str) -> bool {
        self.resume_failed.contains(pty_id)
    }

    /// The idle scan over every PTY. Only a state change, or a stale Subagent
    /// pruned, is kept — as the frontend's scanner does.
    pub fn tick(&self, now: i64, config: &StatusConfig) {
        for mut entry in self.by_pty.iter_mut() {
            let before = hydrate(Some(entry.clone()), None);
            let after = reduce(before.clone(), &StatusEvent::Tick { now, rule: None }, config);
            if after.active_subagents != before.active_subagents {
                entry.active_subagents = after.active_subagents.clone();
                entry.stop_held_for_subagents = after.stop_held_for_subagents;
            }
            if after.state != before.state {
                let changed = work_in(&before) != work_in(&after);
                self.state_change(entry.key(), before.state, after.state);
                *entry = after;
                if changed {
                    self.work_signal(entry.key(), WorkEvent::Changed);
                }
            }
        }
    }

    pub fn remove(&self, pty_id: &str) {
        self.by_pty.remove(pty_id);
        self.touched.remove(pty_id);
        self.owners.remove(pty_id);
        self.subagent_logs.remove(pty_id);
        self.background.remove(pty_id);
        self.pane_agents.remove(pty_id);
        self.resume_failed.remove(pty_id);
        self.work_signal(pty_id, WorkEvent::Ended);
        self.turns.closed(pty_id, crate::hook_apply::now_ms());
    }

    pub fn turns(&self) -> &std::sync::Arc<crate::turn_tokens::PaneTurns> {
        &self.turns
    }

    pub fn view(&self, pty_id: &str) -> Option<StoreView> {
        self.by_pty.get(pty_id).map(|s| StoreView::from(&*s))
    }
}

// ── The authority (phase 3c) ──
//
// The frontend sends each status operation here (`status_apply`) and shows
// what comes back; the idle scan runs here on its own clock and sends its
// changes as `status-updates` events to the PTY's Window.

/// The part of a status the frontend's change listeners see (notifications,
/// Turn telemetry): `StatusSnapshot` there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub state: DotState,
    pub detection_mode: Mode,
    pub hook_driven: bool,
}

impl From<&StoreView> for Snapshot {
    fn from(v: &StoreView) -> Self {
        Self {
            state: v.state,
            detection_mode: v.mode,
            hook_driven: v.hook_driven,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub prev: Snapshot,
    pub next: Snapshot,
    pub cause: StatusEvent,
}

/// What a Window applies for one PTY: its new view (`None`: the entry is
/// gone) and, when the frontend would have announced one, the change.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusUpdate {
    pub pty_id: String,
    pub seq: u64,
    pub view: Option<StoreView>,
    pub change: Option<Change>,
    /// See `StatusStore::host`: the latest change Rust made by itself, as
    /// of this update (its seq and cause).
    pub host_seq: Option<u64>,
    pub host_cause: Option<StatusEvent>,
    /// Only in the answer to `init`: which Agent the PTY runs, for a Window
    /// that was not there to hear it. Not part of `view`, which is compared
    /// with the Window's prediction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<PaneAgent>,
}

/// One status operation from a Window: the store actions of
/// `ptyActivityStore`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StatusOp {
    Init { pty_id: String, mode: Option<Mode> },
    ShellCommandRunning { pty_id: String, running: bool },
    Apply { pty_id: String, event: StatusEvent },
    Touch { pty_id: String, now: i64 },
    Remove { pty_id: String },
    /// Which Agent the PTY runs, as the Window detected it, or none.
    Agent { pty_id: String, agent_id: Option<String> },
}

/// The fields of the frontend's `PtyActivityEntry` that decide whether an
/// event "changed" the entry (`entriesEqual` there).
fn entry_key(v: &StoreView) -> (DotState, Option<i64>, Mode, bool, bool) {
    (v.state, v.working_since, v.mode, v.hook_driven, v.shell_command_running)
}

impl StatusStore {
    fn next_seq(&self, pty_id: &str) -> u64 {
        let mut e = self.seqs.entry(pty_id.to_string()).or_insert(0);
        *e += 1;
        *e
    }

    fn update(&self, pty_id: &str, change: Option<Change>) -> StatusUpdate {
        let host = self.host.get(pty_id).map(|h| h.clone());
        StatusUpdate {
            pty_id: pty_id.to_string(),
            seq: self.next_seq(pty_id),
            view: self.view(pty_id),
            change,
            host_seq: host.as_ref().map(|h| h.0),
            host_cause: host.map(|h| h.1),
            agent: None,
        }
    }

    /// Remember an update Rust made by itself (see `host`).
    fn by_host(&self, update: Option<StatusUpdate>) -> Option<StatusUpdate> {
        if let Some(u) = &update {
            if let Some(c) = &u.change {
                self.host.insert(u.pty_id.clone(), (u.seq, c.cause.clone()));
            }
        }
        update
    }

    /// Run one operation from `client`; what that Window should apply.
    /// `None` when nothing it shows changed.
    pub fn run_op(
        &self,
        client: &crate::event_sink::ClientId,
        op: StatusOp,
        config: &StatusConfig,
    ) -> Option<StatusUpdate> {
        match op {
            StatusOp::Init { pty_id, mode } => {
                // A Window attaching to a running pane (another app, or this
                // one after a reload, its store empty) takes its status as
                // it is now.
                let existed = self.by_pty.contains_key(&pty_id);
                self.watch(&pty_id, client);
                let before = self.view(&pty_id);
                self.init(&pty_id, mode);
                let agent = self.pane_agent(&pty_id);
                (existed || agent != PaneAgent::Unknown || self.view(&pty_id) != before)
                    .then(|| StatusUpdate { agent: Some(agent), ..self.update(&pty_id, None) })
            }
            StatusOp::ShellCommandRunning { pty_id, running } => {
                let before = self.view(&pty_id);
                self.set_shell_command_running(&pty_id, running);
                (self.view(&pty_id) != before).then(|| self.update(&pty_id, None))
            }
            StatusOp::Touch { pty_id, now } => {
                // The Window keeps its own copy of the activity time; nothing
                // to send back for the hottest operation there is.
                self.touch(&pty_id, now);
                None
            }
            StatusOp::Agent { pty_id, agent_id } => {
                self.set_agent(&pty_id, agent_id);
                None
            }
            StatusOp::Remove { pty_id } => {
                self.titles.remove(&pty_id);
                self.host.remove(&pty_id);
                self.shell_started.remove(&pty_id);
                self.gates.remove(&pty_id);
                self.open_code_cancelled.remove(&pty_id);
                self.screen_dirty.remove(&pty_id);
                self.screen_waits.remove(&pty_id);
                let existed = self.by_pty.contains_key(&pty_id);
                self.remove(&pty_id);
                let update = existed.then(|| self.update(&pty_id, None));
                self.seqs.remove(&pty_id);
                update
            }
            StatusOp::Apply { pty_id, event } => {
                if !self.owners.contains_key(&pty_id) {
                    self.watch(&pty_id, client);
                }
                self.apply_change(&pty_id, event, config)
            }
        }
    }

    /// Apply `event` and say what the owning Window should take: the new
    /// view, and the change (with `event` as its cause) when the status moved
    /// or a Turn started. `None` when nothing it shows changed.
    fn apply_change(
        &self,
        pty_id: &str,
        event: StatusEvent,
        config: &StatusConfig,
    ) -> Option<StatusUpdate> {
        let before = self.view(pty_id);
        let prev_view = before
            .clone()
            .unwrap_or_else(|| StoreView::from(&StatusState::initial(Mode::Shell)));
        let after = self.apply(pty_id, &event, config);
        if before.as_ref().is_some_and(|b| b.mode != after.mode) {
            // Into or out of agent mode: a new agent session's titles, and
            // no shell command of its own.
            if let Some(mut t) = self.titles.get_mut(pty_id) {
                t.reset();
            }
            self.shell_started.remove(pty_id);
            self.background.remove(pty_id);
        }
        match &event {
            StatusEvent::AgentDetected => self.agent_started(pty_id, None),
            StatusEvent::AgentExited => {
                self.agent_exited(pty_id, before.as_ref().is_some_and(|b| b.mode == Mode::Agent))
            }
            _ => {}
        }
        let changed = match &before {
            None => true,
            Some(b) => entry_key(b) != entry_key(&after),
        };
        let starts_turn = crate::status_machine::event_starts_turn(&event);
        match &event {
            StatusEvent::Hook { now, .. } if starts_turn => self.turns.started(pty_id, *now, true),
            StatusEvent::Title { now, .. } if starts_turn => self.turns.started(pty_id, *now, false),
            _ => {}
        }
        let change = (changed || starts_turn).then(|| Change {
            prev: Snapshot::from(&prev_view),
            next: Snapshot::from(&after),
            cause: event,
        });
        (before.as_ref() != Some(&after) || change.is_some()).then(|| self.update(pty_id, change))
    }

    /// Apply an event the Host saw itself (a hook, an exit): what the owning
    /// Window should take, if anything changed.
    pub fn apply_from_host(&self, pty_id: &str, event: StatusEvent, config: &StatusConfig) -> Option<StatusUpdate> {
        self.by_host(self.apply_change(pty_id, event, config))
    }

    /// Whether the PTY has a status yet (a Window's `initPty`, or an event).
    pub fn has(&self, pty_id: &str) -> bool {
        self.by_pty.contains_key(pty_id)
    }

    /// The Window that started showing a PTY first (where its Agent
    /// control and hook notices are routed).
    pub fn owner(&self, pty_id: &str) -> Option<crate::event_sink::ClientId> {
        self.owners.get(pty_id).and_then(|o| o.first().cloned())
    }

    /// Every Window a PTY's status updates go to.
    pub fn watchers(&self, pty_id: &str) -> Vec<crate::event_sink::ClientId> {
        self.owners.get(pty_id).map(|o| o.clone()).unwrap_or_default()
    }

    fn watch(&self, pty_id: &str, client: &crate::event_sink::ClientId) {
        let mut list = self.owners.entry(pty_id.to_string()).or_default();
        if !list.contains(client) {
            list.push(client.clone());
        }
    }

    /// A hook moved the pane: whatever Waiting the screen set is no longer
    /// the screen's to lift.
    /// Serialises the screen's check-then-apply with hooks (`screen_gate`).
    pub fn screen_gate(&self) -> std::sync::MutexGuard<'_, ()> {
        self.screen_gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn forget_screen_wait(&self, pty_id: &str) {
        self.screen_waits.remove(pty_id);
    }

    /// The files that tell which Subagents of a PTY still run.
    pub fn subagent_logs(&self) -> Vec<(String, std::path::PathBuf)> {
        self.subagent_logs.iter().map(|e| (e.key().clone(), e.value().clone())).collect()
    }

    pub fn set_subagent_log(&self, pty_id: &str, path: std::path::PathBuf) {
        self.subagent_logs.insert(pty_id.to_string(), path);
    }

    pub fn background_work(&self, pty_id: &str) -> BackgroundWork {
        self.background.get(pty_id).map(|w| *w).unwrap_or_default()
    }

    pub fn set_background_work(&self, pty_id: &str, work: BackgroundWork) {
        self.background.insert(pty_id.to_string(), work);
    }

    pub fn title_status_seen(&self, pty_id: &str) -> bool {
        self.titles.get(pty_id).is_some_and(|t| t.track.seen)
    }

    /// Whether this agent session has announced a **Program status**.
    pub fn program_status_seen(&self, pty_id: &str) -> bool {
        self.titles.get(pty_id).is_some_and(|t| t.program.is_some())
    }

    /// Hear every change of a PTY's [`PaneAgent`], in order. Once, before
    /// any PTY starts. Sending never blocks: the store's locks are held.
    pub fn on_pane_agent_change(&self, changes: crossbeam_channel::Sender<PaneAgentChange>) {
        let _ = self.pane_agent_changes.set(changes);
    }

    /// What is known of the PTY's Agent.
    pub fn pane_agent(&self, pty_id: &str) -> PaneAgent {
        self.pane_agents.get(pty_id).map(|a| a.clone()).unwrap_or_default()
    }

    fn change_pane_agent(&self, pty_id: &str, next: impl FnOnce(&PaneAgent) -> Option<PaneAgent>) {
        let mut now = self.pane_agents.entry(pty_id.to_string()).or_default();
        let Some(after) = next(&now).filter(|after| *after != *now) else { return };
        let before = std::mem::replace(&mut *now, after.clone());
        // It exited, or another Agent or session is there now.
        self.background.remove(pty_id);
        self.work_signal(pty_id, if after == PaneAgent::Exited { WorkEvent::Ended } else { WorkEvent::Changed });
        // Sent under the entry's lock, so changes arrive in the order made.
        if let Some(tx) = self.pane_agent_changes.get() {
            let _ = tx.send(PaneAgentChange { pty_id: pty_id.to_string(), before, after });
        }
    }

    /// An Agent runs in the PTY, `agent` when it is known which. Another one
    /// than before has a session of its own.
    fn agent_started(&self, pty_id: &str, agent: Option<&str>) {
        self.change_pane_agent(pty_id, |now| match (now, agent) {
            (PaneAgent::Running { .. }, None) => None,
            (PaneAgent::Running { agent_id: Some(id), .. }, Some(agent)) if id == agent => None,
            _ => Some(PaneAgent::Running { agent_id: agent.map(str::to_string), session_id: None }),
        });
    }

    /// The Agent's process ended. `agent_mode`: the pane was in agent mode;
    /// the end of anything else is no Agent's.
    fn agent_exited(&self, pty_id: &str, agent_mode: bool) {
        self.change_pane_agent(pty_id, |now| {
            (agent_mode || matches!(now, PaneAgent::Running { .. })).then_some(PaneAgent::Exited)
        });
    }

    /// Whether a hook of `agent` comes from one that the pane's own Agent
    /// runs (Claude Code calling `codex exec`): another one, known by its own
    /// hooks, is in the middle of a Turn there. One that quit unseen is not.
    pub fn runs_inside_another(&self, pty_id: &str, agent: &str) -> bool {
        let another = matches!(
            self.pane_agent(pty_id),
            PaneAgent::Running { agent_id: Some(id), session_id: Some(_) } if id != agent
        );
        another && self.view(pty_id).is_some_and(|v| matches!(v.state, DotState::Working | DotState::Waiting))
    }

    /// `agent`, running in the PTY, is in this conversation now. Nothing when
    /// another Agent runs there.
    pub fn note_agent_session(&self, pty_id: &str, agent: &str, session: &str) {
        self.change_pane_agent(pty_id, |now| match now {
            PaneAgent::Running { agent_id: Some(id), .. } if id == agent => Some(PaneAgent::Running {
                agent_id: Some(id.clone()),
                session_id: Some(session.to_string()),
            }),
            _ => None,
        });
    }

    /// The Agent known to run in the PTY.
    pub fn agent(&self, pty_id: &str) -> Option<String> {
        self.titles.get(pty_id).and_then(|t| t.agent.clone())
    }

    /// The main session of the Vibe or Lumo in the PTY, if it said which.
    pub fn main_session(&self, pty_id: &str) -> Option<String> {
        self.titles.get(pty_id).and_then(|t| t.session.clone())
    }

    pub fn set_main_session(&self, pty_id: &str, session: Option<String>) {
        if let Some(mut t) = self.titles.get_mut(pty_id) {
            t.session = session;
        }
    }

    /// The PTY's Agent announced a **Program status** (ADR-0090), in agent
    /// mode only: what the owning Window should take. Applied as the title
    /// and hook events that mean the same, so the reducer needs no new one:
    /// Working and Waiting hold the idle backstop off, as a busy title does,
    /// and the end of a Turn releases it. An end said twice (Vibe repeats
    /// `done` when its title changes) must not bring back a Ready or Error
    /// the user has already seen.
    pub fn program_status(
        &self,
        pty_id: &str,
        said: crate::program_status::ProgramStatus,
        now: i64,
        config: &StatusConfig,
    ) -> Vec<StatusUpdate> {
        use crate::program_status::ProgramStatus as P;
        use crate::status_machine::{TitleStatus, Transition};
        if !self.view(pty_id).is_some_and(|v| v.mode == Mode::Agent) {
            return Vec::new();
        }
        let prev = {
            let mut t = self.titles.entry(pty_id.to_string()).or_default();
            // A Turn end read from a title before this is decided here now.
            t.grace += 1;
            t.progress.last = None;
            t.progress.awaiting = false;
            t.program.replace(said)
        };
        if !said.busy() && prev == Some(said) {
            return Vec::new();
        }
        let title = |status, starts_turn| StatusEvent::Title { status, now, starts_turn: Some(starts_turn) };
        let ended = |transition| {
            vec![title(TitleStatus::None, false), StatusEvent::Hook { transition, now, starts_turn: Some(false) }]
        };
        if said == P::Idle {
            // Vibe says so as it quits, too.
            self.session_ending(pty_id);
        }
        let events = match said {
            P::Working => vec![title(TitleStatus::Working, !prev.is_some_and(P::busy))],
            P::Blocked => vec![title(TitleStatus::Waiting, false)],
            P::Done => ended(Transition::Ready),
            P::Idle => ended(Transition::Idle),
            P::Error => ended(Transition::Error),
        };
        events.into_iter().filter_map(|e| self.apply_from_host(pty_id, e, config)).collect()
    }

    /// Whether this agent session has announced a **Progress status**.
    pub fn progress_seen(&self, pty_id: &str) -> bool {
        self.titles.get(pty_id).is_some_and(|t| t.progress.last.is_some())
    }

    /// The PTY's Agent announced a **Progress status** (ADR-0091): read in
    /// agent mode only, for an Agent that means its status by it, and not
    /// once it shows a Program status. Busy and paused are applied as a busy
    /// title is. The end of a Turn is Ready when its `turn_end` hook came, or
    /// when no hook ever did (they are off: better one Ready too many than
    /// never one). Otherwise the hook gets the grace window to arrive, and
    /// then it was a cancel or a failure: Idle.
    pub fn progress_status(
        &self,
        pty_id: &str,
        said: crate::progress_status::Progress,
        now: i64,
        config: &StatusConfig,
    ) -> ProgressOutcome {
        // A hook decides on the same facts: one at a time.
        let _gate = self.screen_gate();
        self.progress_status_gated(pty_id, said, now, config)
    }

    /// `progress_status`, called with the `screen_gate` held.
    pub fn progress_status_gated(
        &self,
        pty_id: &str,
        said: crate::progress_status::Progress,
        now: i64,
        config: &StatusConfig,
    ) -> ProgressOutcome {
        use crate::progress_status::Progress as P;
        use crate::status_machine::{TitleStatus, Transition};
        let Some(view) = self.view(pty_id).filter(|v| v.mode == Mode::Agent) else {
            return ProgressOutcome::default();
        };
        let (prev, ready, grace) = {
            let Some(mut t) = self.titles.get_mut(pty_id) else { return ProgressOutcome::default() };
            if t.program.is_some() || !t.agent.as_deref().is_some_and(crate::progress_status::has_progress_status) {
                t.progress.unread = said.busy().then_some(said);
                return ProgressOutcome::default();
            }
            let prev = t.progress.last.replace(said);
            let was_busy = prev.is_some_and(P::busy);
            if said.busy() {
                t.grace += 1;
                t.progress.awaiting = false;
                // A question after `turn_end`: the user's own hook sent Lumo
                // back to work.
                if !was_busy || said == P::Waiting {
                    t.progress.finished = false;
                }
            }
            let ended = was_busy && !said.busy();
            let ready = ended && (std::mem::take(&mut t.progress.finished) || !t.progress.hooks_heard);
            if ended {
                t.grace += 1;
                t.progress.awaiting = !ready;
            }
            (prev, ready, (ended && !ready).then_some(t.grace))
        };
        if grace.is_some() {
            // Lumo quitting in its Turn looks the same.
            self.session_ending(pty_id);
        }
        let title = |status, starts_turn| StatusEvent::Title { status, now, starts_turn: Some(starts_turn) };
        let hook = |transition| StatusEvent::Hook { transition, now, starts_turn: Some(false) };
        let was_busy = prev.is_some_and(P::busy);
        let events = match said {
            // Said again, as Lumo does when its title changes.
            P::Working if prev == Some(said) && view.state == DotState::Working => vec![],
            P::Waiting if prev == Some(said) && view.state == DotState::Waiting => vec![],
            P::Working => vec![title(TitleStatus::Working, !was_busy)],
            P::Waiting => vec![title(TitleStatus::Waiting, false)],
            P::Over if ready => vec![title(TitleStatus::None, false), hook(Transition::Ready)],
            P::Over if was_busy => vec![title(TitleStatus::None, false)],
            P::Over if prev.is_some() => vec![],
            // The first word, with no Turn before it: whatever the output
            // heuristic made of the Agent's start is over.
            P::Over if view.state == DotState::Working => vec![hook(Transition::Idle)],
            P::Over => vec![hook(Transition::Attach)],
        };
        ProgressOutcome {
            updates: events.into_iter().filter_map(|e| self.apply_from_host(pty_id, e, config)).collect(),
            grace,
        }
    }

    /// What the PTY's Agent last said it is busy with, while that was not
    /// read as its status.
    pub fn progress_unread(&self, pty_id: &str) -> Option<crate::progress_status::Progress> {
        self.titles.get(pty_id).and_then(|t| t.progress.unread)
    }

    /// A hook of the pane's own Lumo, `session` open in it.
    pub fn progress_hook(&self, pty_id: &str, session: Option<String>) {
        if let Some(mut t) = self.titles.get_mut(pty_id) {
            t.progress.hooks_heard = true;
            if session.is_some() {
                t.session = session;
            }
        }
    }

    /// Lumo's `user_prompt`, or a Cancel key: a reply that was finished is
    /// not the last one.
    pub fn progress_prompt(&self, pty_id: &str) {
        if let Some(mut t) = self.titles.get_mut(pty_id) {
            t.progress.finished = false;
        }
    }

    /// Lumo's `turn_end`: the reply is finished. The Turn's end, which
    /// follows at once, shows it as Ready; here only when that came first.
    /// Called with the `screen_gate` held.
    pub fn progress_turn_end(&self, pty_id: &str, now: i64, config: &StatusConfig) -> Option<StatusUpdate> {
        {
            let mut t = self.titles.get_mut(pty_id)?;
            if t.progress.last.is_some_and(crate::progress_status::Progress::busy) {
                t.progress.finished = true;
            }
            if !std::mem::take(&mut t.progress.awaiting) {
                return None;
            }
            t.grace += 1;
        }
        let event = StatusEvent::Hook { transition: crate::status_machine::Transition::Ready, now, starts_turn: Some(false) };
        self.apply_from_host(pty_id, event, config)
    }

    /// Whether `session` belongs to a Lumo started inside the pane's own one
    /// (`lumo -p …`, run by the Agent). It opens its session while the
    /// pane's is still open and at work; an id the pane's own Lumo moves to
    /// (a fork, a rewind) is never announced with a start. One that starts
    /// while the pane's Turn is over is a new Lumo there, after one whose
    /// `session_end` never came. With no Progress status the pane's own
    /// hooks tell whether its Turn is at work.
    pub fn is_inner_session(&self, pty_id: &str, session: &str, starts: bool, ends: bool) -> bool {
        let Some(mut t) = self.titles.get_mut(pty_id) else { return false };
        if t.session.as_deref() == Some(session) {
            return false;
        }
        let known = t.progress.inner.iter().any(|s| s == session);
        let at_work = t.progress.last.map_or(t.progress.hook_turn, crate::progress_status::Progress::busy);
        if ends {
            t.progress.inner.retain(|s| s != session);
        } else if starts && t.session.is_some() && !known && at_work {
            t.progress.inner.push(session.to_string());
            return true;
        }
        known
    }

    /// A hook of the pane's own Lumo that opens (`user_prompt`) or closes
    /// (`turn_end`) a Turn.
    pub fn progress_hook_turn(&self, pty_id: &str, open: bool) {
        if let Some(mut t) = self.titles.get_mut(pty_id) {
            t.progress.hook_turn = open;
        }
    }

    /// The pane's own Lumo ended its session: no Turn of it runs, and the
    /// Lumos it started are over with it, also those whose end was lost.
    pub fn progress_session_end(&self, pty_id: &str) {
        if let Some(mut t) = self.titles.get_mut(pty_id) {
            t.session = None;
            t.progress.hook_turn = false;
            t.progress.inner.clear();
        }
    }

    /// Which Agent the PTY runs. A different one starts its titles afresh.
    /// `None` is no exit by itself (`PaneAgent`): that is `AgentExited`.
    pub fn set_agent(&self, pty_id: &str, agent: Option<String>) {
        if let Some(agent) = &agent {
            self.agent_started(pty_id, Some(agent));
        }
        let mut t = self.titles.entry(pty_id.to_string()).or_default();
        if t.agent != agent {
            t.agent = agent;
            t.reset();
            self.screen_dirty.remove(pty_id);
            self.screen_waits.remove(pty_id);
        }
    }

    /// The Agent that has shown a **Program status** turned out to be `agent`
    /// (a custom Agent that wraps it): the same program, so what it said
    /// stays.
    pub fn name_agent(&self, pty_id: &str, agent: &str) {
        if let Some(mut t) = self.titles.get_mut(pty_id) {
            t.agent = Some(agent.to_string());
        }
        self.agent_started(pty_id, Some(agent));
    }

    /// The PTYs whose screen has been quiet for `quiet_ms` since output last
    /// came, or has had output for `max_ms` without a quiet moment (an
    /// animation never settles), with their Agent: each is handed out once
    /// per burst of output.
    pub fn screens_settled(&self, now: i64, quiet_ms: i64, max_ms: i64) -> Vec<(String, String)> {
        let due = |(first, last): &(i64, i64)| now - last >= quiet_ms || now - first >= max_ms;
        let ready: Vec<String> = self
            .screen_dirty
            .iter()
            .filter(|e| due(e.value()))
            .map(|e| e.key().clone())
            .collect();
        ready
            .into_iter()
            .filter_map(|pty| {
                self.screen_dirty.remove_if(&pty, |_, at| due(at))?;
                let agent = self.titles.get(&pty)?.agent.clone()?;
                Some((pty, agent))
            })
            .collect()
    }

    /// What the screen shows, read once its output settled: a prompt during
    /// a Turn (Working, in agent mode) turns the pane Waiting; the prompt
    /// gone lifts a Waiting the screen set, and no other. Only in a pane
    /// whose hooks are live (a screen change is applied as a hook would be,
    /// which would take a pane off the output heuristic), and never while a
    /// Cancel check runs (a hook would end it; the check settles the pane).
    pub fn screen_prompt(&self, pty_id: &str, shown: bool, now: i64, config: &StatusConfig) -> Option<StatusUpdate> {
        let _gate = self.screen_gate();
        let (mode, hook_driven, checking) = {
            let s = self.by_pty.get(pty_id)?;
            (s.mode, s.hook_driven, s.cancel_check_since.is_some())
        };
        if mode != Mode::Agent || !hook_driven {
            self.screen_waits.remove(pty_id);
            return None;
        }
        if checking {
            return None;
        }
        let view = self.view(pty_id)?;
        let transition = if shown {
            if view.state != DotState::Working {
                return None;
            }
            self.screen_waits.insert(pty_id.to_string());
            crate::status_machine::Transition::Waiting
        } else {
            if self.screen_waits.remove(pty_id).is_none() || view.state != DotState::Waiting {
                return None;
            }
            crate::status_machine::Transition::Resume
        };
        let event = StatusEvent::Hook { transition, now, starts_turn: Some(false) };
        self.apply_from_host(pty_id, event, config)
    }

    /// The PTY's terminal title changed (`title_status::change`), in agent
    /// mode only: what the owning Window should take, and a grace window to
    /// run when the title ended a Turn.
    pub fn title_changed(&self, pty_id: &str, title: &str, now: i64, config: &StatusConfig) -> TitleOutcome {
        if !self.view(pty_id).is_some_and(|v| v.mode == Mode::Agent) {
            return TitleOutcome::default();
        }
        let (dispatch, grace) = {
            let mut t = self.titles.entry(pty_id.to_string()).or_default();
            if t.program.is_some() {
                return TitleOutcome::default();
            }
            let c = crate::title_status::change(t.track, t.agent.as_deref(), title);
            t.track = c.track;
            if c.dispatch.is_some() {
                t.grace += 1;
            }
            (c.dispatch, (c.await_turn_end).then_some(t.grace))
        };
        let Some(d) = dispatch else { return TitleOutcome::default() };
        let event = StatusEvent::Title { status: d.status, now, starts_turn: Some(d.starts_turn) };
        TitleOutcome { update: self.apply_from_host(pty_id, event, config), grace }
    }

    /// What the PTY's shell reported (shell integration, phase 6d-4): a typed
    /// Agent enters agent mode; another command is Working; its end is an Error
    /// or a clean finish, and an Agent's end leaves agent mode. What the owning
    /// Window should take.
    pub fn shell_commands(
        &self,
        pty_id: &str,
        commands: &[crate::shell_integration::ShellCommand],
        agents: &crate::shell_integration::AgentCommands,
        now: i64,
        config: &StatusConfig,
    ) -> Vec<StatusUpdate> {
        use crate::shell_integration::ShellCommand;
        let mut out = Vec::new();
        for c in commands {
            let agent_mode = self.view(pty_id).is_some_and(|v| v.mode == Mode::Agent);
            match c {
                ShellCommand::Cwd { .. } => {}
                ShellCommand::ResumeFailed => {
                    self.resume_failed.insert(pty_id.to_string());
                }
                ShellCommand::CommandStart { command_text } => {
                    if let Some(id) = command_text.as_deref().and_then(|t| agents.matching(t)) {
                        self.set_agent(pty_id, Some(id));
                        if self.has(pty_id) && !agent_mode {
                            out.extend(self.apply_from_host(pty_id, StatusEvent::AgentDetected, config));
                        }
                    } else if !agent_mode {
                        self.shell_started.insert(pty_id.to_string());
                        out.extend(self.shell_flag(pty_id, true));
                        out.extend(self.apply_from_host(pty_id, StatusEvent::RecordOutput { now }, config));
                    }
                }
                ShellCommand::CommandEnd { exit_code } => {
                    if agent_mode {
                        out.extend(self.apply_from_host(pty_id, StatusEvent::AgentExited, config));
                        self.set_agent(pty_id, None);
                    } else if matches!(self.pane_agent(pty_id), PaneAgent::Running { .. }) {
                        // An Agent typed before any Window gave the PTY a status.
                        self.agent_exited(pty_id, false);
                        self.set_agent(pty_id, None);
                    } else if self.shell_started.remove(pty_id).is_some() {
                        out.extend(self.shell_flag(pty_id, false));
                        let failed = matches!(exit_code, Some(c) if *c != 0 && !SHELL_USER_STOP_CODES.iter().any(|s| i64::from(*s) == *c));
                        let event = if failed { StatusEvent::RecordError } else { StatusEvent::RecordExitSuccess };
                        out.extend(self.apply_from_host(pty_id, event, config));
                    }
                }
            }
        }
        out
    }

    /// Set the **Activity byte threshold** (the Window's setting).
    pub fn set_byte_threshold(&self, bytes: i64) {
        self.byte_threshold.store(bytes.max(1), std::sync::atomic::Ordering::Relaxed);
    }

    /// The status config, with the byte threshold the user set.
    pub fn config(&self) -> StatusConfig {
        match self.byte_threshold.load(std::sync::atomic::Ordering::Relaxed) {
            0 => StatusConfig::default(),
            n => StatusConfig { activity_byte_threshold: n },
        }
    }

    /// Input reached the PTY (a keystroke, a paste, a mouse report, an
    /// Agent control prompt; not a focus report, which is no input): output
    /// right after it is its echo, not the Agent at work (the input gate).
    /// A **Cancel key** into an agent-mode pane also starts a **Cancel
    /// check** (ADR-0069): Rust reads it here, from whoever typed it (the
    /// user, Agent control's `send-keys`), and the idle scan settles it.
    /// Only on a busy Agent, or one a Mid-turn failure turned red: a Cancel
    /// key Agent control sends into a Ready or failed pane must not
    /// acknowledge it for the user. No check either once the Agent announces
    /// its own state (a Program or Progress status): it says so itself when it stops. An
    /// update only when the key acknowledged a Mid-turn failure.
    pub fn input(&self, pty_id: &str, data: &[u8], now: i64) -> Option<StatusUpdate> {
        if data == b"\x1b[I" || data == b"\x1b[O" {
            return None;
        }
        {
            let mut g = self.gates.entry(pty_id.to_string()).or_default();
            g.last_input_at = now;
            g.bytes_since_idle = 0;
        }
        let starts_check = self.view(pty_id).is_some_and(|v| {
            v.mode == Mode::Agent
                && (matches!(v.state, DotState::Working | DotState::Waiting)
                    || (v.state == DotState::Error && v.pre_error_state.is_some()))
        });
        if !crate::status_machine::is_cancel_key(data) || !starts_check {
            return None;
        }
        // Cancelled after a `turn_end` that did not end the Turn (the user's
        // own hook sent Lumo back to work): not a finished reply any more.
        self.progress_prompt(pty_id);
        use crate::status_machine::Key;
        let key = if self.program_status_seen(pty_id) || self.progress_seen(pty_id) { Key::Other } else { Key::Cancel };
        let event = StatusEvent::Keystroke { key, now };
        self.by_host(self.apply_change(pty_id, event, &self.config()))
    }

    /// The PTY's program was asked to draw its screen again: what it prints
    /// now is an answer, not the Agent at work, as after input. Unlike input
    /// it is no act of the user's. A Working one is left alone: its output
    /// is what keeps it Working.
    pub fn expect_redraw(&self, pty_id: &str, now: i64) {
        if self.view(pty_id).is_some_and(|v| v.mode == Mode::Agent && v.state != DotState::Working) {
            let mut g = self.gates.entry(pty_id.to_string()).or_default();
            g.last_input_at = now;
            g.bytes_since_idle = 0;
        }
    }

    /// One read of the PTY's output (`bytes` long), for the output heuristic
    /// of an agent-mode pane with no hooks (`reduce_output`; a hook-driven
    /// one only keeps its activity time). Only a change is worth telling a
    /// Window: the activity time alone moves with every read.
    pub fn output(&self, pty_id: &str, bytes: usize, now: i64) -> Option<StatusUpdate> {
        if !self.view(pty_id).is_some_and(|v| v.mode == Mode::Agent) {
            return None;
        }
        let screen = self
            .titles
            .get(pty_id)
            .and_then(|t| t.agent.as_deref().map(crate::screen_status::has_screen_status))
            .unwrap_or(false);
        if screen {
            self.screen_dirty
                .entry(pty_id.to_string())
                .and_modify(|(_, last)| *last = now)
                .or_insert((now, now));
        }
        let event = StatusEvent::Output { bytes: bytes as i64, now };
        let update = self.apply_change(pty_id, event, &self.config())?;
        update.change.is_some().then_some(update).and_then(|u| self.by_host(Some(u)))
    }

    /// `setShellCommandRunning` seen by the Host: an update when the view
    /// changed.
    fn shell_flag(&self, pty_id: &str, running: bool) -> Option<StatusUpdate> {
        let before = self.view(pty_id);
        self.set_shell_command_running(pty_id, running);
        (self.view(pty_id) != before).then(|| self.update(pty_id, None))
    }

    /// A grace window ran out: unless a later title (or a new agent session)
    /// cancelled it, the Turn was cancelled or failed.
    pub fn title_grace_ended(&self, pty_id: &str, grace: u64, now: i64, config: &StatusConfig) -> Option<StatusUpdate> {
        {
            let mut t = self.titles.get_mut(pty_id)?;
            if t.grace != grace {
                return None;
            }
            t.track = crate::title_status::grace_ended(t.track);
            t.progress.awaiting = false;
        }
        if !self.has(pty_id) {
            return None;
        }
        self.apply_from_host(pty_id, StatusEvent::TitleTurnEnded { now }, config)
    }

    pub fn open_code_cancelled(&self, pty_id: &str) -> bool {
        self.open_code_cancelled.contains(pty_id)
    }

    pub fn set_open_code_cancelled(&self, pty_id: &str, cancelled: bool) {
        if cancelled {
            self.open_code_cancelled.insert(pty_id.to_string());
        } else {
            self.open_code_cancelled.remove(pty_id);
        }
    }

    /// The PTY exited (its process ended or was killed), seen by the Host
    /// itself: a failure (a non-zero code other than a user stop, 130 or 143)
    /// is an Error, anything else a clean exit, as `classifyShellExit` says.
    /// The status is kept even with no Window; the owning Window, if any, is
    /// told with the change. A clean exit of a PTY with no status is nothing.
    pub fn exit_update(
        &self,
        pty_id: &str,
        code: Option<u32>,
        config: &StatusConfig,
    ) -> Vec<(crate::event_sink::ClientId, StatusUpdate)> {
        self.work_signal(pty_id, WorkEvent::Ended);
        let failed = matches!(code, Some(c) if c != 0 && !SHELL_USER_STOP_CODES.contains(&c));
        if !failed && !self.by_pty.contains_key(pty_id) {
            return Vec::new();
        }
        let event = if failed { StatusEvent::RecordError } else { StatusEvent::RecordExitSuccess };
        let Some(update) = self.apply_from_host(pty_id, event, config) else { return Vec::new() };
        self.watchers(pty_id).into_iter().map(|w| (w, update.clone())).collect()
    }

    /// The idle scan, with what each Window should apply. A change names the
    /// backstop it tripped (`backstopRule` in the frontend): live Subagents
    /// before the tick mean `subagent_drain`, anything else `idle_backstop`.
    pub fn tick_updates(
        &self,
        now: i64,
        config: &StatusConfig,
    ) -> Vec<(crate::event_sink::ClientId, StatusUpdate)> {
        let before: Vec<(String, StoreView)> = self
            .by_pty
            .iter()
            .map(|e| (e.key().clone(), StoreView::from(&*e)))
            .collect();
        self.tick(now, config);
        let mut out = Vec::new();
        for (pty_id, b) in before {
            let Some(after) = self.view(&pty_id) else { continue };
            if after == b {
                continue;
            }
            let watchers = self.watchers(&pty_id);
            if watchers.is_empty() {
                continue;
            }
            let change = (after.state != b.state).then(|| Change {
                prev: Snapshot::from(&b),
                next: Snapshot::from(&after),
                cause: StatusEvent::Tick {
                    now,
                    rule: Some(
                        // An agent's backstops end at Ready: only a settled
                        // Cancel check takes one to Idle (ADR-0069).
                        if after.mode == Mode::Agent && after.state == DotState::Idle {
                            "cancel_check"
                        } else if b.active_subagents.is_empty() {
                            "idle_backstop"
                        } else {
                            "subagent_drain"
                        }
                        .to_string(),
                    ),
                },
            });
            if let Some(u) = self.by_host(Some(self.update(&pty_id, change))) {
                out.extend(watchers.into_iter().map(|w| (w, u.clone())));
            }
        }
        out
    }

    /// A Client went away from a Host, whose PTYs keep running: their
    /// status is kept, and sent to the other Windows that show them, or to
    /// the next one that does.
    pub fn release_client(&self, client: &str) {
        for mut list in self.owners.iter_mut() {
            list.retain(|c| c.as_str() != client);
        }
        self.owners.retain(|_, list| !list.is_empty());
    }

    /// A closed Window's PTYs that no other Window shows are forgotten
    /// with it (on the desktop they die with it).
    pub fn forget_client(&self, client: &str) {
        let mut gone = Vec::new();
        for mut e in self.owners.iter_mut() {
            let before = e.len();
            e.retain(|c| c.as_str() != client);
            if e.is_empty() && before > 0 {
                gone.push(e.key().clone());
            }
        }
        for id in gone {
            self.remove(&id);
            self.seqs.remove(&id);
        }
    }
}

/// Exit codes of a shell or program the user stopped (Ctrl+C, a kill):
/// not failures (`SHELL_USER_STOP_CODES` in the frontend).
pub const SHELL_USER_STOP_CODES: [u32; 2] = [130, 143];

/// How often the idle scan runs (`SCAN_INTERVAL_MS` in the frontend).
pub const SCAN_INTERVAL_MS: u64 = 2000;

/// Run the idle scan on its own thread for the life of the app, sending each
/// Window the updates for its PTYs as one `status-updates` event.
pub fn start_ticker(store: std::sync::Arc<StatusStore>, events: crate::event_sink::Events) {
    use crate::event_sink::EventsExt;
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(SCAN_INTERVAL_MS));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut by_client: std::collections::HashMap<crate::event_sink::ClientId, Vec<StatusUpdate>> =
            std::collections::HashMap::new();
        for (client, update) in store.tick_updates(now, &StatusConfig::default()) {
            by_client.entry(client).or_default().push(update);
        }
        for (client, updates) in by_client {
            events.to_client(&client, "status-updates", updates);
        }
    });
}

/// Run the output heuristic on every PTY's output and input (phase 6d-5),
/// telling each PTY's owning Window (if any) what changed.
pub fn listen_activity(
    ptys: &crate::pty_manager::PtyManager,
    store: std::sync::Arc<StatusStore>,
    events: crate::event_sink::Events,
) {
    use crate::event_sink::EventsExt;
    let redraw = store.clone();
    ptys.on_redraw(std::sync::Arc::new(move |pty: &str| redraw.expect_redraw(pty, crate::hook_apply::now_ms())));
    let input = store.clone();
    let input_events = events.clone();
    ptys.on_input(std::sync::Arc::new(move |pty: &str, data: &[u8]| {
        if let Some(update) = input.input(pty, data, crate::hook_apply::now_ms()) {
            for watcher in input.watchers(pty) {
                input_events.to_client(&watcher, "status-updates", vec![update.clone()]);
            }
        }
    }));
    ptys.on_output(std::sync::Arc::new(move |pty: &str, data: &[u8]| {
        if let Some(update) = store.output(pty, data.len(), crate::hook_apply::now_ms()) {
            for watcher in store.watchers(pty) {
                events.to_client(&watcher, "status-updates", vec![update.clone()]);
            }
        }
    }));
}

/// One mirrored operation in shadow mode, with the frontend's result.
#[cfg(test)]
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ShadowOp {
    Init {
        pty_id: String,
        mode: Option<Mode>,
        expected: Option<StoreView>,
    },
    ShellCommandRunning {
        pty_id: String,
        running: bool,
        expected: Option<StoreView>,
    },
    Apply {
        pty_id: String,
        event: StatusEvent,
        threshold: Option<i64>,
        expected: Option<StoreView>,
    },
    /// The scanner's tick, with the frontend's view of every PTY after it.
    Tick {
        now: i64,
        expected: std::collections::HashMap<String, StoreView>,
    },
    Touch {
        pty_id: String,
        now: i64,
        expected: Option<StoreView>,
    },
    Remove {
        pty_id: String,
    },
}

/// A difference shadow mode found.
#[cfg(test)]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShadowMismatch {
    pub pty_id: String,
    pub op: String,
    pub frontend: Option<StoreView>,
    pub rust: Option<StoreView>,
}

#[cfg(test)]
impl StatusStore {
    /// Run mirrored operations in order; return every difference.
    pub fn shadow(&self, ops: Vec<ShadowOp>) -> Vec<ShadowMismatch> {
        let mut out = Vec::new();
        let mut check = |pty_id: &str, op: &str, expected: Option<StoreView>, store: &Self| {
            let rust = store.view(pty_id);
            if rust != expected {
                out.push(ShadowMismatch {
                    pty_id: pty_id.to_string(),
                    op: op.to_string(),
                    frontend: expected,
                    rust,
                });
            }
        };
        for op in ops {
            match op {
                ShadowOp::Init { pty_id, mode, expected } => {
                    self.init(&pty_id, mode);
                    check(&pty_id, "init", expected, self);
                }
                ShadowOp::ShellCommandRunning { pty_id, running, expected } => {
                    self.set_shell_command_running(&pty_id, running);
                    check(&pty_id, "shellCommandRunning", expected, self);
                }
                ShadowOp::Apply { pty_id, event, threshold, expected } => {
                    let config = StatusConfig {
                        activity_byte_threshold: threshold
                            .unwrap_or(StatusConfig::default().activity_byte_threshold),
                    };
                    let name = serde_json::to_value(&event)
                        .ok()
                        .and_then(|v| v["kind"].as_str().map(str::to_string))
                        .unwrap_or_default();
                    self.apply(&pty_id, &event, &config);
                    check(&pty_id, &name, expected, self);
                }
                ShadowOp::Tick { now, expected } => {
                    self.tick(now, &StatusConfig::default());
                    // Only the sending Window's PTYs: other Windows' live in
                    // this store too, and their own ticks check them.
                    let mut ids: Vec<&String> = expected.keys().collect();
                    ids.sort();
                    for id in ids {
                        check(id, "tick", expected.get(id).cloned(), self);
                    }
                }
                ShadowOp::Touch { pty_id, now, expected } => {
                    self.touch(&pty_id, now);
                    check(&pty_id, "touch", expected, self);
                }
                ShadowOp::Remove { pty_id } => self.remove(&pty_id),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status_machine::Transition;

    fn hook(t: Transition, now: i64) -> StatusEvent {
        StatusEvent::Hook { transition: t, now, starts_turn: None }
    }

    /// A redraw's output leaves an idle Agent without hooks idle, and starts
    /// no Turn; the same output unasked for is work.
    #[test]
    fn a_redraw_is_not_the_agent_at_work() {
        let config = StatusConfig::default();
        for (asked, state) in [(true, DotState::Idle), (false, DotState::Working)] {
            let store = StatusStore::new();
            store.init("p", Some(Mode::Agent));
            let before = store.view("p").unwrap();
            if asked {
                store.expect_redraw("p", 100_000);
            }
            for i in 0..6 {
                store.output("p", config.activity_byte_threshold as usize, 100_100 + i * 200);
            }
            assert_eq!(store.view("p").unwrap().state, state, "asked: {asked}");
            if asked {
                assert_eq!(store.view("p").unwrap(), before);
            }
        }
    }

    #[test]
    fn an_absent_pty_starts_as_an_idle_shell() {
        let store = StatusStore::new();
        let v = store.apply("p", &StatusEvent::RecordError, &StatusConfig::default());
        assert_eq!(v.state, DotState::Error);
        assert_eq!(v.mode, Mode::Shell);
    }

    #[test]
    fn init_only_changes_the_mode_of_an_existing_entry() {
        let store = StatusStore::new();
        store.init("p", Some(Mode::Agent));
        store.apply("p", &hook(Transition::Working, 1), &StatusConfig::default());
        store.init("p", Some(Mode::Shell));
        let v = store.view("p").unwrap();
        assert_eq!(v.state, DotState::Working);
        assert_eq!(v.mode, Mode::Shell);
    }

    #[test]
    fn only_output_keeps_the_heuristic_between_events() {
        let store = StatusStore::new();
        store.init("p", Some(Mode::Agent));
        let c = StatusConfig::default();
        // Output carries its counters from one read to the next (phase
        // 6d-5); any other event starts them empty, as the frontend store's
        // `hydrate` does, so a keystroke event is no input here (`input` is).
        store.apply("p", &StatusEvent::Keystroke { key: crate::status_machine::Key::Other, now: 10_000 }, &c);
        for i in 0..5 {
            store.apply("p", &StatusEvent::Output { bytes: 2000, now: 10_001 + i }, &c);
        }
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
    }

    #[test]
    fn the_tick_moves_a_silent_working_agent_to_ready() {
        let store = StatusStore::new();
        store.init("p", Some(Mode::Agent));
        store.apply("p", &hook(Transition::Working, 1_000), &StatusConfig::default());
        store.tick(1_000 + 30_001, &StatusConfig::default());
        assert_eq!(store.view("p").unwrap().state, DotState::Ready);
    }

    #[test]
    fn shadow_reports_a_difference_and_nothing_when_they_agree() {
        let store = StatusStore::new();
        let mut agent = StoreView::from(&StatusState::initial(Mode::Agent));
        let ok = store.shadow(vec![ShadowOp::Init {
            pty_id: "p".into(),
            mode: Some(Mode::Agent),
            expected: Some(agent.clone()),
        }]);
        assert!(ok.is_empty());
        agent.state = DotState::Ready;
        let bad = store.shadow(vec![ShadowOp::Apply {
            pty_id: "p".into(),
            event: StatusEvent::Focus,
            threshold: None,
            expected: Some(agent),
        }]);
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].op, "focus");
        assert_eq!(bad[0].rust.as_ref().unwrap().state, DotState::Idle);
    }

    /// The real frontend store, driven through random actions with its
    /// scanner ticking (`statusShadowStore.test.ts`): replayed here, nothing
    /// may differ.
    #[test]
    fn replays_the_frontend_store_without_a_difference() {
        let raw = include_str!("../../../../src/lib/__tests__/fixtures/statusShadowStore.json");
        let doc: serde_json::Value = serde_json::from_str(raw).unwrap();
        let mut ops_seen = 0;
        for (i, run) in doc["runs"].as_array().unwrap().iter().enumerate() {
            let ops: Vec<ShadowOp> = serde_json::from_value(run["ops"].clone())
                .unwrap_or_else(|e| panic!("run {i}: {e}"));
            ops_seen += ops.len();
            let store = StatusStore::new();
            let mismatches = store.shadow(ops);
            assert!(mismatches.is_empty(), "run {i}: {:#?}", &mismatches[..mismatches.len().min(3)]);
        }
        assert!(ops_seen > 1000, "only {ops_seen} ops");
    }

    /// The same recording through the authority API the Windows use: every
    /// view must match, and the changes announced (which drive notifications
    /// and Turn telemetry) must be the frontend's, in order, cause included.
    #[test]
    fn as_the_authority_matches_the_frontend_store() {
        use crate::event_sink::ClientId;
        let raw = include_str!("../../../../src/lib/__tests__/fixtures/statusShadowStore.json");
        let doc: serde_json::Value = serde_json::from_str(raw).unwrap();
        let client = ClientId::from("window-1");
        let config = StatusConfig::default();
        let mut changes_checked = 0;
        for (i, run) in doc["runs"].as_array().unwrap().iter().enumerate() {
            let ops: Vec<ShadowOp> = serde_json::from_value(run["ops"].clone()).unwrap();
            let store = StatusStore::new();
            let mut got: Vec<serde_json::Value> = Vec::new();
            let mut push = |u: &StatusUpdate| {
                if let Some(c) = &u.change {
                    got.push(serde_json::json!({
                        "ptyId": u.pty_id,
                        "prev": c.prev,
                        "next": c.next,
                        "cause": c.cause,
                    }));
                }
            };
            for (j, op) in ops.into_iter().enumerate() {
                let (pty, expected) = match op {
                    ShadowOp::Init { pty_id, mode, expected } => {
                        if let Some(u) = store.run_op(&client, StatusOp::Init { pty_id: pty_id.clone(), mode }, &config) { push(&u) }
                        (Some(pty_id), expected)
                    }
                    ShadowOp::ShellCommandRunning { pty_id, running, expected } => {
                        if let Some(u) = store.run_op(&client, StatusOp::ShellCommandRunning { pty_id: pty_id.clone(), running }, &config) { push(&u) }
                        (Some(pty_id), expected)
                    }
                    ShadowOp::Apply { pty_id, event, expected, .. } => {
                        if let Some(u) = store.run_op(&client, StatusOp::Apply { pty_id: pty_id.clone(), event }, &config) { push(&u) }
                        (Some(pty_id), expected)
                    }
                    ShadowOp::Touch { pty_id, now, expected } => {
                        store.run_op(&client, StatusOp::Touch { pty_id: pty_id.clone(), now }, &config);
                        (Some(pty_id), expected)
                    }
                    ShadowOp::Remove { pty_id } => {
                        store.run_op(&client, StatusOp::Remove { pty_id }, &config);
                        (None, None)
                    }
                    ShadowOp::Tick { now, expected } => {
                        for (owner, u) in store.tick_updates(now, &config) {
                            assert_eq!(owner, client);
                            push(&u);
                        }
                        for (id, v) in expected {
                            assert_eq!(store.view(&id), Some(v), "run {i} op {j} tick {id}");
                        }
                        (None, None)
                    }
                };
                if let Some(p) = pty {
                    assert_eq!(store.view(&p), expected, "run {i} op {j}");
                }
            }
            let want = run["changes"].as_array().unwrap();
            assert_eq!(got.len(), want.len(), "run {i}: {} changes, frontend {}", got.len(), want.len());
            for (k, (g, w)) in got.iter().zip(want).enumerate() {
                assert_eq!(g, w, "run {i} change {k}");
            }
            changes_checked += want.len();
        }
        assert!(changes_checked > 300, "only {changes_checked} changes");
    }

    #[test]
    fn an_exit_seen_by_the_host_tells_the_owning_window() {
        use crate::event_sink::ClientId;
        let store = StatusStore::new();
        let config = StatusConfig::default();
        let w = ClientId::from("window-1");
        store.run_op(&w, StatusOp::Init { pty_id: "p".into(), mode: Some(Mode::Agent) }, &config);
        store.run_op(
            &w,
            StatusOp::Apply {
                pty_id: "p".into(),
                event: StatusEvent::Hook { transition: crate::status_machine::Transition::Working, now: 1, starts_turn: None },
            },
            &config,
        );
        let (to, u) = store.exit_update("p", Some(1), &config).pop().unwrap();
        assert_eq!(to, w);
        assert_eq!(u.view.unwrap().state, DotState::Error);
        assert_eq!(u.change.unwrap().cause, StatusEvent::RecordError);
    }

    #[test]
    fn a_user_stop_is_a_clean_exit_and_an_unknown_clean_exit_is_nothing() {
        use crate::event_sink::ClientId;
        let store = StatusStore::new();
        let config = StatusConfig::default();
        store.run_op(&ClientId::from("w"), StatusOp::Init { pty_id: "p".into(), mode: Some(Mode::Shell) }, &config);
        store.run_op(
            &ClientId::from("w"),
            StatusOp::Apply { pty_id: "p".into(), event: StatusEvent::ShellCommandStarted { now: 1 } },
            &config,
        );
        let (_, u) = store.exit_update("p", Some(130), &config).pop().unwrap();
        assert_eq!(u.change.unwrap().cause, StatusEvent::RecordExitSuccess);
        assert!(store.exit_update("never-seen", Some(0), &config).is_empty());
        assert!(store.exit_update("never-seen", None, &config).is_empty());
    }

    #[test]
    fn a_host_keeps_an_exit_with_no_window_to_tell() {
        let store = StatusStore::new();
        let config = StatusConfig::default();
        assert!(store.exit_update("p", Some(2), &config).is_empty());
        assert_eq!(store.view("p").unwrap().state, DotState::Error);
    }

    #[test]
    fn reads_the_windows_agent_op() {
        let op: StatusOp = serde_json::from_str(r#"{"op":"agent","ptyId":"p","agentId":"vibe"}"#).unwrap();
        let store = StatusStore::new();
        assert!(store.run_op(&crate::event_sink::ClientId::from("w"), op, &StatusConfig::default()).is_none());
        assert_eq!(store.titles.get("p").unwrap().agent.as_deref(), Some("vibe"));
        let op: StatusOp = serde_json::from_str(r#"{"op":"agent","ptyId":"p","agentId":null}"#).unwrap();
        store.run_op(&crate::event_sink::ClientId::from("w"), op, &StatusConfig::default());
        assert_eq!(store.titles.get("p").unwrap().agent, None);
    }

    fn agy_pane() -> StatusStore {
        let store = StatusStore::new();
        let config = StatusConfig::default();
        store.run_op(
            &crate::event_sink::ClientId::from("w"),
            StatusOp::Init { pty_id: "p".into(), mode: Some(Mode::Agent) },
            &config,
        );
        store.set_agent("p", Some("agy".into()));
        store
    }

    fn agy_hook(store: &StatusStore, transition: crate::status_machine::Transition, now: i64) {
        let event = StatusEvent::Hook { transition, now, starts_turn: None };
        store.apply_from_host("p", event, &StatusConfig::default());
    }

    #[test]
    fn a_screen_status_agents_output_is_read_once_it_settles() {
        let store = agy_pane();
        store.output("p", 10, 1_000);
        assert!(store.screens_settled(1_100, 200, 500).is_empty());
        store.output("p", 10, 1_150);
        assert!(store.screens_settled(1_300, 200, 500).is_empty());
        assert_eq!(store.screens_settled(1_350, 200, 500), vec![("p".to_string(), "agy".to_string())]);
        // Handed out once per burst.
        assert!(store.screens_settled(2_000, 200, 500).is_empty());
        // Output that never pauses (an animation) is still read now and then.
        for t in (3_000..3_600).step_by(100) {
            store.output("p", 10, t);
            let due = store.screens_settled(t, 200, 500);
            assert_eq!(due.is_empty(), t < 3_500, "{t}");
        }
        // Another Agent's screen is never read.
        let vibe = vibe_pane();
        vibe.output("p", 10, 1_000);
        assert!(vibe.screens_settled(5_000, 200, 500).is_empty());
    }

    #[test]
    fn an_approval_prompt_on_screen_waits_during_a_turn_only() {
        use crate::status_machine::Transition as T;
        let config = StatusConfig::default();
        let store = agy_pane();
        // Before a Turn (Idle) a prompt-shaped menu changes nothing.
        assert!(store.screen_prompt("p", true, 1, &config).is_none());
        agy_hook(&store, T::Working, 2);
        let u = store.screen_prompt("p", true, 3, &config).unwrap();
        assert_eq!(u.view.unwrap().state, DotState::Waiting);
        // Still shown: nothing new.
        assert!(store.screen_prompt("p", true, 4, &config).is_none());
        let u = store.screen_prompt("p", false, 5, &config).unwrap();
        assert_eq!(u.view.unwrap().state, DotState::Working);
        // Gone again: nothing to lift.
        assert!(store.screen_prompt("p", false, 6, &config).is_none());
    }

    #[test]
    fn the_screen_never_lifts_a_waiting_it_did_not_set() {
        use crate::status_machine::Transition as T;
        let config = StatusConfig::default();
        let store = agy_pane();
        agy_hook(&store, T::Working, 1);
        // The question tool's hook set this Waiting.
        agy_hook(&store, T::Waiting, 2);
        assert!(store.screen_prompt("p", true, 3, &config).is_none());
        assert!(store.screen_prompt("p", false, 4, &config).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Waiting);
    }

    #[test]
    fn the_screen_leaves_a_pane_without_hooks_and_a_cancel_check_alone() {
        use crate::status_machine::{Key, Transition as T};
        let config = StatusConfig::default();
        // No hooks: the pane is on the output heuristic and stays there.
        let store = agy_pane();
        store.apply_from_host("p", StatusEvent::Output { bytes: 100_000, now: 1 }, &config);
        assert!(store.screen_prompt("p", true, 2, &config).is_none());
        assert!(!store.view("p").unwrap().hook_driven);
        // Esc on the prompt: the Cancel check settles the pane, not the screen.
        let store = agy_pane();
        agy_hook(&store, T::Working, 1);
        store.screen_prompt("p", true, 2, &config).unwrap();
        store.apply_from_host("p", StatusEvent::Keystroke { key: Key::Cancel, now: 3 }, &config);
        assert!(store.screen_prompt("p", false, 4, &config).is_none());
        assert!(store.by_pty.get("p").unwrap().cancel_check_since.is_some());
    }

    #[test]
    fn a_hook_takes_the_screens_waiting_away() {
        use crate::status_machine::Transition as T;
        let config = StatusConfig::default();
        let store = agy_pane();
        agy_hook(&store, T::Working, 1);
        store.screen_prompt("p", true, 2, &config).unwrap();
        // The next model call resumed it before the screen saw the prompt go.
        crate::hook_apply::apply(&store, "p", "agy", "PreInvocation", r#"{"invocationNum":1}"#, 3, &config);
        // Then the question tool's hook waits; the screen must not lift that.
        crate::hook_apply::apply(&store, "p", "agy", "PreToolUse", "{}", 4, &config);
        assert!(store.screen_prompt("p", false, 5, &config).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Waiting);
    }

    #[test]
    fn a_turn_that_ends_under_a_prompt_is_not_lifted_later() {
        use crate::status_machine::Transition as T;
        let config = StatusConfig::default();
        let store = agy_pane();
        agy_hook(&store, T::Working, 1);
        store.screen_prompt("p", true, 2, &config).unwrap();
        // Esc on the prompt cancelled the Turn: Stop said so.
        agy_hook(&store, T::Idle, 3);
        assert!(store.screen_prompt("p", false, 4, &config).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
        // A new Agent in the pane starts afresh.
        agy_hook(&store, T::Working, 5);
        store.screen_prompt("p", true, 6, &config).unwrap();
        store.set_agent("p", Some("claude".into()));
        assert!(store.screen_prompt("p", false, 7, &config).is_none());
    }

    fn vibe_pane() -> StatusStore {
        let store = StatusStore::new();
        let w = crate::event_sink::ClientId::from("w");
        let config = StatusConfig::default();
        store.run_op(&w, StatusOp::Init { pty_id: "p".into(), mode: Some(Mode::Agent) }, &config);
        store.set_agent("p", Some("vibe".into()));
        store
    }

    fn shell(store: &StatusStore, chunk: &str, now: i64) -> Vec<StatusUpdate> {
        let mut p = crate::shell_integration::Parser::default();
        let agents = crate::shell_integration::AgentCommands::default();
        store.shell_commands("p", &p.parse(chunk.as_bytes()), &agents, now, &StatusConfig::default())
    }

    fn shell_pane() -> StatusStore {
        let store = StatusStore::new();
        let w = crate::event_sink::ClientId::from("w");
        store.run_op(&w, StatusOp::Init { pty_id: "p".into(), mode: Some(Mode::Shell) }, &StatusConfig::default());
        store
    }

    fn agent_pane() -> StatusStore {
        let store = StatusStore::new();
        let w = crate::event_sink::ClientId::from("w");
        store.run_op(&w, StatusOp::Init { pty_id: "p".into(), mode: Some(Mode::Agent) }, &StatusConfig::default());
        store
    }

    fn working_agent() -> StatusStore {
        let store = agent_pane();
        let hook = StatusEvent::Hook { transition: Transition::Working, now: 10_000, starts_turn: None };
        store.apply_from_host("p", hook, &StatusConfig::default());
        store
    }

    #[test]
    fn a_cancel_key_typed_into_a_working_agent_settles_to_idle_once_quiet() {
        let store = working_agent();
        // Nothing changes at the key itself: the check runs.
        assert!(store.input("p", b"\x1b", 20_000).is_none());
        assert!(store.output("p", 300, 20_100).is_none()); // the popup redraw
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
        assert!(store.tick_updates(22_900, &StatusConfig::default()).is_empty());
        let updates = store.tick_updates(23_000, &StatusConfig::default());
        assert_eq!(updates.len(), 1);
        let change = updates[0].1.change.clone().unwrap();
        assert!(matches!(change.cause, StatusEvent::Tick { rule: Some(ref r), .. } if r == "cancel_check"));
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
    }

    #[test]
    fn typing_after_a_cancel_key_is_echo_not_the_agent_carrying_on() {
        let store = working_agent();
        store.input("p", b"\x1b", 20_000);
        for t in [20_500, 21_500, 22_500, 23_200] {
            store.input("p", b"x", t);
            store.output("p", 1, t + 1);
        }
        store.tick_updates(30_000, &StatusConfig::default());
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
    }

    #[test]
    fn a_cancel_key_from_agent_control_never_acknowledges_a_ready_pane() {
        let store = agent_pane();
        let ready = StatusEvent::Hook { transition: Transition::Ready, now: 10_000, starts_turn: None };
        store.apply_from_host("p", ready, &StatusConfig::default());
        assert!(store.input("p", b"\x1b", 20_000).is_none());
        assert!(store.input("p", b"\x03", 20_100).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Ready);
    }

    #[test]
    fn ctrl_c_into_an_agent_that_carries_on_keeps_it_working() {
        let store = working_agent();
        store.input("p", b"\x03", 20_000);
        store.output("p", 50, 23_500);
        assert!(store.tick_updates(26_000, &StatusConfig::default()).is_empty());
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
    }

    #[test]
    fn a_cancel_key_into_a_shell_or_a_longer_sequence_starts_nothing() {
        let store = working_agent();
        store.input("p", b"\x1b[A", 20_000);
        assert!(store.tick_updates(41_000, &StatusConfig::default()).len() == 1);
        assert_eq!(store.view("p").unwrap().state, DotState::Ready, "the 30 s hook backstop, not a cancel");
        let shell = shell_pane();
        shell.input("p", b"\x03", 20_000);
        assert!(shell.tick_updates(40_000, &StatusConfig::default()).is_empty());
    }

    #[test]
    fn sustained_output_makes_an_agent_with_no_hooks_work() {
        let store = agent_pane();
        // Five crossings of the threshold within five seconds.
        for t in 0..4 {
            assert!(store.output("p", 2000, 10_000 + t * 500).is_none());
        }
        let u = store.output("p", 2000, 12_000).unwrap();
        assert!(matches!(u.change.unwrap().cause, StatusEvent::Output { .. }));
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
        // More output only keeps the activity time: nothing to tell.
        assert!(store.output("p", 2000, 12_100).is_none());
        assert_eq!(store.view("p").unwrap().last_activity_at, Some(12_100));
    }

    #[test]
    fn output_right_after_input_is_its_echo() {
        let store = agent_pane();
        for t in 0..10 {
            store.input("p", b"x", 10_000 + t * 200);
            assert!(store.output("p", 5000, 10_000 + t * 200 + 50).is_none());
        }
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
        // A focus report is not input.
        store.input("p", b"\x1b[I", 20_000);
        for t in 0..5 {
            store.output("p", 2000, 20_100 + t * 100);
        }
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
    }

    #[test]
    fn the_byte_threshold_follows_the_setting() {
        let store = agent_pane();
        store.set_byte_threshold(100_000);
        for t in 0..5 {
            store.output("p", 2000, 10_000 + t * 100);
        }
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
        // A shell's output is never activity.
        let shell = shell_pane();
        for t in 0..5 {
            assert!(shell.output("p", 2000, 10_000 + t * 100).is_none());
        }
    }

    #[test]
    fn a_shell_command_works_then_fails_or_finishes() {
        let store = shell_pane();
        shell(&store, "\x1b]7770;command_start;make\x07", 1);
        let v = store.view("p").unwrap();
        assert_eq!((v.state, v.shell_command_running), (DotState::Working, true));
        shell(&store, "\x1b]7770;command_end;2\x07", 2);
        let v = store.view("p").unwrap();
        assert_eq!((v.state, v.shell_command_running), (DotState::Error, false));
        store.apply("p", &StatusEvent::Focus, &StatusConfig::default());
        store.apply("p", &StatusEvent::Click, &StatusConfig::default());
        shell(&store, "\x1b]7770;command_start;sleep 9\x07", 3);
        shell(&store, "\x1b]7770;command_end;130\x07", 4);
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
    }

    #[test]
    fn a_prompt_with_no_command_before_it_is_nothing() {
        let store = shell_pane();
        // The first prompt, after startup files that failed; an empty Enter.
        assert!(shell(&store, "\x1b]7770;command_end;1\x07\x1b]7770;cwd;/x\x07", 1).is_empty());
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
    }

    #[test]
    fn a_typed_agent_enters_agent_mode_and_its_end_leaves_it() {
        let store = shell_pane();
        let u = shell(&store, "\x1b]7770;command_start;npx vibe --x\x07", 1);
        assert!(matches!(u[0].change.as_ref().unwrap().cause, StatusEvent::AgentDetected));
        let v = store.view("p").unwrap();
        assert_eq!((v.mode, v.shell_command_running), (Mode::Agent, false));
        assert_eq!(store.titles.get("p").unwrap().agent.as_deref(), Some("vibe"));
        shell(&store, "\x1b]7770;command_end;0\x07", 2);
        assert_eq!(store.view("p").unwrap().mode, Mode::Shell);
        assert_eq!(store.titles.get("p").unwrap().agent, None);
        // The Agent's end is not a shell command's: the next prompt is nothing.
        assert!(shell(&store, "\x1b]7770;command_end;1\x07", 3).is_empty());
    }

    #[test]
    fn an_answer_names_the_latest_change_rust_made_itself() {
        let store = vibe_pane();
        let config = StatusConfig::default();
        let w = crate::event_sink::ClientId::from("w");
        let own = store.title_changed("p", ">> Vibe", 1, &config).update.unwrap();
        assert!(own.host_cause.is_none());
        let answer = store
            .run_op(&w, StatusOp::Apply { pty_id: "p".into(), event: StatusEvent::AgentExited }, &config)
            .unwrap();
        assert_eq!(answer.host_seq, Some(own.seq));
        assert!(matches!(answer.host_cause, Some(StatusEvent::Title { .. })));
    }

    #[test]
    fn a_vibe_title_drives_the_status() {
        let store = vibe_pane();
        let config = StatusConfig::default();
        assert!(store.title_changed("p", "Vibe", 1, &config).update.is_none());
        assert!(!store.title_status_seen("p"));
        let o = store.title_changed("p", ">> Vibe", 2, &config);
        assert!(store.title_status_seen("p"));
        assert_eq!(o.update.unwrap().view.unwrap().state, DotState::Working);
        let o = store.title_changed("p", "? Vibe", 3, &config);
        assert_eq!(o.update.unwrap().view.unwrap().state, DotState::Waiting);
        // Bare again: wait for the hook, then call it a cancel.
        let o = store.title_changed("p", "Vibe", 4, &config);
        let grace = o.grace.unwrap();
        let u = store.title_grace_ended("p", grace, 5, &config).unwrap();
        assert_eq!(u.view.unwrap().state, DotState::Idle);
    }

    #[test]
    fn a_later_title_cancels_the_grace_window() {
        let store = vibe_pane();
        let config = StatusConfig::default();
        store.title_changed("p", ">> Vibe", 1, &config);
        let grace = store.title_changed("p", "Vibe", 2, &config).grace.unwrap();
        store.title_changed("p", ">> Vibe", 3, &config);
        assert!(store.title_grace_ended("p", grace, 4, &config).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
    }

    #[test]
    fn titles_count_only_in_agent_mode_and_start_afresh_with_a_new_session() {
        let store = vibe_pane();
        let config = StatusConfig::default();
        store.title_changed("p", ">> Vibe", 1, &config);
        store.apply_from_host("p", StatusEvent::AgentExited, &config);
        assert!(!store.title_status_seen("p"));
        assert!(store.title_changed("p", ">> Vibe", 2, &config).update.is_none());
        let shell = StatusStore::new();
        shell.set_agent("p", Some("vibe".into()));
        assert!(shell.title_changed("p", ">> Vibe", 1, &config).update.is_none());
    }

    use crate::program_status::ProgramStatus as P;

    fn say(store: &StatusStore, said: P, now: i64) -> DotState {
        store.program_status("p", said, now, &StatusConfig::default());
        store.view("p").unwrap().state
    }

    #[test]
    fn a_program_status_drives_any_agent_at_once() {
        // `agent_pane` runs an Agent Abundio knows nothing about.
        for store in [vibe_pane(), agent_pane()] {
            assert_eq!(say(&store, P::Idle, 1), DotState::Idle);
            assert!(store.view("p").unwrap().hook_driven);
            assert_eq!(say(&store, P::Working, 2), DotState::Working);
            assert_eq!(say(&store, P::Blocked, 3), DotState::Waiting);
            assert_eq!(say(&store, P::Working, 4), DotState::Working);
            assert_eq!(say(&store, P::Done, 5), DotState::Ready);
            assert_eq!(say(&store, P::Working, 6), DotState::Working);
            assert_eq!(say(&store, P::Error, 7), DotState::Error);
            assert_eq!(say(&store, P::Working, 8), DotState::Working);
            assert_eq!(say(&store, P::Idle, 9), DotState::Idle);
        }
    }

    #[test]
    fn only_a_new_turn_starts_one() {
        let store = vibe_pane();
        let starts = |said, now| {
            store
                .program_status("p", said, now, &StatusConfig::default())
                .iter()
                .any(|u| u.change.as_ref().is_some_and(|c| crate::status_machine::event_starts_turn(&c.cause)))
        };
        assert!(starts(P::Working, 1));
        assert!(!starts(P::Blocked, 2));
        assert!(!starts(P::Working, 3));
        assert!(!starts(P::Done, 4));
        assert!(starts(P::Working, 5));
    }

    #[test]
    fn an_end_said_twice_does_not_bring_back_what_the_user_saw() {
        let store = vibe_pane();
        let config = StatusConfig::default();
        for end in [P::Done, P::Error] {
            say(&store, P::Working, 1);
            say(&store, end, 2);
            store.apply("p", &StatusEvent::Click, &config);
            assert!(store.program_status("p", end, 3, &config).is_empty());
            assert_eq!(store.view("p").unwrap().state, DotState::Idle);
        }
        // A prompt asked again (the next question) does count.
        say(&store, P::Blocked, 4);
        store.apply("p", &hook(Transition::Working, 5), &config);
        assert_eq!(say(&store, P::Blocked, 6), DotState::Waiting);
    }

    #[test]
    fn a_program_status_makes_the_other_sources_stand_down() {
        let store = vibe_pane();
        let config = StatusConfig::default();
        // A Turn end read from the title just before waits for its hook.
        store.title_changed("p", ">> Vibe", 1, &config);
        let grace = store.title_changed("p", "Vibe", 2, &config).grace.unwrap();
        say(&store, P::Working, 3);
        assert!(store.title_grace_ended("p", grace, 4, &config).is_none());
        // Titles.
        let o = store.title_changed("p", "? Vibe", 5, &config);
        assert!(o.update.is_none() && o.grace.is_none());
        // The Cancel check, for a Working and a Waiting pane; and a long
        // quiet tool run is still running.
        for said in [P::Working, P::Blocked] {
            let state = say(&store, said, 10_000);
            assert!(store.input("p", b"\x1b", 20_000).is_none());
            store.output("p", 300, 24_000);
            assert!(store.tick_updates(90_000, &config).is_empty());
            assert_eq!(store.view("p").unwrap().state, state);
        }
        // The output heuristic.
        say(&store, P::Idle, 100_000);
        for t in 0..20 {
            assert!(store.output("p", 5000, 110_000 + t * 200).is_none());
        }
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
    }

    #[test]
    fn a_program_status_counts_only_in_agent_mode_and_for_one_session() {
        let store = vibe_pane();
        let config = StatusConfig::default();
        say(&store, P::Working, 1);
        store.apply_from_host("p", StatusEvent::AgentExited, &config);
        assert!(!store.program_status_seen("p"));
        assert!(store.program_status("p", P::Done, 2, &config).is_empty());
        assert!(!store.program_status_seen("p"));
        // The next Agent's titles are read again.
        store.apply_from_host("p", StatusEvent::AgentDetected, &config);
        store.set_agent("p", Some("vibe".into()));
        assert!(store.title_changed("p", ">> Vibe", 3, &config).update.is_some());
        let shell = shell_pane();
        assert!(shell.program_status("p", P::Working, 1, &config).is_empty());
    }

    use crate::progress_status::Progress;

    fn lumo_pane() -> StatusStore {
        let store = agent_pane();
        store.set_agent("p", Some("lumo".into()));
        store
    }

    fn progress(store: &StatusStore, said: Progress, now: i64) -> DotState {
        store.progress_status("p", said, now, &StatusConfig::default());
        store.view("p").unwrap().state
    }

    #[test]
    fn a_progress_status_works_waits_and_ends() {
        let store = lumo_pane();
        assert_eq!(progress(&store, Progress::Working, 1), DotState::Working);
        assert_eq!(progress(&store, Progress::Waiting, 2), DotState::Waiting);
        assert_eq!(progress(&store, Progress::Working, 3), DotState::Working);
        // No hook was ever heard: hooks are off, so an end is Ready at once.
        assert_eq!(progress(&store, Progress::Over, 4), DotState::Ready);
        // Said again as the title changes: what the user saw stays seen.
        store.apply("p", &StatusEvent::Click, &StatusConfig::default());
        assert_eq!(progress(&store, Progress::Over, 5), DotState::Idle);
    }

    #[test]
    fn only_a_new_turn_after_an_end_starts_one() {
        let store = lumo_pane();
        let starts = |said, now| {
            store
                .progress_status("p", said, now, &StatusConfig::default())
                .updates
                .iter()
                .any(|u| u.change.as_ref().is_some_and(|c| crate::status_machine::event_starts_turn(&c.cause)))
        };
        assert!(starts(Progress::Working, 1));
        assert!(!starts(Progress::Waiting, 2));
        assert!(!starts(Progress::Working, 3));
        assert!(!starts(Progress::Working, 4));
        assert!(!starts(Progress::Over, 5));
        assert!(starts(Progress::Working, 6));
    }

    #[test]
    fn a_progress_status_said_again_tells_the_window_nothing() {
        let store = lumo_pane();
        let config = StatusConfig::default();
        for said in [Progress::Working, Progress::Waiting, Progress::Over] {
            store.progress_status("p", said, 1, &config);
            assert!(store.progress_status("p", said, 2, &config).updates.is_empty(), "{said:?}");
        }
    }

    #[test]
    fn with_hooks_an_end_without_turn_end_waits_then_shows_idle() {
        let store = lumo_pane();
        let config = StatusConfig::default();
        store.progress_hook("p", Some("s".into()));
        progress(&store, Progress::Working, 1);
        let o = store.progress_status("p", Progress::Over, 2, &config);
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
        store.title_grace_ended("p", o.grace.unwrap(), 3, &config).unwrap();
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
        // Too late now.
        assert!(store.progress_turn_end("p", 4, &config).is_none());
        // A new Turn within the window cancels it.
        progress(&store, Progress::Working, 5);
        let grace = store.progress_status("p", Progress::Over, 6, &config).grace.unwrap();
        progress(&store, Progress::Working, 7);
        assert!(store.title_grace_ended("p", grace, 8, &config).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
    }

    #[test]
    fn a_turn_end_on_either_side_of_the_end_is_ready() {
        let store = lumo_pane();
        let config = StatusConfig::default();
        store.progress_hook("p", None);
        progress(&store, Progress::Working, 1);
        // First the hook, as Lumo sends it: nothing shows yet.
        assert!(store.progress_turn_end("p", 2, &config).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
        assert_eq!(progress(&store, Progress::Over, 3), DotState::Ready);
        // Then the end, with the hook late.
        progress(&store, Progress::Working, 4);
        let grace = store.progress_status("p", Progress::Over, 5, &config).grace.unwrap();
        store.progress_turn_end("p", 6, &config).unwrap();
        assert_eq!(store.view("p").unwrap().state, DotState::Ready);
        assert!(store.title_grace_ended("p", grace, 7, &config).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Ready);
    }

    #[test]
    fn a_queued_message_cancelled_after_a_finished_reply_is_not_ready() {
        let store = lumo_pane();
        let config = StatusConfig::default();
        store.progress_hook("p", None);
        progress(&store, Progress::Working, 1);
        store.progress_turn_end("p", 2, &config);
        store.progress_prompt("p");
        assert!(store.progress_status("p", Progress::Over, 3, &config).grace.is_some());
    }

    #[test]
    fn a_progress_status_makes_the_guesses_stand_down() {
        let store = lumo_pane();
        let config = StatusConfig::default();
        for said in [Progress::Working, Progress::Waiting] {
            let state = progress(&store, said, 10_000);
            assert!(store.input("p", b"\x1b", 20_000).is_none());
            assert!(store.tick_updates(90_000, &config).is_empty());
            assert_eq!(store.view("p").unwrap().state, state);
        }
        progress(&store, Progress::Over, 100_000);
        store.apply("p", &StatusEvent::Click, &config);
        for t in 0..20 {
            assert!(store.output("p", 5000, 110_000 + t * 200).is_none());
        }
        assert_eq!(store.view("p").unwrap().state, DotState::Idle);
    }

    #[test]
    fn a_first_end_settles_what_the_output_heuristic_made_of_the_start() {
        let store = lumo_pane();
        for t in 0..20 {
            store.output("p", 5000, 10_000 + t * 200);
        }
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
        assert_eq!(progress(&store, Progress::Over, 20_000), DotState::Idle);
        assert!(store.view("p").unwrap().hook_driven);
    }

    #[test]
    fn a_progress_sequence_counts_only_for_a_lumo_in_agent_mode() {
        // A build tool or another Agent draws its own progress bar.
        for store in [agent_pane(), vibe_pane(), shell_pane()] {
            let before = store.view("p");
            progress(&store, Progress::Working, 1);
            assert_eq!(store.view("p"), before);
            assert!(!store.progress_seen("p"));
        }
        // It ends with the agent session.
        let store = lumo_pane();
        progress(&store, Progress::Working, 1);
        store.apply_from_host("p", StatusEvent::AgentExited, &StatusConfig::default());
        assert!(!store.progress_seen("p"));
    }

    #[test]
    fn a_program_status_takes_over_from_a_progress_status() {
        let store = lumo_pane();
        let config = StatusConfig::default();
        store.progress_hook("p", None);
        progress(&store, Progress::Working, 1);
        let grace = store.progress_status("p", Progress::Over, 2, &config).grace.unwrap();
        assert_eq!(say(&store, P::Working, 3), DotState::Working);
        assert!(store.title_grace_ended("p", grace, 4, &config).is_none());
        assert_eq!(progress(&store, Progress::Waiting, 5), DotState::Working);
        assert!(store.progress_turn_end("p", 6, &config).is_none());
        assert_eq!(store.view("p").unwrap().state, DotState::Working);
    }

    #[test]
    fn shadow_reads_the_frontend_json() {
        let ops: Vec<ShadowOp> = serde_json::from_str(
            r#"[{"op":"init","ptyId":"p","mode":"agent","expected":null},
                {"op":"apply","ptyId":"p","event":{"kind":"hook","transition":"working","now":5},"threshold":1024,"expected":null},
                {"op":"tick","now":9,"expected":{}},
                {"op":"remove","ptyId":"p"}]"#,
        )
        .unwrap();
        assert_eq!(ops.len(), 4);
    }

    /// Phase 9: a pane two Windows show (two apps on one Host) tells both;
    /// one going leaves the other, and the last one going forgets the pane.
    #[test]
    fn every_window_showing_a_pane_hears_its_status() {
        use crate::event_sink::ClientId;
        let store = StatusStore::new();
        let config = StatusConfig::default();
        let (a, b) = (ClientId::from("laptop"), ClientId::from("desk"));
        store.run_op(&a, StatusOp::Init { pty_id: "p".into(), mode: Some(Mode::Shell) }, &config);
        // The desk attaches to the running pane: it hears its status now
        // (and again after a reload of its Window).
        assert!(store.run_op(&b, StatusOp::Init { pty_id: "p".into(), mode: None }, &config).is_some());
        assert!(store.run_op(&b, StatusOp::Init { pty_id: "p".into(), mode: None }, &config).is_some());
        assert_eq!(store.watchers("p"), vec![a.clone(), b.clone()]);
        assert_eq!(store.owner("p"), Some(a.clone()));
        let to: Vec<String> = store.exit_update("p", Some(1), &config).into_iter().map(|(c, _)| c.0).collect();
        assert_eq!(to, ["laptop", "desk"]);
        // The laptop app goes: the desk still hears, and is the owner now.
        store.release_client("laptop");
        assert_eq!(store.watchers("p"), vec![b.clone()]);
        assert_eq!(store.owner("p"), Some(b));
        // The desk's Window closes: nobody shows it, so it is forgotten.
        store.forget_client("desk");
        assert!(store.view("p").is_none());
    }

    fn running(agent: Option<&str>, session: Option<&str>) -> PaneAgent {
        PaneAgent::Running { agent_id: agent.map(String::from), session_id: session.map(String::from) }
    }

    #[test]
    fn a_panes_agent_is_told_apart_running_exited_and_never_heard_of() {
        let s = shell_pane();
        let config = StatusConfig::default();
        assert_eq!(s.pane_agent("p"), PaneAgent::Unknown);
        // The end of what is no Agent is no exit.
        s.apply_from_host("p", StatusEvent::AgentExited, &config);
        assert_eq!(s.pane_agent("p"), PaneAgent::Unknown);
        s.apply_from_host("p", StatusEvent::AgentDetected, &config);
        assert_eq!(s.pane_agent("p"), running(None, None));
        s.set_agent("p", Some("claude".into()));
        s.note_agent_session("p", "claude", "s1");
        s.apply_from_host("p", StatusEvent::AgentDetected, &config);
        s.set_agent("p", Some("claude".into()));
        assert_eq!(s.pane_agent("p"), running(Some("claude"), Some("s1")));
        s.note_agent_session("p", "codex", "other");
        s.note_agent_session("p", "claude", "s2");
        assert_eq!(s.pane_agent("p"), running(Some("claude"), Some("s2")));
        // Another Agent has a session of its own.
        s.set_agent("p", Some("codex".into()));
        assert_eq!(s.pane_agent("p"), running(Some("codex"), None));
        // A Window that forgot its record says nothing about an exit.
        s.set_agent("p", None);
        assert_eq!(s.pane_agent("p"), running(Some("codex"), None));
        s.apply_from_host("p", StatusEvent::AgentExited, &config);
        s.note_agent_session("p", "codex", "late");
        assert_eq!(s.pane_agent("p"), PaneAgent::Exited);
        s.set_agent("p", Some("claude".into()));
        assert_eq!(s.pane_agent("p"), running(Some("claude"), None));
        s.remove("p");
        assert_eq!(s.pane_agent("p"), PaneAgent::Unknown);
    }

    #[test]
    fn the_shell_says_when_a_typed_agent_starts_and_exits_even_with_no_status_yet() {
        for s in [shell_pane(), StatusStore::new()] {
            shell(&s, "\x1b]7770;command_start;claude\x07", 1);
            assert_eq!(s.pane_agent("p"), running(Some("claude"), None));
            shell(&s, "\x1b]7770;command_end;0\x07", 2);
            assert_eq!(s.pane_agent("p"), PaneAgent::Exited);
        }
    }

    #[test]
    fn only_the_answer_to_init_says_which_agent_runs() {
        let s = shell_pane();
        let config = StatusConfig::default();
        s.set_agent("p", Some("claude".into()));
        s.note_agent_session("p", "claude", "s1");
        let u = s.apply_from_host("p", StatusEvent::AgentDetected, &config).unwrap();
        assert!(serde_json::to_value(&u).unwrap().get("agent").is_none());
        // The Window's view already equals this one: told all the same.
        let init = |pty: &str| {
            let op = StatusOp::Init { pty_id: pty.into(), mode: None };
            serde_json::to_value(s.run_op(&"back".into(), op, &config).unwrap()).unwrap()["agent"].clone()
        };
        assert_eq!(init("p"), serde_json::json!({ "state": "running", "agentId": "claude", "sessionId": "s1" }));
        assert_eq!(init("new"), serde_json::json!({ "state": "unknown" }));
        s.apply_from_host("p", StatusEvent::AgentExited, &config);
        assert_eq!(init("p"), serde_json::json!({ "state": "exited" }));
    }

    #[test]
    fn changes_of_a_panes_agent_are_sent_in_order_and_only_once() {
        let s = shell_pane();
        let (tx, rx) = crossbeam_channel::unbounded();
        s.on_pane_agent_change(tx);
        for _ in 0..2 {
            s.set_agent("p", Some("claude".into()));
            s.note_agent_session("p", "claude", "s1");
        }
        s.apply_from_host("p", StatusEvent::AgentDetected, &StatusConfig::default());
        s.apply_from_host("p", StatusEvent::AgentExited, &StatusConfig::default());
        let after: Vec<_> = rx.try_iter().map(|c| c.after).collect();
        assert_eq!(after, [running(Some("claude"), None), running(Some("claude"), Some("s1")), PaneAgent::Exited]);
    }
}
