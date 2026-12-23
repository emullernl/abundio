//! What an Abundio server saves so that it can bring its Agents back after a
//! restart, whatever ended it (ADR-0101): which Agents are Working or Waiting
//! (`interrupted_agents`), which Orchestrators run (`running_orchestrators`)
//! and when the server ran (`server_runs`).
//!
//! [`start`] is the one writer of the first two while the server runs. It has
//! its own thread, so nothing is written on a PTY's reader thread or under a
//! lock of the status store. A signal only says that something changed: what
//! is saved is read from the store afterwards, so the last write is always
//! what is true now.
//!
//! A Turn that ends takes its record away at once. An Agent, session or
//! terminal that ends does so only a while later, and not once the server is
//! stopping: a stop ends the Agents too, often before the server hears of it.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;
use rusqlite::{params, OptionalExtension};

use crate::error::AbundioError;
use crate::pane_agent_saver::WithHost;
use crate::status_store::{PaneAgent, StatusStore, Work, WorkEvent, WorkSignal};
use crate::workspace_store::WorkspaceStore;

// ── The records ──

/// One saved Agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interrupted {
    pub pane_id: String,
    /// `None`: interrupted before, and never told to continue (again).
    pub work: Option<Work>,
}

pub fn all(store: &WorkspaceStore) -> Result<Vec<Interrupted>, AbundioError> {
    let conn = store.conn.lock().unwrap();
    let mut stmt = conn.prepare("SELECT pane_id, state FROM interrupted_agents")?;
    let rows = stmt.query_map([], |r| {
        let state: String = r.get(1)?;
        Ok(Interrupted {
            pane_id: r.get(0)?,
            work: match state.as_str() {
                "working" => Some(Work::Working),
                "waiting" => Some(Work::Waiting),
                _ => None,
            },
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn save(store: &WorkspaceStore, pane: &str, workspace: &str, work: Work, since: i64) -> Result<(), AbundioError> {
    let state = match work {
        Work::Working => "working",
        Work::Waiting => "waiting",
    };
    store.conn.lock().unwrap().execute(
        "INSERT INTO interrupted_agents (pane_id, workspace_id, state, since) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(pane_id) DO UPDATE SET workspace_id = ?2, state = ?3, since = ?4",
        params![pane, workspace, state, since],
    )?;
    Ok(())
}

pub fn forget(store: &WorkspaceStore, pane: &str) -> Result<(), AbundioError> {
    store.conn.lock().unwrap().execute("DELETE FROM interrupted_agents WHERE pane_id = ?1", [pane])?;
    Ok(())
}

/// Drop every record but those of `panes`.
pub fn keep_only(store: &WorkspaceStore, panes: &HashSet<String>) -> Result<(), AbundioError> {
    for row in all(store)?.iter().filter(|r| !panes.contains(&r.pane_id)) {
        forget(store, &row.pane_id)?;
    }
    Ok(())
}

/// The Agent of `pane` was Working and may be told to continue: from this
/// write on it never is again, whatever happens next. `false`: it may not.
pub fn tell(store: &WorkspaceStore, pane: &str) -> Result<bool, AbundioError> {
    let n = store
        .conn
        .lock()
        .unwrap()
        .execute("UPDATE interrupted_agents SET state = 'told' WHERE pane_id = ?1 AND state = 'working'", [pane])?;
    Ok(n == 1)
}

pub fn orchestrators(store: &WorkspaceStore) -> Result<HashSet<String>, AbundioError> {
    let conn = store.conn.lock().unwrap();
    let mut stmt = conn.prepare("SELECT pane_id FROM running_orchestrators")?;
    let rows = stmt.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Drop every running Orchestrator but those of `panes`.
pub fn keep_orchestrators(store: &WorkspaceStore, panes: &HashSet<String>) -> Result<(), AbundioError> {
    for pane in orchestrators(store)?.iter().filter(|p| !panes.contains(*p)) {
        forget_orchestrator(store, pane)?;
    }
    Ok(())
}

pub fn forget_orchestrator(store: &WorkspaceStore, pane: &str) -> Result<(), AbundioError> {
    note_orchestrator(store, pane, "", false)
}

fn note_orchestrator(store: &WorkspaceStore, pane: &str, workspace: &str, runs: bool) -> Result<(), AbundioError> {
    let conn = store.conn.lock().unwrap();
    if runs {
        conn.execute("INSERT OR REPLACE INTO running_orchestrators (pane_id, workspace_id) VALUES (?1, ?2)", [pane, workspace])?;
    } else {
        conn.execute("DELETE FROM running_orchestrators WHERE pane_id = ?1", [pane])?;
    }
    Ok(())
}

// ── The server's runs ──

/// How many runs are remembered.
const RUNS_KEPT: i64 = 50;

/// This start of the server, and what came before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerStart {
    pub id: i64,
    /// Unix milliseconds, as all times here.
    pub at: i64,
    /// The last run did not stop neatly.
    pub after_crash: bool,
    /// How long the server was away; 0 when it never ran, or when the clock
    /// went backwards.
    pub away_ms: i64,
    /// The starts after a crash within the crash window, this one included,
    /// since the last neat stop.
    pub crashes: usize,
}

/// Record a start of the server.
pub fn begin_run(store: &WorkspaceStore, now: i64, crash_window: Duration) -> Result<ServerStart, AbundioError> {
    let conn = store.conn.lock().unwrap();
    let last: Option<(i64, Option<i64>)> = conn
        .query_row("SELECT alive_at, stopped_at FROM server_runs ORDER BY id DESC LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let after_crash = matches!(last, Some((_, None)));
    let away_ms = last.map_or(0, |(alive, stopped)| (now - alive.max(stopped.unwrap_or(alive))).max(0));
    let mut crashes = usize::from(after_crash);
    if after_crash {
        let window = i64::try_from(crash_window.as_millis()).unwrap_or(i64::MAX);
        let mut stmt = conn.prepare("SELECT started_at, after_crash FROM server_runs ORDER BY id DESC")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))?;
        for row in rows {
            let (started, crashed) = row?;
            if !crashed || (now - started).abs() > window {
                break;
            }
            crashes += 1;
        }
    }
    conn.execute(
        "INSERT INTO server_runs (started_at, alive_at, after_crash) VALUES (?1, ?1, ?2)",
        params![now, after_crash],
    )?;
    let id = conn.last_insert_rowid();
    conn.execute("DELETE FROM server_runs WHERE id <= ?1", [id - RUNS_KEPT])?;
    Ok(ServerStart { id, at: now, after_crash, away_ms, crashes })
}

pub fn alive(store: &WorkspaceStore, run: i64, now: i64) -> Result<(), AbundioError> {
    store.conn.lock().unwrap().execute("UPDATE server_runs SET alive_at = ?2 WHERE id = ?1", [run, now])?;
    Ok(())
}

/// The server stops neatly. Recorded as soon as it is asked to.
pub fn stopped(store: &WorkspaceStore, run: i64, now: i64) -> Result<(), AbundioError> {
    store.conn.lock().unwrap().execute("UPDATE server_runs SET stopped_at = ?2 WHERE id = ?1", [run, now])?;
    Ok(())
}

// ── The saver ──

/// The panes whose record is of a Turn from before the restart: it stays as
/// it is until the Agent starts a new Turn or exits, or the user has seen it.
#[derive(Default)]
pub struct Held(Mutex<HashSet<String>>);

impl Held {
    pub fn hold(&self, pane: &str) {
        self.0.lock().unwrap().insert(pane.to_string());
    }
    /// Whether it was held.
    pub fn release(&self, pane: &str) -> bool {
        self.0.lock().unwrap().remove(pane)
    }
    fn has(&self, pane: &str) -> bool {
        self.0.lock().unwrap().contains(pane)
    }
}

#[derive(Clone)]
struct PaneOf {
    pane: String,
    workspace: String,
    orchestrator: bool,
}

struct Saver {
    status: Arc<StatusStore>,
    held: Arc<Held>,
    stopping: Arc<AtomicBool>,
    with_host: WithHost,
    delay: Duration,
    panes: HashMap<String, PaneOf>,
    /// Which PTY each pane's records are of.
    current: HashMap<String, String>,
    saved: HashMap<String, Work>,
    running: HashSet<String>,
    ending: HashSet<String>,
    due: HashMap<String, Instant>,
}

/// Start saving, for the life of the server.
pub fn start(status: Arc<StatusStore>, held: Arc<Held>, delay: Duration, stopping: Arc<AtomicBool>, with_host: WithHost) {
    let (tx, signals) = crossbeam_channel::unbounded();
    status.on_work_signal(tx);
    let mut saver = Saver {
        status,
        held,
        stopping,
        with_host,
        delay,
        panes: HashMap::new(),
        current: HashMap::new(),
        saved: HashMap::new(),
        running: HashSet::new(),
        ending: HashSet::new(),
        due: HashMap::new(),
    };
    std::thread::spawn(move || loop {
        let next = match saver.due.values().min() {
            Some(due) => signals.recv_deadline(*due),
            None => signals.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(signal) => saver.take(&signal),
            Err(RecvTimeoutError::Timeout) => saver.settle(),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    });
}

impl Saver {
    /// The pane a PTY was started for. Kept, since an ended PTY no longer
    /// says.
    fn pane_of(&mut self, pty: &str) -> Option<PaneOf> {
        if let Some(p) = self.panes.get(pty) {
            return Some(p.clone());
        }
        let mut found = None;
        (self.with_host)(&mut |host| {
            let Some((workspace, pane)) = host.ptys.pane_of_pty(pty) else { return };
            let kind = host.workspaces.kind_of(&workspace).ok().flatten();
            found = Some(PaneOf { pane, workspace, orchestrator: kind.as_deref() == Some("orchestrator") });
        });
        let found = found?;
        self.panes.insert(pty.to_string(), found.clone());
        self.current.insert(found.pane.clone(), pty.to_string());
        Some(found)
    }

    fn is_live(&self, pty: &str) -> bool {
        let mut live = false;
        (self.with_host)(&mut |host| live = host.ptys.is_live(pty));
        live
    }

    fn write(&self, what: &str, f: &dyn Fn(&WorkspaceStore) -> Result<(), AbundioError>) {
        // Read as late as can be. Once stopping, what ends ends with it.
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        (self.with_host)(&mut |host| {
            if let Err(e) = f(host.workspaces) {
                log::warn!("[restart] {what}: what its Agent is at cannot be saved: {e}");
            }
        });
    }

    fn take(&mut self, signal: &WorkSignal) {
        let pty = signal.pty_id.as_str();
        let Some(p) = self.pane_of(pty) else { return };
        if self.current.get(&p.pane).is_some_and(|c| c != pty) {
            // The pane runs another one by now.
            self.panes.remove(pty);
            return;
        }
        if signal.what == WorkEvent::TurnStarted {
            self.held.release(&p.pane);
            self.ending.remove(pty);
        }
        // Until it settles, or a new Turn starts, what stops is not believed.
        if signal.what == WorkEvent::Ended {
            self.ending.insert(pty.to_string());
        }
        let runs = matches!(self.status.pane_agent(pty), PaneAgent::Running { .. });
        if p.orchestrator && runs && self.running.insert(p.pane.clone()) {
            self.write(&p.pane, &|s| note_orchestrator(s, &p.pane, &p.workspace, true));
        }
        let held = self.held.has(&p.pane);
        match self.status.work(pty).filter(|_| !held) {
            Some((work, since)) => {
                if self.saved.get(&p.pane) != Some(&work) {
                    let since = since.filter(|_| work == Work::Working).unwrap_or_else(crate::hook_apply::now_ms);
                    self.write(&p.pane, &|s| save(s, &p.pane, &p.workspace, work, since));
                    self.saved.insert(p.pane.clone(), work);
                }
            }
            None if self.ending.contains(pty) => {}
            None if !held && self.saved.remove(&p.pane).is_some() => {
                self.write(&p.pane, &|s| forget(s, &p.pane));
            }
            None => {}
        }
        if signal.what == WorkEvent::Ended {
            self.due.insert(pty.to_string(), Instant::now() + self.delay);
        }
    }

    /// Believe the ends that came a while ago.
    fn settle(&mut self) {
        let now = Instant::now();
        let due: Vec<String> = self.due.iter().filter(|(_, at)| **at <= now).map(|(p, _)| p.clone()).collect();
        for pty in due {
            self.due.remove(&pty);
            let Some(p) = self.panes.get(&pty).cloned() else { continue };
            let live = self.is_live(&pty);
            if self.current.get(&p.pane) == Some(&pty) {
                let agent = self.status.pane_agent(&pty);
                let gone = !live || agent == PaneAgent::Exited;
                if gone && self.running.remove(&p.pane) {
                    self.write(&p.pane, &|s| note_orchestrator(s, &p.pane, &p.workspace, false));
                }
                let over = if self.held.has(&p.pane) { gone } else { !live || self.status.work(&pty).is_none() };
                if over {
                    self.held.release(&p.pane);
                    self.saved.remove(&p.pane);
                    self.write(&p.pane, &|s| forget(s, &p.pane));
                }
                if !live {
                    self.current.remove(&p.pane);
                }
            }
            self.ending.remove(&pty);
            if !live {
                self.panes.remove(&pty);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_api::tests::{host_of, world, World, PID};
    use crate::status_machine::{Mode, StatusConfig, StatusEvent, Transition};

    const MIN: i64 = 60_000;
    const WINDOW: Duration = Duration::from_secs(600);

    fn store() -> WorkspaceStore {
        world().workspaces
    }

    #[test]
    fn time_away_counts_from_the_last_sign_of_life() {
        let s = store();
        let first = begin_run(&s, 1000, WINDOW).unwrap();
        assert_eq!((first.after_crash, first.away_ms, first.crashes), (false, 0, 0), "never ran before");
        alive(&s, first.id, 5000).unwrap();
        let second = begin_run(&s, 9000, WINDOW).unwrap();
        assert_eq!((second.after_crash, second.away_ms, second.crashes), (true, 4000, 1));
        stopped(&s, second.id, 20_000).unwrap();
        let third = begin_run(&s, 21_000, WINDOW).unwrap();
        assert_eq!((third.after_crash, third.away_ms, third.crashes), (false, 1000, 0));
        // The clock went back.
        assert_eq!(begin_run(&s, 100, WINDOW).unwrap().away_ms, 0);
    }

    #[test]
    fn only_crashes_close_together_count_and_a_neat_stop_ends_the_count() {
        let s = store();
        let crashes = |at: i64| begin_run(&s, at * MIN, WINDOW).unwrap();
        assert_eq!([0, 1, 2, 3].map(|m| crashes(m).crashes), [0, 1, 2, 3]);
        // It ran for more than ten minutes.
        assert_eq!(crashes(20).crashes, 1);
        let last = crashes(21);
        assert_eq!(last.crashes, 2);
        stopped(&s, last.id, 22 * MIN).unwrap();
        assert_eq!([22, 23].map(|m| crashes(m).crashes), [0, 1]);
    }

    fn with_pane() -> (Arc<World>, String, String) {
        let w = world();
        let ws = w.workspaces.create("w", &std::env::temp_dir().to_string_lossy(), PID).unwrap();
        let pane = crate::control_local::workspace_panes(&ws.tabs)[0].id().to_string();
        (Arc::new(w), ws.workspace.id, pane)
    }

    #[test]
    fn an_agent_is_told_once() {
        let (w, ws, pane) = with_pane();
        let s = &w.workspaces;
        save(s, &pane, &ws, Work::Waiting, 1).unwrap();
        assert!(!tell(s, &pane).unwrap(), "one that waits is never told");
        save(s, &pane, &ws, Work::Working, 2).unwrap();
        assert!(tell(s, &pane).unwrap() && !tell(s, &pane).unwrap());
        assert_eq!(all(s).unwrap(), [Interrupted { pane_id: pane.clone(), work: None }]);
        s.delete(&ws).unwrap();
        assert_eq!(all(s).unwrap(), [], "a removed Workspace takes its records along");
    }

    /// What the server saves as an Agent works, and what it does not once it
    /// stops.
    #[test]
    fn the_record_follows_the_agent_until_the_server_stops() {
        let (w, ws, pane) = with_pane();
        let status = Arc::new(StatusStore::default());
        let (held, stopping) = (Arc::new(Held::default()), Arc::new(AtomicBool::new(false)));
        let of = w.clone();
        start(status.clone(), held.clone(), Duration::from_millis(150), stopping.clone(), Box::new(move |f| f(&host_of(&of))));
        w.ptys.start_for_test("pty", &ws, &pane);
        let config = StatusConfig::default();
        let hook = |transition, turn| {
            let event = StatusEvent::Hook { transition, now: 7, starts_turn: Some(turn) };
            status.apply_from_host("pty", event, &config);
        };
        let saved = |want: Option<Option<Work>>| {
            let begun = Instant::now();
            loop {
                let now = all(&w.workspaces).unwrap().first().map(|r| r.work);
                if now == want {
                    return;
                }
                assert!(begun.elapsed() < Duration::from_secs(5), "{now:?}, not {want:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        status.init("pty", Some(Mode::Agent));
        hook(Transition::Working, true);
        saved(Some(Some(Work::Working)));
        hook(Transition::Waiting, false);
        saved(Some(Some(Work::Waiting)));
        hook(Transition::Ready, false);
        saved(None);
        // A Turn from before the restart stays until the next one starts.
        save(&w.workspaces, &pane, &ws, Work::Working, 1).unwrap();
        assert!(tell(&w.workspaces, &pane).unwrap());
        held.hold(&pane);
        hook(Transition::Idle, false);
        std::thread::sleep(Duration::from_millis(50));
        saved(Some(None));
        hook(Transition::Working, true);
        saved(Some(Some(Work::Working)));
        // Its session ends: not believed at once, but after a while.
        status.session_ending("pty");
        hook(Transition::Idle, false);
        std::thread::sleep(Duration::from_millis(50));
        saved(Some(Some(Work::Working)));
        std::thread::sleep(Duration::from_millis(150));
        saved(None);
        // The server stops, and ends it.
        hook(Transition::Working, true);
        saved(Some(Some(Work::Working)));
        status.session_ending("pty");
        hook(Transition::Idle, false);
        stopping.store(true, Ordering::SeqCst);
        status.exit_update("pty", Some(1), &config);
        std::thread::sleep(Duration::from_millis(300));
        saved(Some(Some(Work::Working)));
    }
}
