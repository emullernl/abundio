//! **Repeating tasks** at work (ADR-0103, ADR-0104): one thread looks every
//! second at what is due, starts a **Run** through the launch path of Agent
//! control (`control_work::Starter`), and follows it to its end. The same in
//! the desktop app, for a Workspace one of its Windows has open, and on an
//! Abundio server, with or without an app connected. What is kept, and every
//! rule that must hold in one step, is in `repeating_store.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bring_back::AnyHost;
use crate::control_host::{HostEffects, OwnEffects};
use crate::control_local::{CtlError, Effects, Pane};
use crate::control_protocol::Caller;
use crate::control_spawn::{self as spawn, connected, err, find_pane, tell};
use crate::control_state::Flag;
use crate::control_work::{close_pane, Starter};
use crate::error::AbundioError;
use crate::host_api::Host;
use crate::repeating_schedule::Schedule;
use crate::repeating_store::{Report, Run, RunState, Task, TaskInput, TaskState};
use crate::status_machine::{DotState, Mode};
use crate::status_store::{BackgroundWork, StateChange, StatusStore};

/// Told to every Client of the Profile, with nothing in it: read again.
pub const CHANGED_EVENT: &str = "repeating-tasks-changed";

/// Lines of the screen kept of a Run that did not say how it went.
const SCREEN_LINES: usize = 100;

const CLOSED: &str = "The Workspace was closed";
const NO_FOLDER: &str = "The Workspace's folder is missing";
const BUSY: &str = "The previous run was still going";
const LATE: &str = "Abundio was not running, or the computer was asleep";
const NO_REPORT: &str = "The agent did not say how it went";

/// How long things take, in milliseconds. Only tests change it.
#[derive(Debug, Clone)]
pub struct Timing {
    pub tick: i64,
    /// Due longer ago than this is too late, and skipped.
    pub late: i64,
    /// A Run of a Workspace not open here is skipped after this: it may be
    /// opening, or be open in another Abundio on the same data.
    pub closed: i64,
    /// An Agent whose user typed this recently is not free.
    pub typing: i64,
    /// So quiet for so long, a Run without a report is reminded, then fails.
    pub quiet: i64,
    /// Without a Turn for so long, a Run whose Agent waits for something is
    /// reminded.
    pub long: i64,
    /// After its report an Agent has this long to end its Turn.
    pub turn_end: i64,
    /// A terminal, or the Agent in it, is gone once it was away so long: a
    /// server that stops kills its terminals a moment before it says so.
    pub gone: i64,
    /// An error is one once it lasts.
    pub error: i64,
    /// A minute of a time limit.
    pub minute: i64,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            tick: 1000,
            late: 60_000,
            closed: 60_000,
            typing: 60_000,
            quiet: 120_000,
            long: 1_800_000,
            turn_end: 30_000,
            gone: 3000,
            error: 5000,
            minute: 60_000,
        }
    }
}

impl Timing {
    /// The real ones, changed by `text`: `name=milliseconds` with commas
    /// (`ABUNDIO_TEST_REPEATING`, only for tests).
    pub fn changed_by(text: &str) -> Self {
        let mut t = Timing::default();
        for (name, ms) in text.split(',').filter_map(|p| p.split_once('=')) {
            let Ok(ms) = ms.trim().parse() else { continue };
            match name.trim() {
                "tick" => t.tick = ms,
                "late" => t.late = ms,
                "closed" => t.closed = ms,
                "typing" => t.typing = ms,
                "quiet" => t.quiet = ms,
                "long" => t.long = ms,
                "turn_end" => t.turn_end = ms,
                "gone" => t.gone = ms,
                "error" => t.error = ms,
                "minute" => t.minute = ms,
                _ => {}
            }
        }
        t
    }
}

#[derive(Default)]
struct State {
    /// When the user last typed in each terminal.
    typed: HashMap<String, i64>,
    /// The tasks that are due and wait for their pane to be free.
    waiting: HashSet<String>,
    /// The tasks whose working hours opened while their Workspace was closed
    /// here: that due time, and when this was first seen.
    opening: HashMap<String, (i64, i64)>,
    /// Failed Runs whose Agent said later that it was done, or had nothing to
    /// do: their panes close once the Turn ends, as after any good Run.
    corrected: Vec<(Run, i64)>,
    /// The panes that a Run going on, or a helper of it, started, with that
    /// Run. The layout's `spawnedBy` cannot say: it goes when the owner's pane
    /// closes, and an existing Agent's pane had helpers before its Run.
    helpers: HashMap<String, i64>,
    /// The Attention flags on the panes of Runs that go on for a reason no one
    /// knows, by Run.
    marks: HashMap<i64, Mark>,
    /// When other processes' Runs were last looked at.
    others_at: i64,
}

struct Mark {
    pane_id: String,
    flag_id: String,
    profile_id: String,
}

/// The Repeating tasks of one backend.
#[derive(Default)]
pub struct Repeating {
    pub timing: Timing,
    stopping: Arc<AtomicBool>,
    any_host: OnceLock<AnyHost>,
    state: Mutex<State>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Repeating {
    /// `stopping` is set once this backend ends, and its terminals with it.
    pub fn new(timing: Timing, stopping: Arc<AtomicBool>) -> Self {
        Repeating { timing, stopping, any_host: OnceLock::new(), state: Default::default() }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The Run that pane `pane` was started for, of those `going_on`.
    pub fn helped_run(&self, pane: &str, going_on: &[Run]) -> Option<Run> {
        let id = self.lock().helpers.get(pane).copied()?;
        going_on.iter().find(|r| r.id == id).cloned()
    }

    /// `pane` is started for `run`; what is known of ended ones goes.
    pub fn note_helper(&self, pane: &str, run: i64, going_on: &[Run]) {
        let mut state = self.lock();
        state.helpers.retain(|_, id| going_on.iter().any(|r| r.id == *id));
        state.helpers.insert(pane.to_string(), run);
    }

    fn stops(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// A Client sent `data` to a terminal: the user typing, or xterm.js
    /// answering the program in it.
    pub fn typed(&self, pty_id: &str, data: &str) {
        if is_typed(data) {
            self.lock().typed.insert(pty_id.to_string(), now_ms());
        }
    }

    fn typed_at(&self, pty_id: &str) -> Option<i64> {
        self.lock().typed.get(pty_id).copied()
    }
}

/// Whether `data` holds more than what a terminal sends by itself: answers to
/// a program's questions, focus and mouse reports.
fn is_typed(data: &str) -> bool {
    static REPORTS: OnceLock<regex::Regex> = OnceLock::new();
    let reports = REPORTS.get_or_init(|| {
        regex::Regex::new(concat!(
            // Strings that end in ST or BEL: colours, versions, settings.
            r"(?s)\x1b[\]P_^].*?(?:\x1b\\|\x07)",
            // Mouse, SGR and X10.
            r"|\x1b\[<[0-9;]*[Mm]|\x1b\[M.{3}",
            // Focus, cursor and window reports, attributes, modes.
            r"|\x1b\[[IO]|\x1b\[\??[0-9]+(?:;[0-9]+)+R|\x1b\[[0-9;]*[nt]|\x1b\[[?>=][0-9;]*(?:c|n|u|\$y)|\x1b\[[0-9;]*\$y",
        ))
        .expect("a fixed pattern")
    });
    !reports.replace_all(data, "").is_empty()
}

// ── Following a Run ──

/// What there is to see of a Run's terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    /// `None`: the terminal is gone.
    state: Option<DotState>,
    /// The Agent runs in it (not the shell it leaves behind).
    agent: bool,
    /// An error of one call, with the Turn going on.
    mid_turn_error: bool,
    subagents: bool,
    /// An `abundio` wait made in it is open.
    open_wait: bool,
    /// What its Agent said of its Background work as its Turn ended.
    background: BackgroundWork,
    /// The last output or typing.
    active_at: Option<i64>,
    /// When the user last typed in it.
    typed_at: Option<i64>,
    reported: bool,
}

/// What to do about a Run now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Wait,
    /// It reported and its Turn is over.
    Reported,
    Remind,
    /// It goes on, and only the user can see what for.
    Mark,
    Fail(&'static str),
    TimeUp,
    Cancelled,
    /// Its terminal is gone.
    Gone,
}

/// The last reminder a Run got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Reminder {
    #[default]
    None,
    Sent {
        /// What was known of its Background work then.
        under: BackgroundWork,
        /// A Turn has started since.
        answered: bool,
    },
    /// Due, but it could not be typed.
    Held,
}

/// What the engine remembers of a Run while it goes.
#[derive(Debug, Default)]
struct Follow {
    last_seen: Option<i64>,
    /// Working time, not counted while it waits for the user.
    worked_ms: i64,
    /// Whether it ever worked; one that did not may show a question no hook
    /// tells of, and nothing is typed into that.
    worked: bool,
    cancelled: bool,
    /// When its Turn started; `None` until the next look after it did.
    turn_from: Option<i64>,
    quiet_from: Option<i64>,
    /// Since when it does nothing but wait: its Turn's end or the last
    /// reminder. Unlike `quiet_from`, a redraw or a look at the pane leaves it.
    idle_from: Option<i64>,
    reminder: Reminder,
    /// The user was asked to look, as `Step::Mark` says.
    marked: bool,
    reported_at: Option<i64>,
    gone_at: Option<i64>,
    error_at: Option<i64>,
    /// The user was told that it asks something.
    asked: bool,
    /// It asks something, as the overview was last told.
    waits: bool,
}

/// Looks missed in a row that mean the computer was asleep.
const ASLEEP_TICKS: i64 = 10;

impl Follow {
    /// A change of state the status store told of, which the next look at the
    /// Run may come too late to see.
    fn changed(&mut self, from: DotState, to: DotState) {
        use DotState::*;
        match to {
            Working | Waiting => {
                self.at_work();
                if !matches!(from, Working | Waiting) {
                    self.turn_from = None;
                }
            }
            // A finished Turn is Ready first; the user looking at it makes
            // that Idle.
            Idle if matches!(from, Working | Waiting) => self.cancelled = true,
            _ => {}
        }
        self.quiet_from = None;
    }

    /// A Turn goes on, which answers a reminder. One that was held back is due
    /// anew after it.
    fn at_work(&mut self) {
        self.worked = true;
        self.cancelled = false;
        self.idle_from = None;
        match &mut self.reminder {
            Reminder::Sent { answered, .. } => *answered = true,
            held => *held = Reminder::None,
        }
    }

