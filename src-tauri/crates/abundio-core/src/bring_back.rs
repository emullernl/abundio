//! Bringing the Agents back after an Abundio server restarted, with no Client
//! needed (ADR-0101): those of the Opened workspaces, and the Orchestrator if
//! it was running. One that was Working is also told, once, to continue.
//!
//! [`BringBack::plan`] decides before the server accepts Clients which panes
//! it will start, so a Client that wants one of them waits for the server's
//! start and attaches to it ([`BringBack::wait_for`]). [`run`] then starts
//! them: each Workspace is checked on a thread of its own (a Missing folder
//! or a stopped Docker is tried again for a while), and at most a few Agents
//! start at the same time, in order.
//!
//! What the user should know is kept in one [`Summary`] until a Client has
//! shown it, in memory: a new start of the server has its own. A pane that
//! needs the user gets an **Attention flag**.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::agent_defs::AgentDef;
use crate::control_local::{workspace_panes, Pane};
use crate::control_spawn::{self as spawn, Start};
use crate::event_sink::EventsExt;
use crate::host_api::Host;
use crate::interrupted::{self, Held, ServerStart};
use crate::pty_manager::TaskLaunch;
use crate::status_store::{PaneAgent, Work};

/// What an Interrupted agent is told.
pub const CONTINUE_PROMPT: &str = "The Abundio server on this machine restarted while you were working. Commands and subagents you had running may have been cut off. First check what is already done, then continue your work. If you were already finished, say so and stop.";

pub const WAS_WAITING: &str = "Was waiting for your answer when the server restarted.";
pub const NOT_CONTINUED: &str = "Was working when the server restarted, and did not continue by itself.";
pub const NOT_REOPENED: &str = "Could not reopen its conversation after the server restarted.";

/// Told to every Client when the summary changes.
pub const CHANGED_EVENT: &str = "server-restart-changed";

/// How soon after its start a failed resume means "nothing to resume", for
/// the Orchestrator (`ORCHESTRATOR_FALLBACK_SECS` in `orchestratorLaunch.ts`).
const ORCHESTRATOR_FALLBACK_SECS: u32 = 20;

/// The longest a Client waits for the server's start of a pane. Long: with
/// many Agents the last ones start minutes later, a few at a time.
const CLIENT_WAIT: Duration = Duration::from_secs(10 * 60);

const POLL: Duration = Duration::from_millis(100);

/// Every delay and limit, so no test waits for the real ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timing {
    /// A Workspace that is not ready is tried again this often…
    pub retry: Duration,
    /// …for this long.
    pub give_up: Duration,
    /// How many Agents start at the same time.
    pub places: usize,
    /// An Agent that reports no session frees its place after this.
    pub place_max: Duration,
    /// An Agent that exits this soon after a resume did not reopen it.
    pub resume_window: Duration,
    /// This many starts after a crash within `crash_window` is a loop.
    pub crash_limit: usize,
    pub crash_window: Duration,
    /// After being away this long nobody is told to continue.
    pub stale_after: Duration,
    /// How often the server records that it still runs.
    pub alive_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            retry: Duration::from_secs(15),
            give_up: Duration::from_secs(10 * 60),
            places: 3,
            place_max: Duration::from_secs(10),
            resume_window: Duration::from_secs(60),
            crash_limit: 3,
            crash_window: Duration::from_secs(10 * 60),
            stale_after: Duration::from_secs(24 * 60 * 60),
            alive_every: Duration::from_secs(60),
        }
    }
}

impl Timing {
    /// The real ones, changed by `text`: `name=milliseconds` with commas.
    /// Only tests set it (`ABUNDIO_TEST_BRING_BACK`).
    pub fn changed_by(text: &str) -> Self {
        let mut t = Timing::default();
        for (name, ms) in text.split(',').filter_map(|p| p.split_once('=')) {
            let Ok(ms) = ms.trim().parse() else { continue };
            let ms = Duration::from_millis(ms);
            match name.trim() {
                "retry" => t.retry = ms,
                "give_up" => t.give_up = ms,
                "place_max" => t.place_max = ms,
                "resume_window" => t.resume_window = ms,
                "crash_window" => t.crash_window = ms,
                "stale_after" => t.stale_after = ms,
                "alive_every" => t.alive_every = ms,
                _ => {}
            }
        }
        t
    }
}

// ── What the user is told ──

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Agents are being started.
    Starting,
    /// Only Workspaces that are not ready yet are left.
    Retrying,
    Done,
}

/// A pane that needs the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedsYou {
    pub pane_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub profile_id: String,
    pub profile_name: String,
    /// Its Agent, by handle.
    pub name: String,
    pub why: String,
}

/// A Workspace, or one Agent of it, that did not start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotStarted {
    pub workspace_id: String,
    pub workspace_name: String,
    pub profile_id: String,
    pub profile_name: String,
    pub agents: usize,
    pub why: String,
}

/// What the last restart of the server did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    /// When the server started again, in Unix milliseconds.
    pub at: i64,
    pub phase: Phase,
    pub came_back: usize,
    pub continued: usize,
    pub needs_you: Vec<NeedsYou>,
    pub not_started: Vec<NotStarted>,
    /// Workspaces that are not ready and are tried again.
    pub retrying: Vec<NotStarted>,
    /// It crashed too often, and started nothing.
    pub crash_limit: bool,
    /// Its desktop notification was shown.
    pub notified: bool,
}

// ── The plan ──