    fn step(&mut self, seen: Seen, limit: Option<i64>, now: i64, t: &Timing) -> Step {
        let mut passed = now - self.last_seen.replace(now).unwrap_or(now);
        // The computer slept, and the Agent with it: that time does not count.
        if passed > ASLEEP_TICKS * t.tick {
            passed = 0;
            for since in [&mut self.quiet_from, &mut self.idle_from, &mut self.reported_at, &mut self.gone_at, &mut self.error_at] {
                *since = since.map(|_| now);
            }
        }
        let turn_from = *self.turn_from.get_or_insert(now);
        let Some(state) = seen.state.filter(|_| seen.agent) else {
            let since = *self.gone_at.get_or_insert(now);
            return match now - since >= t.gone {
                false => Step::Wait,
                true if seen.reported => Step::Reported,
                true if seen.state.is_none() => Step::Gone,
                true => Step::Fail("The agent ended without saying how it went"),
            };
        };
        self.gone_at = None;
        let busy = matches!(state, DotState::Working | DotState::Waiting) || seen.mid_turn_error;
        if seen.reported {
            let since = *self.reported_at.get_or_insert(now);
            return if !busy || now - since >= t.turn_end { Step::Reported } else { Step::Wait };
        }
        if state != DotState::Waiting {
            self.worked_ms += passed;
            if limit.is_some_and(|limit| self.worked_ms >= limit) {
                return Step::TimeUp;
            }
        }
        if matches!(state, DotState::Working | DotState::Waiting) {
            self.at_work();
        }
        if state == DotState::Error && !seen.mid_turn_error {
            let since = *self.error_at.get_or_insert(now);
            return if now - since >= t.error { Step::Fail("The agent stopped with an error") } else { Step::Wait };
        }
        self.error_at = None;
        let working = matches!(state, DotState::Working | DotState::Waiting);
        // It answered and then waited for something real: what comes after
        // that is a new silence, with a reminder of its own.
        if !working && (seen.open_wait || seen.background == BackgroundWork::Runs) {
            if let Reminder::Sent { answered: true, .. } = self.reminder {
                self.reminder = Reminder::None;
            }
        }
        if working || seen.subagents || seen.open_wait {
            self.quiet_from = None;
            self.idle_from = None;
            return Step::Wait;
        }
        let since = (*self.quiet_from.get_or_insert(now)).max(seen.active_at.unwrap_or(0));
        let idle = now - *self.idle_from.get_or_insert(now);
        let Some(step) = self.quiet_step(seen, now - since, idle, turn_from, t) else { return Step::Wait };
        self.quiet_from = Some(now);
        self.idle_from = Some(now);
        step
    }

    /// Its Agent has been quiet for `quiet` and without a Turn for `idle`, with
    /// no report. `None`: not for long enough yet.
    fn quiet_step(&mut self, seen: Seen, quiet: i64, idle: i64, turn_from: i64, t: &Timing) -> Option<Step> {
        use BackgroundWork::*;
        if quiet < t.quiet {
            return None;
        }
        if self.cancelled {
            return Some(Step::Cancelled);
        }
        // One that never worked is never typed into, and so never reminded.
        let work = if self.worked { seen.background } else { Unknown };
        match (work, self.reminder) {
            (_, Reminder::Sent { answered: false, .. }) => return Some(Step::Fail(NO_REPORT)),
            // It has nothing to wait for, whatever it answered.
            (Nothing, Reminder::Sent { under: Nothing, .. }) => return Some(Step::Fail(NO_REPORT)),
            (Nothing | Unknown, Reminder::Held) => return Some(Step::Fail(NO_REPORT)),
            (Unknown, Reminder::Sent { under: Unknown, .. }) if !self.marked => {
                self.marked = true;
                return Some(Step::Mark);
            }
            _ => {}
        }
        if (work == Runs || (work == Unknown && self.marked)) && idle < t.long {
            return None;
        }
        // What the user typed since the Turn started may be a message not sent
        // yet, which the reminder would send.
        if self.worked && seen.typed_at.is_none_or(|at| at < turn_from) {
            self.reminder = Reminder::Sent { under: work, answered: false };
            return Some(Step::Remind);
        }
        self.hold_reminder();
        Some(Step::Wait)
    }

    /// The reminder that was due did not reach the Agent.
    fn hold_reminder(&mut self) {
        self.reminder = Reminder::Held;
    }
}

// ── The engine ──

/// What the engine's thread keeps from one look to the next.
#[derive(Default)]
struct Watch {
    follows: HashMap<i64, Follow>,
    /// The Runs followed, by terminal.
    by_pty: HashMap<String, i64>,
    /// Changes of terminals no Run is known to have: an Agent can be at work
    /// before its Run's terminal is written down.
    early: Vec<(std::time::Instant, StateChange)>,
}

/// How long such a change may turn out to be a Run's.
const EARLY: Duration = Duration::from_secs(10);

impl Watch {
    fn changed(&mut self, c: StateChange) -> bool {
        let follow = self.by_pty.get(&c.pty_id).and_then(|id| self.follows.get_mut(id));
        if let Some(follow) = follow {
            follow.changed(c.from, c.to);
            return true;
        }
        self.early.retain(|(at, _)| at.elapsed() < EARLY);
        self.early.push((std::time::Instant::now(), c));
        false
    }

    /// Follow exactly these Runs, a new one from its first change on.
    fn follow(&mut self, runs: &[Run]) {
        self.follows.retain(|id, _| runs.iter().any(|r| r.id == *id));
        self.by_pty = runs.iter().filter_map(|r| Some((r.pty_id.clone()?, r.id))).collect();
        for run in runs {
            if self.follows.contains_key(&run.id) {
                continue;
            }
            let mut follow = Follow::default();
            self.early.retain(|(_, c)| {
                let its = run.pty_id.as_deref() == Some(&*c.pty_id);
                if its {
                    follow.changed(c.from, c.to);
                }
                !its
            });
            self.follows.insert(run.id, follow);
        }
    }
}

/// Start looking after the Repeating tasks. Before any other terminal starts:
/// Runs of a process that ended are settled first (`recover`).
pub fn start(host: &Arc<Repeating>, status: &StatusStore, any_host: AnyHost) {
    let _ = host.any_host.set(any_host.clone());
    let (tx, changes) = crossbeam_channel::unbounded();
    status.on_state_change(tx);
    let me = host.clone();
    let run = move || {
        let mut watch = Watch::default();
        while !me.stops() {
            me.wait(&mut watch, &changes);
            any_host(&mut |host| me.look(host, &mut watch, now_ms()));
        }
    };
    if let Err(e) = std::thread::Builder::new().name("repeating-tasks".into()).spawn(run) {
        log::error!("[repeating] cannot start: {e}");
    }
}

/// Settle the Runs whose Abundio process ended. `alone`: no other process
/// can be running on this data.
pub fn recover(host: &Host<'_>, alone: bool) {
    let runs = host.workspaces.running_repeating_runs().unwrap_or_else(|e| {
        log::warn!("[repeating] the last Runs cannot be read: {e}");
        Vec::new()
    });
    let own = std::process::id();
    settle(host, runs.into_iter().filter(|r| alone || r.process_id == own || !is_abundio(r.process_id)));
}

/// End Runs whose process is gone.
fn settle(host: &Host<'_>, runs: impl Iterator<Item = Run>) {
    for run in runs {
        let (state, reason) = match run.report {
            Some(report) => report.outcome(run.final_text.as_deref()),
            None => (RunState::Interrupted, Some("Abundio stopped during this run".to_string())),
        };
        if let Err(e) = host.workspaces.end_repeating_run(run.id, state, reason.as_deref(), None, now_ms()) {
            log::warn!("[repeating] run {}: {e}", run.id);
        } else if let Ok(Some(task)) = host.workspaces.repeating_task(&run.task_id) {
            changed(host, &task);
        }
    }
}

/// How often other processes' Runs are looked at.
const OTHERS_EVERY: i64 = 30_000;

fn is_abundio(process_id: u32) -> bool {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let pid = Pid::from_u32(process_id);
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    system.process(pid).is_some_and(|p| p.name().to_string_lossy().to_lowercase().contains("abundio"))
}

impl Repeating {
    /// Until the next look: a second, or sooner when a Run's status changes.
    fn wait(&self, watch: &mut Watch, changes: &Receiver<StateChange>) {
        let until = std::time::Instant::now() + Duration::from_millis(self.timing.tick.max(1) as u64);
        let mut soon = false;
        while !soon || !changes.is_empty() {
            let left = until.saturating_duration_since(std::time::Instant::now());
            match changes.recv_timeout(left) {
                Ok(c) => {
                    soon |= watch.changed(c);
                }
                Err(RecvTimeoutError::Timeout) => return,
                Err(RecvTimeoutError::Disconnected) => return std::thread::sleep(left),
            }
        }
    }

    fn look(self: &Arc<Self>, host: &Host<'_>, watch: &mut Watch, now: i64) {
        if let Err(e) = self.follow_runs(host, watch, now) {
            log::warn!("[repeating] following the Runs: {e}");
        }
        self.close_corrected(host, now);
        if let Err(e) = self.start_due(host, now) {
            log::warn!("[repeating] starting what is due: {e}");
        }
        let mut state = self.lock();
        if !state.typed.is_empty() {
            state.typed.retain(|pty, _| host.ptys.is_live(pty));
        }
    }

    // ── What is due ──

    fn start_due(self: &Arc<Self>, host: &Host<'_>, now: i64) -> Result<(), AbundioError> {
        let mut tasks = host.workspaces.repeating_tasks(None)?;
        tasks.retain(|t| t.state == TaskState::Active);
        {
            let mut state = self.lock();
            state.waiting.retain(|id| tasks.iter().any(|t| t.id == *id));
            state.opening.retain(|id, (due, _)| tasks.iter().any(|t| t.id == *id && t.next_at == Some(*due)));
        }
        // Several that wait for one Agent start in the order they became due.
        tasks.sort_by_key(|t| t.next_at.unwrap_or(i64::MAX));
        for task in tasks {
            if self.stops() {
                break;
            }
            if let Err(e) = self.start_if_due(host, &task, now) {
                log::warn!("[repeating] {}: {e}", task.id);
            }
        }
        Ok(())
    }

    fn start_if_due(self: &Arc<Self>, host: &Host<'_>, task: &Task, now: i64) -> Result<(), AbundioError> {
        let store = host.workspaces;
        if store.end_repeating_if_done(&task.id, now)? {
            changed(host, task);
            return Ok(());
        }
        let Some(due) = task.next_at.filter(|due| *due <= now) else {
            self.lock().waiting.remove(&task.id);
            return Ok(());
        };
        let skip = |reason: &str| -> Result<(), AbundioError> {
            self.lock().waiting.remove(&task.id);
            store.skip_repeating_run(&task.id, due, reason, now)?;
            changed(host, task);
            Ok(())
        };
        if store.running_repeating_runs()?.iter().any(|r| r.task_id == task.id) {
            return skip(BUSY);
        }
        let schedule = &task.input.schedule;
        let opens = schedule.may_start_late(due, now);
        if let Err(e) = place(host, task) {
            // Abundio may have started long after the opening, and its
            // Workspaces open a moment later.
            let since = if opens { self.lock().opening.entry(task.id.clone()).or_insert((due, now)).1 } else { due };
            return if e == CLOSED && now - since < self.timing.closed { Ok(()) } else { skip(&e) };
        }
        if now - due > self.timing.late && !opens && !self.lock().waiting.contains(&task.id) {
            return skip(LATE);
        }
        if schedule.allowed_from(now) != Some(now) {
            // It waited for its Agent, or was a moment late, until they ended.
            self.lock().waiting.remove(&task.id);
            store.defer_repeating_run(&task.id, due, now)?;
            changed(host, task);
            return Ok(());
        }
        let target = match can_run(host, &task.input) {
            Ok(target) => target,
            Err(e) => {
                if store.repeating_paused_itself(&task.id, &e)? {
                    changed(host, task);
                }
                return Ok(());
            }
        };
        if let Some(pane) = &target {
            if self.busy(host, pane).is_some() || self.typed_lately(pane, now) {
                if self.lock().waiting.insert(task.id.clone()) {
                    changed(host, task);
                }
                return Ok(());
            }
        }
        self.claim(host, task, Some(due), target, now)?;
        Ok(())
    }