/// One Agent to bring back.
#[derive(Debug, Clone)]
struct Planned {
    pane_id: String,
    workspace_id: String,
    workspace_name: String,
    profile_id: String,
    profile_name: String,
    orchestrator: bool,
    /// Its Agent, by handle.
    name: String,
    /// What it was in the middle of. `Some(None)`: it was told to continue
    /// before, and has not started a Turn since.
    busy: Option<Option<Work>>,
    may_continue: bool,
    step: Step,
    /// Its turn among the panes a Client waits for, which go first.
    asked: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Waiting,
    Starting,
}

/// A planned Workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Checking,
    /// Why not.
    NotReady(String),
    Ready,
}

impl Summary {
    fn empty(at: i64) -> Self {
        Summary {
            id: uuid::Uuid::new_v4().to_string(),
            at,
            phase: Phase::Starting,
            came_back: 0,
            continued: 0,
            needs_you: Vec::new(),
            not_started: Vec::new(),
            retrying: Vec::new(),
            crash_limit: false,
            notified: false,
        }
    }

    /// Whether there is anything to tell the user.
    fn says_something(&self) -> bool {
        self.came_back > 0
            || self.crash_limit
            || !(self.needs_you.is_empty() && self.not_started.is_empty() && self.retrying.is_empty())
    }
}

/// `panes`, all of one Workspace, did not start.
fn not_started_of(panes: &[&Planned], why: &str) -> Option<NotStarted> {
    let first = panes.first()?;
    Some(NotStarted {
        workspace_id: first.workspace_id.clone(),
        workspace_name: first.workspace_name.clone(),
        profile_id: first.profile_id.clone(),
        profile_name: first.profile_name.clone(),
        agents: panes.len(),
        why: why.to_string(),
    })
}

#[derive(Default)]
struct State {
    /// In the order they start. One that started, or never will, is gone.
    panes: Vec<Planned>,
    places: HashMap<String, Place>,
    /// Workspaces to try at once.
    poked: HashSet<String>,
    /// How many Agents are starting now.
    starting: usize,
    /// The panes this server started, for `wait_for`.
    started: HashSet<String>,
    summary: Option<Summary>,
    /// When this server started.
    at: i64,
    /// A Client has shown which Workspaces are tried again.
    retries_shown: bool,
}

impl State {
    /// The summary to add news to: a new one when a Client took the last.
    fn news(&mut self) -> &mut Summary {
        let at = self.at;
        self.summary.get_or_insert_with(|| Summary::empty(at))
    }

    /// Bring the summary in line with the plan.
    fn refresh(&mut self) {
        let mut retrying: Vec<NotStarted> = Vec::new();
        let mut starting = self.starting > 0;
        for p in &self.panes {
            let Some(Place::NotReady(why)) = self.places.get(&p.workspace_id) else {
                starting = true;
                continue;
            };
            match retrying.iter_mut().find(|r| r.workspace_id == p.workspace_id) {
                Some(r) => r.agents += 1,
                None => retrying.extend(not_started_of(&[p], why)),
            }
        }
        let Some(m) = self.summary.as_mut() else { return };
        m.phase = match (starting, retrying.is_empty()) {
            (true, _) => Phase::Starting,
            (false, true) => Phase::Done,
            (false, false) => Phase::Retrying,
        };
        m.retrying = if self.retries_shown { Vec::new() } else { retrying };
        if m.phase == Phase::Done && !m.says_something() {
            self.summary = None;
        }
    }
}

pub struct BringBack {
    pub timing: Timing,
    pub held: Arc<Held>,
    stopping: Arc<AtomicBool>,
    state: Mutex<State>,
    changed: Condvar,
}

/// What a wait for the server's start of a pane came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    /// The server does not bring this pane back: the caller starts it.
    NotPlanned,
    Started,
    TooLong,
}

/// Runs a closure on the server's `Host`.
pub type AnyHost = Arc<dyn Fn(&mut dyn FnMut(&Host<'_>)) + Send + Sync>;

fn enabled(host: &Host<'_>) -> bool {
    crate::host_settings::get(host.workspaces).ok().flatten().is_none_or(|s| s.brings_agents_back())
}

fn agents(host: &Host<'_>) -> Vec<AgentDef> {
    crate::agent_defs::of_host(crate::host_settings::get(host.workspaces).ok().flatten().as_ref())
}

/// The Agent a pane remembers, if it is **Watched**.
fn agent_of<'a>(pane: &Pane, agents: &'a [AgentDef]) -> Option<&'a AgentDef> {
    let id = pane.str("agentId")?;
    agents.iter().find(|a| a.id == id && a.enabled)
}

fn is_open(host: &Host<'_>, p: &Planned) -> bool {
    p.orchestrator
        || host.workspaces.restore_opened(&p.profile_id).is_ok_and(|open| open.contains(&p.workspace_id))
}

/// Whether the shell a pane of `workspace` starts can launch an Agent.
fn shell_ok(host: &Host<'_>, workspace: &str) -> bool {
    match host.containers.exec_target(workspace) {
        Ok(Some(target)) => target.shell.contains("zsh") || target.shell.contains("bash"),
        _ => spawn::check_shell(host).is_ok(),
    }
}

/// The user has seen the flag the server put on `pane`, or sent it a prompt:
/// a later restart does not mention that Turn again.
pub fn seen(host: &Host<'_>, pane: &str) {
    if host.bring_back.is_some_and(|b| b.held.release(pane)) {
        if let Err(e) = interrupted::forget(host.workspaces, pane) {
            log::warn!("[restart] {pane}: {e}");
        }
    }
}