    /// Why an existing Agent cannot be replaced now.
    fn busy(&self, host: &Host<'_>, pane: &Pane) -> Option<&'static str> {
        let taken = host.workspaces.running_repeating_runs().unwrap_or_default();
        if taken.iter().any(|r| r.pane_id.as_deref() == Some(pane.id())) {
            return Some("another run is going on in that agent's pane");
        }
        if host.bring_back.is_some_and(|b| b.brings_back(pane.id())) {
            return Some("that agent is just being brought back");
        }
        let view = host.ptys.pty_of_pane(pane.id()).and_then(|pty| host.status.view(&pty))?;
        let works = matches!(view.state, DotState::Working | DotState::Waiting) || !view.active_subagents.is_empty();
        (works || view.pre_error_state.is_some() || view.shell_command_running).then_some("that agent is busy")
    }

    fn typed_lately(&self, pane: &Pane, now: i64) -> bool {
        pane.pty_id().and_then(|pty| self.typed_at(pty)).is_some_and(|at| now - at < self.timing.typing)
    }

    /// Take the Run and start it on a thread of its own: a container may take
    /// a while. `false`: it is another's, or one goes on.
    fn claim(
        self: &Arc<Self>,
        host: &Host<'_>,
        task: &Task,
        due: Option<i64>,
        target: Option<Pane>,
        now: i64,
    ) -> Result<bool, AbundioError> {
        let pane_id = target.as_ref().map_or_else(|| uuid::Uuid::new_v4().to_string(), |p| p.id().to_string());
        let claimed = host.workspaces.claim_repeating_run(task, due, &pane_id, std::process::id(), now)?;
        let Some(run) = claimed else { return Ok(false) };
        self.lock().waiting.remove(&task.id);
        log::info!("[repeating] {} starts run {}", task.id, run.id);
        changed(host, task);
        let Some(any_host) = self.any_host.get().cloned() else { return Ok(true) };
        let (me, task) = (self.clone(), task.clone());
        std::thread::spawn(move || any_host(&mut |host| me.start_run(host, &task, &run, target.as_ref())));
        Ok(true)
    }

    fn start_run(&self, host: &Host<'_>, task: &Task, run: &Run, target: Option<&Pane>) {
        let store = host.workspaces;
        let pane = run.pane_id.as_deref().unwrap_or_default();
        let done = match launch(host, task, pane, target) {
            Ok(pty) => match store.repeating_run_started(run.id, &pty) {
                // The user stopped it meanwhile. The Agent of a deleted
                // task goes on as an ordinary one.
                Ok(()) => match store.repeating_run(run.id) {
                    Ok(Some(now)) if now.state == RunState::Stopped => {
                        end_agent(host, task, pane, &pty);
                        Ok(())
                    }
                    other => other.map(|_| ()),
                },
                Err(e) => Err(e),
            },
            // It is settled at the next start.
            Err(_) if self.stops() => Ok(()),
            Err(e) => {
                log::warn!("[repeating] run {} did not start: {} ({})", run.id, e.message, e.code);
                match e.code {
                    // None of these is the Agent's doing.
                    "container" | "folder_missing" | "window_gone" => {
                        store.unclaim_repeating_run(run.id, &sentence(&e.message), now_ms())
                    }
                    "not_found" => {
                        store.end_repeating_run(run.id, RunState::Stopped, Some("Its pane was closed"), None, now_ms()).map(|_| ())
                    }
                    _ => {
                        self.finish(host, task, run, RunState::Failed, Some(&format!("It could not start: {}", e.message)));
                        Ok(())
                    }
                }
            }
        };
        if let Err(e) = done {
            log::warn!("[repeating] run {}: {e}", run.id);
        }
        changed(host, task);
    }

    // ── What goes on ──

    fn follow_runs(&self, host: &Host<'_>, watch: &mut Watch, now: i64) -> Result<(), AbundioError> {
        let own = std::process::id();
        let mut runs = host.workspaces.running_repeating_runs()?;
        // Another Abundio on this data may have ended without settling its own.
        if runs.iter().any(|r| r.process_id != own) && now - self.lock().others_at >= OTHERS_EVERY {
            self.lock().others_at = now;
            settle(host, runs.iter().filter(|r| r.process_id != own && !is_abundio(r.process_id)).cloned());
        }
        runs.retain(|r| r.process_id == own && r.pty_id.is_some());
        watch.follow(&runs);
        self.unmark_ended(host, &runs);
        for run in runs {
            let Some(task) = host.workspaces.repeating_task(&run.task_id)? else { continue };
            let follow = watch.follows.entry(run.id).or_default();
            self.follow(host, &task, &run, follow, now);
        }
        Ok(())
    }

    fn follow(&self, host: &Host<'_>, task: &Task, run: &Run, follow: &mut Follow, now: i64) {
        let pty = run.pty_id.as_deref().unwrap_or_default();
        let pane = run.pane_id.as_deref().unwrap_or_default();
        let view = host.status.view(pty).filter(|_| host.ptys.is_live(pty));
        let seen = Seen {
            state: view.as_ref().map(|v| v.state),
            agent: view.as_ref().is_some_and(|v| v.mode == Mode::Agent),
            mid_turn_error: view.as_ref().is_some_and(|v| v.state == DotState::Error && v.pre_error_state.is_some()),
            subagents: view.as_ref().is_some_and(|v| !v.active_subagents.is_empty()),
            open_wait: host.waits.is_waiting(pty),
            background: host.status.background_work(pty),
            active_at: view.as_ref().and_then(|v| v.last_activity_at).max(self.typed_at(pty)),
            typed_at: self.typed_at(pty),
            reported: run.report.is_some(),
        };
        let waits = seen.state == Some(DotState::Waiting);
        self.ask(host, task, pane, follow, waits);
        if std::mem::replace(&mut follow.waits, waits) != waits {
            changed(host, task);
        }
        let limit = task.input.time_limit_minutes.map(|m| i64::from(m) * self.timing.minute);
        let step = follow.step(seen, limit, now, &self.timing);
        // Its terminal ended with this backend: that is no one's failure, and
        // the next start says so.
        if step == Step::Wait || self.stops() {
            return;
        }
        match step {
            Step::Wait => {}
            Step::Mark => self.mark(host, task, run),
            Step::Remind => {
                let profile = profile_of(host, task);
                let effects = OwnEffects(HostEffects { host, profile_id: &profile });
                let live = crate::control_host::HostLive { host };
                // The Turn it starts would clear the Agent's own flag, too.
                let kept = host.control.keep_flag(pane);
                if let Some(now) = &kept {
                    crate::control_signals::changed(host, &profile, now);
                }
                if let Err(e) = crate::control_local::send_prompt(&live, &effects, pane, pty, &reminder(is_back_to_back(task))) {
                    log::warn!("[repeating] run {}: no reminder: {}", run.id, e.message);
                    let flag = kept.and_then(|now| now.flag);
                    if let Some(now) = flag.and_then(|f| host.control.release_flag(pane, &f.id)) {
                        crate::control_signals::changed(host, &profile, &now);
                    }
                    follow.hold_reminder();
                }
            }
            Step::Reported => {
                let (state, reason) = run.report.map_or((RunState::Good, None), |r| r.outcome(run.final_text.as_deref()));
                self.finish(host, task, run, state, reason.as_deref());
            }
            Step::Fail(why) => self.finish(host, task, run, RunState::Failed, Some(why)),
            Step::Cancelled => self.finish(host, task, run, RunState::Stopped, Some("You interrupted the agent")),
            Step::TimeUp => {
                let limit = task.input.time_limit_minutes.unwrap_or_default();
                let why = format!("It took longer than its time limit ({limit} min)");
                self.finish(host, task, run, RunState::Failed, Some(&why));
                let _ = host.ptys.kill(pty);
            }
            Step::Gone => {
                let (state, why) = gone(host, task, pane);
                self.finish(host, task, run, state, Some(why));
            }
        }
    }

    /// The Run goes on and Abundio cannot tell why: ask the user to look, once
    /// per Run. A flag that is there already does that too.
    fn mark(&self, host: &Host<'_>, task: &Task, run: &Run) {
        match host.workspaces.repeating_run_still_going(run.id) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => log::warn!("[repeating] run {}: {e}", run.id),
        }
        let flag = new_flag(task, "Still going, but it has not said why it waits".into());
        let flag_id = flag.id.clone();
        if let Some(pane) = flagged_pane(host, task, run) {
            if let Some(now) = host.control.set_flag_if_none(pane, &task.input.workspace_id, flag) {
                let profile_id = profile_of(host, task);
                crate::control_signals::changed(host, &profile_id, &now);
                self.lock().marks.insert(run.id, Mark { pane_id: pane.to_string(), flag_id, profile_id });
            }
        }
        changed(host, task);
    }

    /// Take the marks away of Runs that no longer go on, however they ended. A
    /// failed one has put its own flag there.
    fn unmark_ended(&self, host: &Host<'_>, going_on: &[Run]) {
        let ended: Vec<Mark> = {
            let mut state = self.lock();
            let ids: Vec<i64> = state.marks.keys().copied().filter(|id| going_on.iter().all(|r| r.id != *id)).collect();
            ids.iter().filter_map(|id| state.marks.remove(id)).collect()
        };
        for mark in ended {
            if let Some(now) = host.control.clear_flag(&mark.pane_id, Some(&mark.flag_id)) {
                crate::control_signals::changed(host, &mark.profile_id, &now);
            }
        }
    }

    /// With no app connected nobody shows that the Agent asks something, so it
    /// is kept for the next one.
    fn ask(&self, host: &Host<'_>, task: &Task, pane: &str, follow: &mut Follow, waits: bool) {
        if waits == follow.asked || (waits && !connected(host, &profile_of(host, task)).is_empty()) {
            return;
        }
        follow.asked = waits;
        if let Err(e) = host.workspaces.set_repeating_question(&task.id, waits.then_some(pane)) {
            log::warn!("[repeating] {}: {e}", task.id);
        }
    }

    /// The Run ends: its text kept, its Tab closed after one that went well (good
    /// or nothing to do), and the user's attention asked for after a failed one.
    fn finish(&self, host: &Host<'_>, task: &Task, run: &Run, state: RunState, reason: Option<&str>) {
        let text = run.pty_id.as_deref().and_then(|pty| screen_text(host, pty));
        let ended = match host.workspaces.end_repeating_run(run.id, state, reason, text.as_deref(), now_ms()) {
            Ok(Some(ended)) => ended,
            Ok(None) => return,
            Err(e) => {
                log::warn!("[repeating] run {}: {e}", run.id);
                return;
            }
        };
        log::info!("[repeating] run {} ended: {state:?}", run.id);
        match state {
            RunState::Good | RunState::NothingToDo => self.leave(host, task, &ended),
            RunState::Failed => raise_flag(host, task, &ended),
            _ => {}
        }
        changed(host, task);
    }

    /// A Run that went well needs nobody: the Tab it opened goes, unless the user typed
    /// in it; an Agent that stays shows nothing new.
    fn leave(&self, host: &Host<'_>, task: &Task, run: &Run) {
        let (Some(pane_id), Some(pty)) = (run.pane_id.as_deref(), run.pty_id.as_deref()) else { return };
        let profile = profile_of(host, task);
        if host.ptys.pty_of_pane(pane_id).as_deref() != Some(pty) {
            return;
        }
        let Some(pane) = find_pane(host, &task.input.workspace_id, pane_id) else { return };
        if !run.opened_tab || self.typed_at(pty).is_some() {
            HostEffects { host, profile_id: &profile }.input(pane_id, "");
        } else if let Err(e) = close_pane(host, &task.input.workspace_id, &profile, &pane) {
            log::warn!("[repeating] run {}: its pane stays: {}", run.id, e.message);
        }
    }

    fn close_corrected(&self, host: &Host<'_>, now: i64) {
        let all = std::mem::take(&mut self.lock().corrected);
        for (run, since) in all {
            let works = run.pty_id.as_deref().and_then(|pty| host.status.view(pty)).is_some_and(|v| {
                matches!(v.state, DotState::Working | DotState::Waiting)
            });
            if works && now - since < self.timing.turn_end {
                self.lock().corrected.push((run, since));
            } else if let Ok(Some(task)) = host.workspaces.repeating_task(&run.task_id) {
                self.leave(host, &task, &run);
            }
        }
    }