impl BringBack {
    pub fn new(timing: Timing, stopping: Arc<AtomicBool>) -> Self {
        BringBack { timing, held: Default::default(), stopping, state: Default::default(), changed: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stops(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Decide what this start brings back. Before any Client is accepted and
    /// before any terminal starts.
    pub fn plan(&self, host: &Host<'_>, start: &ServerStart) {
        if let Err(e) = self.make_plan(host, start) {
            log::warn!("[restart] the Agents are not brought back: {e}");
        }
    }

    fn make_plan(&self, host: &Host<'_>, start: &ServerStart) -> Result<(), crate::error::AbundioError> {
        let on = enabled(host);
        let mut planned = if on { self.find(host)? } else { Vec::new() };
        let ids: HashSet<String> = planned.iter().map(|p| p.pane_id.clone()).collect();
        interrupted::keep_only(host.workspaces, &ids)?;
        interrupted::keep_orchestrators(host.workspaces, &ids)?;
        if !on {
            log::info!("[restart] this Host does not bring its Agents back");
            return Ok(());
        }
        if start.after_crash {
            host.containers.after_crash();
        }
        if planned.is_empty() {
            return Ok(());
        }
        let stale = Duration::from_millis(start.away_ms.unsigned_abs()) >= self.timing.stale_after;
        let looping = start.crashes >= self.timing.crash_limit;
        for p in planned.iter_mut().filter(|p| p.busy.is_some()) {
            self.held.hold(&p.pane_id);
            if stale || looping {
                interrupted::tell(host.workspaces, &p.pane_id)?;
                p.may_continue = false;
            }
        }
        {
            let mut s = self.lock();
            s.at = start.at;
            s.summary = Some(Summary { crash_limit: looping, ..Summary::empty(start.at) });
        }
        if looping {
            log::warn!("[restart] {} starts after a crash in a short time: starting no Agents", start.crashes);
            for p in &planned {
                self.mark_busy(host, p);
                if p.orchestrator {
                    interrupted::forget_orchestrator(host.workspaces, &p.pane_id)?;
                }
            }
        } else {
            log::info!("[restart] bringing back {} Agent(s)", planned.len());
            let mut s = self.lock();
            s.places = planned.iter().map(|p| (p.workspace_id.clone(), Place::Checking)).collect();
            s.panes = planned;
        }
        self.update(host);
        Ok(())
    }

    /// The panes to bring back, in the order they start.
    fn find(&self, host: &Host<'_>) -> Result<Vec<Planned>, crate::error::AbundioError> {
        let agents = agents(host);
        let busy: HashMap<String, Option<Work>> =
            interrupted::all(host.workspaces)?.into_iter().map(|i| (i.pane_id, i.work)).collect();
        let orchestrators = interrupted::orchestrators(host.workspaces)?;
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for profile in host.profiles.list()? {
            let open = host.workspaces.restore_opened(&profile.id)?;
            for w in host.workspaces.list(&profile.id)? {
                let orchestrator = w.workspace.kind == "orchestrator";
                if !orchestrator && !open.contains(&w.workspace.id) {
                    continue;
                }
                for pane in workspace_panes(&w.tabs) {
                    if orchestrator && !orchestrators.contains(pane.id()) {
                        continue;
                    }
                    let Some(def) = agent_of(&pane, &agents) else { continue };
                    let p = Planned {
                        pane_id: pane.id().to_string(),
                        workspace_id: w.workspace.id.clone(),
                        workspace_name: w.workspace.name.clone(),
                        profile_id: profile.id.clone(),
                        profile_name: profile.name.clone(),
                        orchestrator,
                        name: pane.str("agentHandle").unwrap_or(&def.name).to_string(),
                        busy: busy.get(pane.id()).copied(),
                        may_continue: true,
                        step: Step::Waiting,
                        asked: None,
                    };
                    if orchestrator { &mut first } else { &mut rest }.push(p);
                }
            }
        }
        first.append(&mut rest);
        Ok(first)
    }

    // ── What Clients ask ──

    /// Whether the server is about to start `pane`'s Agent.
    pub fn brings_back(&self, pane: &str) -> bool {
        self.lock().panes.iter().any(|p| p.pane_id == pane)
    }

    /// Wait until the server has started `pane`'s Agent, if it is about to.
    pub fn wait_for(&self, pane: &str) -> Waited {
        let until = Instant::now() + CLIENT_WAIT;
        let mut s = self.lock();
        let mut waited = false;
        loop {
            let Some(p) = s.panes.iter().find(|p| p.pane_id == pane) else {
                return if waited && s.started.contains(pane) { Waited::Started } else { Waited::NotPlanned };
            };
            let ws = p.workspace_id.clone();
            if !waited {
                // The first asked for goes first: a Window asks for the pane
                // on screen before the hidden ones.
                let last = s.panes.iter().filter_map(|p| p.asked).max().unwrap_or(0);
                if let Some(p) = s.panes.iter_mut().find(|p| p.pane_id == pane) {
                    p.asked.get_or_insert(last + 1);
                }
                s.poked.insert(ws);
                self.changed.notify_all();
                waited = true;
            }
            let Some(left) = until.checked_duration_since(Instant::now()) else { return Waited::TooLong };
            if self.stops() {
                return Waited::TooLong;
            }
            s = self.changed.wait_timeout(s, left.min(POLL * 5)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// A Client opened this Workspace: try it at once.
    pub fn try_now(&self, workspace: &str) {
        let mut s = self.lock();
        if s.places.get(workspace).is_some_and(|p| *p != Place::Ready) {
            s.poked.insert(workspace.to_string());
            self.changed.notify_all();
        }
    }

    /// The Workspace was closed or removed: what has not started never will.
    pub fn drop_workspace(&self, host: &Host<'_>, workspace: &str) {
        let gone: Vec<Planned> = {
            let mut s = self.lock();
            if s.places.remove(workspace).is_none() {
                return;
            }
            let (gone, kept) = std::mem::take(&mut s.panes).into_iter().partition(|p| p.workspace_id == workspace);
            s.panes = kept;
            gone
        };
        for p in &gone {
            self.forget(host, p);
        }
        self.update(host);
    }

    fn forget(&self, host: &Host<'_>, p: &Planned) {
        self.held.release(&p.pane_id);
        let _ = interrupted::forget(host.workspaces, &p.pane_id);
        if p.orchestrator {
            let _ = interrupted::forget_orchestrator(host.workspaces, &p.pane_id);
        }
    }

    /// Nothing is brought back any more: the user switched it off.
    pub fn drop_all(&self, host: &Host<'_>) {
        let places: Vec<String> = self.lock().places.keys().cloned().collect();
        for workspace in places {
            self.drop_workspace(host, &workspace);
        }
    }

    /// Whether `p` is still to be started.
    fn is_planned(&self, p: &Planned) -> bool {
        self.lock().panes.iter().any(|q| q.pane_id == p.pane_id)
    }

    /// Take the panes out of the plan that were closed meanwhile.
    fn prune(&self, host: &Host<'_>) {
        let waiting: Vec<Planned> = self.lock().panes.iter().filter(|p| p.step == Step::Waiting).cloned().collect();
        // Each Workspace's layout is read once.
        let mut there: std::collections::HashMap<&str, Vec<String>> = Default::default();
        for p in &waiting {
            let panes = there.entry(&p.workspace_id).or_insert_with(|| {
                let tabs = host.workspaces.list_tabs(&p.workspace_id).unwrap_or_default();
                workspace_panes(&tabs).iter().map(|p| p.id().to_string()).collect()
            });
            if panes.contains(&p.pane_id) {
                continue;
            }
            let gone = {
                let mut s = self.lock();
                let before = s.panes.len();
                s.panes.retain(|q| q.pane_id != p.pane_id || q.step != Step::Waiting);
                s.refresh();
                s.panes.len() != before
            };
            if gone {
                self.forget(host, p);
            }
        }
    }

    /// What the last restart did, until a Client has shown it.
    pub fn summary(&self, host: &Host<'_>) -> Option<Summary> {
        self.prune(host);
        self.lock().summary.clone().filter(Summary::says_something)
    }

    /// Take the summary to show it: the first to ask gets it, once every
    /// Agent that could start has. What still happens to the Workspaces that
    /// are tried again is a summary of its own.
    pub fn claim(&self, host: &Host<'_>, id: &str) -> Option<Summary> {
        self.prune(host);
        let taken = {
            let mut s = self.lock();
            if !s.summary.as_ref().is_some_and(|m| m.id == id && m.phase != Phase::Starting && m.says_something()) {
                return None;
            }
            let taken = s.summary.take()?;
            if taken.phase == Phase::Retrying {
                s.retries_shown = true;
                s.summary = Some(Summary { phase: Phase::Retrying, notified: taken.notified, ..Summary::empty(taken.at) });
            }
            taken
        };
        host.events.broadcast(CHANGED_EVENT, serde_json::json!({}));
        Some(taken)
    }

    /// Whether the caller is the one to show the desktop notification.
    pub fn claim_notification(&self, id: &str) -> bool {
        let mut s = self.lock();
        let summary = s.summary.as_mut().filter(|m| m.id == id && m.phase != Phase::Starting);
        summary.is_some_and(|m| !std::mem::replace(&mut m.notified, true))
    }

    /// The plan or the summary changed: wake who waits, and tell the Clients.
    fn update(&self, host: &Host<'_>) {
        self.prune(host);
        {
            let mut s = self.lock();
            s.refresh();
            self.changed.notify_all();
        }
        host.events.broadcast(CHANGED_EVENT, serde_json::json!({}));
    }

    // ── Marks ──

    /// Put an Attention flag on a pane, and count it as one that needs the
    /// user.
    fn mark(&self, host: &Host<'_>, p: &Planned, why: &str) {
        let flag = crate::control_state::Flag {
            id: uuid::Uuid::new_v4().to_string(),
            message: why.to_string(),
            at: crate::hook_apply::now_ms(),
            by: p.name.clone(),
            restart: true,
        };
        if let Some(now) = host.control.set_flag(&p.pane_id, &p.workspace_id, flag) {
            crate::control_signals::changed(host, &p.profile_id, &now);
        }
        {
            let mut s = self.lock();
            let m = s.news();
            m.needs_you.retain(|n| n.pane_id != p.pane_id);
            m.needs_you.push(NeedsYou {
                pane_id: p.pane_id.clone(),
                workspace_id: p.workspace_id.clone(),
                workspace_name: p.workspace_name.clone(),
                profile_id: p.profile_id.clone(),
                profile_name: p.profile_name.clone(),
                name: p.name.clone(),
                why: why.to_string(),
            });
        }
    }

    /// Mark a pane whose Agent was busy and is not told to continue.
    fn mark_busy(&self, host: &Host<'_>, p: &Planned) {
        let Some(work) = p.busy else { return };
        if work == Some(Work::Waiting) {
            return self.mark(host, p, WAS_WAITING);
        }
        // A later restart must not tell it either.
        if let Err(e) = interrupted::tell(host.workspaces, &p.pane_id) {
            log::warn!("[restart] {}: {e}", p.pane_id);
        }
        self.mark(host, p, NOT_CONTINUED);
    }

    /// These did not start: they are the Client's again.
    fn not_started(&self, host: &Host<'_>, panes: &[Planned], why: &str) {
        let Some(first) = panes.first() else { return };
        log::warn!("[restart] {}: {} Agent(s) did not start: {why}", first.workspace_name, panes.len());
        for p in panes {
            self.mark_busy(host, p);
            if p.orchestrator {
                let _ = interrupted::forget_orchestrator(host.workspaces, &p.pane_id);
            }
        }
        {
            let mut s = self.lock();
            let m = s.news();
            match m.not_started.iter_mut().find(|n| n.workspace_id == first.workspace_id && n.why == why) {
                Some(n) => n.agents += panes.len(),
                None => m.not_started.extend(not_started_of(&panes.iter().collect::<Vec<_>>(), why)),
            }
        }
    }

    // ── Workspaces ──

    /// Try one Workspace until it is ready, closed, or it has been too long.
    fn check_place(&self, with_host: &AnyHost, workspace: &str) {
        let started = Instant::now();
        loop {
            let mut found = Checked::NotYet(String::new());
            with_host(&mut |host| found = self.check(host, workspace));
            if self.stops() || !self.lock().places.contains_key(workspace) {
                return;
            }
            let why = match found {
                Checked::Ready => {
                    self.lock().places.insert(workspace.to_string(), Place::Ready);
                    return with_host(&mut |host| self.update(host));
                }
                Checked::Failed(why) => return self.give_up(with_host, workspace, &why),
                Checked::NotYet(why) => why,
            };
            if started.elapsed() >= self.timing.give_up {
                return self.give_up(with_host, workspace, &why);
            }
            let not_ready = Place::NotReady(why.clone());
            if self.lock().places.insert(workspace.to_string(), not_ready.clone()) != Some(not_ready) {
                log::info!("[restart] {workspace} is not ready ({why}); trying again");
                with_host(&mut |host| self.update(host));
            }
            let until = Instant::now() + self.timing.retry;
            let mut s = self.lock();
            while !s.poked.remove(workspace) && s.places.contains_key(workspace) && !self.stops() {
                let Some(left) = until.checked_duration_since(Instant::now()) else { break };
                s = self.changed.wait_timeout(s, left.min(POLL * 5)).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
    }

    fn give_up(&self, with_host: &AnyHost, workspace: &str, why: &str) {
        with_host(&mut |host| self.prune(host));
        let left: Vec<Planned> = {
            let mut s = self.lock();
            s.places.remove(workspace);
            // Still planned while they are marked, so a Client's start waits.
            s.panes.iter().filter(|p| p.workspace_id == workspace).cloned().collect()
        };
        with_host(&mut |host| {
            self.not_started(host, &left, why);
            self.lock().panes.retain(|p| p.workspace_id != workspace);
            self.update(host);
        });
    }

    /// Whether Agents can start in a Workspace now.
    fn check(&self, host: &Host<'_>, workspace: &str) -> Checked {
        use crate::container::Phase as P;
        let profile = {
            let s = self.lock();
            let Some(p) = s.panes.iter().find(|p| p.workspace_id == workspace) else { return Checked::Ready };
            p.orchestrator.then(|| p.profile_id.clone())
        };
        if let Some(profile) = profile {
            // Its instructions are written afresh on every start (ADR-0057).
            return match crate::orchestrator::ensure(host.workspaces, &crate::app_paths::shared_root(), &profile) {
                Ok(_) => Checked::Ready,
                Err(e) => Checked::NotYet(e.to_string()),
            };
        }
        let root = match host.workspaces.root_folder(workspace) {
            Ok(Some(root)) => root,
            Ok(None) => return Checked::Failed("it was removed".into()),
            Err(e) => return Checked::NotYet(e.to_string()),
        };
        if !Path::new(&root).is_dir() {
            return Checked::NotYet(format!("its folder is missing ({root})"));
        }
        if !host.workspaces.container_enabled(workspace).unwrap_or(false) {
            return Checked::Ready;
        }
        if let Err(e) = host.containers.prepare(workspace) {
            return Checked::Failed(e.to_string());
        }
        let started = Instant::now();
        loop {
            let info = host.containers.info(workspace);
            match info.phase {
                P::Ready | P::Off => {
                    return match host.containers.exec_target(workspace) {
                        Ok(_) => Checked::Ready,
                        Err(e) => Checked::Failed(e.to_string()),
                    };
                }
                P::Failed => {
                    let why = info.message.unwrap_or_else(|| "the build failed".into());
                    return Checked::Failed(format!("its container did not start: {why}"));
                }
                P::DockerUnavailable | P::DockerMissing => {
                    return Checked::NotYet(info.message.unwrap_or_else(|| "Docker isn't running".into()));
                }
                P::Stopped => return Checked::NotYet("its container was stopped".into()),
                P::Preparing => {}
            }
            if self.stops() || !self.lock().places.contains_key(workspace) {
                return Checked::NotYet(String::new());
            }
            // A long build holds up only its own Workspace's Agents, and the
            // message about the others.
            if started.elapsed() >= self.timing.place_max {
                let building = Place::NotReady("its container is still being made".into());
                if self.lock().places.insert(workspace.to_string(), building.clone()) != Some(building) {
                    self.update(host);
                }
            }
            std::thread::sleep(POLL);
        }
    }

    // ── Starting ──

    /// The next pane to start, its place taken. `None`: nothing is left.
    fn next(&self) -> Option<Planned> {
        let mut s = self.lock();
        loop {
            if self.stops() || s.panes.is_empty() {
                return None;
            }
            if s.starting < self.timing.places {
                let ready = (0..s.panes.len())
                    .filter(|&i| {
                        let p = &s.panes[i];
                        p.step == Step::Waiting && s.places.get(&p.workspace_id) == Some(&Place::Ready)
                    })
                    .min_by_key(|&i| s.panes[i].asked.unwrap_or(u64::MAX));
                if let Some(i) = ready {
                    s.panes[i].step = Step::Starting;
                    s.starting += 1;
                    return Some(s.panes[i].clone());
                }
            }
            s = self.changed.wait_timeout(s, POLL * 5).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Start one Agent, keep its place until it is up, and then watch whether
    /// it reopened its conversation.
    fn bring(&self, with_host: &AnyHost, p: &Planned) {
        let place = StartPlace { of: self, pane: &p.pane_id };
        let mut up = None;
        with_host(&mut |host| {
            let made = self.start(host, p);
            // Marked before the pane is given free: whoever waits for it
            // finds everything done.
            match &made {
                Ok(Some(s)) => {
                    if !s.told {
                        self.mark_busy(host, p);
                    }
                    let mut state = self.lock();
                    let m = state.news();
                    m.came_back += 1;
                    m.continued += usize::from(s.told);
                }
                Ok(None) => self.forget(host, p),
                Err(why) => self.not_started(host, std::slice::from_ref(p), why),
            }
            {
                let mut s = self.lock();
                s.panes.retain(|q| q.pane_id != p.pane_id);
                if matches!(made, Ok(Some(_))) {
                    s.started.insert(p.pane_id.clone());
                }
                self.changed.notify_all();
            }
            up = made.ok().flatten();
        });
        let started = Instant::now();
        let (mut failed, mut running) = (false, false);
        if let Some(up) = &up {
            while started.elapsed() < self.timing.place_max && !self.stops() {
                let mut state = Up::Starting;
                with_host(&mut |host| state = look(host, up));
                failed = up.resumed && matches!(state, Up::Exited | Up::StartedAfresh);
                running = state == Up::Running;
                if state != Up::Starting {
                    break;
                }
                std::thread::sleep(POLL);
            }
            if failed {
                with_host(&mut |host| self.not_reopened(host, p, up));
            }
        }
        drop(place);
        with_host(&mut |host| self.update(host));
        let Some(up) = up.filter(|up| up.resumed && !failed && !running) else { return };
        while started.elapsed() < self.timing.resume_window && !self.stops() {
            let mut state = Up::Starting;
            with_host(&mut |host| state = look(host, &up));
            if matches!(state, Up::Exited | Up::StartedAfresh) {
                return with_host(&mut |host| {
                    self.not_reopened(host, p, &up);
                    self.update(host);
                });
            }
            // Once it is in its session, an exit is the user's or its own.
            if matches!(state, Up::Gone | Up::Running) {
                return;
            }
            std::thread::sleep(POLL * 2);
        }
    }

    fn not_reopened(&self, host: &Host<'_>, p: &Planned, up: &Started) {
        // The server's own stop ends them too.
        if self.stops() || spawn::find_pane(host, &p.workspace_id, &p.pane_id).is_none() || !is_open(host, p) {
            return;
        }
        log::warn!("[restart] {}: its conversation could not be reopened", p.pane_id);
        if let Some(m) = self.lock().summary.as_mut() {
            // The Orchestrator is back, in a new conversation.
            if !host.status.resume_failed(&up.pty) {
                m.came_back = m.came_back.saturating_sub(1);
            }
            m.continued = m.continued.saturating_sub(usize::from(up.told));
        }
        self.mark(host, p, NOT_REOPENED);
    }

    /// Start `p`'s Agent. `Ok(None)`: there is nothing to start any more.
    fn start(&self, host: &Host<'_>, p: &Planned) -> Result<Option<Started>, String> {
        let Some(pane) = spawn::find_pane(host, &p.workspace_id, &p.pane_id).filter(|_| is_open(host, p) && self.is_planned(p))
        else {
            return Ok(None);
        };
        let agents = agents(host);
        let Some(def) = agent_of(&pane, &agents) else { return Ok(None) };
        if host.ptys.pty_of_pane(&p.pane_id).is_some() {
            return Ok(None);
        }
        let resume = crate::host_settings::get(host.workspaces).ok().flatten().is_none_or(|s| s.resumes_sessions());
        let session = pane.str("agentSessionId").filter(|_| resume);
        let resumed = session.and_then(|s| def.resume_form(s)).is_some();
        let spawns = shell_ok(host, &p.workspace_id);
        let argv = session
            .filter(|_| spawns && p.may_continue && p.busy == Some(Some(Work::Working)))
            .and_then(|s| def.continue_argv(s, CONTINUE_PROMPT));
        // From this write on it is never told again, also when the start
        // below fails.
        let told = argv.is_some() && interrupted::tell(host.workspaces, &p.pane_id).unwrap_or(false);
        let argv = argv.filter(|_| told);
        let plain = def.relaunch_line(None, false);
        let argv = argv.or_else(|| {
            // The Orchestrator always rides the spawn, for its fallback.
            (p.orchestrator && spawns).then(|| {
                let mut argv = def.base_argv();
                argv.extend(session.and_then(|s| def.resume_form(s)).unwrap_or_default());
                argv
            })
        });
        let task = argv.map(|argv| TaskLaunch {
            argv,
            setup: None,
            fallback: (p.orchestrator && resumed).then(|| plain.clone()),
            fallback_within_secs: (p.orchestrator && resumed).then_some(ORCHESTRATOR_FALLBACK_SECS),
        });
        let typed = task.is_none().then(|| crate::control_local::one_line(&def.relaunch_line(session, resume)));
        let start = Start {
            workspace_id: &p.workspace_id,
            pane_id: &p.pane_id,
            // The Orchestrator's folder is always its own.
            cwd: pane.str("cwd").filter(|_| !p.orchestrator),
            size: spawn::DEFAULT_SIZE,
            owner: "abundio-server",
            agent_id: task.is_some().then_some(def.id.as_str()),
            task,
            typed,
            replaces: None,
        };
        let pty = spawn::start(host, start, || Ok(())).map_err(|e| e.message)?;
        if !is_open(host, p) || !self.is_planned(p) {
            // Closed while it started. (A Profile switch leaves it on its
            // restore list, and only takes it out of the plan.)
            host.status.remove(&pty);
            let _ = host.ptys.kill(&pty);
            return Ok(None);
        }
        // Closed again meanwhile: it ended its terminal.
        if spawn::publish_pty(host, &pane.tab_id, &p.pane_id, &pty).is_err() {
            return Ok(None);
        }
        log::info!("[restart] {} is back{}", p.pane_id, if told { " and was told to continue" } else { "" });
        Ok(Some(Started { pty, resumed, told }))
    }
}

/// One of the few places to start an Agent, taken by `next`. Given back when
/// dropped, also by a panic, so the queue never stalls and nobody waits for
/// that pane.
struct StartPlace<'a> {
    of: &'a BringBack,
    pane: &'a str,
}

impl Drop for StartPlace<'_> {
    fn drop(&mut self) {
        let mut s = self.of.lock();
        s.starting -= 1;
        s.panes.retain(|p| p.pane_id != self.pane);
        s.refresh();
        self.of.changed.notify_all();
    }
}

enum Checked {
    Ready,
    NotYet(String),
    Failed(String),
}

#[derive(Debug)]
struct Started {
    pty: String,
    /// It was to go on in its own session.
    resumed: bool,
    told: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Up {
    Starting,
    /// It said which session it is in.
    Running,
    /// Its Agent exited.
    Exited,
    /// Its resume failed, and it was started plainly instead.
    StartedAfresh,
    /// Its terminal was closed.
    Gone,
}

fn look(host: &Host<'_>, up: &Started) -> Up {
    if host.status.resume_failed(&up.pty) {
        return Up::StartedAfresh;
    }
    match host.status.pane_agent(&up.pty) {
        PaneAgent::Exited => Up::Exited,
        _ if !host.ptys.is_live(&up.pty) => Up::Gone,
        PaneAgent::Running { session_id: Some(_), .. } => Up::Running,
        _ => Up::Starting,
    }
}

/// Bring back what was planned, in the background.
pub fn run(bring_back: Arc<BringBack>, with_host: AnyHost) {
    let places: Vec<String> = bring_back.lock().places.keys().cloned().collect();
    if places.is_empty() {
        return;
    }
    for ws in places {
        let (b, h) = (bring_back.clone(), with_host.clone());
        std::thread::spawn(move || b.check_place(&h, &ws));
    }
    std::thread::spawn(move || {
        while let Some(p) = bring_back.next() {
            let (b, h) = (bring_back.clone(), with_host.clone());
            std::thread::spawn(move || b.bring(&h, &p));
        }
    });
}

/// Record that the server still runs, now and then (`ServerStart::away_ms`).
pub fn keep_alive_times(run: i64, every: Duration, stopping: Arc<AtomicBool>, with_host: AnyHost) {
    std::thread::spawn(move || loop {
        std::thread::sleep(every);
        if stopping.load(Ordering::SeqCst) {
            return;
        }
        with_host(&mut |host| {
            if let Err(e) = interrupted::alive(host.workspaces, run, crate::hook_apply::now_ms()) {
                log::warn!("[restart] {e}");
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docker::FakeDocker;
    use crate::host_api::tests::{host_of, world, PID};

    #[test]
    fn a_test_changes_only_the_times_it_names() {
        let t = Timing::changed_by("retry=5, give_up=x,nonsense");
        assert_eq!(t, Timing { retry: Duration::from_millis(5), ..Default::default() });
    }

    /// A Workspace of one pane, planned.
    fn planned(w: &crate::host_api::tests::World, name: &str) -> Planned {
        let ws = w.workspaces.create(name, &format!("/no/such/{name}"), PID).unwrap();
        Planned {
            pane_id: workspace_panes(&ws.tabs)[0].id().to_string(),
            workspace_id: ws.workspace.id,
            workspace_name: name.into(),
            profile_id: PID.into(),
            profile_name: "Default".into(),
            orchestrator: false,
            name: "Claude 1".into(),
            busy: Some(Some(Work::Working)),
            may_continue: true,
            step: Step::Waiting,
            asked: None,
        }
    }

    #[test]
    fn the_summary_waits_and_then_goes_to_one_client() {
        let w = world();
        let host = host_of(&w);
        let b = BringBack::new(Timing::default(), Default::default());
        let (one, two) = (planned(&w, "a"), planned(&w, "b"));
        let id = {
            let mut s = b.lock();
            s.at = 5;
            s.news().came_back = 2;
            s.panes = vec![one.clone(), two.clone()];
            s.places = [(one.workspace_id.clone(), Place::Checking), (two.workspace_id.clone(), Place::NotReady("why".into()))].into();
            s.news().id.clone()
        };
        b.update(&host);
        assert!(!b.claim_notification(&id) && b.claim(&host, &id).is_none(), "not while Agents start");
        b.lock().places.insert(one.workspace_id.clone(), Place::NotReady("no".into()));
        b.update(&host);
        assert_eq!(b.summary(&host).unwrap().retrying.len(), 2);
        assert!(b.claim_notification(&id) && !b.claim_notification(&id));
        assert_eq!(b.claim(&host, &id).unwrap().came_back, 2);
        assert!(b.claim(&host, &id).is_none() && b.summary(&host).is_none(), "the rest has nothing to say yet");
        // One is closed, one is removed.
        b.drop_workspace(&host, &one.workspace_id);
        w.workspaces.delete(&two.workspace_id).unwrap();
        assert!(b.summary(&host).is_none() && b.lock().panes.is_empty());
    }

    /// A plan of three ready panes.
    fn three(w: &crate::host_api::tests::World) -> (BringBack, Vec<String>) {
        let b = BringBack::new(Timing::default(), Default::default());
        let panes: Vec<Planned> = ["a", "b", "c"].iter().map(|n| planned(w, n)).collect();
        let ids = panes.iter().map(|p| p.pane_id.clone()).collect();
        let mut s = b.lock();
        s.places = panes.iter().map(|p| (p.workspace_id.clone(), Place::Ready)).collect();
        s.panes = panes;
        drop(s);
        (b, ids)
    }

    #[test]
    fn a_pane_a_client_waits_for_goes_first() {
        let w = world();
        let (b, ids) = three(&w);
        let b = Arc::new(b);
        let waits: Vec<_> = [2, 1]
            .into_iter()
            .map(|i| {
                let (b2, id) = (b.clone(), ids[i].clone());
                let t = std::thread::spawn(move || b2.wait_for(&id));
                while b.lock().panes[i].asked.is_none() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                t
            })
            .collect();
        let order: Vec<String> = (0..3).map(|_| b.next().unwrap().pane_id).collect();
        assert_eq!(order, [&ids[2], &ids[1], &ids[0]].map(String::clone));
        b.lock().panes.clear();
        b.changed.notify_all();
        for t in waits {
            assert!(matches!(t.join().unwrap(), Waited::NotPlanned));
        }
    }

    #[test]
    fn a_start_that_panics_gives_its_place_back() {
        let w = world();
        let (b, _) = three(&w);
        let p = b.next().unwrap();
        let with_host: AnyHost = Arc::new(|_: &mut dyn FnMut(&Host<'_>)| panic!("on purpose"));
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| b.bring(&with_host, &p)));
        assert!(ended.is_err());
        let s = b.lock();
        assert_eq!((s.starting, s.panes.len()), (0, 2));
    }

    #[test]
    fn what_fails_after_the_notice_was_taken_is_news_again() {
        let w = world();
        let host = host_of(&w);
        let b = BringBack::new(Timing::default(), Default::default());
        let p = planned(&w, "a");
        b.lock().at = 5;
        for _ in 0..3 {
            b.not_started(&host, std::slice::from_ref(&p), "it broke");
        }
        b.update(&host);
        let first = b.summary(&host).unwrap();
        assert_eq!((first.not_started.len(), first.not_started[0].agents), (1, 3), "one line per Workspace and reason");
        assert!(b.claim(&host, &first.id).is_some());
        b.mark(&host, &p, NOT_REOPENED);
        b.update(&host);
        let then = b.summary(&host).unwrap();
        assert_eq!((then.at, then.needs_you.len(), then.phase, then.came_back), (5, 1, Phase::Done, 0));
        assert_ne!(then.id, first.id);
    }

    #[test]
    fn switched_off_or_closed_a_planned_pane_is_the_clients_again() {
        let w = world();
        let host = host_of(&w);
        let b = BringBack::new(Timing::default(), Default::default());
        let (one, two) = (planned(&w, "a"), planned(&w, "b"));
        w.workspaces.set_restore_opened(&one.workspace_id, true).unwrap();
        {
            let mut s = b.lock();
            s.panes = vec![one.clone(), two.clone()];
            s.places = [&one, &two].map(|p| (p.workspace_id.clone(), Place::Ready)).into();
        }
        assert!(b.is_planned(&one));
        // A Profile switch closes it but keeps it on the restore list.
        b.drop_workspace(&host, &one.workspace_id);
        assert!(is_open(&host, &one) && b.start(&host, &one).unwrap().is_none());
        b.drop_all(&host);
        assert_eq!(b.wait_for(&two.pane_id), Waited::NotPlanned);
        assert!(b.lock().places.is_empty() && host.control.list(|_| true).is_empty());
    }

    /// Docker that is not up yet is tried again; a container that fails is
    /// reported at once.
    #[test]
    fn a_workspace_waits_for_docker_but_not_for_a_broken_container() {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let conn = rusqlite::Connection::open(dir.path().join("t.db")).unwrap();
            crate::migrations::run_migrations(&conn).unwrap();
            crate::workspace_store::WorkspaceStore::new(conn)
        };
        let docker = Arc::new(FakeDocker::default());
        docker.answer(&["info"], false, "Cannot connect to the Docker daemon");
        let mut w = world();
        w.workspaces = open();
        w.containers = crate::container::Containers::new(
            open(),
            w.events.clone(),
            crate::container::ContainersConfig { docker: Some(docker.clone()), ..Default::default() },
        );
        w.containers.set_hook_port(4000);
        let ws = w.workspaces.create("w", &dir.path().to_string_lossy(), PID).unwrap().workspace.id;
        w.containers.set_enabled(&ws, true).unwrap();
        let b = BringBack::new(Timing::default(), Default::default());
        b.lock().places.insert(ws.clone(), Place::Checking);
        b.lock().panes.push(Planned {
            pane_id: "p".into(),
            workspace_id: ws.clone(),
            workspace_name: "w".into(),
            profile_id: PID.into(),
            profile_name: "Default".into(),
            orchestrator: false,
            name: "Claude 1".into(),
            busy: None,
            may_continue: true,
            step: Step::Waiting,
            asked: None,
        });
        let host = host_of(&w);
        assert!(matches!(b.check(&host, &ws), Checked::NotYet(_)));
        // It is up now, and cannot make the container.
        docker.answers.lock().unwrap().clear();
        docker.answer(&["info"], true, "{}");
        docker.answer(&["build"], false, "no such image");
        docker.answer(&["create"], false, "no");
        docker.answer(&["run"], false, "no");
        docker.answer(&["container", "inspect"], false, "no such container");
        assert!(matches!(b.check(&host, &ws), Checked::Failed(_)));
    }
}