    // ── The Run report ──

    /// `abundio task done`, `task wait` and `task failed`: about the Run of the caller's
    /// own terminal, and nothing else.
    pub fn report(&self, host: &Host<'_>, caller: &Caller, report: Report, text: &str) -> Result<Value, CtlError> {
        let none = || err("no_run", "your pane has no run of a repeating task, so there is nothing to report");
        let store = host.workspaces;
        let run = store.repeating_run_of(&caller.pty_id, &caller.pane_id)?.ok_or_else(none)?;
        let task = store.repeating_task(&run.task_id)?.ok_or_else(none)?;
        let reply = |run: &str| Ok(json!({ "task": task.input.name, "run": run }));
        let wait = matches!(report, Report::Wait { .. });
        if wait && matches!(run.state, RunState::Running | RunState::Failed) && !is_back_to_back(&task) {
            return Err(err(
                "not_back_to_back",
                "only a back-to-back task can wait; this one has its own times for the next run. If there was nothing \
                 to do, report that with: abundio task done \"<short summary>\"",
            ));
        }
        let said = match report {
            Report::Failed => "failed",
            Report::Wait { .. } => "nothingToDo",
            Report::Done | Report::Last => "good",
        };
        match run.state {
            RunState::Running if store.repeating_run_reported(run.id, report, text)? => {
                changed(host, &task);
                reply(said)
            }
            RunState::Failed if report != Report::Failed => {
                if let Some(run) = store.correct_repeating_run(run.id, report, text, now_ms())? {
                    if let Some(now) = run.pane_id.as_deref().and_then(|p| host.control.clear_flag(p, None)) {
                        crate::control_signals::changed(host, &profile_of(host, &task), &now);
                    }
                    self.lock().corrected.push((run, now_ms()));
                    changed(host, &task);
                }
                reply(said)
            }
            // Said again.
            RunState::Good if matches!(report, Report::Done | Report::Last) => reply(said),
            RunState::NothingToDo if wait => reply(said),
            RunState::Failed => reply(said),
            _ => Err(err("run_ended", "that run has ended already; there is nothing left to report")),
        }
    }
}

// ── What a Run needs, and what it leaves ──

fn profile_of(host: &Host<'_>, task: &Task) -> String {
    host.workspaces.profile_of(&task.input.workspace_id).ok().flatten().unwrap_or_default()
}

fn changed(host: &Host<'_>, task: &Task) {
    tell(host, &profile_of(host, task), CHANGED_EVENT, &json!({}));
}

/// Whether the task's Workspace is open here. On a Host that is what its
/// Profile remembers, app or not; the desktop app needs a Window that has it.
fn is_open(host: &Host<'_>, task: &Task) -> bool {
    let id = &task.input.workspace_id;
    if host.clients.ptys_outlive_clients() {
        return host.workspaces.restore_opened(&profile_of(host, task)).is_ok_and(|open| open.contains(id));
    }
    host.holders.holders_of(id).iter().any(|h| host.clients.holder_alive(h))
}

/// Why no Run can start in the task's Workspace now, which is no failure.
fn place(host: &Host<'_>, task: &Task) -> Result<(), String> {
    let id = &task.input.workspace_id;
    if !is_open(host, task) {
        return Err(CLOSED.into());
    }
    if host.removals.is_removing(id) {
        return Err("Its worktree is being removed".into());
    }
    let root = host.workspaces.root_folder(id).ok().flatten();
    if !root.is_some_and(|r| std::path::Path::new(&r).is_dir()) {
        return Err(NO_FOLDER.into());
    }
    Ok(())
}

/// Whether a Run of `input` can start at all, and the pane it would take
/// over. An `Err` stays one until the user changes something.
fn can_run(host: &Host<'_>, input: &TaskInput) -> Result<Option<Pane>, String> {
    spawn::check_shell(host).map_err(|e| sentence(&e.message))?;
    spawn::agent_argv(host, &input.agent_id, Some("x"), &[]).map_err(|e| match e.code {
        "not_found" => format!("Its agent ({}) is switched off or gone", input.agent_id),
        _ => format!("Its agent ({}) cannot be started with a task", input.agent_id),
    })?;
    let Some(pane) = &input.target_pane_id else { return Ok(None) };
    find_pane(host, &input.workspace_id, pane).map(Some).ok_or_else(|| "The pane of its agent was closed".into())
}

/// Start the Agent; the terminal it runs in.
fn launch(host: &Host<'_>, task: &Task, pane_id: &str, target: Option<&Pane>) -> Result<String, CtlError> {
    let input = &task.input;
    let prompt = run_prompt(&input.prompt, is_back_to_back(task));
    let (def, argv) = spawn::agent_argv(host, &input.agent_id, Some(&prompt), &[])?;
    spawn::ensure_hooks(host, &def.id);
    let profile = profile_of(host, task);
    let owner = spawn::owner_label(host, &profile, "abundio-server")?;
    let starter = Starter {
        host,
        profile_id: &profile,
        owner: &owner,
        size: spawn::DEFAULT_SIZE,
        cancel: &crossbeam_channel::never(),
    };
    match target {
        Some(pane) => starter.agent_in_pane(&input.workspace_id, pane, &def, argv),
        None => starter.agent_in_new_tab(&input.workspace_id, pane_id, &input.name, &def, argv),
    }
}

/// Only such a task's Runs may ask to wait: the others have times the user chose.
fn is_back_to_back(task: &Task) -> bool {
    matches!(task.input.schedule, Schedule::BackToBack { .. })
}

/// How long to wait, as told to the Agent. Advice only: 1 second is accepted.
const WAIT_ADVICE: &str = "if the task says how long to wait, use that; otherwise 300 seconds or more, by how soon \
     there may be new work";

/// Said below every Run's task: only this ends a Run well (ADR-0104).
fn run_prompt(prompt: &str, back_to_back: bool) -> String {
    let wait = if back_to_back {
        format!(
            "\n- abundio task wait <seconds> \"<reason>\" (there was nothing to do now, but there may be later: the \
             next run starts after that time; {WAIT_ADVICE})"
        )
    } else {
        String::new()
    };
    format!(
        "{prompt}\n\n---\n\
         Abundio started this as one run of a repeating task; nobody may be watching. When you have finished, \
         report it by running exactly one of these commands in your shell, as the last thing you do:\n\
         - abundio task done \"<short summary>\" (this run is done)\n\
         - abundio task done --last \"<short summary>\" (done, and nothing is left for later runs: the repeating task ends)\
         {wait}\n\
         - abundio task failed \"<reason>\" (you could not do it)"
    )
}

fn reminder(back_to_back: bool) -> String {
    let wait = if back_to_back {
        format!("abundio task wait <seconds> \"<reason>\" (nothing to do now, but there may be later; {WAIT_ADVICE}), ")
    } else {
        String::new()
    };
    format!(
        "You have not reported this run of the repeating task yet. If you have finished, run one of: \
         abundio task done \"<short summary>\", abundio task done --last \"<short summary>\" (nothing is left for later \
         runs), {wait}or abundio task failed \"<reason>\". If you have not, go on. If you are still waiting for \
         something, say so in one short line and go on; report at the end."
    )
}

fn screen_text(host: &Host<'_>, pty: &str) -> Option<String> {
    let lines = host.ptys.read_screen(pty, false, Some(SCREEN_LINES)).ok()?;
    let text = lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n");
    (!text.trim().is_empty()).then_some(text)
}

/// Why a Run's terminal is gone.
fn gone(host: &Host<'_>, task: &Task, pane_id: &str) -> (RunState, &'static str) {
    let profile = profile_of(host, task);
    if !host.clients.ptys_outlive_clients() && connected(host, &profile).is_empty() {
        return (RunState::Interrupted, "The window was closed during this run");
    }
    if !is_open(host, task) {
        return (RunState::Stopped, CLOSED);
    }
    if find_pane(host, &task.input.workspace_id, pane_id).is_none() {
        return (RunState::Stopped, "Its pane was closed");
    }
    if host.ptys.pty_of_pane(pane_id).is_some() {
        return (RunState::Stopped, "Its pane was restarted");
    }
    (RunState::Failed, "Its terminal ended before the agent said how it went")
}

/// End what a stopped Run left running, its pane staying as it is.
fn end_agent(host: &Host<'_>, task: &Task, pane_id: &str, pty: &str) {
    let ours = find_pane(host, &task.input.workspace_id, pane_id).is_some_and(|p| p.pty_id() == Some(pty));
    if ours {
        let _ = host.ptys.kill(pty);
    }
}

/// A failed Run counts as one that needs the user until they look at it. It
/// needs no Agent running, so it is the kind the server raises itself.
fn raise_flag(host: &Host<'_>, task: &Task, run: &Run) {
    let Some(pane) = flagged_pane(host, task, run) else { return };
    let message = format!("A run failed. {}", run.reason.as_deref().unwrap_or_default()).trim_end().to_string();
    if let Some(now) = host.control.set_flag(pane, &task.input.workspace_id, new_flag(task, message)) {
        crate::control_signals::changed(host, &profile_of(host, task), &now);
    }
}

/// The Run's pane, if it is still there to flag.
fn flagged_pane<'r>(host: &Host<'_>, task: &Task, run: &'r Run) -> Option<&'r str> {
    run.pane_id.as_deref().filter(|p| find_pane(host, &task.input.workspace_id, p).is_some())
}

/// A flag about a Run. As a restart's (`restart`) it stays when the Agent works
/// again, and pops no notification: the task's notice does.
fn new_flag(task: &Task, message: String) -> Flag {
    Flag { id: uuid::Uuid::new_v4().to_string(), message, at: now_ms(), by: task.input.name.clone(), restart: true }
}

/// `text` as a sentence of its own.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

// ── The commands ──

/// A task as the overview shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    #[serde(flatten)]
    pub task: Task,
    /// The Agent of its Run going on asks the user something.
    pub waiting: bool,
    /// It is due, and the existing Agent it uses is not free yet.
    pub held: bool,
    /// Its newest line: the Run going on, or how the last one ended.
    pub last_run: Option<Run>,
}

pub fn list(host: &Host<'_>, profile_id: &str) -> Result<Vec<Listed>, AbundioError> {
    host.workspaces.repeating_tasks(Some(profile_id))?.into_iter().map(|task| listed(host, task)).collect()
}

pub fn listed(host: &Host<'_>, task: Task) -> Result<Listed, AbundioError> {
    let last_run = host.workspaces.repeating_last_run(&task.id)?;
    let going_on = last_run.as_ref().filter(|r| r.state == RunState::Running);
    let view = going_on.and_then(|r| r.pty_id.as_deref()).and_then(|pty| host.status.view(pty));
    let waiting = view.is_some_and(|v| v.state == DotState::Waiting);
    let held = host.repeating.lock().waiting.contains(&task.id);
    Ok(Listed { task, waiting, held, last_run })
}

/// `id`, if it is a task of that Workspace.
fn task_in(host: &Host<'_>, workspace_id: &str, id: &str) -> Result<Task, AbundioError> {
    host.workspaces
        .repeating_task(id)?
        .filter(|t| t.input.workspace_id == workspace_id)
        .ok_or_else(|| AbundioError::NotFound("that Repeating task is gone".into()))
}

pub fn runs(host: &Host<'_>, workspace_id: &str, task_id: &str) -> Result<Vec<Run>, AbundioError> {
    host.workspaces.repeating_runs(&task_in(host, workspace_id, task_id)?.id)
}

/// `input` as it would be saved in that Workspace, or why it cannot be.
pub fn checked(host: &Host<'_>, workspace_id: &str, mut input: TaskInput) -> Result<TaskInput, AbundioError> {
    input.workspace_id = workspace_id.to_string();
    input.name = input.name.trim().to_string();
    let no = |e: String| AbundioError::InvalidOperation(e);
    input.check(now_ms()).map_err(|e| no(sentence(&e)))?;
    if host.workspaces.kind_of(workspace_id)?.as_deref() != Some("work") {
        return Err(no("A repeating task needs a Workspace".into()));
    }
    can_run(host, &input).map_err(no)?;
    Ok(input)
}

/// `by`, here and below: the Agent that does it, by its handle; `None` for
/// the user.
pub fn create(host: &Host<'_>, workspace_id: &str, input: TaskInput, by: Option<&str>) -> Result<Task, AbundioError> {
    let task = host.workspaces.create_repeating_task(&checked(host, workspace_id, input)?, by, now_ms())?;
    changed(host, &task);
    Ok(task)
}

pub fn update(
    host: &Host<'_>,
    workspace_id: &str,
    id: &str,
    input: TaskInput,
    by: Option<&str>,
) -> Result<(), AbundioError> {
    let task = task_in(host, workspace_id, id)?;
    host.workspaces.update_repeating_task(id, &checked(host, workspace_id, input)?, by, now_ms())?;
    changed(host, &task);
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Pause,
    Resume,
    RunNow,
    /// End the Run going on.
    Stop,
    Delete,
}

pub fn act(
    host: &Host<'_>,
    workspace_id: &str,
    id: &str,
    action: Action,
    by: Option<&str>,
) -> Result<(), AbundioError> {
    let task = task_in(host, workspace_id, id)?;
    let store = host.workspaces;
    match action {
        Action::Pause => store.pause_repeating_task(id, by)?,
        Action::Resume => {
            can_run(host, &task.input).map_err(AbundioError::InvalidOperation)?;
            store.resume_repeating_task(id, now_ms())?;
        }
        Action::RunNow => run_now(host, &task)?,
        Action::Stop => stop(host, &task, by)?,
        Action::Delete => store.delete_repeating_task(id)?,
    }
    changed(host, &task);
    Ok(())
}

fn run_now(host: &Host<'_>, task: &Task) -> Result<(), AbundioError> {
    let no = |e: String| AbundioError::InvalidOperation(e);
    if task.state == TaskState::Ended {
        return Err(no("This task has ended. Resume it first".into()));
    }
    place(host, task).map_err(no)?;
    let target = can_run(host, &task.input).map_err(no)?;
    if let Some(why) = target.as_ref().and_then(|p| host.repeating.busy(host, p)) {
        return Err(no(sentence(why)));
    }
    if !host.repeating.claim(host, task, None, target, now_ms())? {
        return Err(no("A run of this task is going on".into()));
    }
    Ok(())
}

fn stop(host: &Host<'_>, task: &Task, by: Option<&str>) -> Result<(), AbundioError> {
    let running = host.workspaces.running_repeating_runs()?.into_iter().find(|r| r.task_id == task.id);
    let Some(run) = running else {
        return Err(AbundioError::InvalidOperation("No run of this task is going on".into()));
    };
    if run.process_id != std::process::id() {
        return Err(AbundioError::InvalidOperation("Another Abundio on this computer started that run".into()));
    }
    let who = by.unwrap_or("You");
    host.repeating.finish(host, task, &run, RunState::Stopped, Some(&format!("{who} stopped it")));
    if let (Some(pane), Some(pty)) = (&run.pane_id, &run.pty_id) {
        end_agent(host, task, pane, pty);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_api::tests::{host_of, world, World};
    use crate::repeating_schedule::WorkingHours;
    use crate::repeating_store::tests::{input, PROFILE};
    use DotState::*;

    const T: Timing = Timing {
        tick: 1000,
        late: 60_000,
        closed: 60_000,
        typing: 60_000,
        quiet: 120_000,
        long: 1_800_000,
        turn_end: 30_000,
        gone: 3000,
        error: 5000,
        minute: 60_000,
    };

    fn seen(state: DotState) -> Seen {
        Seen {
            state: Some(state),
            agent: true,
            mid_turn_error: false,
            subagents: false,
            open_wait: false,
            background: BackgroundWork::Nothing,
            active_at: None,
            typed_at: None,
            reported: false,
        }
    }

    fn ready(background: BackgroundWork) -> Seen {
        Seen { background, ..seen(Ready) }
    }

    /// Look every second from `from` to `to`; the first step that is not
    /// Wait, and when.
    fn until(f: &mut Follow, s: Seen, from: i64, to: i64) -> Option<(Step, i64)> {
        (from..=to).map(|sec| (f.step(s, None, sec * 1000, &T), sec)).find(|(step, _)| *step != Step::Wait)
    }

    #[test]
    fn a_quiet_agent_is_reminded_once_and_then_fails() {
        let mut f = Follow::default();
        assert_eq!(until(&mut f, seen(Working), 0, 600), None);
        assert_eq!(until(&mut f, seen(Ready), 601, 900), Some((Step::Remind, 721)));
        // The reminder makes it work again, and the quiet time starts anew.
        assert_eq!(until(&mut f, seen(Working), 722, 730), None);
        assert_eq!(until(&mut f, seen(Ready), 731, 900), Some((Step::Fail(NO_REPORT), 851)));
    }

    #[test]
    fn an_open_wait_is_never_quiet() {
        for background in [BackgroundWork::Runs, BackgroundWork::Nothing, BackgroundWork::Unknown] {
            let mut f = Follow { worked: true, ..Default::default() };
            let waits = Seen { open_wait: true, ..ready(background) };
            assert_eq!(until(&mut f, waits, 0, 20_000), None);
            f.cancelled = true;
            assert_eq!(until(&mut f, waits, 20_001, 21_000), None);
            assert_eq!(until(&mut f, ready(background), 21_001, 30_000), Some((Step::Cancelled, 21_121)));
        }
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, Seen { open_wait: true, ..seen(Ready) }, 0, 9000), None);
        assert_eq!(until(&mut f, seen(Ready), 9001, 9999), Some((Step::Remind, 9121)), "the clock starts anew");
    }

    #[test]
    fn running_work_is_reminded_every_half_hour_until_a_reminder_gets_no_answer() {
        let runs = ready(BackgroundWork::Runs);
        let mut f = Follow { worked: true, ..Default::default() };
        let mut from = 0;
        for _ in 0..5 {
            assert_eq!(until(&mut f, runs, from, from + 9000), Some((Step::Remind, from + 1800)));
            assert_eq!(until(&mut f, seen(Working), from + 1801, from + 1810), None);
            from += 1811;
        }
        assert_eq!(until(&mut f, runs, from, from + 9000), Some((Step::Remind, from + 1800)));
        assert_eq!(until(&mut f, runs, from + 1801, from + 9000), Some((Step::Fail(NO_REPORT), from + 1920)));
        // A Turn too short for any look to see is an answer as well.
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, runs, 0, 9000), Some((Step::Remind, 1800)));
        f.changed(Idle, Working);
        f.changed(Working, Ready);
        assert_eq!(until(&mut f, runs, 1801, 9000), Some((Step::Remind, 3601)));
    }

    #[test]
    fn looking_at_the_pane_does_not_put_the_next_reminder_off() {
        let mut f = Follow { worked: true, ..Default::default() };
        let runs = |active: i64| Seen { active_at: Some(active * 1000), ..ready(BackgroundWork::Runs) };
        assert_eq!(until(&mut f, runs(0), 0, 1000), None);
        // The user focuses it, and it draws itself again.
        f.changed(Ready, Idle);
        assert_eq!(until(&mut f, Seen { state: Some(Idle), ..runs(1000) }, 1001, 9000), Some((Step::Remind, 1800)));
        // Never into output that still comes.
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, runs(0), 0, 1000), None);
        assert_eq!(until(&mut f, runs(1790), 1001, 9000), Some((Step::Remind, 1910)));
    }

    #[test]
    fn work_after_an_answer_makes_the_next_silence_a_new_one() {
        for waited in [ready(BackgroundWork::Runs), Seen { open_wait: true, ..seen(Ready) }] {
            for after in [BackgroundWork::Nothing, BackgroundWork::Unknown] {
                let mut f = Follow { worked: true, ..Default::default() };
                assert_eq!(until(&mut f, ready(after), 0, 900), Some((Step::Remind, 120)));
                assert_eq!(until(&mut f, seen(Working), 121, 130), None);
                assert_eq!(until(&mut f, waited, 131, 700), None);
                assert_eq!(until(&mut f, seen(Working), 701, 710), None);
                assert_eq!(until(&mut f, ready(after), 711, 9000), Some((Step::Remind, 831)));
            }
        }
    }

    #[test]
    fn once_nothing_runs_any_more_the_short_rule_starts_with_a_reminder_of_its_own() {
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, ready(BackgroundWork::Runs), 0, 9000), Some((Step::Remind, 1800)));
        assert_eq!(until(&mut f, seen(Working), 1801, 1810), None);
        assert_eq!(until(&mut f, seen(Ready), 1811, 9000), Some((Step::Remind, 1931)));
        assert_eq!(until(&mut f, seen(Working), 1932, 1940), None);
        assert_eq!(until(&mut f, seen(Ready), 1941, 9000), Some((Step::Fail(NO_REPORT), 2061)));
    }

    #[test]
    fn an_agent_that_does_not_say_what_runs_is_trusted_once_it_answers() {
        let unknown = ready(BackgroundWork::Unknown);
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, unknown, 0, 900), Some((Step::Remind, 120)));
        let mut from = 121;
        assert_eq!(until(&mut f, seen(Working), from, from + 9), None);
        assert_eq!(until(&mut f, unknown, from + 10, 9000), Some((Step::Mark, from + 130)));
        from += 131;
        // The mark comes once; a reminder every half hour.
        for _ in 0..3 {
            let (step, at) = until(&mut f, unknown, from, from + 9000).unwrap();
            assert_eq!(step, Step::Remind);
            assert!((1799..=1800).contains(&(at - from)), "{at} after {from}");
            assert_eq!(until(&mut f, seen(Working), at + 1, at + 10), None);
            from = at + 11;
        }
        let (_, at) = until(&mut f, unknown, from, from + 9000).unwrap();
        assert_eq!(until(&mut f, unknown, at + 1, at + 900), Some((Step::Fail(NO_REPORT), at + 120)));
        // No answer at all.
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, unknown, 0, 900), Some((Step::Remind, 120)));
        assert_eq!(until(&mut f, unknown, 121, 900), Some((Step::Fail(NO_REPORT), 240)));
    }

    #[test]
    fn unsent_typing_holds_a_reminder_back_and_fails_no_run_whose_work_runs() {
        let typed = |background| Seen { typed_at: Some(15_000), ..ready(background) };
        let turn = || {
            let mut f = Follow::default();
            f.changed(Idle, Working);
            assert_eq!(until(&mut f, seen(Working), 0, 10), None);
            f.changed(Working, Ready);
            f
        };
        let mut f = turn();
        assert_eq!(until(&mut f, typed(BackgroundWork::Runs), 11, 20_000), None);
        // Nor does one that could not be typed.
        let mut f = turn();
        assert_eq!(until(&mut f, ready(BackgroundWork::Runs), 11, 9000), Some((Step::Remind, 1811)));
        f.hold_reminder();
        assert_eq!(until(&mut f, ready(BackgroundWork::Runs), 1812, 9000), Some((Step::Remind, 3611)));
        for background in [BackgroundWork::Nothing, BackgroundWork::Unknown] {
            assert_eq!(until(&mut turn(), typed(background), 11, 900), Some((Step::Fail(NO_REPORT), 251)));
        }
        // Sent after all: the reminder is still to come.
        let mut f = turn();
        assert_eq!(until(&mut f, typed(BackgroundWork::Nothing), 11, 140), None);
        f.changed(Ready, Working);
        assert_eq!(until(&mut f, seen(Working), 141, 150), None);
        assert_eq!(until(&mut f, typed(BackgroundWork::Nothing), 151, 900), Some((Step::Remind, 271)));
    }

    #[test]
    fn the_time_limit_and_sleep_count_the_same_while_it_waits() {
        let waits = Seen { open_wait: true, ..seen(Ready) };
        for s in [waits, ready(BackgroundWork::Runs), ready(BackgroundWork::Unknown)] {
            let mut f = Follow { worked: true, ..Default::default() };
            let first = (0..=60).map(|sec| f.step(s, Some(60_000), sec * 1000, &T)).find(|s| *s != Step::Wait);
            assert_eq!(first, Some(Step::TimeUp));
        }
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, ready(BackgroundWork::Runs), 0, 1700), None);
        assert_eq!(until(&mut f, ready(BackgroundWork::Runs), 28_800, 40_000), Some((Step::Remind, 30_600)));
        // Asleep right after a reminder: its two minutes start at waking.
        assert_eq!(until(&mut f, ready(BackgroundWork::Runs), 60_000, 70_000), Some((Step::Fail(NO_REPORT), 60_120)));
    }

    #[test]
    fn subagents_output_and_a_question_are_not_quiet() {
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, Seen { subagents: true, ..seen(Ready) }, 0, 600), None);
        assert_eq!(until(&mut f, seen(Waiting), 601, 9000), None);
        let printed = Seen { active_at: Some(9_100_000), ..seen(Ready) };
        assert_eq!(until(&mut f, printed, 9001, 9400), Some((Step::Remind, 9220)));
    }

    #[test]
    fn sleep_is_not_working_time_nor_quiet_time() {
        let mut f = Follow::default();
        let hour = Some(3_600_000);
        assert_eq!(f.step(seen(Working), hour, 0, &T), Step::Wait);
        assert_eq!(f.step(seen(Working), hour, 28_800_000, &T), Step::Wait);
        assert_eq!(f.worked_ms, 0);
        let mut f = Follow { worked: true, ..Default::default() };
        assert_eq!(until(&mut f, seen(Ready), 0, 60), None);
        assert_eq!(until(&mut f, seen(Ready), 28_800, 29_000), Some((Step::Remind, 28_920)));
    }

    #[test]
    fn a_message_the_user_may_not_have_sent_is_not_sent_for_them() {
        let mut f = Follow::default();
        f.changed(Idle, Working);
        assert_eq!(until(&mut f, seen(Working), 0, 10), None);
        f.changed(Working, Ready);
        let typed = Seen { typed_at: Some(15_000), active_at: Some(15_000), ..seen(Ready) };
        assert_eq!(until(&mut f, typed, 11, 900), Some((Step::Fail(NO_REPORT), 255)));
        // Sent: what it typed before the Turn is no draft.
        let mut f = Follow::default();
        f.changed(Idle, Working);
        assert_eq!(until(&mut f, Seen { typed_at: Some(15_000), ..seen(Working) }, 16, 20), None);
        assert_eq!(until(&mut f, Seen { typed_at: Some(15_000), ..seen(Ready) }, 21, 900), Some((Step::Remind, 141)));
    }

    #[test]
    fn an_agent_that_never_worked_is_not_typed_into() {
        let mut f = Follow::default();
        assert_eq!(until(&mut f, seen(Idle), 0, 600), Some((Step::Fail(NO_REPORT), 240)));
    }

    #[test]
    fn what_an_agent_did_before_its_run_was_known_counts() {
        let run = |id, pty: &str| Run {
            id,
            task_id: "t".into(),
            state: RunState::Running,
            started_at: 0,
            ended_at: None,
            reason: None,
            final_text: None,
            pane_id: None,
            pty_id: Some(pty.into()),
            opened_tab: true,
            report: None,
            process_id: 1,
            times: 1,
            first_started_at: 0,
        };
        let change = |pty: &str, from, to| StateChange { pty_id: pty.into(), from, to };
        let mut w = Watch::default();
        assert!(!w.changed(change("a", Idle, Working)));
        assert!(!w.changed(change("b", Idle, Working)));
        w.follow(&[run(1, "a")]);
        assert!(w.follows[&1].worked);
        assert_eq!(w.early.len(), 1);
        assert!(w.changed(change("a", Working, Ready)));
        w.follow(&[run(2, "c")]);
        assert!(!w.follows.contains_key(&1) && !w.follows[&2].worked);
    }

    #[test]
    fn a_turn_the_user_cancelled_stops_the_run() {
        let mut f = Follow::default();
        f.changed(Idle, Working);
        f.changed(Working, Idle);
        assert_eq!(until(&mut f, seen(Idle), 0, 600), Some((Step::Cancelled, 120)));
        // Looking at a finished one is not that, nor is going on after all.
        let mut f = Follow::default();
        f.changed(Idle, Working);
        f.changed(Working, Ready);
        f.changed(Ready, Idle);
        assert_eq!(until(&mut f, seen(Idle), 0, 600), Some((Step::Remind, 120)));
        let mut f = Follow::default();
        f.changed(Waiting, Idle);
        f.changed(Idle, Working);
        assert_eq!(until(&mut f, seen(Ready), 0, 600), Some((Step::Remind, 120)));
    }

    #[test]
    fn a_report_waits_for_the_end_of_the_turn() {
        let done = |s| Seen { reported: true, ..seen(s) };
        let mut f = Follow::default();
        assert_eq!(until(&mut f, done(Working), 0, 10), None);
        assert_eq!(until(&mut f, done(Ready), 11, 11), Some((Step::Reported, 11)));
        assert_eq!(until(&mut Follow::default(), done(Working), 0, 99), Some((Step::Reported, 30)));
        // The Agent may leave after it.
        let left = Seen { agent: false, ..done(Idle) };
        assert_eq!(until(&mut Follow::default(), left, 0, 99), Some((Step::Reported, 3)));
    }

    #[test]
    fn an_error_an_exit_and_a_lost_terminal_end_it() {
        assert_eq!(until(&mut Follow::default(), seen(Error), 0, 99).unwrap().1, 5);
        let going_on = Seen { mid_turn_error: true, ..seen(Error) };
        assert_eq!(until(&mut Follow { worked: true, ..Default::default() }, going_on, 0, 119), None);
        let shell = Seen { agent: false, ..seen(Idle) };
        assert!(matches!(until(&mut Follow::default(), shell, 0, 99), Some((Step::Fail(_), 3))));
        let lost = Seen { state: None, agent: false, ..seen(Idle) };
        assert_eq!(until(&mut Follow::default(), lost, 0, 99), Some((Step::Gone, 3)));
        let mut f = Follow::default();
        assert_eq!(until(&mut f, lost, 0, 2), None);
        assert_eq!(until(&mut f, seen(Working), 3, 50), None, "it was only a moment");
    }

    #[test]
    fn the_time_limit_does_not_count_a_question() {
        let mut f = Follow::default();
        let mut look = |s, sec: i64| f.step(seen(s), Some(60_000), sec * 1000, &T);
        assert_eq!((0..=59).map(|s| look(Working, s)).filter(|s| *s != Step::Wait).count(), 0);
        assert_eq!((60..=5000).map(|s| look(Waiting, s)).filter(|s| *s != Step::Wait).count(), 0);
        assert_eq!(look(Working, 5001), Step::TimeUp);
    }

    #[test]
    fn only_the_user_s_own_keys_are_typing() {
        for own in ["a", "\r", "\x1b", "\x1b[A", "\x1b[200~pasted\x1b[201~", "\x1b[Ix", "\x1b[1;2P", "\x03"] {
            assert!(is_typed(own), "{own:?}");
        }
        for report in [
            "", "\x1b[I", "\x1b[O", "\x1b[24;80R", "\x1b[?1;2c", "\x1b[>0;276;0c", "\x1b[0n", "\x1b[?2026;2$y",
            "\x1b[<35;10;20M", "\x1b[<0;1;1m", "\x1b]11;rgb:1e1e/1e1e/1e1e\x1b\\", "\x1bP>|xterm.js(6.0)\x1b\\",
            "\x1b[?0u", "\x1b[I\x1b[O", "\x1b[8;40;120t",
        ] {
            assert!(!is_typed(report), "{report:?}");
        }
    }

    // ── With a host ──

    fn open_workspace(w: &World, dir: &std::path::Path) -> String {
        let ws = w.workspaces.create("App", &dir.to_string_lossy(), PROFILE).unwrap().workspace.id;
        w.holders.hold("w1", &ws);
        let settings = json!({ "agentSwitches": { "claude": true }, "shellPath": "/bin/bash" });
        w.workspaces.set_setting(crate::host_settings::KEY, &settings.to_string()).unwrap();
        ws
    }

    const HOURLY: Schedule = Schedule::Interval { minutes: 60, hours: None };

    fn states(w: &World, task: &str) -> Vec<(RunState, String)> {
        let runs = w.workspaces.repeating_runs(task).unwrap();
        runs.into_iter().map(|r| (r.state, r.reason.unwrap_or_default())).collect()
    }

    #[test]
    fn nothing_starts_where_it_cannot_and_the_reason_is_kept() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let task = w.workspaces.create_repeating_task(&input(&ws, HOURLY), None, 0).unwrap();
        let next = || w.workspaces.repeating_task(&task.id).unwrap().unwrap().next_at.unwrap();

        // The Window that had it open closed it.
        w.holders.forget_workspace(&ws);
        w.repeating.start_due(&host, 59_999).unwrap();
        assert_eq!(states(&w, &task.id), [], "it may be open elsewhere, or be opening");
        w.repeating.start_due(&host, 60_000).unwrap();
        assert_eq!(states(&w, &task.id), [(RunState::Skipped, CLOSED.to_string())]);
        assert_eq!(next(), 3_600_000);
        // Late: the computer slept.
        w.holders.hold("w1", &ws);
        w.repeating.start_due(&host, 9_000_000).unwrap();
        assert_eq!(states(&w, &task.id)[0], (RunState::Skipped, LATE.to_string()));
        assert_eq!(next(), 10_800_000, "never caught up");
        dir.close().unwrap();
        w.repeating.start_due(&host, 10_800_000).unwrap();
        assert_eq!(states(&w, &task.id)[0], (RunState::Skipped, NO_FOLDER.to_string()));
        assert_eq!(w.workspaces.repeating_task(&task.id).unwrap().unwrap().runs_started, 0);
    }

    fn utc(text: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(text).unwrap().timestamp_millis()
    }

    /// Every `minutes`, on weekdays 09:00–18:00 UTC.
    fn office(minutes: u32) -> Schedule {
        let (from, to) = ("09:00".into(), "18:00".into());
        let hours = WorkingHours { days: vec![1, 2, 3, 4, 5], from, to, time_zone: "UTC".into() };
        Schedule::Interval { minutes, hours: Some(hours) }
    }

    fn next_of(w: &World, task: &str) -> i64 {
        w.workspaces.repeating_task(task).unwrap().unwrap().next_at.unwrap()
    }

    fn end(w: &World, task: &str, now: i64) {
        let run = w.workspaces.repeating_last_run(task).unwrap().unwrap();
        w.workspaces.end_repeating_run(run.id, RunState::Good, None, None, now).unwrap().unwrap();
    }

    #[test]
    fn outside_the_working_hours_nothing_starts_and_nothing_is_skipped() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        // A Friday.
        let last = utc("2027-01-08T17:45:00Z");
        let (evening, monday) = (utc("2027-01-08T18:30:00Z"), utc("2027-01-11T09:00:00Z"));
        let task = w.workspaces.create_repeating_task(&input(&ws, office(30)), None, last).unwrap();
        w.repeating.start_due(&host, last).unwrap();
        assert_eq!(next_of(&w, &task.id), monday);
        // The Run goes on past the end of the hours.
        w.repeating.start_due(&host, evening).unwrap();
        assert_eq!(states(&w, &task.id), [(RunState::Running, String::new())]);
        end(&w, &task.id, evening);
        let mut now = evening;
        while now < monday {
            w.repeating.start_due(&host, now).unwrap();
            now += 600_000;
        }
        assert_eq!(states(&w, &task.id).len(), 1);
        w.repeating.start_due(&host, monday).unwrap();
        assert_eq!(states(&w, &task.id)[0].0, RunState::Running);
        assert_eq!(next_of(&w, &task.id), monday + 30 * 60_000);
    }

    #[test]
    fn the_first_run_of_the_working_hours_starts_on_waking_while_they_last() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let made = utc("2027-01-10T12:00:00Z");
        let task = w.workspaces.create_repeating_task(&input(&ws, office(120)), None, made).unwrap();
        assert_eq!(next_of(&w, &task.id), utc("2027-01-11T09:00:00Z"));
        // Abundio has just started: the Window opens the Workspace a moment later.
        w.holders.forget_workspace(&ws);
        let woke = utc("2027-01-11T09:20:00Z");
        w.repeating.start_due(&host, woke).unwrap();
        assert_eq!(states(&w, &task.id), []);
        w.holders.hold("w1", &ws);
        w.repeating.start_due(&host, woke + 5000).unwrap();
        assert_eq!(states(&w, &task.id), [(RunState::Running, String::new())]);
        assert_eq!(next_of(&w, &task.id), woke + 5000 + 120 * 60_000, "its rhythm follows from that Run");
        end(&w, &task.id, woke + 60_000);

        // Asleep from before the end of the day: 17:20 is late, the opening is not.
        let c = |at: i64| {
            let c = w.workspaces.conn.lock().unwrap();
            c.execute("UPDATE repeating_tasks SET next_at = ?1", [at]).unwrap();
        };
        c(utc("2027-01-11T17:20:00Z"));
        let woke = utc("2027-01-12T09:20:00Z");
        w.repeating.start_due(&host, woke).unwrap();
        assert_eq!(states(&w, &task.id)[0], (RunState::Skipped, LATE.to_string()));
        w.repeating.start_due(&host, woke + 1000).unwrap();
        assert_eq!(states(&w, &task.id)[0].0, RunState::Running);
        end(&w, &task.id, woke + 60_000);

        // Woken after they ended: that day is over.
        c(utc("2027-01-13T09:00:00Z"));
        w.repeating.start_due(&host, utc("2027-01-13T18:10:00Z")).unwrap();
        assert_eq!(states(&w, &task.id)[0], (RunState::Skipped, LATE.to_string()));
        assert_eq!(next_of(&w, &task.id), utc("2027-01-14T09:00:00Z"));
    }

    #[test]
    fn a_daily_task_runs_each_day_however_late_the_computer_wakes() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let made = utc("2027-01-10T12:00:00Z");
        let task = w.workspaces.create_repeating_task(&input(&ws, office(1440)), None, made).unwrap();
        for woke in ["2027-01-11T09:20:00Z", "2027-01-12T10:00:00Z", "2027-01-13T09:00:00Z"] {
            w.repeating.start_due(&host, utc(woke)).unwrap();
            assert_eq!(states(&w, &task.id)[0].0, RunState::Running, "{woke}");
            end(&w, &task.id, utc(woke) + 60_000);
        }
        assert_eq!(next_of(&w, &task.id), utc("2027-01-14T09:00:00Z"));
    }

    #[test]
    fn a_closed_workspace_skips_the_opening_after_the_usual_moment() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let open = utc("2027-01-11T09:00:00Z");
        let task = w.workspaces.create_repeating_task(&input(&ws, office(120)), None, open).unwrap();
        w.holders.forget_workspace(&ws);
        w.repeating.start_due(&host, open + 1_000_000).unwrap();
        w.repeating.start_due(&host, open + 1_059_999).unwrap();
        assert_eq!(states(&w, &task.id), []);
        w.repeating.start_due(&host, open + 1_060_000).unwrap();
        assert_eq!(states(&w, &task.id), [(RunState::Skipped, CLOSED.to_string())]);
        assert_eq!(next_of(&w, &task.id), open + 120 * 60_000);
    }

    #[test]
    fn a_run_that_waits_for_its_agent_when_the_hours_end_waits_for_the_next_opening() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let due = utc("2027-01-11T17:59:30Z");
        let layout = json!({ "type": "terminal", "id": "p1", "ptyId": "t1", "agentId": "claude" });
        w.workspaces.create_tab_with(&ws, "Tab", &layout.to_string()).unwrap();
        let on_pane = TaskInput { target_pane_id: Some("p1".into()), ..input(&ws, office(30)) };
        let task = w.workspaces.create_repeating_task(&on_pane, None, due).unwrap();
        w.repeating.lock().typed.insert("t1".into(), due);
        w.repeating.start_due(&host, due).unwrap();
        assert!(list(&host, PROFILE).unwrap()[0].held);
        w.repeating.start_due(&host, due + 3_600_000).unwrap();
        assert_eq!(states(&w, &task.id), []);
        assert!(!list(&host, PROFILE).unwrap()[0].held);
        assert_eq!(next_of(&w, &task.id), utc("2027-01-12T09:00:00Z"));
    }

    #[test]
    fn run_now_goes_past_the_working_hours() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        // Closed now: they begin two days from today.
        let day = chrono::Datelike::weekday(&chrono::Utc::now()).num_days_from_sunday() as u8;
        let hours = WorkingHours { days: vec![(day + 2) % 7], from: "09:00".into(), to: "10:00".into(), time_zone: "UTC".into() };
        let schedule = Schedule::Interval { minutes: 1, hours: Some(hours) };
        let task = create(&host, &ws, input(&ws, schedule), None).unwrap();
        assert!(task.next_at.unwrap() > now_ms() + 86_400_000);
        act(&host, &ws, &task.id, Action::RunNow, None).unwrap();
        assert_eq!(states(&w, &task.id), [(RunState::Running, String::new())]);
        assert_eq!(next_of(&w, &task.id), task.next_at.unwrap());
    }

    #[test]
    fn a_due_run_is_claimed_and_the_next_one_skipped_while_it_goes_on() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let task = w.workspaces.create_repeating_task(&input(&ws, HOURLY), None, 0).unwrap();
        w.repeating.start_due(&host, 10).unwrap();
        assert_eq!(states(&w, &task.id), [(RunState::Running, String::new())]);
        assert!(run_now(&host, &task).unwrap_err().to_string().contains("going on"));
        w.repeating.start_due(&host, 3_600_010).unwrap();
        assert_eq!(states(&w, &task.id)[0], (RunState::Skipped, BUSY.to_string()));
        assert_eq!(list(&host, PROFILE).unwrap()[0].last_run.as_ref().unwrap().state, RunState::Running);
        // Stopped before its terminal was there.
        act(&host, &ws, &task.id, Action::Stop, None).unwrap();
        assert_eq!(states(&w, &task.id)[1], (RunState::Stopped, "You stopped it".to_string()));
        assert!(act(&host, &ws, &task.id, Action::Stop, None).is_err());
        assert!(act(&host, "other", &task.id, Action::Delete, None).is_err(), "only by its own Workspace");
    }

    #[test]
    fn a_task_whose_agent_is_switched_off_or_closed_pauses_and_says_so() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let pane = TaskInput { target_pane_id: Some("gone".into()), ..input(&ws, HOURLY) };
        let closed = w.workspaces.create_repeating_task(&pane, None, 0).unwrap();
        let off = w.workspaces.create_repeating_task(&TaskInput { agent_id: "codex".into(), ..input(&ws, HOURLY) }, None, 0).unwrap();
        w.repeating.start_due(&host, 10).unwrap();
        for (task, why) in [(&closed, "The pane of its agent was closed"), (&off, "Its agent (codex) is switched off or gone")] {
            let now = w.workspaces.repeating_task(&task.id).unwrap().unwrap();
            assert_eq!((now.state, now.state_reason.as_deref()), (TaskState::Paused, Some(why)));
            assert!(act(&host, &ws, &task.id, Action::Resume, None).is_err());
        }
        assert_eq!(w.workspaces.take_repeating_notices(PROFILE).unwrap().len(), 2);
        // Nor can one be made.
        for bad in [&pane, &TaskInput { agent_id: "kimi".into(), ..input(&ws, HOURLY) }] {
            assert!(create(&host, &ws, bad.clone(), None).is_err());
        }
        assert!(create(&host, &ws, input("", HOURLY), None).is_ok());
    }

    #[test]
    fn one_agent_takes_its_tasks_in_turn_and_never_while_it_or_its_user_is_busy() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let layout = json!({ "type": "terminal", "id": "p1", "ptyId": "t1", "agentId": "claude" });
        w.workspaces.create_tab_with(&ws, "Tab", &layout.to_string()).unwrap();
        let on_pane = TaskInput { target_pane_id: Some("p1".into()), ..input(&ws, HOURLY) };
        let later = w.workspaces.create_repeating_task(&on_pane, None, 5).unwrap();
        let first = w.workspaces.create_repeating_task(&on_pane, None, 1).unwrap();
        let typed = now_ms();
        w.repeating.typed("t1", "hello");
        w.repeating.start_due(&host, typed + 10).unwrap();
        assert_eq!(states(&w, &first.id)[0].1, LATE, "that is another day than 1970");
        for t in [&first, &later] {
            let c = w.workspaces.conn.lock().unwrap();
            c.execute("UPDATE repeating_tasks SET next_at = ?2 + created_at WHERE id = ?1", rusqlite::params![t.id, typed]).unwrap();
        }
        w.repeating.start_due(&host, typed + 10).unwrap();
        assert!(list(&host, PROFILE).unwrap().iter().all(|t| t.held && !t.waiting));
        // The user is done; the wait was longer than late allows.
        w.repeating.start_due(&host, typed + 70_000).unwrap();
        assert_eq!(states(&w, &first.id)[0].0, RunState::Running);
        assert_ne!(states(&w, &later.id)[0].0, RunState::Running);
        let all = list(&host, PROFILE).unwrap();
        assert_eq!(all.iter().filter(|t| t.held).map(|t| t.task.id.as_str()).collect::<Vec<_>>(), [later.id.as_str()]);
        assert!(act(&host, &ws, &later.id, Action::RunNow, None).is_err(), "taken");
    }

    #[test]
    fn a_run_is_reported_only_from_its_own_terminal() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let task = w.workspaces.create_repeating_task(&input(&ws, HOURLY), None, 0).unwrap();
        let run = w.workspaces.claim_repeating_run(&task, Some(0), "p1", std::process::id(), 1).unwrap().unwrap();
        w.workspaces.repeating_run_started(run.id, "t1").unwrap();
        let caller = |pty: &str| Caller {
            pty_id: pty.into(),
            pane_id: "p1".into(),
            workspace_id: ws.clone(),
            window_label: "w1".into(),
            label: None,
            plain_shell: false,
        };
        let say = |pty: &str, r, text: &str| w.repeating.report(&host, &caller(pty), r, text);
        assert_eq!(say("t2", Report::Done, "x").unwrap_err().code, "no_run", "a later terminal of the pane");
        assert_eq!(say("t1", Report::Failed, "no network\nat all").unwrap()["run"], "failed");
        // Its terminal is gone, so the report is all there is to wait for.
        let mut watch = Watch::default();
        w.repeating.follow_runs(&host, &mut watch, 1000).unwrap();
        assert_eq!(states(&w, &task.id)[0].0, RunState::Running);
        w.repeating.follow_runs(&host, &mut watch, 5000).unwrap();
        assert_eq!(states(&w, &task.id)[0], (RunState::Failed, "no network".to_string()));
        // It was done after all.
        assert_eq!(say("t1", Report::Done, "it works now").unwrap()["run"], "good");
        assert_eq!(states(&w, &task.id)[0], (RunState::Good, String::new()));
        assert_eq!(say("t1", Report::Failed, "or not").unwrap_err().code, "run_ended");
        assert_eq!(runs(&host, &ws, &task.id).unwrap()[0].final_text.as_deref(), Some("it works now"));
    }

    /// The Run of a task in pane "p1", which its Workspace has.
    fn run_in_a_pane(w: &World, ws: &str) -> (Task, Run) {
        let layout = json!({ "type": "terminal", "id": "p1", "ptyId": "t1", "agentId": "claude" });
        w.workspaces.create_tab_with(ws, "Tab", &layout.to_string()).unwrap();
        let task = w.workspaces.create_repeating_task(&input(ws, HOURLY), None, 0).unwrap();
        let run = w.workspaces.claim_repeating_run(&task, Some(0), "p1", std::process::id(), 1).unwrap().unwrap();
        w.workspaces.repeating_run_started(run.id, "t1").unwrap();
        (task, run)
    }

    fn flag_on(w: &World) -> Option<Flag> {
        w.control.list(|_| true).into_iter().find(|s| s.pane_id == "p1").and_then(|s| s.flag)
    }

    #[test]
    fn a_mark_goes_with_its_run_and_so_does_its_notice() {
        for end in [RunState::Good, RunState::NothingToDo, RunState::Stopped] {
            let w = world();
            let dir = tempfile::tempdir().unwrap();
            let ws = open_workspace(&w, dir.path());
            let host = host_of(&w);
            let (task, run) = run_in_a_pane(&w, &ws);
            w.repeating.mark(&host, &task, &run);
            let flag = flag_on(&w).unwrap();
            assert_eq!((flag.message.as_str(), flag.restart), ("Still going, but it has not said why it waits", true));
            w.repeating.unmark_ended(&host, std::slice::from_ref(&run));
            assert!(flag_on(&w).is_some(), "it goes on");
            w.workspaces.end_repeating_run(run.id, end, None, None, 2).unwrap();
            w.repeating.unmark_ended(&host, &[]);
            assert_eq!(flag_on(&w), None, "{end:?}");
            assert_eq!(w.workspaces.take_repeating_notices(PROFILE).unwrap(), [], "{end:?}");
        }
    }

    #[test]
    fn a_failed_run_replaces_its_mark_and_an_agents_own_flag_stays() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let (task, run) = run_in_a_pane(&w, &ws);
        w.repeating.mark(&host, &task, &run);
        let told = w.workspaces.take_repeating_notices(PROFILE).unwrap();
        assert_eq!(told.len(), 1);
        assert!(told[0].text.ends_with(" is still going, but its agent has not said why it waits"), "{}", told[0].text);
        w.repeating.finish(&host, &task, &run, RunState::Failed, Some(NO_REPORT));
        w.repeating.unmark_ended(&host, &[]);
        assert!(flag_on(&w).unwrap().message.starts_with("A run failed."));
        assert!(w.workspaces.take_repeating_notices(PROFILE).unwrap()[0].text.contains("a run failed"));
        // An ended Run is not marked.
        w.control.clear_flag("p1", None);
        w.repeating.mark(&host, &task, &run);
        assert_eq!(flag_on(&w), None);

        // The Agent asked for the user itself; what an earlier Run left to
        // tell is not lost either.
        let own = Flag { id: "own".into(), message: "Which one?".into(), at: 1, by: "Claude 1".into(), restart: false };
        w.control.set_flag("p1", &ws, own.clone());
        let next = w.workspaces.claim_repeating_run(&task, None, "p1", std::process::id(), 3).unwrap().unwrap();
        w.workspaces.repeating_run_started(next.id, "t1").unwrap();
        w.repeating.mark(&host, &task, &next);
        w.workspaces.end_repeating_run(next.id, RunState::Good, None, None, 4).unwrap();
        w.repeating.unmark_ended(&host, &[]);
        assert_eq!(flag_on(&w), Some(own));
    }

    #[test]
    fn a_notice_not_told_yet_is_not_replaced_by_a_mark() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let (task, run) = run_in_a_pane(&w, &ws);
        w.repeating.finish(&host, &task, &run, RunState::Failed, Some(NO_REPORT));
        let next = w.workspaces.claim_repeating_run(&task, None, "p1", std::process::id(), 3).unwrap().unwrap();
        w.repeating.mark(&host, &task, &next);
        w.workspaces.end_repeating_run(next.id, RunState::Good, None, None, 4).unwrap();
        assert!(w.workspaces.take_repeating_notices(PROFILE).unwrap()[0].text.contains("a run failed"));
    }

    #[test]
    fn only_a_back_to_back_run_can_wait_and_the_last_report_counts() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let wait = Report::Wait { seconds: 600 };
        let start = |schedule, pty: &str| {
            let task = w.workspaces.create_repeating_task(&input(&ws, schedule), None, 0).unwrap();
            let run = w.workspaces.claim_repeating_run(&task, None, pty, std::process::id(), 1).unwrap().unwrap();
            w.workspaces.repeating_run_started(run.id, pty).unwrap();
            task.id
        };
        let say = |pty: &str, r, text: &str| {
            let caller = Caller {
                pty_id: pty.into(),
                pane_id: pty.into(),
                workspace_id: ws.clone(),
                window_label: "w1".into(),
                label: None,
            plain_shell: false,
            };
            w.repeating.report(&host, &caller, r, text)
        };
        // Their terminals are gone, so a report is all there is to wait for.
        let end_all = || {
            let mut watch = Watch::default();
            w.repeating.follow_runs(&host, &mut watch, 1000).unwrap();
            w.repeating.follow_runs(&host, &mut watch, 5000).unwrap();
        };
        assert_eq!(say("none", wait, "x").unwrap_err().code, "no_run");
        let again = || Schedule::BackToBack { pause_minutes: 0, hours: None };
        let times = Schedule::Times { days: vec![1], time: "09:00".into(), time_zone: "UTC".into() };
        let (hourly, weekly) = (start(HOURLY, "h"), start(times, "t"));
        for pty in ["h", "t"] {
            let no = say(pty, wait, "x").unwrap_err();
            assert_eq!(no.code, "not_back_to_back");
            assert!(no.message.contains("abundio task done"), "{}", no.message);
        }
        assert!(w.workspaces.repeating_runs(&hourly).unwrap()[0].report.is_none(), "not reported by that");
        say("h", Report::Failed, "no").unwrap();
        say("t", Report::Done, "yes").unwrap();

        let (waits, done, failed) = (start(again(), "a"), start(again(), "b"), start(again(), "c"));
        say("a", Report::Done, "x").unwrap();
        assert_eq!(say("a", wait, "No open items").unwrap()["run"], "nothingToDo");
        say("b", wait, "x").unwrap();
        say("b", Report::Done, "found some").unwrap();
        say("c", Report::Failed, "no network").unwrap();
        end_all();
        assert_eq!(states(&w, &weekly)[0].0, RunState::Good);
        assert_eq!(say("h", wait, "x").unwrap_err().code, "not_back_to_back", "a failed one too");
        assert_eq!(states(&w, &waits)[0], (RunState::NothingToDo, "No open items".to_string()));
        assert_eq!(states(&w, &done)[0].0, RunState::Good);

        // Said again it changes nothing, and nothing else can be said.
        let before = w.workspaces.repeating_task(&waits).unwrap().unwrap();
        assert_eq!(say("a", Report::Wait { seconds: 9000 }, "other").unwrap()["run"], "nothingToDo");
        assert_eq!(w.workspaces.repeating_task(&waits).unwrap().unwrap(), before);
        assert_eq!(states(&w, &waits)[0].1, "No open items");
        assert_eq!(say("a", Report::Done, "x").unwrap_err().code, "run_ended");
        assert_eq!(say("a", Report::Failed, "x").unwrap_err().code, "run_ended");
        assert_eq!(say("b", wait, "x").unwrap_err().code, "run_ended", "a good one");

        assert_eq!(states(&w, &failed)[0].0, RunState::Failed);
        assert_eq!(say("c", wait, "nothing after all").unwrap()["run"], "nothingToDo");
        assert_eq!(states(&w, &failed)[0], (RunState::NothingToDo, "nothing after all".to_string()));
    }

    #[test]
    fn only_a_back_to_back_agent_is_told_it_can_wait() {
        for text in [run_prompt("Do it", true), reminder(true)] {
            assert!(text.contains("abundio task wait <seconds> \"<reason>\"") && text.contains("300 seconds or more"), "{text}");
            assert!(text.contains("task done --last") && text.contains("task failed"), "{text}");
        }
        for text in [run_prompt("Do it", false), reminder(false)] {
            assert!(!text.contains("task wait") && !text.contains("300"), "{text}");
            assert!(text.contains("task done --last") && text.contains("task failed"), "{text}");
        }
    }

    #[test]
    fn a_wait_reported_before_abundio_stopped_is_settled_at_the_next_start() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let again = input(&ws, Schedule::BackToBack { pause_minutes: 0, hours: None });
        let task = w.workspaces.create_repeating_task(&again, None, 0).unwrap();
        let run = w.workspaces.claim_repeating_run(&task, Some(0), "p1", 1, 1).unwrap().unwrap();
        w.workspaces.repeating_run_reported(run.id, Report::Wait { seconds: 600 }, "No open items").unwrap();
        let before = now_ms();
        recover(&host, true);
        assert_eq!(states(&w, &task.id), [(RunState::NothingToDo, "No open items".to_string())]);
        let next = w.workspaces.repeating_task(&task.id).unwrap().unwrap().next_at.unwrap();
        assert!((before + 600_000..=now_ms() + 600_000).contains(&next));
        assert_eq!(w.workspaces.take_repeating_notices(PROFILE).unwrap(), []);
    }

    #[test]
    fn runs_of_a_process_that_ended_are_interrupted_unless_they_reported() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let ws = open_workspace(&w, dir.path());
        let host = host_of(&w);
        let mut ids = Vec::new();
        for report in [None, Some(Report::Done)] {
            let task = w.workspaces.create_repeating_task(&input(&ws, HOURLY), None, 0).unwrap();
            let run = w.workspaces.claim_repeating_run(&task, Some(0), "p1", 1, 1).unwrap().unwrap();
            if let Some(r) = report {
                w.workspaces.repeating_run_reported(run.id, r, "done").unwrap();
            }
            ids.push(task.id);
        }
        recover(&host, false);
        assert_eq!(states(&w, &ids[0])[0].0, RunState::Interrupted);
        assert_eq!(states(&w, &ids[1])[0].0, RunState::Good);
        assert_eq!(w.workspaces.take_repeating_notices(PROFILE).unwrap(), [], "not a failure");
        // Also one that ends while this process goes on.
        let task = w.workspaces.create_repeating_task(&input(&ws, HOURLY), None, 0).unwrap();
        w.workspaces.claim_repeating_run(&task, Some(0), "p1", 1, 1).unwrap().unwrap();
        w.repeating.follow_runs(&host, &mut Watch::default(), OTHERS_EVERY).unwrap();
        assert_eq!(states(&w, &task.id)[0].0, RunState::Interrupted);
    }
}
