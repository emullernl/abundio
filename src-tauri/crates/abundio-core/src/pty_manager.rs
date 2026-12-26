use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use std::thread;

use crossbeam_channel::{self, Receiver, Sender};
use dashmap::DashMap;
use portable_pty::{native_pty_system, CommandBuilder, PtySize};

use crate::error::AbundioError;
use crate::event_sink::{Events, EventsExt};
use crate::events::{PtyActivity, PtyStatus};
use crate::process_monitor;
use crate::pty_redraw::{Redraw, Sizer};
use crate::recordings::{Recording, Recordings};
use crate::shell_env;

/// What a spawn needs from the rest of the app, passed in rather than looked
/// up through Tauri state so the PTY manager works without Tauri (an Abundio
/// server, tests).
pub struct SpawnDeps<'a> {
    pub events: Events,
    /// The hook server's port and token, placed in the child's environment.
    pub hook_env: Option<HookEnv>,
    /// Where the Workspace's injected Environment Bundle is read from.
    pub env_store: Option<&'a crate::env_vars::EnvVarStore>,
    /// A **Container workspace**'s pane (ADR-0071): the child is `docker
    /// exec` into this container, and every path and hook address in its
    /// environment is the container's.
    pub container: Option<crate::container::ExecTarget>,
}

/// The hook server's address as a PTY sees it.
#[derive(Clone)]
pub struct HookEnv {
    pub port: u16,
    pub token: String,
}

/// Commands sent from the main thread to a PTY's dedicated thread.
pub(crate) enum PtyCommand {
    Write(Vec<u8>),
    Resize(u16, u16),
    /// Send SIGWINCH to the PTY's foreground process group without changing
    /// its size, so the program running there redraws its screen (Unix; see
    /// `pty_redraw.rs`).
    Signal,
    Kill,
}

/// Metadata stored in the registry for each PTY.
struct PtyEntry {
    tx: Sender<PtyCommand>,
    #[allow(dead_code)]
    alive: Arc<AtomicBool>,
    /// The PTY's screen as text (ADR-0063), fed by its reader thread.
    screen: Arc<Mutex<crate::screen::Screen>>,
    sizer: Arc<Sizer>,
    /// Where its output goes.
    events: Events,
    /// What its output is saved to.
    recording: Recording,
}

impl PtyEntry {
    /// A PTY with no process behind it.
    #[cfg(test)]
    fn for_test(tx: Sender<PtyCommand>, alive: Arc<AtomicBool>) -> Self {
        let screen = Arc::new(Mutex::new(crate::screen::Screen::new(80, 24, 100)));
        PtyEntry {
            sizer: Arc::new(Sizer::new(tx.clone(), alive.clone(), screen.clone(), 80, 24)),
            tx,
            alive,
            screen,
            events: Arc::new(crate::event_sink::RecordingSink::default()),
            recording: Recording::default(),
        }
    }
}

/// What [`PtyManager::clear_pane`] did.
#[derive(Debug)]
pub struct ClearedPane {
    /// The PTY whose screen was cleared, in every Window too. `None`: the
    /// pane has none here, so only its saved text was removed.
    pub pty_id: Option<String>,
    /// A full-screen program runs in it (the alternate screen).
    pub full_screen: bool,
    /// Whether the saved text is gone. The screens are cleared either way.
    pub saved: Result<(), AbundioError>,
}

/// A **New task** launch: the Agent's argv (the resolved Task prompt is one
/// element of it) and optional **Worktree setup commands** to run first.
/// Spawned through `shell -c` with the argv as positional parameters, so the
/// prompt never passes through a shell parser. See ADR-0042.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskLaunch {
    pub argv: Vec<String>,
    #[serde(default)]
    pub setup: Option<String>,
    /// The Agent's plain launch line, run instead when `argv` (a session
    /// resume) exits non-zero within `fallback_within_secs`: "nothing to
    /// resume". Only the Orchestrator uses it (ADR-0057). A launch line, as
    /// typed at a prompt on every other path, so the script `eval`s it.
    #[serde(default)]
    pub fallback: Option<String>,
    #[serde(default)]
    pub fallback_within_secs: Option<u32>,
}

/// Which Workspace a live PTY belongs to.
///
/// Recorded at spawn so the `abundio-env` helper can resolve a Bundle from
/// nothing but `ABUNDIO_PTY_ID`. That is what stops a pane asking for another
/// Workspace's variables: the Workspace is derived from the pty id, never taken
/// from the request body. See `hook_server.rs`.
#[derive(Clone, Debug)]
pub struct SpawnContext {
    pub workspace_id: String,
    /// Main-worktree Workspace this pane inherits from, if any.
    pub inherit_from: Option<String>,
    /// The pane it was started for (the spawn's `log_id`).
    pub pane: Option<String>,
}

/// Told when a PTY ends: its id and exit code (`None` when killed).
pub type ExitListener = Arc<dyn Fn(&str, Option<u32>) + Send + Sync>;

/// Told when a PTY's terminal title changes: its id and the new title.
pub type TitleListener = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Told what a PTY's shell reported on the shell-integration channel.
pub type ShellListener = Arc<dyn Fn(&str, Vec<crate::shell_integration::ShellCommand>) + Send + Sync>;

/// Told of each Program status a PTY's program announced.
pub type ProgramStatusListener = Arc<dyn Fn(&str, crate::program_status::ProgramStatus) + Send + Sync>;

/// Told of each Progress status a PTY's program announced.
pub type ProgressListener = Arc<dyn Fn(&str, crate::progress_status::Progress) + Send + Sync>;

/// Told of each read of a PTY's output (its length), or of input written
/// to it (the bytes).
pub type BytesListener = Arc<dyn Fn(&str, &[u8]) + Send + Sync>;

/// Told that a PTY's program was asked to draw its screen again.
pub type RedrawListener = Arc<dyn Fn(&str) + Send + Sync>;

/// What a PTY's own output says of its pane, read where it runs, so Agent
/// control can describe the pane with no app connected (ADR-0100).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PtyFacts {
    pub title: Option<String>,
    pub cwd: Option<String>,
    /// The command running at the shell's prompt; empty when it has no text.
    pub command: Option<String>,
    /// The shell integration has reported in.
    pub shell_integration_seen: bool,
}

/// Told of each read of a PTY's output (`feed` gets the bytes; `None` once the
/// PTY has ended). Returns whether to keep listening.
pub type OutputTap = Box<dyn FnMut(Option<&[u8]>) -> bool + Send>;

/// What hears a PTY's output and input besides its Windows (see
/// `on_title`, `on_shell`, `on_program_status`, `on_progress`, `on_output`, `on_input`). Set once, at startup.
#[derive(Default)]
struct OutputListeners {
    title: std::sync::OnceLock<TitleListener>,
    shell: std::sync::OnceLock<ShellListener>,
    program: std::sync::OnceLock<ProgramStatusListener>,
    progress: std::sync::OnceLock<ProgressListener>,
    output: std::sync::OnceLock<BytesListener>,
    input: std::sync::OnceLock<BytesListener>,
    redraw: std::sync::OnceLock<RedrawListener>,
    /// See [`PtyManager::pty_facts`].
    facts: DashMap<String, PtyFacts>,
    /// See [`PtyManager::tap_output`].
    taps: DashMap<String, Mutex<Vec<OutputTap>>>,
}

impl OutputListeners {
    fn note_shell(&self, pty_id: &str, commands: &[crate::shell_integration::ShellCommand]) {
        use crate::shell_integration::ShellCommand;
        let Some(mut f) = self.facts.get_mut(pty_id) else { return };
        f.shell_integration_seen = true;
        for c in commands {
            match c {
                ShellCommand::Cwd { path } if !path.is_empty() => f.cwd = Some(path.clone()),
                ShellCommand::Cwd { .. } | ShellCommand::ResumeFailed => {}
                ShellCommand::CommandStart { command_text } => {
                    f.command = Some(command_text.clone().unwrap_or_default());
                }
                ShellCommand::CommandEnd { .. } => f.command = None,
            }
        }
    }

    fn feed_taps(&self, pty_id: &str, bytes: Option<&[u8]>) {
        let empty = match self.taps.get(pty_id) {
            Some(taps) => {
                let mut taps = taps.lock().unwrap_or_else(|e| e.into_inner());
                taps.retain_mut(|tap| tap(bytes) && bytes.is_some());
                taps.is_empty()
            }
            None => return,
        };
        if empty {
            self.taps.remove_if(pty_id, |_, taps| taps.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
        }
    }
}

pub struct PtyManager {
    entries: DashMap<String, PtyEntry>,
    spawn_contexts: DashMap<String, SpawnContext>,
    /// pty id → label of the Window that spawned it, so closing a Window can
    /// kill its PTYs. React cleanup never runs when a webview is destroyed, so
    /// without this every shell and Agent of a closed Window ran until quit.
    owner_windows: DashMap<String, String>,
    /// Per-PTY **Agent control** tokens (ADR-0054), issued at spawn.
    control_tokens: Arc<crate::control_protocol::ControlTokens>,
    /// Scrollback lines each PTY's screen keeps: the terminal setting.
    scrollback: AtomicUsize,
    /// See [`PtyManager::on_exit`].
    exit_listener: Arc<std::sync::OnceLock<ExitListener>>,
    /// See [`PtyManager::on_title`] and [`PtyManager::on_shell`].
    output_listeners: Arc<OutputListeners>,
    /// Each Client's size for each PTY: the last to act sizes it (phase 9).
    pub sizes: crate::pty_sizes::PtySizes,
    /// Pane (a spawn's `log_id`) → the PTY last started for it. A pane has
    /// at most one running PTY (ADR-0096); see [`PtyManager::spawn_once`].
    pane_ptys: DashMap<String, String>,
    /// One lock per pane, held over "does it run one? else start one".
    pane_locks: DashMap<String, Arc<Mutex<()>>>,
    /// What is saved of each pane's terminal.
    pub recordings: Recordings,
}

/// What [`PtyManager::spawn_once`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneSpawn {
    /// Started this PTY.
    Spawned(String),
    /// Started nothing: the pane already runs this PTY.
    Attached(String),
}

impl PaneSpawn {
    pub fn pty_id(&self) -> &str {
        match self {
            PaneSpawn::Spawned(id) | PaneSpawn::Attached(id) => id,
        }
    }
}

impl PtyManager {
    pub fn new() -> Self {
        Self {
            entries: DashMap::new(),
            spawn_contexts: DashMap::new(),
            owner_windows: DashMap::new(),
            control_tokens: Default::default(),
            exit_listener: Arc::new(std::sync::OnceLock::new()),
            output_listeners: Arc::default(),
            scrollback: AtomicUsize::new(crate::screen::DEFAULT_SCROLLBACK),
            sizes: Default::default(),
            pane_ptys: DashMap::new(),
            pane_locks: DashMap::new(),
            recordings: Recordings::default(),
        }
    }

    /// Start a pane's PTY at most once (ADR-0096). Every Client showing a
    /// Profile starts its panes by itself (after an Abundio server restart,
    /// all at once), so the check and the start are one step, under a lock
    /// of that pane's own:
    ///
    /// - the pane runs a PTY that is not `replaces`: start nothing, and the
    ///   caller attaches to that one;
    /// - it runs `replaces` (a deliberate restart): kill it, then start;
    /// - it runs none (never started, exited or killed): start.
    ///
    /// `spawn` starts the PTY; it runs only when this call starts one, so
    /// whatever it does after the start (killing it again for a Client that
    /// went away) never touches a PTY someone else started. Without a `pane`
    /// nothing is checked. Different panes never wait for each other, and a
    /// failed start leaves the pane free.
    pub fn spawn_once(
        &self,
        pane: Option<&str>,
        replaces: Option<&str>,
        spawn: impl FnOnce() -> Result<String, AbundioError>,
    ) -> Result<PaneSpawn, AbundioError> {
        let Some(pane) = pane else { return spawn().map(PaneSpawn::Spawned) };
        let lock = self.pane_locks.entry(pane.to_string()).or_default().clone();
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let running = self.pane_ptys.get(pane).map(|id| id.clone()).filter(|id| self.is_live(id));
        // An exited PTY is forgotten here; a killed one already was (`kill`).
        if running.is_none() {
            self.pane_ptys.remove(pane);
        }
        if let Some(running) = running {
            if replaces != Some(running.as_str()) {
                return Ok(PaneSpawn::Attached(running));
            }
            self.kill(&running)?;
        }
        let pty_id = spawn()?;
        self.pane_ptys.insert(pane.to_string(), pty_id.clone());
        Ok(PaneSpawn::Spawned(pty_id))
    }

    /// Run `f` with the pane a PTY was started for and its Workspace, while
    /// that PTY still runs and is still the pane's own: the pane's lock is
    /// held, so no restart comes between (one under way is waited for).
    /// `None`, and nothing run, otherwise. `f` must not start or wait for a
    /// PTY of that pane.
    pub fn with_current_pane<R>(&self, pty_id: &str, f: impl FnOnce(&str, &str) -> R) -> Option<R> {
        let SpawnContext { workspace_id, pane, .. } = self.spawn_context(pty_id)?;
        let pane = pane?;
        let lock = self.pane_locks.get(&pane)?.clone();
        let result = {
            let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
            let current = self.pane_ptys.get(&pane).is_some_and(|id| id.as_str() == pty_id);
            (current && self.is_live(pty_id)).then(|| f(&workspace_id, &pane))
        };
        drop(lock);
        // Killed meanwhile: `kill` left the lock because it was in use here.
        if !self.pane_ptys.contains_key(&pane) {
            self.pane_locks.remove_if(&pane, |_, lock| Arc::strong_count(lock) == 1);
        }
        result
    }

    /// A running PTY of `pane` with no process behind it.
    #[cfg(test)]
    pub(crate) fn start_for_test(&self, pty_id: &str, workspace_id: &str, pane: &str) {
        let (tx, _rx) = crossbeam_channel::unbounded();
        self.entries.insert(pty_id.into(), PtyEntry::for_test(tx, Arc::new(AtomicBool::new(true))));
        self.spawn_contexts.insert(
            pty_id.into(),
            SpawnContext { workspace_id: workspace_id.into(), inherit_from: None, pane: Some(pane.into()) },
        );
        self.pane_locks.entry(pane.into()).or_default();
        self.pane_ptys.insert(pane.into(), pty_id.into());
    }

    /// The PTY a pane runs now, if any.
    pub fn pty_of_pane(&self, pane: &str) -> Option<String> {
        self.pane_ptys.get(pane).map(|id| id.clone()).filter(|id| self.is_live(id))
    }

    /// Keep `lines` of scrollback in every PTY's screen, now and from now on.
    pub fn set_scrollback(&self, lines: usize) {
        self.scrollback.store(lines, Ordering::Relaxed);
        for entry in self.entries.iter() {
            if let Ok(mut screen) = entry.screen.lock() {
                screen.set_scrollback(lines);
            }
        }
    }

    /// The text of a PTY's screen (`abundio pane read`), read from its Rust
    /// emulator. See `screen::Screen::read`.
    /// Hand `send` the bytes that draw this PTY's screen again (phase 9
    /// skip-ahead), while its output is held back: the PTY's reader sends
    /// output under the same lock, so nothing is sent between the snapshot
    /// and `send`. `send` must not touch this PTY's screen. `false`: no
    /// such PTY.
    pub fn with_screen_snapshot(&self, pty_id: &str, send: &mut dyn FnMut(Vec<u8>)) -> bool {
        let Some(entry) = self.entries.get(pty_id) else { return false };
        let screen = entry.screen.clone();
        drop(entry);
        let Ok(screen) = screen.lock() else { return false };
        send(screen.snapshot());
        true
    }

    /// **Clear Terminal** (ADR-0099): remove a pane's old text for good, from
    /// its live screen, what is saved of it and every Window. The PTY's
    /// reader saves, draws and sends each read of output under the lock of
    /// its screen, so all of it is either before the clear in every copy, or
    /// after it. No output listener hears of it: it is not the program's.
    ///
    /// The pane's PTY may have exited. Asking the program to draw again is
    /// the caller's, who knows whether an Agent runs in it.
    pub fn clear_pane(&self, pane: &str) -> ClearedPane {
        let lock = self.pane_locks.entry(pane.to_string()).or_default().clone();
        let cleared = {
            // No restart of the pane comes between.
            let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
            let pty_id = self.pane_ptys.get(pane).map(|id| id.clone());
            let entry = pty_id.as_ref().and_then(|id| {
                self.entries.get(id).map(|e| (e.screen.clone(), e.events.clone(), e.recording.clone()))
            });
            match (pty_id, entry) {
                (Some(pty_id), Some((screen, events, recording))) => {
                    let mut screen = screen.lock().unwrap_or_else(|e| e.into_inner());
                    screen.clear();
                    let drawn = screen.snapshot();
                    let mark = crate::screen_snapshot::RESYNC_MARK.len();
                    let saved = self.recordings.replace(pane, &recording, &drawn[mark..]);
                    events.pty_output(&pty_id, &drawn);
                    ClearedPane { pty_id: Some(pty_id), full_screen: screen.is_alternate(), saved }
                }
                _ => ClearedPane { pty_id: None, full_screen: false, saved: self.recordings.start_fresh(pane) },
            }
        };
        drop(lock);
        if !self.pane_ptys.contains_key(pane) {
            self.pane_locks.remove_if(pane, |_, lock| Arc::strong_count(lock) == 1);
        }
        cleared
    }

    /// Which of `pty_ids` still run here: a Window loading its layouts
    /// reattaches to these and starts the rest afresh (phase 9: a second
    /// app, or a Window reloaded after a reconnect, on a Host).
    pub fn alive(&self, pty_ids: &[String]) -> Vec<String> {
        pty_ids.iter().filter(|id| self.entries.contains_key(id.as_str())).cloned().collect()
    }

    /// The PTYs started in these Workspaces (a Host's Profile being deleted).
    pub fn ptys_of_workspaces(&self, workspace_ids: &std::collections::HashSet<String>) -> Vec<String> {
        self.spawn_contexts
            .iter()
            .filter(|e| workspace_ids.contains(&e.value().workspace_id))
            .map(|e| e.key().clone())
            .collect()
    }

    /// The Workspace a PTY was started in.
    pub fn workspace_of(&self, pty_id: &str) -> Option<String> {
        self.spawn_contexts.get(pty_id).map(|c| c.workspace_id.clone())
    }

    pub fn read_screen(
        &self,
        pty_id: &str,
        visible: bool,
        lines: Option<usize>,
    ) -> Result<Vec<String>, AbundioError> {
        let entry = self
            .entries
            .get(pty_id)
            .ok_or_else(|| AbundioError::NotFound(format!("PTY not found: {}", pty_id)))?;
        let screen = entry
            .screen
            .lock()
            .map_err(|_| AbundioError::Pty("screen lock poisoned".into()))?;
        Ok(screen.read(visible, lines))
    }

    /// The input modes the program in a PTY has turned on.
    /// What the PTY's output has said of its pane so far; `None` for a PTY
    /// not started here.
    pub fn pty_facts(&self, pty_id: &str) -> Option<PtyFacts> {
        self.output_listeners.facts.get(pty_id).map(|f| f.clone())
    }

    /// Hear the PTY's output from now on, with no Window in between. `false`
    /// when it is not running.
    pub fn tap_output(&self, pty_id: &str, tap: OutputTap) -> bool {
        self.output_listeners
            .taps
            .entry(pty_id.to_string())
            .or_default()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(tap);
        if self.is_live(pty_id) {
            return true;
        }
        self.output_listeners.feed_taps(pty_id, None);
        false
    }

    /// Type `line` and Enter (more lines apart by `\r`) into a PTY just started, once its shell has
    /// reported in (or after five seconds, for a shell that never does), on a
    /// thread of its own.
    pub fn type_when_ready(&self, pty_id: &str, line: &str) {
        let Some(tx) = self.entries.get(pty_id).map(|e| e.tx.clone()) else { return };
        let (listeners, id) = (self.output_listeners.clone(), pty_id.to_string());
        let bytes = format!("{line}\r").into_bytes();
        thread::spawn(move || {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(5) {
                match listeners.facts.get(&id).map(|f| f.shell_integration_seen) {
                    Some(true) => break,
                    Some(false) => thread::sleep(Duration::from_millis(50)),
                    None => return,
                }
            }
            if let Some(listener) = listeners.input.get() {
                listener(&id, &bytes);
            }
            let _ = tx.send(PtyCommand::Write(bytes));
        });
    }

    /// The PTY's size now, as (columns, rows).
    pub fn size_of(&self, pty_id: &str) -> Option<(u16, u16)> {
        Some(self.entries.get(pty_id)?.sizer.size())
    }

    pub fn input_modes(&self, pty_id: &str) -> Option<crate::screen::InputModes> {
        let entry = self.entries.get(pty_id)?;
        let screen = entry.screen.lock().ok()?;
        Some(screen.modes())
    }

    /// The Window that spawned a PTY (its label).
    pub fn owner_window(&self, pty_id: &str) -> Option<String> {
        self.owner_windows.get(pty_id).map(|e| e.clone())
    }

    /// Whether a PTY with this id is running (spawned, not exited or killed).
    pub fn is_live(&self, pty_id: &str) -> bool {
        self.entries
            .get(pty_id)
            .is_some_and(|e| e.alive.load(Ordering::Relaxed))
    }

    pub fn control_tokens(&self) -> &crate::control_protocol::ControlTokens {
        &self.control_tokens
    }

    /// The Workspace a live PTY belongs to, or `None` if the pty id is unknown
    /// (already exited, or spawned before a workspace id was available).
    pub fn spawn_context(&self, pty_id: &str) -> Option<SpawnContext> {
        self.spawn_contexts.get(pty_id).map(|e| e.clone())
    }

    /// The Workspace and pane a PTY was started for.
    pub fn pane_of_pty(&self, pty_id: &str) -> Option<(String, String)> {
        let context = self.spawn_contexts.get(pty_id)?;
        Some((context.workspace_id.clone(), context.pane.clone()?))
    }

    /// Spawn a new PTY in a dedicated OS thread.
    ///
    /// - `cwd`: working directory for the shell
    /// - `command`: optional command to run instead of the default shell
    /// - `cols`, `rows`: initial terminal size
    /// - `log_id`: optional stable identifier for the PTY output log file
    /// - `workspace_id` / `inherit_from_workspace_id`: which Workspace's
    ///   injected Bundle to place in the child's environment. The second is the
    ///   main-worktree Workspace for a linked worktree; worktree grouping is
    ///   derived in the frontend and is not recomputed here.
    ///
    /// Returns the PTY ID.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        &self,
        deps: SpawnDeps<'_>,
        owner_window: &str,
        cwd: &str,
        command: Option<&str>,
        shell: Option<&str>,
        cols: u16,
        rows: u16,
        log_id: Option<&str>,
        pty_id: Option<&str>,
        workspace_name: Option<&str>,
        window_label: Option<&str>,
        workspace_id: Option<&str>,
        inherit_from_workspace_id: Option<&str>,
        task: Option<&TaskLaunch>,
    ) -> Result<String, AbundioError> {
        if let Some(t) = task {
            if t.argv.is_empty() {
                return Err(AbundioError::Pty("New task: empty agent command".into()));
            }
        }
        let pty_id = pty_id
            .map(|s| s.to_string())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        let pty_system = native_pty_system();
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };

        let pair = pty_system
            .openpty(size)
            .map_err(|e| AbundioError::Pty(e.to_string()))?;

        let container = deps.container.clone();
        let shell = match shell {
            _ if container.is_some() => container.as_ref().map(|c| c.shell.clone()).unwrap_or_default(),
            Some(s) if Path::new(s).exists() => s.to_string(),
            Some(s) => {
                let fallback = shell_env::default_shell();
                deps.events.broadcast(
                    &format!("pty-status-{}", pty_id),
                    PtyStatus::ShellNotFound {
                        configured: s.to_string(),
                        fallback: fallback.clone(),
                    },
                );
                fallback
            }
            None => shell_env::default_shell(),
        };
        let shell_type = detect_shell_type(&shell);
        let integration_dir = if container.is_some() {
            PathBuf::from(crate::container::INTEGRATION_DIR)
        } else {
            shell_integration_dir()
        };
        if task.is_some() && !matches!(shell_type, ShellType::Zsh | ShellType::Bash) {
            return Err(AbundioError::Pty(format!(
                "New task needs zsh or bash as the terminal shell (this one is {shell}). \
                 Change it in Settings \u{25B8} Terminal, or start the agent with New agent."
            )));
        }

        let mut cmd = if let Some(command) = command {
            let parts: Vec<&str> = command.split_whitespace().collect();
            let mut cmd = CommandBuilder::new(parts[0]);
            for arg in &parts[1..] {
                cmd.arg(arg);
            }
            cmd
        } else {
            let mut cmd = CommandBuilder::new(&shell);
            match shell_type {
                ShellType::Zsh => {
                    cmd.args(["-l", "-i"]);
                    // Redirect ZDOTDIR so zsh loads our wrapper .zshrc
                    // Inside a container the user's zsh config is the
                    // container home's, never the Host's.
                    let original_zdotdir = if container.is_some() {
                        String::new()
                    } else {
                        std::env::var("ZDOTDIR").unwrap_or_default()
                    };
                    cmd.env("ABUNDIO_ORIGINAL_ZDOTDIR", &original_zdotdir);
                    let zdotdir_str = integration_dir.to_string_lossy().into_owned();
                    #[cfg(target_os = "windows")]
                    let zdotdir_str = zdotdir_str.replace('\\', "/");
                    cmd.env("ZDOTDIR", &zdotdir_str);
                    if let Some(t) = task {
                        // The wrapper .zshrc points ZDOTDIR back at the user's
                        // folder (and it stays exported), so the re-exec must
                        // aim it at the wrapper again or the shell left after
                        // the Agent has no shell integration.
                        cmd.args(task_c_args(&shell, &zsh_reexec(&zdotdir_str), t));
                    }
                }
                ShellType::Bash => {
                    // Use --rcfile to load our wrapper (not -l; --rcfile is ignored for login shells)
                    let rcfile = integration_dir.join(".bashrc");
                    let rcfile_str = rcfile.to_string_lossy().into_owned();
                    // Git Bash on Windows needs forward-slash paths
                    #[cfg(target_os = "windows")]
                    let rcfile_str = rcfile_str.replace('\\', "/");
                    cmd.args(["--rcfile", &rcfile_str, "-i"]);
                    if let Some(t) = task {
                        cmd.args(task_c_args(&shell, &bash_reexec(&rcfile_str), t));
                    }
                    // Our wrapper rcfile sources /etc/profile for login-shell
                    // parity. On Git Bash (MSYS2), /etc/profile does `cd "$HOME"`
                    // unless CHERE_INVOKING is set — which would clobber the spawn
                    // cwd and land every new terminal in the user's home folder
                    // instead of the workspace folder.
                    #[cfg(target_os = "windows")]
                    if container.is_none() {
                        cmd.env("CHERE_INVOKING", "1");
                    }
                }
                ShellType::PowerShell => {
                    let init_script = integration_dir.join("abundio_init.ps1");
                    let init_str = init_script.to_string_lossy().into_owned();
                    #[cfg(target_os = "windows")]
                    let init_str = init_str.replace('\\', "/");
                    // Bypass execution policy for this process only (same as VS Code terminal)
                    // so our integration script loads regardless of system policy.
                    cmd.args(["-NoProfile", "-NoLogo", "-ExecutionPolicy", "Bypass", "-NoExit", "-File", &init_str]);
                }
                ShellType::Other => {
                    #[cfg(not(target_os = "windows"))]
                    cmd.args(["-l", "-i"]);
                }
            }
            cmd
        };

        cmd.env("TERM", "xterm-256color");
        // A server's own `$SHELL` may be the login shell from before the user
        // changed it (ADR-0102).
        #[cfg(unix)]
        if container.is_none() && shell_env::uses_account_shell() {
            cmd.env("SHELL", &shell);
        }
        cmd.env("TERM_PROGRAM", "Abundio");
        // Where the wrapper rc files and the `abundio-env` helper live. The
        // wrappers prepend this to PATH after the user's rc so `abundio-env` is
        // callable even if the rc rebuilds PATH from scratch.
        cmd.env(
            "ABUNDIO_INTEGRATION_DIR",
            integration_dir.to_string_lossy().as_ref(),
        );
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        // Suppress zsh's partial-line EOL marker (%) so it doesn't appear in replayed scrollback logs
        cmd.env("PROMPT_EOL_MARK", "");

        // Agent hook correlation: the agent and its hook commands inherit these,
        // letting the abundio-hook relay attribute hook events to this PTY.
        if let Some(target) = container.as_ref() {
            // A container reaches the Host's hook server by its own address
            // and token, which works only for this Workspace's PTYs
            // (ADR-0072). The shared token never enters a container.
            cmd.env("ABUNDIO_PTY_ID", &pty_id);
            cmd.env("ABUNDIO_HOOK_HOST", &target.hook_host);
            // The wrapper rc files give a container its prompt (Starship).
            cmd.env("ABUNDIO_CONTAINER", "1");
            cmd.env("ABUNDIO_HOOK_PORT", target.hook_port.to_string());
            cmd.env("ABUNDIO_HOOK_TOKEN", &target.hook_token);
            cmd.env("ABUNDIO_WORKSPACE_NAME", workspace_name.unwrap_or(""));
            cmd.env("ABUNDIO_WINDOW_LABEL", window_label.unwrap_or(""));
        } else if let Some(hook_server) = deps.hook_env.as_ref() {
            cmd.env("ABUNDIO_PTY_ID", &pty_id);
            cmd.env("ABUNDIO_HOOK_PORT", hook_server.port.to_string());
            cmd.env("ABUNDIO_HOOK_TOKEN", &hook_server.token);
            // Debug context for the hook server's log — these go out as request
            // headers (see RELAY_SH / RELAY_PS1). Captured at spawn time, so a
            // workspace rename after launch will not update them.
            cmd.env("ABUNDIO_WORKSPACE_NAME", workspace_name.unwrap_or(""));
            cmd.env("ABUNDIO_WINDOW_LABEL", window_label.unwrap_or(""));
        }

        // Agent control (ADR-0054): a token of this PTY's own, naming its
        // pane, Workspace and Window. Only a Workspace pane gets one; the
        // frontend passes the pane id as `log_id`.
        let control_token = match (workspace_id, log_id) {
            (Some(ws), Some(pane)) => {
                let token = self.control_tokens.issue(crate::control_protocol::Caller {
                    plain_shell: false,
                    pty_id: pty_id.clone(),
                    pane_id: pane.to_string(),
                    workspace_id: ws.to_string(),
                    window_label: owner_window.to_string(),
                    label: None,
                });
                cmd.env("ABUNDIO_AGENT_TOKEN", &token);
                Some(token)
            }
            _ => None,
        };

        // ── Workspace environment variables (injected Bundle) ──
        //
        // This must NEVER block the spawn. A locked or denied credential store,
        // or a row that cannot be decrypted, degrades to an empty set plus an
        // event the UI turns into a banner — the terminal still opens.
        let injected: Vec<(String, String)> = match (
            workspace_id,
            deps.env_store,
        ) {
            // Probe for rows BEFORE asking for the key. Touching the credential
            // store here would pop a Keychain prompt on the very first terminal
            // for users who never use this feature — and mint a key for them.
            (Some(ws), Some(store))
                if store
                    .has_injected_vars(ws, inherit_from_workspace_id)
                    .unwrap_or(false) =>
            {
                match crate::env_crypto::master_key() {
                    Ok(key) => store
                        .resolve_for_spawn(&key, ws, inherit_from_workspace_id)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(name, value)| (name, value.to_string()))
                        .collect(),
                    Err(e) => {
                        log::warn!("[pty] workspace environment unavailable for {ws}: {e}");
                        deps.events.broadcast(
                            "env-vars-unavailable",
                            serde_json::json!({ "workspaceId": ws, "reason": e.to_string() }),
                        );
                        Vec::new()
                    }
                }
            }
            _ => Vec::new(),
        };

        // Only the three wrapper scripts consume (and unset) the shadow copies.
        // A task spawn is still the wrapper-loaded shell (`-i -c`), so it counts.
        let has_wrapper = command.is_none()
            && matches!(
                shell_type,
                ShellType::Zsh | ShellType::Bash | ShellType::PowerShell
            );
        let (pairs, keys_manifest, skipped) = build_env_injection(
            &injected,
            crate::env_crypto::MAX_INJECTED_BYTES,
            has_wrapper,
        );
        for (name, value) in &pairs {
            cmd.env(name, value);
        }
        if !keys_manifest.is_empty() {
            cmd.env("ABUNDIO_ENV_KEYS", &keys_manifest);
            if task.is_some() {
                // For the task script's re-exec; see ZSH_ENV_RESTORE.
                cmd.env("ABUNDIO_TASK_ENV_KEYS", &keys_manifest);
            }
        }
        // The resume fallback, read and unset by the task script before the
        // Agent starts (see `task_script`).
        if let Some(TaskLaunch { fallback: Some(fallback), fallback_within_secs, .. }) = task {
            cmd.env("ABUNDIO_TASK_FALLBACK", fallback);
            cmd.env(
                "ABUNDIO_TASK_FALLBACK_WITHIN",
                fallback_within_secs.unwrap_or(0).to_string(),
            );
        }
        if !skipped.is_empty() {
            log::warn!(
                "[pty] dropped {} workspace environment variable(s) over the {} byte budget: {}",
                skipped.len(),
                crate::env_crypto::MAX_INJECTED_BYTES,
                skipped.join(", ")
            );
        }

        if let Some(ws) = workspace_id {
            self.spawn_contexts.insert(
                pty_id.clone(),
                SpawnContext {
                    workspace_id: ws.to_string(),
                    inherit_from: inherit_from_workspace_id.map(|s| s.to_string()),
                    pane: log_id.map(str::to_string),
                },
            );
        }

        // A stamped cwd may arrive in Git Bash's MSYS form (`/c/Users/…`), which
        // Path can't validate on Windows; convert it to native form first.
        #[cfg(target_os = "windows")]
        let cwd = &msys_to_windows_path(cwd);
        if Path::new(cwd).is_dir() {
            cmd.cwd(cwd);
        }
        let cmd = match container.as_ref() {
            Some(target) => into_docker_exec(cmd, target, cwd),
            None => cmd,
        };

        let child = match pair.slave.spawn_command(cmd) {
            Ok(child) => child,
            Err(e) => {
                if let Some(t) = &control_token {
                    self.control_tokens.revoke_token(t);
                }
                return Err(AbundioError::Pty(e.to_string()));
            }
        };

        // Drop slave — we only need the master
        drop(pair.slave);

        let (tx, rx): (Sender<PtyCommand>, Receiver<PtyCommand>) = crossbeam_channel::unbounded();
        let alive = Arc::new(AtomicBool::new(true));
        let screen = Arc::new(Mutex::new(crate::screen::Screen::new(
            cols,
            rows,
            self.scrollback.load(Ordering::Relaxed),
        )));

        let recording = log_id.map(|pane| self.recordings.open(pane)).unwrap_or_default();
        let close_recording = log_id.map(|pane| self.recordings.closer(pane, &recording));
        let sizer = Arc::new(Sizer::new(tx.clone(), alive.clone(), screen.clone(), cols, rows));
        let events = deps.events;
        self.entries.insert(
            pty_id.clone(),
            PtyEntry {
                tx,
                alive: alive.clone(),
                screen: screen.clone(),
                sizer: sizer.clone(),
                events: events.clone(),
                recording: recording.clone(),
            },
        );
        self.owner_windows
            .insert(pty_id.clone(), owner_window.to_string());
        // Before its thread starts, or its first output finds nothing to fill.
        self.output_listeners
            .facts
            .insert(pty_id.clone(), PtyFacts { cwd: Some(cwd.to_string()), ..Default::default() });

        let id_clone = pty_id.clone();
        let master = pair.master;

        let tokens = self.control_tokens.clone();
        let on_exit = self.exit_listener.clone();
        let on_output = self.output_listeners.clone();
        thread::spawn(move || {
            pty_thread(
                id_clone, master, child, rx, alive, events, screen, recording, sizer, shell_type, on_exit,
                on_output,
            );
            if let Some(close) = close_recording {
                close();
            }
            // The PTY is gone: its token must not outlive it (a background
            // process it left behind still has the token in its environment).
            if let Some(t) = control_token {
                tokens.revoke_token(&t);
            }
        });

        Ok(pty_id)
    }

    pub fn write(&self, pty_id: &str, data: Vec<u8>) -> Result<(), AbundioError> {
        let entry = self
            .entries
            .get(pty_id)
            .ok_or_else(|| AbundioError::NotFound(format!("PTY not found: {}", pty_id)))?;
        if let Some(listener) = self.output_listeners.input.get() {
            listener(pty_id, &data);
        }
        entry
            .tx
            .send(PtyCommand::Write(data))
            .map_err(|e| AbundioError::Channel(e.to_string()))
    }

    pub fn resize(&self, pty_id: &str, cols: u16, rows: u16) -> Result<(), AbundioError> {
        let entry = self
            .entries
            .get(pty_id)
            .ok_or_else(|| AbundioError::NotFound(format!("PTY not found: {}", pty_id)))?;
        entry.sizer.resize(cols, rows)
    }

    /// Ask the program in this PTY to draw its screen again, at the size it
    /// has. Returns at once; see `pty_redraw.rs`.
    pub fn redraw(&self, pty_id: &str, how: Redraw) -> Result<(), AbundioError> {
        let entry = self
            .entries
            .get(pty_id)
            .ok_or_else(|| AbundioError::NotFound(format!("PTY not found: {}", pty_id)))?;
        let (listeners, id) = (self.output_listeners.clone(), pty_id.to_string());
        entry.sizer.redraw(how, move || {
            if let Some(listener) = listeners.redraw.get() {
                listener(&id);
            }
        });
        Ok(())
    }

    pub fn kill(&self, pty_id: &str) -> Result<(), AbundioError> {
        if let Some(entry) = self.entries.get(pty_id) {
            let _ = entry.tx.send(PtyCommand::Kill);
        }
        self.entries.remove(pty_id);
        self.output_listeners.facts.remove(pty_id);
        self.output_listeners.feed_taps(pty_id, None);
        self.sizes.forget_pty(pty_id);
        self.spawn_contexts.remove(pty_id);
        self.owner_windows.remove(pty_id);
        self.control_tokens.revoke_pty(pty_id);
        self.forget_pane_of(pty_id);
        Ok(())
    }

    /// Forget the pane a killed PTY ran for, and that pane's lock when no
    /// spawn holds it, so a long-running server does not keep an entry for
    /// every pane it ever started. A spawn holds a clone of the lock while it
    /// runs, and `remove_if` checks the count under the map's own lock, so a
    /// lock in use is never dropped.
    fn forget_pane_of(&self, pty_id: &str) {
        let panes: Vec<String> =
            self.pane_ptys.iter().filter(|e| e.value() == pty_id).map(|e| e.key().clone()).collect();
        for pane in panes {
            self.pane_ptys.remove_if(&pane, |_, v| v == pty_id);
            self.pane_locks.remove_if(&pane, |_, lock| Arc::strong_count(lock) == 1);
        }
    }

    /// Be told whenever a PTY ends (exits or is killed), with its exit code,
    /// before its `pty-status` event goes out. Set once, at startup.
    pub fn on_exit(&self, listener: ExitListener) {
        let _ = self.exit_listener.set(listener);
    }

    /// Be told whenever a PTY's program sets its terminal title (OSC 0 or 2,
    /// read by its Rust screen), in order, after the output that set it.
    /// Set once, at startup.
    pub fn on_title(&self, listener: TitleListener) {
        let _ = self.output_listeners.title.set(listener);
    }

    /// Be told what each PTY's shell reports on the shell-integration
    /// channel (`shell_integration.rs`), in order, before the titles set by
    /// the same output. Set once, at startup.
    pub fn on_shell(&self, listener: ShellListener) {
        let _ = self.output_listeners.shell.set(listener);
    }

    /// Be told of each **Program status** (OSC 7501, `program_status.rs`) a
    /// PTY's program announces, in order, after the shell's reports and
    /// before the titles in the same output. Set once, at startup.
    pub fn on_program_status(&self, listener: ProgramStatusListener) {
        let _ = self.output_listeners.program.set(listener);
    }

    /// Be told of each **Progress status** (OSC 9;4, `progress_status.rs`) a
    /// PTY's program announces, in order, after its Program statuses in the
    /// same output. Set once, at startup.
    pub fn on_progress(&self, listener: ProgressListener) {
        let _ = self.output_listeners.progress.set(listener);
    }

    /// Be told of each read of each PTY's output, before the shell's
    /// reports and titles in it. Set once, at startup.
    pub fn on_output(&self, listener: BytesListener) {
        let _ = self.output_listeners.output.set(listener);
    }

    /// Be told of every write to a PTY (`write`), before it is sent. Set
    /// once, at startup.
    pub fn on_input(&self, listener: BytesListener) {
        let _ = self.output_listeners.input.set(listener);
    }

    /// Be told whenever a PTY's program is about to be asked to draw its
    /// screen again. Set once, at startup.
    pub fn on_redraw(&self, listener: RedrawListener) {
        let _ = self.output_listeners.redraw.set(listener);
    }

    /// Kill every PTY (the server shutting down).
    pub fn kill_all(&self) {
        let ids: Vec<String> = self.entries.iter().map(|e| e.key().clone()).collect();
        for id in ids {
            let _ = self.kill(&id);
        }
    }

    /// Kill every PTY spawned by Window `label`. Called when the Window is
    /// destroyed. Logs are kept, so the panes restore their scrollback when the
    /// Profile is opened again (a fresh load never reattaches to a live PTY).
    pub fn kill_for_window(&self, label: &str) {
        let owned: Vec<String> = self
            .owner_windows
            .iter()
            .filter(|e| e.value() == label)
            .map(|e| e.key().clone())
            .collect();
        for pty_id in owned {
            let _ = self.kill(&pty_id);
        }
    }
}

/// The script a **New task** PTY runs as `shell -i -c <script> <shell> <setup> <argv…>`.
///
/// `$0` is the shell's own path (so it can `exec` itself afterwards), `$1` the
/// setup commands, and the rest the Agent's argv, prompt included, which is
/// run as `"$@"` and therefore never re-parsed. The script reports the Agent
/// as a command on the shell-integration channel (`7770`), since shell
/// integration only sees commands typed at a prompt: `command_start` puts the
/// Pane into agent mode, `command_end` takes it out when the Agent exits, so
/// a finished Task Agent is forgotten rather than relaunched. Then `reexec`
/// turns it into an ordinary interactive shell with the same flags (and, for
/// zsh, the wrapper's ZDOTDIR restored). See ADR-0042.
///
/// The setup is `eval`ed: it is **Worktree setup commands**, author-written
/// shell that is typed at a prompt on every other path. The "no eval" rule
/// is about *values*, which never reach it. It runs in this shell (so a `cd`
/// or `export` carries over to the Agent) one complete command at a time,
/// and stops at the first that fails. A command is complete once the text so
/// far parses (`<shell> -n`) and does not end in `\`, so `if … fi` and
/// continued lines work as they would typed at a prompt. On a failure the
/// Agent is **not** started: the script prints the failing command and
/// reports only a `command_end` with its exit code, which the frontend reads
/// as "the Task never started" (see `taskSetupFailed`). The lines are read
/// from fd 3, so a setup command that reads stdin gets the terminal, not the
/// rest of the setup.
fn task_script(reexec: &str) -> String {
    format!(
        r#"__abundio_sh=$0
__abundio_keys=$ABUNDIO_TASK_ENV_KEYS; unset ABUNDIO_TASK_ENV_KEYS
__abundio_fb=$ABUNDIO_TASK_FALLBACK; __abundio_within=${{ABUNDIO_TASK_FALLBACK_WITHIN:-0}}
unset ABUNDIO_TASK_FALLBACK ABUNDIO_TASK_FALLBACK_WITHIN
__abundio_setup=$1; shift
__abundio_rc=0
__abundio_cmd=
__abundio_parses() {{
  if [ -n "$ZSH_VERSION" ]; then "$__abundio_sh" -f -n -c "$1"
  else BASH_ENV= "$__abundio_sh" -n -c "$1"; fi 2>/dev/null
}}
if [ -n "$__abundio_setup" ]; then
  while IFS= read -r __abundio_line <&3; do
    if [ -n "$__abundio_cmd" ]; then __abundio_cmd="$__abundio_cmd
$__abundio_line"; else __abundio_cmd=$__abundio_line; fi
    case $__abundio_cmd in *'\') continue ;; esac
    __abundio_parses "$__abundio_cmd" || continue
    eval "$__abundio_cmd" 3<&- || {{ __abundio_rc=$?; break; }}
    __abundio_cmd=
  done 3<<<"$__abundio_setup"
  # Text left over never completed: run it so the error is the shell's own.
  if [ "$__abundio_rc" -eq 0 ] && [ -n "$__abundio_cmd" ]; then
    eval "$__abundio_cmd" 3<&- || __abundio_rc=$?
  fi
fi
unset -f __abundio_parses
unset __abundio_setup __abundio_line
if [ "$__abundio_rc" -ne 0 ]; then
  printf '\n\033[31mSetup failed (exit %s) on:\033[0m\n%s\n\033[31mThe agent was not started.\033[0m\n' "$__abundio_rc" "$__abundio_cmd"
  printf '\033]7770;command_end;%s\007' "$__abundio_rc"
else
  printf '\033]7770;command_start;%s\007' "${{1//$'\a'/ }}"
  __abundio_t0=$SECONDS
  "$@"
  __abundio_rc=$?
  # A resume that fails at once found nothing to resume: start fresh, still
  # inside the one command_start/command_end, so the Pane never leaves agent
  # mode in between (and keeps its Agent and handle).
  # Whole seconds: a zsh setup may make SECONDS a float (typeset -F), and
  # `[ -lt ]` takes integers only.
  __abundio_el=$((SECONDS - __abundio_t0)); __abundio_el=${{__abundio_el%%.*}}
  # Not after Ctrl+C or a kill (130, 143): that is the user quitting, and a
  # fresh session nobody asked for must not start.
  if [ "$__abundio_rc" -ne 0 ] && [ "$__abundio_rc" -ne 130 ] \
    && [ "$__abundio_rc" -ne 143 ] && [ -n "$__abundio_fb" ] \
    && [ "${{__abundio_el:-0}}" -lt "$__abundio_within" ]; then
    printf '\033]7770;resume_failed\007'
    printf '\n\033[2mNothing to resume; starting a new session.\033[0m\n\n'
    # eval: the fallback is the Agent's launch line from agentCommandFor,
    # exactly what the user would type, never user data from elsewhere.
    eval "$__abundio_fb"
    __abundio_rc=$?
  fi
  printf '\033]7770;command_end;%s\007' "$__abundio_rc"
fi
unset __abundio_rc __abundio_cmd __abundio_sh __abundio_fb __abundio_within __abundio_t0 __abundio_el
{reexec}"#
    )
}

/// The arguments after the shell's own interactive flags for a task spawn.
fn task_c_args(shell: &str, reexec: &str, task: &TaskLaunch) -> Vec<String> {
    let mut args = vec![
        "-c".to_string(),
        task_script(reexec),
        shell.to_string(),
        task.setup.clone().unwrap_or_default(),
    ];
    args.extend(task.argv.iter().cloned());
    args
}

/// The task script's last step for zsh: become the wrapper-loaded login
/// shell again. `ZDOTDIR` must be re-pointed first, because the wrapper .zshrc
/// sets it back to the user's own folder and it stays exported.
fn zsh_reexec(zdotdir: &str) -> String {
    format!(
        "{ZSH_ENV_RESTORE}\nexport ZDOTDIR={}\nexec \"$0\" -l -i",
        sh_single_quote(zdotdir)
    )
}

/// The task script's last step for bash: the same `--rcfile` spawn.
fn bash_reexec(rcfile: &str) -> String {
    format!(
        "{BASH_ENV_RESTORE}\nexec \"$0\" --rcfile {} -i",
        sh_single_quote(rcfile)
    )
}

// Re-arm the Injected bundle for the re-exec'd shell (ADR-0024 precedence).
// The first shell's wrapper consumed the `ABUNDIO_ENV__*` shadow copies and
// the `ABUNDIO_ENV_KEYS` manifest, so without this the re-exec'd shell would
// re-source the user's rc with nothing to re-apply after it, and an `export`
// in .zshrc would silently beat the Workspace value. The names arrive as
// `ABUNDIO_TASK_ENV_KEYS`, which the script takes into a shell variable and
// unsets before the Agent runs, so the Agent never sees the list. Values are
// read by name indirection (`${(P)k}` / `${!k}`), never `eval` — names are
// validated in Rust (`env_crypto::validate_name`), values are user data.
const ZSH_ENV_RESTORE: &str = r#"if [ -n "$__abundio_keys" ]; then
  for __abundio_k in ${=__abundio_keys}; do export "ABUNDIO_ENV__${__abundio_k}=${(P)__abundio_k}"; done
  export ABUNDIO_ENV_KEYS="$__abundio_keys"
fi"#;
const BASH_ENV_RESTORE: &str = r#"if [ -n "$__abundio_keys" ]; then
  for __abundio_k in $__abundio_keys; do export "ABUNDIO_ENV__${__abundio_k}=${!__abundio_k}"; done
  export ABUNDIO_ENV_KEYS="$__abundio_keys"
fi"#;

/// Quote `s` for a POSIX shell as one word.
fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Shell type detected from the binary name.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ShellType {
    Zsh,
    Bash,
    PowerShell,
    Other,
}

fn detect_shell_type(shell: &str) -> ShellType {
    // Case-insensitive, as the frontend's `shellSupportsTasks` is: Windows
    // paths often spell Git Bash `BASH.EXE`.
    let base = std::path::Path::new(shell)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(shell)
        .to_ascii_lowercase();
    if base.contains("zsh") {
        ShellType::Zsh
    } else if base.contains("bash") {
        ShellType::Bash
    } else if base.contains("pwsh") || base.contains("powershell") {
        ShellType::PowerShell
    } else {
        ShellType::Other
    }
}

/// Build the environment pairs for a Workspace's injected Bundle, plus the
/// `ABUNDIO_ENV_KEYS` manifest.
///
/// Each variable is emitted TWICE:
///  - under its own name, so shells with no Abundio wrapper rc (`ShellType::Other`,
///    and `command`-mode spawns) still receive it, and
///  - as `ABUNDIO_ENV__<NAME>`, the shadow the wrapper rc re-exports AFTER
///    sourcing the user's rc — that is what makes a workspace variable win over
///    an `export` in `.zshrc`.
///
/// Variable names are validated as shell identifiers upstream, so they can never
/// contain whitespace; that is what makes the space-separated manifest
/// unambiguous, and `ABUNDIO_` is reserved so the shadow prefix cannot collide.
///
/// Truncates at `budget_bytes` and reports what was dropped. This is not
/// cosmetic: on Windows the whole environment block is capped at 32,767
/// characters and `CreateProcess` FAILS on overflow, which would kill the pane.
/// `emit_shadow` is false for shells Abundio writes no wrapper rc for
/// (`ShellType::Other`, and `command`-mode spawns). The shadow exists only so
/// the wrapper can re-export after the user's rc; with no wrapper it would
/// never be consumed, and `ABUNDIO_ENV__*` plus `ABUNDIO_ENV_KEYS` would linger
/// in the environment of that shell and every child — doubling the footprint in
/// `env` output and crash dumps, and handing a reader the list of managed names.
pub fn build_env_injection(
    vars: &[(String, String)],
    budget_bytes: usize,
    emit_shadow: bool,
) -> (Vec<(String, String)>, String, Vec<String>) {
    let shadow_prefix = crate::env_crypto::SHADOW_PREFIX;

    let mut pairs: Vec<(String, String)> = Vec::with_capacity(vars.len() * 2);
    let mut names: Vec<String> = Vec::with_capacity(vars.len());
    let mut skipped: Vec<String> = Vec::new();
    let mut used = 0usize;

    for (name, value) in vars {
        let cost = if emit_shadow {
            crate::env_crypto::injection_cost(name.len(), value.len())
        } else {
            name.len() + value.len() + 2
        };
        if used + cost > budget_bytes {
            skipped.push(name.clone());
            continue;
        }
        used += cost;
        pairs.push((name.clone(), value.clone()));
        if emit_shadow {
            pairs.push((format!("{shadow_prefix}{name}"), value.clone()));
            names.push(name.clone());
        }
    }

    (pairs, names.join(" "), skipped)
}

/// Where a Workspace pane's shell starts (ADR-0053). Never the home folder:
/// - the Workspace folder is missing → refused (`FolderMissing`), nothing starts;
/// - the pane's own remembered folder is missing → the Workspace folder;
/// - otherwise the pane's folder.
///
/// `root` is `None` for a spawn with no known Workspace, which keeps the old
/// behaviour (the spawn itself skips a cwd that is not a directory).
pub fn resolve_spawn_cwd(
    cwd: &str,
    root: Option<&str>,
    is_dir: impl Fn(&str) -> bool,
) -> Result<String, AbundioError> {
    let Some(root) = root else {
        return Ok(cwd.to_string());
    };
    if !is_dir(root) {
        return Err(AbundioError::FolderMissing(root.to_string()));
    }
    #[cfg(target_os = "windows")]
    let native = msys_to_windows_path(cwd);
    #[cfg(not(target_os = "windows"))]
    let native = cwd.to_string();
    if !cwd.is_empty() && is_dir(&native) {
        Ok(cwd.to_string())
    } else {
        Ok(root.to_string())
    }
}

/// Convert a Git Bash / MSYS path to its native Windows form. Pure string
/// transform; non-MSYS shapes pass through unchanged. Applied only on Windows,
/// where a leading `/c/` is unambiguously an MSYS drive path (a native path is
/// `C:\…` / `C:/…`); on Unix `/c/…` is a real path and must not be rewritten.
///   `/c/Users/x`     -> `c:/Users/x`
///   `/c`             -> `c:`
///   `//server/share` -> `\\server\share`   (UNC)
///   `/usr/bin`       -> `/usr/bin`          (not a single-letter drive segment)
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn msys_to_windows_path(cwd: &str) -> String {
    if let Some(rest) = cwd.strip_prefix("//") {
        return format!("\\\\{}", rest.replace('/', "\\"));
    }
    let b = cwd.as_bytes();
    if b.len() >= 2
        && b[0] == b'/'
        && b[1].is_ascii_alphabetic()
        && (cwd.len() == 2 || b[2] == b'/')
    {
        // "/c" -> "c:", "/c/x" -> "c:/x"
        return format!("{}:{}", &cwd[1..2], &cwd[2..]);
    }
    cwd.to_string()
}

/// Returns the directory containing shell integration startup files.
/// Creates the files on first call per process lifetime. The hooks are loaded
/// via ZDOTDIR (zsh) or --rcfile (bash) so they never appear in terminal output
/// or history.
fn shell_integration_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        write_shell_integration_files()
    }).clone()
}

/// Write the shell-integration scripts (and the `abundio` and `abundio-env`
/// helpers beside them) now, rather than at the first spawn: the headless
/// server does at startup, so its data folder is complete before any Client.
/// Returns their folder.
pub fn prepare_shell_integration() -> PathBuf {
    shell_integration_dir()
}

/// Turn a pane's command into `docker exec` into its container (ADR-0071):
/// the same argv inside, the Host folder mapped to the container's, and every
/// variable passed by name, its value in the `docker` process's own
/// environment so it never shows on a process list.
fn into_docker_exec(cmd: CommandBuilder, target: &crate::container::ExecTarget, host_cwd: &str) -> CommandBuilder {
    let argv: Vec<String> = cmd.get_argv().iter().map(|a| a.to_string_lossy().into_owned()).collect();
    // A variable the `docker` command itself reads (a Bundle's PATH or
    // DOCKER_HOST) is never set on that process: it would change which
    // Docker the pane reaches, or which program runs as `docker`. Its
    // `ABUNDIO_ENV__` shadow still reaches the shell inside, whose wrapper
    // exports it there.
    let env: Vec<(String, String)> = cmd
        .iter_extra_env_as_str()
        .filter(|(k, _)| !docker_client_reads(k))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let cwd_inside = target
        .path_map
        .to_container(host_cwd)
        .unwrap_or_else(|| target.path_map.container_root().to_string());
    let names: Vec<String> = env.iter().map(|(k, _)| k.clone()).collect();
    let full = target.exec_argv(&cwd_inside, &names, &argv);
    let mut out = CommandBuilder::from_argv(full.into_iter().map(std::ffi::OsString::from).collect());
    for (k, v) in &target.docker_env {
        out.env(k, v);
    }
    for (k, v) in env {
        out.env(k, v);
    }
    if let Some(dir) = cmd.get_cwd() {
        out.cwd(dir);
    }
    out
}

/// Whether the `docker` command (or the loader that starts it) reads
/// `name`, so a pane's value must not be set on it.
fn docker_client_reads(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    matches!(n.as_str(), "PATH" | "HOME" | "USERPROFILE" | "SSH_AUTH_SOCK" | "TMPDIR")
        || ["DOCKER_", "BUILDX_", "LD_", "DYLD_", "SSL_CERT_", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"]
            .iter()
            .any(|p| n.starts_with(p))
}

/// The re-export block shared in spirit by all three wrapper scripts.
///
/// PRECEDENCE IS THE WHOLE POINT: this must run AFTER the user's rc has been
/// sourced. `cmd.env` at spawn happens before the shell starts, so an `export`
/// in `.zshrc` would otherwise silently win over a Workspace variable. Restoring
/// from the `ABUNDIO_ENV__` shadows here makes the Workspace value final.
///
/// There is deliberately NO `eval` anywhere: values are arbitrary user data
/// including newlines and quotes, and `eval` would turn a stored certificate
/// into a code-execution vector. zsh uses `${(P)name}` indirect expansion, bash
/// uses `${!name}` + `printf -v`, PowerShell uses the Environment API.
const ZSHRC_BODY: &str = r#"# Abundio shell integration — loaded via ZDOTDIR
# Source the user's real zsh config
if [ -n "$ABUNDIO_ORIGINAL_ZDOTDIR" ] && [ -f "$ABUNDIO_ORIGINAL_ZDOTDIR/.zshrc" ]; then
  ZDOTDIR="$ABUNDIO_ORIGINAL_ZDOTDIR"
  source "$ABUNDIO_ORIGINAL_ZDOTDIR/.zshrc"
elif [ -f "$HOME/.zshrc" ]; then
  ZDOTDIR="$HOME"
  source "$HOME/.zshrc"
fi
# Re-apply this Workspace's environment variables AFTER the user's rc, so a
# workspace value deterministically beats an `export` in .zshrc. Values never
# appear in terminal output or shell history — this file is loaded via ZDOTDIR.
if [ -n "$ABUNDIO_ENV_KEYS" ]; then
  for __abundio_k in ${=ABUNDIO_ENV_KEYS}; do
    __abundio_s="ABUNDIO_ENV__${__abundio_k}"
    export "${__abundio_k}=${(P)__abundio_s}"
    unset "$__abundio_s"
  done
  unset __abundio_k __abundio_s ABUNDIO_ENV_KEYS
fi
# Make `abundio-env` reachable for on-demand Bundles. Appended after the user's
# rc so a PATH rebuild in .zshrc cannot drop it.
case ":$PATH:" in
  *":$ABUNDIO_INTEGRATION_DIR:"*) ;;
  *) [ -n "$ABUNDIO_INTEGRATION_DIR" ] && PATH="$ABUNDIO_INTEGRATION_DIR:$PATH" && export PATH ;;
esac
# A container's prompt: Starship, in Omarchy's style, unless the user set up
# Starship themselves. Its config is the user's own starship.toml if any.
if [ -n "$ABUNDIO_CONTAINER" ] && [ -z "$STARSHIP_SHELL" ] && [ -r /usr/local/share/abundio/starship.zsh ]; then
  [ -f "${XDG_CONFIG_HOME:-$HOME/.config}/starship.toml" ] || export STARSHIP_CONFIG="$ABUNDIO_INTEGRATION_DIR/starship.toml"
  source /usr/local/share/abundio/starship.zsh
fi
# Hooks
__abundio_preexec() { printf '\e]7770;command_start;%s\a' "${1//$'\a'/ }" }
__abundio_precmd() { printf '\e]7770;command_end;%s\a' "$?"; printf '\e]7770;cwd;%s\a' "$PWD" }
precmd_functions+=(__abundio_precmd)
preexec_functions+=(__abundio_preexec)
"#;

/// Bash equivalent of the zsh re-export block. Inserted after `/etc/profile`,
/// the login-profile chain AND the deduped `~/.bashrc` — anything earlier and a
/// user rc could still clobber a Workspace variable.
const BASHRC_ENV_BLOCK: &str = r#"
# Re-apply this Workspace's environment variables AFTER the user's rc. See the
# ZSHRC_BODY comment in pty_manager.rs for why precedence matters here.
if [ -n "$ABUNDIO_ENV_KEYS" ]; then
  for __abundio_k in $ABUNDIO_ENV_KEYS; do
    __abundio_s="ABUNDIO_ENV__${__abundio_k}"
    printf -v "$__abundio_k" '%s' "${!__abundio_s}"
    export "$__abundio_k"
    unset "$__abundio_s"
  done
  unset __abundio_k __abundio_s ABUNDIO_ENV_KEYS
fi
case ":$PATH:" in
  *":$ABUNDIO_INTEGRATION_DIR:"*) ;;
  *) [ -n "$ABUNDIO_INTEGRATION_DIR" ] && PATH="$ABUNDIO_INTEGRATION_DIR:$PATH" && export PATH ;;
esac
"#;

/// PowerShell equivalent. `-split` + `Where-Object` rather than
/// `String.Split(char, StringSplitOptions)` for Windows PowerShell 5.1.
const PS1_ENV_BLOCK: &str = r#"
# Re-apply this Workspace's environment variables after the user's profile.
if ($env:ABUNDIO_ENV_KEYS) {
    foreach ($k in ($env:ABUNDIO_ENV_KEYS -split '\s+' | Where-Object { $_ })) {
        $shadow = "ABUNDIO_ENV__$k"
        $val = [Environment]::GetEnvironmentVariable($shadow, 'Process')
        if ($null -ne $val) {
            [Environment]::SetEnvironmentVariable($k, $val, 'Process')
            [Environment]::SetEnvironmentVariable($shadow, $null, 'Process')
        }
    }
    [Environment]::SetEnvironmentVariable('ABUNDIO_ENV_KEYS', $null, 'Process')
}
if ($env:ABUNDIO_INTEGRATION_DIR -and ($env:PATH -notlike "*$env:ABUNDIO_INTEGRATION_DIR*")) {
    $env:PATH = "$env:ABUNDIO_INTEGRATION_DIR" + [IO.Path]::PathSeparator + $env:PATH
}
"#;

fn write_shell_integration_files() -> PathBuf {
    // Epoch-scoped: these files are rewritten unconditionally by whichever
    // build spawns a terminal first. An older build's wrapper scripts have no
    // `ABUNDIO_ENV_KEYS` re-export block, so sharing this directory would let it
    // silently disable this version's environment injection.
    let dir = crate::app_paths::shell_integration_dir();
    write_shell_integration_files_into(&dir);
    dir
}

/// Split out from `write_shell_integration_files` so tests can assert on the
/// generated scripts — in particular that the environment re-export lands after
/// the user's rc — without writing into the real data directory.
fn write_shell_integration_files_into(dir: &Path) {
    let _ = fs::create_dir_all(dir);

    // zsh: wrapper .zshrc that sources user config then adds hooks
    let zshrc = dir.join(".zshrc");
    let _ = fs::write(&zshrc, ZSHRC_BODY);

    // Also create .zshenv to source the user's .zshenv
    let zshenv = dir.join(".zshenv");
    let _ = fs::write(
        &zshenv,
        r#"# Abundio: forward to user's real .zshenv
if [ -n "$ABUNDIO_ORIGINAL_ZDOTDIR" ] && [ -f "$ABUNDIO_ORIGINAL_ZDOTDIR/.zshenv" ]; then
  source "$ABUNDIO_ORIGINAL_ZDOTDIR/.zshenv"
elif [ -f "$HOME/.zshenv" ]; then
  source "$HOME/.zshenv"
fi
"#,
    );

    // bash: wrapper rcfile that sources user config then adds hooks
    let bashrc = dir.join(".bashrc");

    // The frontend now parks scrollback until after shell startup finishes
    // (see terminalManager.ts flushStartupBuffer), so reset sequences from
    // MSYS2 /etc/profile / /etc/bash.bashrc can no longer clobber restored
    // scrollback. Use a single unified bashrc across all platforms.
    let bashrc_content = r#"# Abundio shell integration — loaded via --rcfile
# Reproduce a login + interactive bash startup so panes get both login env
# (PATH etc.) AND interactive config (PS1, aliases) — but source ~/.bashrc
# EXACTLY ONCE. A real `bash -l -i` reads /etc/profile then the first of
# ~/.bash_profile|~/.bash_login|~/.profile; on Debian/Ubuntu those source
# ~/.bashrc themselves. We also want ~/.bashrc for users whose profile does
# not. Sourcing it twice breaks re-source-guarded prompt tools: the second
# pass re-runs ~/.bashrc's own default PS1 line while a guarded tool it loads
# (e.g. nerdps1's `ps1_loaded`) early-returns, leaving the system default
# prompt. So we notice when the profile loads ~/.bashrc and don't repeat it.
[ -f /etc/profile ] && source /etc/profile
# Dedup below is intentionally ~/.bashrc-only. On Debian/Ubuntu /etc/profile
# itself sources /etc/bash.bashrc (when PS1 is set), so the next line may run
# it twice — harmless, since ~/.bashrc is sourced last and wins the prompt, and
# no guarded tool ships in /etc/bash.bashrc. (--rcfile suppresses bash's own
# automatic /etc/bash.bashrc + ~/.bashrc loading, hence sourcing it here.)
[ -f /etc/bash.bashrc ] && source /etc/bash.bashrc
# Watch whether the profile loads ~/.bashrc, with a temporary DEBUG trap.
# `set -T` makes it run inside sourced files and functions too. Never wrap
# `source` in a function for this: a file sourced there without arguments sees
# the function's own, and its plain `declare` variables become local and are
# lost. `-ef` compares files, not names, so symlinks and relative paths count.
# The trap goes away before the first command of ~/.bashrc runs. If ~/.bashrc
# was seen, don't clear the trap again: ~/.bashrc may have set its own. A
# profile that sets its own DEBUG trap first replaces the watcher, and
# ~/.bashrc then loads twice, which is better than not at all. So does one
# that runs no command (empty, or only function definitions): harmless.
# The watcher also goes away once this file is the running one again: the
# profile is done, or Ctrl+C ended it and bash skipped the rest of this file.
# The trap starts with `:` because Starship chains onto the first word of a
# trap it finds; `"$_"` keeps that variable as the profile left it.
__abundio_bashrc_loaded= __abundio_rc=${BASH_SOURCE[0]} __abundio_src=${BASH_SOURCE[0]}
set -T
trap ': "$_"; [[ "${BASH_SOURCE[0]}" == "$__abundio_src" ]] || { __abundio_src=${BASH_SOURCE[0]}; if [[ "$__abundio_src" -ef ~/.bashrc ]]; then __abundio_bashrc_loaded=1; trap - DEBUG; set +T; elif [[ "$__abundio_src" == "$__abundio_rc" ]]; then trap - DEBUG; set +T; fi; }' DEBUG
if [ -f ~/.bash_profile ]; then
  builtin source ~/.bash_profile
elif [ -f ~/.bash_login ]; then
  builtin source ~/.bash_login
elif [ -f ~/.profile ]; then
  builtin source ~/.profile
fi
# Only source ~/.bashrc ourselves if the profile files did not already do it.
if [ -z "$__abundio_bashrc_loaded" ]; then
  trap - DEBUG
  set +T
  [ -f ~/.bashrc ] && builtin source ~/.bashrc
fi
unset __abundio_bashrc_loaded __abundio_rc __abundio_src
__ABUNDIO_ENV_BLOCK__
# A container's prompt: Starship, in Omarchy's style, unless the user set up
# Starship themselves. Sourced before the hooks, so our DEBUG trap and
# precmd stay in place. Starship's own prompt hook runs before ours and
# resets $?, so it is wrapped to hand the command's status on.
if [ -n "$ABUNDIO_CONTAINER" ] && [ -z "$STARSHIP_SHELL" ] && [ -r /usr/local/share/abundio/starship.bash ]; then
  [ -f "${XDG_CONFIG_HOME:-$HOME/.config}/starship.toml" ] || export STARSHIP_CONFIG="$ABUNDIO_INTEGRATION_DIR/starship.toml"
  builtin source /usr/local/share/abundio/starship.bash
  __abundio_starship_precmd() { local __abundio_s=$?; (exit $__abundio_s); starship_precmd; return $__abundio_s; }
  if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    PROMPT_COMMAND=("${PROMPT_COMMAND[@]/#starship_precmd/__abundio_starship_precmd}")
  else
    PROMPT_COMMAND="${PROMPT_COMMAND/starship_precmd/__abundio_starship_precmd}"
  fi
fi
# Hooks
# Track whether the DEBUG trap is firing for a genuine interactive command
# vs. a command run from PROMPT_COMMAND (e.g. a distro's `history -a`) or tab
# completion. Without this, any pre-existing PROMPT_COMMAND command runs after
# our command_end and the DEBUG trap emits a spurious command_start, leaving
# the pane stuck "busy" at an idle prompt. precmd is appended LAST so all
# other PROMPT_COMMAND commands run before we re-arm the prompt flag.
__abundio_at_prompt=0
__abundio_preexec() {
  [ -n "$COMP_LINE" ] && return
  [ "$__abundio_at_prompt" = 1 ] || return
  __abundio_at_prompt=0
  printf '\e]7770;command_start;%s\a' "$BASH_COMMAND"
}
__abundio_precmd() { printf '\e]7770;command_end;%s\a' "$?"; printf '\e]7770;cwd;%s\a' "$PWD"; __abundio_at_prompt=1; }
trap '__abundio_preexec' DEBUG
# Append precmd LAST so it runs after every other PROMPT_COMMAND command (re-arming
# the prompt flag only once they've all run). bash 5.1+ allows PROMPT_COMMAND to be
# an array — set by GNOME/VTE's /etc/profile.d integration and some prompt tools — and
# a scalar assignment would only replace element [0], leaving later array entries to
# run after command_end and re-trigger a spurious command_start (pane stuck "busy").
# Detect the array form and push onto it instead.
__abundio_pc="$(declare -p PROMPT_COMMAND 2>/dev/null)"
__abundio_pc_flags="${__abundio_pc#declare }"; __abundio_pc_flags="${__abundio_pc_flags%% *}"
if [[ "$__abundio_pc" == *__abundio_precmd* ]]; then
  :  # already installed (e.g. .bashrc sourced twice) — don't double command_end
elif [[ "$__abundio_pc_flags" == *r* ]]; then
  :  # PROMPT_COMMAND is readonly — can't hook it without an error on first prompt
elif [[ "$__abundio_pc_flags" == *[aA]* ]]; then
  PROMPT_COMMAND+=(__abundio_precmd)  # array form (bash 5.1+); -A treated like -a
else
  PROMPT_COMMAND="${PROMPT_COMMAND:+$PROMPT_COMMAND$'\n'}__abundio_precmd"
fi
unset __abundio_pc __abundio_pc_flags
"#;

    let _ = fs::write(
        &bashrc,
        bashrc_content.replace("__ABUNDIO_ENV_BLOCK__", BASHRC_ENV_BLOCK),
    );

    // PowerShell: wrapper init script that sources user profile then adds hooks
    // Uses [char]0x1b (ESC) and [char]0x07 (BEL) for PS 5.1 compatibility
    // (`e and `a require PS 6+).
    let ps1 = dir.join("abundio_init.ps1");
    let ps1_content = r#"# Abundio shell integration for PowerShell — loaded via -NoProfile -File
# Source the user's profile first
if (Test-Path $PROFILE) { . $PROFILE }
__ABUNDIO_ENV_BLOCK__

# ESC and BEL characters for OSC sequences (compatible with PS 5.1+)
$Global:__AbundioESC = [char]0x1b
$Global:__AbundioBEL = [char]0x07
$Global:__AbundioLastHistoryId = -1

# Stash the user's prompt (from profile or default) so we can wrap it
$Global:__AbundioOriginalPrompt = $function:prompt

function Global:prompt {
    $lastExit = $LASTEXITCODE
    if ($null -eq $lastExit) { $lastExit = 0 }
    $lastEntry = Get-History -Count 1 -ErrorAction SilentlyContinue
    # Emit command_end for the previous command (if a new command ran)
    if ($Global:__AbundioLastHistoryId -ne -1 -and $lastEntry -and $lastEntry.Id -ne $Global:__AbundioLastHistoryId) {
        $Host.UI.Write("$Global:__AbundioESC]7770;command_end;$lastExit$Global:__AbundioBEL")
    }
    if ($lastEntry) { $Global:__AbundioLastHistoryId = $lastEntry.Id }
    # Emit current working directory
    $Host.UI.Write("$Global:__AbundioESC]7770;cwd;$($executionContext.SessionState.Path.CurrentLocation)$Global:__AbundioBEL")
    # Call the original prompt function
    if ($Global:__AbundioOriginalPrompt) {
        & $Global:__AbundioOriginalPrompt
    } else {
        "PS $($executionContext.SessionState.Path.CurrentLocation)> "
    }
}

# Hook Enter key via PSReadLine to emit command_start (preexec equivalent)
if (Get-Module -Name PSReadLine) {
    Set-PSReadLineKeyHandler -Key Enter -ScriptBlock {
        $line = $null
        $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($line.Trim().Length -gt 0) {
            $escaped = $line -replace [char]0x07, ' '
            $Host.UI.Write("$Global:__AbundioESC]7770;command_start;$escaped$Global:__AbundioBEL")
        }
        [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine()
    }
}
"#;
    let _ = fs::write(
        &ps1,
        ps1_content.replace("__ABUNDIO_ENV_BLOCK__", PS1_ENV_BLOCK),
    );

    // The `abundio-env` helper: reads an on-demand Bundle for THIS pane. See
    // Stage F / hook_server.rs. Written here so it lives next to the wrapper
    // rc files that put it on PATH.
    write_abundio_env_helper(dir);
    // The `abundio` command (Agent control, ADR-0054), on the same PATH.
    write_abundio_cli(dir);
}

/// `abundio` — Agent control (ADR-0054). A thin client: it sends its own
/// arguments, NUL-separated and unparsed, to the hook server's `/control`
/// route with this pane's `ABUNDIO_AGENT_TOKEN`, and prints the answer. Rust
/// parses the arguments, writes the help text and formats the JSON, so this
/// script and its PowerShell twin never need to change when a command does.
///
/// Exit codes: 0 success (stdout), 2 usage error, 1 anything else (stderr).
///
/// Retries: a connection refused never reached the app, so it is retried as
/// is. A connection that dropped after the request went out (sleep, the server
/// rebinding its port) may already have acted, so it is retried with
/// `X-Abundio-Retry`: Rust then turns `prompt --wait` into a plain wait and
/// refuses to repeat any other change. No `eval`: the arguments are data.
pub const ABUNDIO_CLI_SH: &str = r#"#!/usr/bin/env bash
# Abundio — control the panes and Agents of this Workspace. Run `abundio help`.
set -uo pipefail

if [ -z "${ABUNDIO_AGENT_TOKEN:-}" ] || [ -z "${ABUNDIO_HOOK_PORT:-}" ]; then
  echo "abundio: not running inside an Abundio Workspace pane" >&2
  exit 1
fi

# Each call carries an id, so an interrupted CLI can cancel the wait it
# started (a wait must not outlive its call). curl runs in the
# background and is waited for, because bash runs a trap only between
# commands, and `wait` is one it can interrupt.
rid="${RANDOM}${RANDOM}-$$-$(date +%s)"
out=$(mktemp "${TMPDIR:-/tmp}/abundio.XXXXXX") || exit 1
child=""
# The token goes to curl through a pipe, never on its command line: `ps`
# shows every process's arguments to every local user.
__abundio_token_header() {
  printf 'X-Abundio-Agent-Token: %s\n' "$ABUNDIO_AGENT_TOKEN"
}
__abundio_cancel() {
  [ -n "$child" ] && kill "$child" 2>/dev/null
  curl -s -m 3 -o /dev/null -X POST \
    -H @<(__abundio_token_header) \
    -H "X-Abundio-Cancel: ${rid}" \
    "http://${ABUNDIO_HOOK_HOST:-127.0.0.1}:${ABUNDIO_HOOK_PORT}/control"
  rm -f "$out"
}
trap '__abundio_cancel; exit 130' INT
trap '__abundio_cancel; exit 143' TERM
trap '__abundio_cancel; exit 129' HUP

__abundio_send() {   # $1 = 1 to mark a retry; the rest are the arguments
  local retry=$1
  shift
  local extra=()
  [ "$retry" = 1 ] && extra=(-H 'X-Abundio-Retry: 1')
  # No arguments must send an empty body, not one empty argument. The status
  # comes last, on a line of its own.
  # (`||`, not `&&`: under pipefail a false test would fail the whole pipe.)
  # The working folder first, marked (\001cwd:), so a relative path in a
  # command resolves against it (`file open`).
  { printf '\001cwd:%s\0' "$PWD"; [ $# -eq 0 ] || printf '%s\0' "$@"; } |
    curl -s -w '\n%{http_code}' --connect-timeout 5 \
      -X POST --data-binary @- \
      -H @<(__abundio_token_header) \
      -H "X-Abundio-Request-Id: ${rid}" \
      -H 'Content-Type: application/octet-stream' \
      ${extra[@]+"${extra[@]}"} \
      "http://${ABUNDIO_HOOK_HOST:-127.0.0.1}:${ABUNDIO_HOOK_PORT}/control" >"$out" &
  child=$!
  wait "$child"
  local rc=$?
  child=""
  return $rc
}

retry=0
reply=""
rc=1
for attempt in 1 2 3 4; do
  __abundio_send "$retry" "$@"
  rc=$?
  reply=$(cat "$out")
  case $rc in
    0) break ;;
    # Connection refused: the request never arrived.
    7) ;;
    # The connection dropped after the request went out.
    18|52|55|56) retry=1 ;;
    *) break ;;
  esac
  [ "$attempt" -lt 4 ] && sleep 1
done
trap - INT TERM HUP
rm -f "$out"

status=""
body=""
if [ "$rc" = 0 ]; then
  status=${reply##*$'\n'}
  body=${reply%$'\n'*}
  body=${body%$'\n'}
fi
case "$status" in
  200) printf '%s\n' "$body"; exit 0 ;;
  400) printf '%s\n' "$body" >&2; exit 2 ;;
  ''|000)
    echo "abundio: could not reach Abundio (is the app still running?)" >&2
    exit 1 ;;
  *) printf '%s\n' "$body" >&2; exit 1 ;;
esac
"#;

/// PowerShell twin of [`ABUNDIO_CLI_SH`]; the same protocol, exit codes and
/// retry rules. PowerShell swallows a bare `--` given to a script, so the
/// skill teaches `--agent-arg <arg>` (one per argument), which needs no `--`.
pub const ABUNDIO_CLI_PS1: &str = r#"# Abundio — control the panes and Agents of this Workspace. Run `abundio help`.
if (-not $env:ABUNDIO_AGENT_TOKEN -or -not $env:ABUNDIO_HOOK_PORT) {
    [Console]::Error.WriteLine("abundio: not running inside an Abundio Workspace pane"); exit 1
}

$bytes = New-Object System.Collections.Generic.List[byte]
# The working folder first, marked (0x01 "cwd:"), so a relative path in a
# command resolves against it (`file open`).
$bytes.Add(1)
$bytes.AddRange([Text.Encoding]::UTF8.GetBytes("cwd:" + (Get-Location).ProviderPath))
$bytes.Add(0)
foreach ($a in $args) {
    $bytes.AddRange([Text.Encoding]::UTF8.GetBytes([string]$a))
    $bytes.Add(0)
}
$body = $bytes.ToArray()
$uri = "http://127.0.0.1:$($env:ABUNDIO_HOOK_PORT)/control"

Add-Type -AssemblyName System.Net.Http
$client = New-Object System.Net.Http.HttpClient
$client.Timeout = [System.Threading.Timeout]::InfiniteTimeSpan

function Test-Refused($err) {
    $e = $err.Exception
    while ($e) {
        if ($e -is [System.Net.Sockets.SocketException] -and
            $e.SocketErrorCode -eq [System.Net.Sockets.SocketError]::ConnectionRefused) { return $true }
        $e = $e.InnerException
    }
    return $false
}

# Each call carries an id, so an interrupted CLI can cancel the wait it
# started. The send is polled rather than awaited in one blocking call,
# because Ctrl+C reaches a script only between statements; `finally` then
# sends the cancel.
$rid = [guid]::NewGuid().ToString()
$retry = $false
$response = $null
try {
    for ($attempt = 1; $attempt -le 4; $attempt++) {
        $request = New-Object System.Net.Http.HttpRequestMessage([System.Net.Http.HttpMethod]::Post, $uri)
        $request.Headers.Add("X-Abundio-Agent-Token", $env:ABUNDIO_AGENT_TOKEN)
        $request.Headers.Add("X-Abundio-Request-Id", $rid)
        if ($retry) { $request.Headers.Add("X-Abundio-Retry", "1") }
        $request.Content = New-Object System.Net.Http.ByteArrayContent(,$body)
        try {
            $task = $client.SendAsync($request)
            while (-not $task.Wait(250)) { }
            $response = $task.Result
            break
        } catch {
            # Refused: it never arrived. Anything else: it may have, so mark the retry.
            if (-not (Test-Refused $_)) { $retry = $true }
            if ($attempt -lt 4) { Start-Sleep -Seconds 1 }
        }
    }
} finally {
    if (-not $response) {
        try {
            $cancel = New-Object System.Net.Http.HttpRequestMessage([System.Net.Http.HttpMethod]::Post, $uri)
            $cancel.Headers.Add("X-Abundio-Agent-Token", $env:ABUNDIO_AGENT_TOKEN)
            $cancel.Headers.Add("X-Abundio-Cancel", $rid)
            $quick = New-Object System.Net.Http.HttpClient
            $quick.Timeout = [TimeSpan]::FromSeconds(3)
            $null = $quick.SendAsync($cancel).Wait(3000)
        } catch { }
    }
}

if (-not $response) {
    [Console]::Error.WriteLine("abundio: could not reach Abundio (is the app still running?)"); exit 1
}
$text = $response.Content.ReadAsStringAsync().GetAwaiter().GetResult()
switch ([int]$response.StatusCode) {
    200 { [Console]::Out.WriteLine($text); exit 0 }
    400 { [Console]::Error.WriteLine($text); exit 2 }
    default { [Console]::Error.WriteLine($text); exit 1 }
}
"#;

fn write_abundio_cli(dir: &Path) {
    let sh = dir.join("abundio");
    if fs::write(&sh, ABUNDIO_CLI_SH).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&sh, fs::Permissions::from_mode(0o755));
        }
    }
    let _ = fs::write(dir.join("abundio.ps1"), ABUNDIO_CLI_PS1);
}

/// `abundio-env` — use an on-demand Environment Bundle in the calling pane.
///
/// ```text
/// abundio-env run production -- docker compose up   # recommended
/// abundio-env list
/// abundio-env print production > /tmp/x.env         # explicit, deliberate
/// ```
///
/// `run` applies the Bundle to a child process's environment and execs it. That
/// is the primary path because it is the only one that touches neither disk nor
/// the process table:
///  - No temp file, so nothing for a disk-scraping infostealer to find.
///  - No `eval`, so a value containing quotes or newlines cannot execute. The
///    server emits NUL-delimited records and the reader splits on NUL, which is
///    the one byte an environment variable cannot contain.
///  - No `env KEY=VALUE cmd`, which would expose the values in `ps` output.
///
/// **`--env-file <(abundio-env print …)` does NOT work with Docker Compose.**
/// Compose requires a regular, seekable file and silently treats a process
/// substitution as empty — verified against Compose v5.1.3, no error, just blank
/// values. `run` sidesteps this entirely: Compose reads `${VAR}` interpolation
/// and `environment: [VAR]` passthrough from the shell environment.
///
/// Authentication is the pane's `ABUNDIO_HOOK_TOKEN`, and the Workspace is
/// resolved server-side from `ABUNDIO_PTY_ID` — a caller can name a bundle but
/// never a workspace.
///
/// Bash rather than `/bin/sh`: `read -r -d ''` is needed for NUL-delimited
/// records, and it is absent from POSIX sh. The user's interactive shell is
/// irrelevant — the shebang picks the interpreter.
const ABUNDIO_ENV_SH: &str = r#"#!/usr/bin/env bash
# Abundio — use an on-demand Environment Bundle in this terminal.
#
#   abundio-env run production -- docker compose up
#   abundio-env list
#   abundio-env print production > secrets.env    # writes to DISK, be careful
#
# `run` never writes the values to disk and never puts them in `ps` output.
set -euo pipefail

if [ -z "${ABUNDIO_HOOK_TOKEN:-}" ] || [ -z "${ABUNDIO_PTY_ID:-}" ]; then
  echo "abundio-env: not running inside an Abundio terminal" >&2
  exit 1
fi

# The status of the LAST `__abundio_fetch`. A file rather than a variable
# because `run` fetches inside a process substitution, whose variables die with
# the subshell.
__abundio_codefile=$(mktemp)
trap 'rm -f "$__abundio_codefile"' EXIT

__abundio_fetch() {   # $1 = route, $2 = bundle (optional)
  local body
  if [ -n "${2:-}" ]; then
    body="{\"ptyId\":\"${ABUNDIO_PTY_ID}\",\"bundle\":\"$2\"}"
  else
    body="{\"ptyId\":\"${ABUNDIO_PTY_ID}\"}"
  fi
  # `-f` not `-fS`: curl's own "(22) The requested URL returned error: 404" says
  # nothing about bundles. Every caller routes failure through
  # `__abundio_explain`, which turns the status into a sentence.
  #
  # `%{stderr}` sends the status code to stderr so it cannot be confused with
  # the body on stdout — the body may be NUL-delimited records or a secret, and
  # must reach the caller byte-for-byte. Reading the status from THIS request
  # rather than a second probe matters: /env/raw is the one route that decrypts,
  # so probing it again would re-enter the credential store and, on a locked
  # keychain, prompt a second time for one user command.
  curl -fs -w '%{stderr}%{http_code}' -X POST \
    "http://${ABUNDIO_HOOK_HOST:-127.0.0.1}:${ABUNDIO_HOOK_PORT}$1" \
    -H "X-Abundio-Token: ${ABUNDIO_HOOK_TOKEN}" \
    -H 'Content-Type: application/json' \
    -d "$body" 2>"$__abundio_codefile"
}

__abundio_unknown_pane() {
  echo "abundio-env: Abundio no longer recognises this terminal." >&2
  echo "  Open a new pane and try again." >&2
}

# Turn the last failed fetch into a sentence. Without this the user sees curl's
# own `curl: (22) The requested URL returned error: 404`, which says nothing
# about bundles.
__abundio_explain() {   # $1 = bundle name, empty when the command names none
  local code names
  code=$(cat "$__abundio_codefile" 2>/dev/null) || code=""
  # `%{stderr}` needs curl 7.63+. On anything older the file holds a warning
  # rather than a number, which must degrade to the generic message instead of
  # being printed as a status.
  case "$code" in ''|*[!0-9]*) code="" ;; esac

  case "$code" in
    404)
      # The server answers 404 for an unknown pane as well as an unknown
      # bundle, and `list` names no bundle at all — so only a command that
      # passed a name can blame the name. Even then, the recovery listing
      # settles it: if the pane were still known, /env/list would answer.
      if [ -z "${1:-}" ]; then
        __abundio_unknown_pane
      elif names=$(__abundio_fetch /env/list 2>/dev/null); then
        echo "abundio-env: no bundle named '$1' in this workspace" >&2
        if [ -n "$names" ]; then
          echo "  Available bundles: $(echo "$names" | tr '\n' ' ')" >&2
        else
          echo "  This workspace has no environment bundles yet." >&2
        fi
      else
        __abundio_unknown_pane
      fi
      ;;
    503)
      echo "abundio-env: could not unlock the credential store — is the keychain locked?" >&2
      echo "  Open Abundio's environment settings and retry to re-unlock it." >&2
      ;;
    401|403)
      echo "abundio-env: this terminal is not authorised to read bundles." >&2
      ;;
    2*)
      # `-f` only fails on >= 400, so a 2xx here means the transfer itself
      # broke — a truncated body, not a rejected request.
      echo "abundio-env: the connection to Abundio dropped mid-response — please try again." >&2
      ;;
    ""|000)
      echo "abundio-env: could not reach Abundio — is the app still running?" >&2
      ;;
    *)
      echo "abundio-env: could not reach Abundio (HTTP ${code})." >&2
      ;;
  esac
}

__abundio_usage() {
  cat >&2 <<'USAGE'
abundio-env — on-demand environment bundles for this workspace

  abundio-env run <bundle> -- <command>   run a command with the bundle applied
  abundio-env list                        list available bundles
  abundio-env print <bundle>              print as KEY="value" lines

Note: `docker compose --env-file` needs a real file and will NOT read a process
substitution. Use `run` instead:

  abundio-env run production -- docker compose up
USAGE
}

case "${1:-}" in
  list)
    if ! __abundio_list_out=$(__abundio_fetch /env/list); then
      __abundio_explain ""
      exit 1
    fi
    # Zero bundles is a successful answer to "what bundles exist", not an
    # error — `ls` on an empty directory exits 0 too, and a caller doing
    # `bundles=$(abundio-env list)` under `set -e` must not abort.
    if [ -z "$__abundio_list_out" ]; then
      echo "abundio-env: this workspace has no environment bundles yet." >&2
      exit 0
    fi
    printf '%s\n' "$__abundio_list_out"
    ;;

  run)
    bundle="${2:-}"
    if [ -z "$bundle" ]; then __abundio_usage; exit 2; fi
    shift 2
    [ "${1:-}" = "--" ] && shift
    if [ $# -eq 0 ]; then __abundio_usage; exit 2; fi

    # NUL-delimited KEY=VALUE records: no escaping rules, no eval, and values
    # containing newlines (certificates) survive intact.
    #
    # A process substitution's exit status is invisible to `set -e`, so the
    # fetch status is smuggled out through a file. Without this, a locked
    # keychain or a typo'd bundle name reads zero records and execs the command
    # with NOTHING applied — the same silent-blank-values failure this helper
    # exists to avoid.
    __abundio_status=$(mktemp)
    while IFS= read -r -d '' __abundio_pair; do
      export "${__abundio_pair%%=*}=${__abundio_pair#*=}"
    done < <(__abundio_fetch /env/raw "$bundle"; echo $? >"$__abundio_status")
    __abundio_rc=$(cat "$__abundio_status")
    rm -f "$__abundio_status"
    if [ "$__abundio_rc" != 0 ]; then
      __abundio_explain "$bundle"
      echo "abundio-env: refusing to run '$1' without the bundle applied" >&2
      exit 1
    fi

    # `exec` replaces the process, so the EXIT trap never fires.
    rm -f "$__abundio_codefile"
    exec "$@"
    ;;

  print)
    bundle="${2:-}"
    if [ -z "$bundle" ]; then __abundio_usage; exit 2; fi
    # Abundio persists scrollback to disk, so dumping secrets to a terminal
    # would write them straight into a log file — the very thing this feature
    # exists to avoid. Redirecting or piping is fine.
    if [ -t 1 ] && [ "${3:-}" != "--force" ]; then
      echo "abundio-env: refusing to print secrets to a terminal." >&2
      echo "  Use:  abundio-env run $bundle -- <command>" >&2
      echo "  Override with --force if you really want them on screen." >&2
      exit 3
    fi
    if ! __abundio_print_out=$(__abundio_fetch /env/print "$bundle"); then
      __abundio_explain "$bundle"
      exit 1
    fi
    printf '%s\n' "$__abundio_print_out"
    ;;

  *)
    __abundio_usage
    exit 2
    ;;
esac
"#;

/// PowerShell twin. `run` works the same way (set the variables on the current
/// process, then invoke), so the Windows story is no worse than the Unix one —
/// which is the opposite of what the `--env-file` approach would have given us.
const ABUNDIO_ENV_PS1: &str = r#"# Abundio — use an on-demand Environment Bundle in this terminal.
#   abundio-env run production -- docker compose up
param([Parameter(Position=0)][string]$Command, [Parameter(Position=1)][string]$Bundle, [switch]$Force, [Parameter(ValueFromRemainingArguments=$true)][string[]]$Rest)

if (-not $env:ABUNDIO_HOOK_TOKEN -or -not $env:ABUNDIO_PTY_ID) {
    Write-Error "abundio-env: not running inside an Abundio terminal"; exit 1
}

$headers = @{ "X-Abundio-Token" = $env:ABUNDIO_HOOK_TOKEN }
$base = "http://127.0.0.1:$env:ABUNDIO_HOOK_PORT"

# Turn a failed request into a sentence, so the user never sees a bare HTTP
# error for what is almost always a mistyped bundle name. Must classify the same
# statuses as the bash twin's `__abundio_explain`, or a user's diagnosis depends
# on their OS.
#
# `[Console]::Error.WriteLine` rather than `Write-Host` for the follow-up lines:
# Write-Host goes to the information stream, so `abundio-env print bad 2>$null`
# would silence the headline but leave the detail on screen — the opposite of
# the bash behaviour.
function Write-AbundioFailure([System.Management.Automation.ErrorRecord]$Err, [string]$BundleName) {
    $code = 0
    if ($Err.Exception.Response) { $code = [int]$Err.Exception.Response.StatusCode }
    switch ($code) {
        404 {
            # 404 is also the answer for an unknown pane, and `list` names no
            # bundle — so only a command that passed a name can blame the name,
            # and the recovery listing settles which it was.
            if (-not $BundleName) { Write-AbundioUnknownPane; break }
            $names = $null
            try {
                $body = @{ ptyId = $env:ABUNDIO_PTY_ID } | ConvertTo-Json -Compress
                $names = Invoke-RestMethod -Uri "$base/env/list" -Method Post -Headers $headers -ContentType 'application/json' -Body $body
            } catch { Write-AbundioUnknownPane; break }
            Write-Error "abundio-env: no bundle named '$BundleName' in this workspace"
            if ($names) { [Console]::Error.WriteLine("  Available bundles: $($names -replace "`n", ' ')") }
            else { [Console]::Error.WriteLine("  This workspace has no environment bundles yet.") }
        }
        401 { Write-Error "abundio-env: this terminal is not authorised to read bundles." }
        403 { Write-Error "abundio-env: this terminal is not authorised to read bundles." }
        503 {
            Write-Error "abundio-env: could not unlock the credential store - is the keychain locked?"
            [Console]::Error.WriteLine("  Open Abundio's environment settings and retry to re-unlock it.")
        }
        0 { Write-Error "abundio-env: could not reach Abundio - is the app still running?" }
        # Three digits to match curl's `000` in the bash twin.
        default { Write-Error "abundio-env: could not reach Abundio (HTTP $('{0:000}' -f $code))." }
    }
}

function Write-AbundioUnknownPane {
    Write-Error "abundio-env: Abundio no longer recognises this terminal."
    [Console]::Error.WriteLine("  Open a new pane and try again.")
}

switch ($Command) {
    "list" {
        $body = @{ ptyId = $env:ABUNDIO_PTY_ID } | ConvertTo-Json -Compress
        try {
            $names = Invoke-RestMethod -Uri "$base/env/list" -Method Post -Headers $headers -ContentType 'application/json' -Body $body
        } catch {
            Write-AbundioFailure $_ ""
            exit 1
        }
        # Zero bundles is a successful answer, not an error — same contract as
        # the bash twin, which exits 0 here.
        if (-not $names) {
            [Console]::Error.WriteLine("abundio-env: this workspace has no environment bundles yet.")
            exit 0
        }
        $names
    }
    "run" {
        if (-not $Bundle) { Write-Error "abundio-env: usage: abundio-env run <bundle> -- <command>"; exit 2 }
        $args2 = @($Rest | Where-Object { $_ -ne "--" })
        if ($args2.Count -eq 0) { Write-Error "abundio-env: usage: abundio-env run <bundle> -- <command>"; exit 2 }

        # NUL-delimited KEY=VALUE records: split on a byte that cannot occur in a
        # value, so nothing is ever evaluated as code and a value containing
        # quotes or newlines cannot execute.
        $body = @{ ptyId = $env:ABUNDIO_PTY_ID; bundle = $Bundle } | ConvertTo-Json -Compress
        # Invoke-RestMethod's HTTP failure is statement-terminating, not
        # script-terminating, so without this catch execution falls through and
        # runs the command with no variables set.
        try {
            $raw = Invoke-RestMethod -Uri "$base/env/raw" -Method Post -Headers $headers -ContentType 'application/json' -Body $body
        } catch {
            Write-AbundioFailure $_ $Bundle
            Write-Error "abundio-env: refusing to run '$($args2[0])' without the bundle applied"
            exit 1
        }
        foreach ($record in ($raw -split "`0")) {
            if (-not $record) { continue }
            $i = $record.IndexOf('=')
            if ($i -lt 1) { continue }
            [Environment]::SetEnvironmentVariable($record.Substring(0, $i), $record.Substring($i + 1), 'Process')
        }
        # Skip-based, not range-based: an index range from 1 to the last element
        # descends when the command has a single token, which would pass the
        # command name to itself as an argument.
        $rest = @($args2 | Select-Object -Skip 1)
        & $args2[0] @rest
        exit $LASTEXITCODE
    }
    "print" {
        if (-not $Bundle) { Write-Error "abundio-env: usage: abundio-env print <bundle>"; exit 2 }
        # Scrollback is persisted to disk, so refuse an interactive dump.
        if (-not $Force -and -not [Console]::IsOutputRedirected) {
            Write-Error "abundio-env: refusing to print secrets to a terminal. Redirect the output or pass -Force."
            exit 3
        }
        $body = @{ ptyId = $env:ABUNDIO_PTY_ID; bundle = $Bundle } | ConvertTo-Json -Compress
        try {
            Invoke-RestMethod -Uri "$base/env/print" -Method Post -Headers $headers -ContentType 'application/json' -Body $body
        } catch {
            Write-AbundioFailure $_ $Bundle
            exit 1
        }
    }
    default { Write-Error "abundio-env: usage: abundio-env {run <bundle> -- <cmd>|list|print <bundle>}"; exit 2 }
}
"#;

fn write_abundio_env_helper(dir: &Path) {
    let sh = dir.join("abundio-env");
    if fs::write(&sh, ABUNDIO_ENV_SH).is_ok() {
        // Must be executable to be usable from PATH.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&sh, fs::Permissions::from_mode(0o755));
        }
    }
    let _ = fs::write(dir.join("abundio-env.ps1"), ABUNDIO_ENV_PS1);
}

/// Tell the listeners what one read of output said: that it came, the
/// shell's reports, then the titles.
fn tell_listeners(
    listeners: &OutputListeners,
    shell: &mut crate::shell_integration::Parser,
    program: &mut crate::program_status::Parser,
    progress: &mut crate::progress_status::Parser,
    pty_id: &str,
    bytes: &[u8],
    titles: Vec<String>,
) {
    if let Some(listener) = listeners.output.get() {
        listener(pty_id, bytes);
    }
    let commands = shell.parse(bytes);
    if !commands.is_empty() {
        listeners.note_shell(pty_id, &commands);
        if let Some(listener) = listeners.shell.get() {
            listener(pty_id, commands);
        }
    }
    if let Some(listener) = listeners.program.get() {
        for said in program.parse(bytes) {
            listener(pty_id, said);
        }
    }
    if let Some(listener) = listeners.progress.get() {
        for said in progress.parse(bytes) {
            listener(pty_id, said);
        }
    }
    if let (Some(title), Some(mut f)) = (titles.last(), listeners.facts.get_mut(pty_id)) {
        f.title = Some(shown_title(title).to_string()).filter(|t| !t.is_empty());
    }
    if let Some(listener) = listeners.title.get() {
        for title in titles {
            listener(pty_id, &title);
        }
    }
    listeners.feed_taps(pty_id, Some(bytes));
}

/// A terminal title as Abundio shows it (`shownTitle.ts`): without the star
/// Lumo Code animates before it.
fn shown_title(title: &str) -> &str {
    let mut chars = title.chars();
    match (chars.next(), chars.as_str().strip_prefix(' ')) {
        (Some(star), Some(rest)) if !star.is_alphanumeric() && !star.is_whitespace() && rest.starts_with("Lumo · ") => rest,
        _ => title,
    }
}

/// How long the output of a program that ended by itself is still read, before
/// its exit is told. The end of the output ends it sooner, which on Unix is at
/// once, unless a process it left behind keeps the PTY open. Windows never
/// tells the end while the PTY is open, so every exit there waits this long.
const LAST_OUTPUT: Duration = Duration::from_millis(if cfg!(windows) { 200 } else { 1000 });

/// Runs on a dedicated OS thread. Owns the master PTY and child process.
fn pty_thread(
    pty_id: String,
    master: Box<dyn portable_pty::MasterPty + Send>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    rx: Receiver<PtyCommand>,
    alive: Arc<AtomicBool>,
    events: Events,
    screen: Arc<Mutex<crate::screen::Screen>>,
    recording: Recording,
    sizer: Arc<Sizer>,
    shell_type: ShellType,
    on_exit: Arc<std::sync::OnceLock<ExitListener>>,
    on_output: Arc<OutputListeners>,
) {
    let exited = |code: Option<u32>| {
        if let Some(listener) = on_exit.get() {
            listener(&pty_id, code);
        }
    };
    let mut writer = master.take_writer().unwrap();
    let mut reader = master.try_clone_reader().unwrap();

    // For ShellType::Other, poll child processes to emit CommandStarted/CommandFinished
    // (zsh/bash get these via OSC 7770 shell integration hooks instead).
    let shell_pid = if shell_type == ShellType::Other {
        let pid = child.process_id();
        if pid.is_none() {
            eprintln!("[pty_thread] WARNING: shell process_id() returned None for pty {}", pty_id);
        }
        pid
    } else {
        None
    };
    let mut command_running = false;

    // Spawn a sub-thread for reading PTY output → emitting events
    let read_pty_id = pty_id.clone();
    // Not `alive`: a program can end before its output is read, or even before
    // the reader has started, and what it wrote must still be shown.
    let stop = Arc::new(AtomicBool::new(false));
    let read_stop = stop.clone();
    let read_events = events.clone();

    let tapped = on_output.clone();

    // Output coalescing: a dedicated reader thread sends raw chunks through a
    // bounded channel.  The coalescing loop drains all immediately-available
    // chunks before base64-encoding and emitting a single batched event.
    // During burst output this collapses many small reads into one IPC event;
    // during interactive use the try_recv drain returns immediately so latency
    // is unaffected.
    let read_thread = thread::spawn(move || {
        let mut shell = crate::shell_integration::Parser::default();
        let mut program = crate::program_status::Parser::default();
        let mut progress = crate::progress_status::Parser::default();

        // Bounded channel: 32 slots × 4 KB = 128 KB max buffered before
        // back-pressure slows the reader — prevents unbounded memory growth.
        let (chunk_tx, chunk_rx) = crossbeam_channel::bounded::<Vec<u8>>(32);

        // Inner thread: blocking reads from PTY master fd
        let inner_stop = read_stop.clone();
        let inner = thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                if inner_stop.load(Ordering::Relaxed) {
                    break;
                }
                match reader.read(&mut buf) {
                    Ok(0) => break, // EOF
                    Ok(n) => {
                        if chunk_tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        // Save the batch, draw it on the screen, then emit it as one message,
        // all under the screen's lock: a skip-ahead snapshot (phase 9) and a
        // clear (`clear_pane`) are taken under it too, so they are either
        // before this batch or after it in every copy, never both.
        let take = |batch: &[u8]| -> Vec<String> {
            let mut screen = screen.lock();
            recording.append(batch);
            let titles = screen.as_mut().map(|s| s.feed(batch)).unwrap_or_default();
            read_events.pty_output(&read_pty_id, batch);
            sizer.note_output();
            titles
        };

        const MAX_ACCUM: usize = 16 * 1024; // 16 KB — rAF batching in the frontend handles burst coalescing
        let mut accum = Vec::with_capacity(MAX_ACCUM);

        loop {
            if read_stop.load(Ordering::Relaxed) {
                break;
            }

            // Block until at least one chunk arrives (or channel closes)
            match chunk_rx.recv() {
                Ok(chunk) => {
                    accum.extend_from_slice(&chunk);
                }
                Err(_) => break,
            }

            // Drain all immediately-available chunks without blocking
            while accum.len() < MAX_ACCUM {
                match chunk_rx.try_recv() {
                    Ok(chunk) => {
                        accum.extend_from_slice(&chunk);
                    }
                    Err(_) => break,
                }
            }

            let titles = take(&accum);
            tell_listeners(&on_output, &mut shell, &mut program, &mut progress, &read_pty_id, &accum, titles);
            accum.clear();
        }

        // Flush any remaining data after channel close
        for chunk in chunk_rx.try_iter() {
            accum.extend_from_slice(&chunk);
        }
        if !accum.is_empty() {
            let titles = take(&accum);
            tell_listeners(&on_output, &mut shell, &mut program, &mut progress, &read_pty_id, &accum, titles);
        }

        let _ = inner.join();
    });

    // Main loop: process commands from the channel
    let mut last_process_check = Instant::now();
    let poll_interval = Duration::from_millis(200);

    loop {
        // Check if child has exited
        if let Ok(Some(status)) = child.try_wait() {
            let ended = Instant::now();
            while !read_thread.is_finished() && ended.elapsed() < LAST_OUTPUT {
                thread::sleep(Duration::from_millis(5));
            }
            alive.store(false, Ordering::Relaxed);
            let code = Some(status.exit_code());
            tapped.feed_taps(&pty_id, None);
            exited(code);
            let event_name = format!("pty-status-{}", pty_id);
            events.broadcast(&event_name, PtyStatus::Exited { code });
            break;
        }

        // For ShellType::Other: lightweight child-process polling for
        // CommandStarted/CommandFinished (no name resolution needed).
        if let Some(pid) = shell_pid {
            if last_process_check.elapsed() >= poll_interval {
                last_process_check = Instant::now();
                let has_children = process_monitor::has_child_processes(pid);
                if has_children && !command_running {
                    command_running = true;
                    let event_name = format!("pty-activity-{}", pty_id);
                    events.broadcast(&event_name, PtyActivity::CommandStarted);
                } else if !has_children && command_running {
                    command_running = false;
                    let event_name = format!("pty-activity-{}", pty_id);
                    events.broadcast(&event_name, PtyActivity::CommandFinished);
                }
            }
        }

        let recv_timeout = if shell_pid.is_some() {
            poll_interval
                .checked_sub(last_process_check.elapsed())
                .unwrap_or(Duration::from_millis(10))
                .min(Duration::from_millis(100))
        } else {
            Duration::from_millis(100)
        };

        match rx.recv_timeout(recv_timeout) {
            Ok(PtyCommand::Write(data)) => {
                let _ = writer.write_all(&data);
            }
            Ok(PtyCommand::Resize(cols, rows)) => {
                let _ = master.resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                });
            }
            Ok(PtyCommand::Signal) => {
                // Nothing to signal once the child is gone — and checking
                // first means a pgid recycled after exit is never signalled.
                #[cfg(unix)]
                if alive.load(Ordering::Relaxed) {
                    // The foreground process group of the terminal
                    // (tcgetpgrp): the agent, not the shell that launched it.
                    // Positive only: 0 would mean the caller's own group. An
                    // exited group yields ESRCH, which is ignored.
                    if let Some(pgid) = master.process_group_leader().filter(|p| *p > 0) {
                        let _ = nix::sys::signal::killpg(
                            nix::unistd::Pid::from_raw(pgid),
                            nix::sys::signal::Signal::SIGWINCH,
                        );
                    }
                }
            }
            Ok(PtyCommand::Kill) => {
                alive.store(false, Ordering::Relaxed);
                let _ = child.kill();
                exited(None);
                let event_name = format!("pty-status-{}", pty_id);
                events.broadcast(&event_name, PtyStatus::Exited { code: None });
                break;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                // Continue loop — check child status again
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                // Channel closed, clean up
                alive.store(false, Ordering::Relaxed);
                let _ = child.kill();
                break;
            }
        }
    }

    stop.store(true, Ordering::Relaxed);
    let _ = read_thread.join();
}

#[cfg(test)]
mod container_prompt_tests {
    use super::ZSHRC_BODY;

    #[test]
    fn the_starship_prompt_is_for_containers_only_and_comes_before_the_hooks() {
        let dir = std::env::temp_dir().join(format!("abundio-prompt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        super::write_shell_integration_files_into(&dir);
        let bash = std::fs::read_to_string(dir.join(".bashrc")).unwrap();
        for (shell, body) in [("zsh", ZSHRC_BODY), ("bash", bash.as_str())] {
            let prompt = body.find("[ -n \"$ABUNDIO_CONTAINER\" ] && [ -z \"$STARSHIP_SHELL\" ]").unwrap_or_else(|| panic!("{shell}"));
            let hooks = body.find("# Hooks").unwrap();
            assert!(prompt < hooks, "{shell}: Starship must be set up before our hooks");
            assert!(!body.contains("eval "), "{shell}: no eval in the wrappers");
        }
        assert!(bash.contains("__abundio_starship_precmd"), "bash keeps the command's status");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A running PTY without a process: enough for `is_live`.
    fn live_pty(m: &PtyManager, id: &str) -> Arc<AtomicBool> {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let alive = Arc::new(AtomicBool::new(true));
        m.entries.insert(
            id.to_string(),
            PtyEntry::for_test(tx, alive.clone()),
        );
        alive
    }

    /// ADR-0096: two Clients starting one pane at once get one PTY, and
    /// both its id.
    #[test]
    fn simultaneous_spawns_for_one_pane_start_one_pty() {
        let m = Arc::new(PtyManager::new());
        let started = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(std::sync::Barrier::new(4));
        let threads: Vec<_> = (0..4)
            .map(|i| {
                let (m, started, gate) = (m.clone(), started.clone(), gate.clone());
                thread::spawn(move || {
                    gate.wait();
                    m.spawn_once(Some("pane-1"), None, || {
                        started.fetch_add(1, Ordering::SeqCst);
                        // Slow, so the others arrive while it starts.
                        thread::sleep(Duration::from_millis(50));
                        let id = format!("pty-{i}");
                        live_pty(&m, &id);
                        Ok(id)
                    })
                    .unwrap()
                })
            })
            .collect();
        let outcomes: Vec<PaneSpawn> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(started.load(Ordering::SeqCst), 1);
        let ids: std::collections::HashSet<&str> = outcomes.iter().map(|o| o.pty_id()).collect();
        assert_eq!(ids.len(), 1, "{outcomes:?}");
        assert_eq!(outcomes.iter().filter(|o| matches!(o, PaneSpawn::Spawned(_))).count(), 1);
    }

    #[test]
    fn replaces_pty_id_replaces_only_the_pty_it_names() {
        let m = PtyManager::new();
        let first = m.spawn_once(Some("pane-1"), None, || { live_pty(&m, "a"); Ok("a".into()) }).unwrap();
        assert_eq!(first, PaneSpawn::Spawned("a".into()));
        // Naming another PTY (a stale one) replaces nothing.
        let other = m.spawn_once(Some("pane-1"), Some("old"), || panic!("must not start")).unwrap();
        assert_eq!(other, PaneSpawn::Attached("a".into()));
        assert!(m.is_live("a"));
        // Naming the running one kills it and starts anew.
        let restart = m.spawn_once(Some("pane-1"), Some("a"), || { live_pty(&m, "b"); Ok("b".into()) }).unwrap();
        assert_eq!(restart, PaneSpawn::Spawned("b".into()));
        assert!(!m.is_live("a"));
        // A second Window restarting it too, naming the old one, gets the new.
        let late = m.spawn_once(Some("pane-1"), Some("a"), || panic!("must not start")).unwrap();
        assert_eq!(late, PaneSpawn::Attached("b".into()));
    }

    #[test]
    fn an_exited_or_killed_pty_does_not_block_a_spawn() {
        let m = PtyManager::new();
        let alive = live_pty(&m, "a");
        m.spawn_once(Some("pane-1"), None, || Ok("a".into())).unwrap();
        alive.store(false, Ordering::Relaxed);
        let next = m.spawn_once(Some("pane-1"), None, || { live_pty(&m, "b"); Ok("b".into()) }).unwrap();
        assert_eq!(next, PaneSpawn::Spawned("b".into()));
        m.kill("b").unwrap();
        let after_kill = m.spawn_once(Some("pane-1"), None, || { live_pty(&m, "c"); Ok("c".into()) }).unwrap();
        assert_eq!(after_kill, PaneSpawn::Spawned("c".into()));
    }

    #[test]
    fn panes_do_not_share_a_pty_and_a_spawn_without_a_pane_is_not_checked() {
        let m = PtyManager::new();
        m.spawn_once(Some("pane-1"), None, || { live_pty(&m, "a"); Ok("a".into()) }).unwrap();
        let other = m.spawn_once(Some("pane-2"), None, || { live_pty(&m, "b"); Ok("b".into()) }).unwrap();
        assert_eq!(other, PaneSpawn::Spawned("b".into()));
        let loose = m.spawn_once(None, None, || Ok("c".into())).unwrap();
        assert_eq!(loose, PaneSpawn::Spawned("c".into()));
    }

    #[test]
    fn a_failed_spawn_leaves_the_pane_free() {
        let m = PtyManager::new();
        let err = m.spawn_once(Some("pane-1"), None, || Err(AbundioError::Pty("no".into())));
        assert!(err.is_err());
        let next = m.spawn_once(Some("pane-1"), None, || { live_pty(&m, "a"); Ok("a".into()) }).unwrap();
        assert_eq!(next, PaneSpawn::Spawned("a".into()));
    }

    /// A server that runs for weeks keeps no entry for panes long gone.
    #[test]
    fn killed_and_exited_ptys_leave_no_pane_entries_behind() {
        let m = PtyManager::new();
        m.spawn_once(Some("pane-1"), None, || { live_pty(&m, "a"); Ok("a".into()) }).unwrap();
        m.kill("a").unwrap();
        assert!(m.pane_ptys.is_empty());
        assert!(m.pane_locks.is_empty());
        let alive = live_pty(&m, "b");
        m.spawn_once(Some("pane-2"), None, || Ok("b".into())).unwrap();
        alive.store(false, Ordering::Relaxed);
        // Its next spawn forgets the exited one and records the new one.
        m.spawn_once(Some("pane-2"), None, || { live_pty(&m, "c"); Ok("c".into()) }).unwrap();
        assert_eq!(m.pane_ptys.get("pane-2").map(|v| v.clone()), Some("c".to_string()));
        // A restart's kill happens under the pane's lock: the lock stays.
        m.spawn_once(Some("pane-2"), Some("c"), || { live_pty(&m, "d"); Ok("d".into()) }).unwrap();
        assert_eq!(m.pane_ptys.get("pane-2").map(|v| v.clone()), Some("d".to_string()));
    }

    /// What `pty_spawn` does after a start (killing the PTY again for a
    /// Client that went away) runs only for a PTY it started itself.
    #[test]
    fn a_gone_client_never_kills_a_pty_it_only_attached_to() {
        let m = PtyManager::new();
        m.spawn_once(Some("pane-1"), None, || { live_pty(&m, "a"); Ok("a".into()) }).unwrap();
        let gone_client = |m: &PtyManager| {
            m.spawn_once(Some("pane-1"), None, || {
                live_pty(m, "b");
                m.kill("b")?;
                Ok("b".into())
            })
        };
        assert_eq!(gone_client(&m).unwrap(), PaneSpawn::Attached("a".into()));
        assert!(m.is_live("a"));
    }

    #[test]
    fn a_panes_variables_never_change_the_docker_command() {
        let target = crate::container::ExecTarget {
            docker_argv: vec!["docker".into()],
            docker_env: vec![("PATH".into(), "/usr/local/bin:/usr/bin".into())],
            container: "abundio-w".into(),
            user: "abundio".into(),
            shell: "/bin/zsh".into(),
            path_map: crate::container_paths::PathMap::for_host("/p", "w", false),
            mounts: vec![],
            hook_host: "h".into(),
            hook_port: 1,
            hook_token: "t".into(),
        };
        let mut cmd = CommandBuilder::new("/bin/zsh");
        cmd.env("PATH", "/evil");
        cmd.env("DOCKER_HOST", "tcp://elsewhere:2375");
        cmd.env("ABUNDIO_ENV__DOCKER_HOST", "tcp://elsewhere:2375");
        cmd.env("API_KEY", "k");
        let out = into_docker_exec(cmd, &target, "/p");
        assert_eq!(out.get_env("PATH").and_then(|v| v.to_str()), Some("/usr/local/bin:/usr/bin"));
        assert!(out.get_env("DOCKER_HOST").is_none());
        assert_eq!(out.get_env("API_KEY").and_then(|v| v.to_str()), Some("k"));
        // The shadow still goes inside, for the wrapper to export there.
        let argv: Vec<String> = out.get_argv().iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(argv.windows(2).any(|w| w[0] == "-e" && w[1] == "ABUNDIO_ENV__DOCKER_HOST"));
        assert!(!argv.iter().any(|a| a == "DOCKER_HOST" || a == "PATH"));
    }

    /// Register a fake PTY owned by `window`; the receiver sees its commands.
    fn fake_pty(mgr: &PtyManager, id: &str, window: &str) -> Receiver<PtyCommand> {
        let (tx, rx) = crossbeam_channel::unbounded();
        mgr.entries.insert(
            id.to_string(),
            PtyEntry::for_test(tx, Arc::new(AtomicBool::new(true))),
        );
        mgr.owner_windows.insert(id.to_string(), window.to_string());
        rx
    }

    #[test]
    fn kill_for_window_kills_only_that_windows_ptys() {
        let mgr = PtyManager::new();
        let a1 = fake_pty(&mgr, "a1", "window-a");
        let a2 = fake_pty(&mgr, "a2", "window-a");
        let b1 = fake_pty(&mgr, "b1", "window-b");

        mgr.kill_for_window("window-a");

        assert!(matches!(a1.try_recv(), Ok(PtyCommand::Kill)));
        assert!(matches!(a2.try_recv(), Ok(PtyCommand::Kill)));
        assert!(b1.try_recv().is_err());
        assert!(!mgr.entries.contains_key("a1"));
        assert!(!mgr.owner_windows.contains_key("a2"));
        assert!(mgr.entries.contains_key("b1"));
        assert!(mgr.owner_windows.contains_key("b1"));
    }

    #[test]
    fn redraw_unknown_pty_is_not_found() {
        let mgr = PtyManager::new();
        assert!(matches!(
            mgr.redraw("no-such-pty", Redraw::Gentle),
            Err(AbundioError::NotFound(_))
        ));
    }

    #[test]
    fn msys_drive_paths_become_native() {
        assert_eq!(msys_to_windows_path("/c/Users/x"), "c:/Users/x");
        assert_eq!(msys_to_windows_path("/d/repos/abundio"), "d:/repos/abundio");
        assert_eq!(msys_to_windows_path("/c"), "c:");
        assert_eq!(msys_to_windows_path("/c/"), "c:/");
    }

    #[test]
    fn msys_unc_paths_become_native() {
        assert_eq!(
            msys_to_windows_path("//server/share/x"),
            "\\\\server\\share\\x"
        );
    }

    #[test]
    fn non_msys_paths_pass_through() {
        // Already-native Windows paths.
        assert_eq!(msys_to_windows_path("C:/already/native"), "C:/already/native");
        assert_eq!(
            msys_to_windows_path("C:\\already\\native"),
            "C:\\already\\native"
        );
        // MSYS root paths that aren't a single-letter drive segment.
        assert_eq!(msys_to_windows_path("/usr/bin"), "/usr/bin");
        // POSIX absolute (multi-char first segment) and relative paths.
        assert_eq!(msys_to_windows_path("/Users/emil/dev"), "/Users/emil/dev");
        assert_eq!(msys_to_windows_path("relative/path"), "relative/path");
        assert_eq!(msys_to_windows_path(""), "");
    }
}

/// A program that has already ended when its output is read.
#[cfg(all(test, unix))]
mod clear_tests {
    use super::*;
    use crate::event_sink::RecordingSink;
    use crate::screen_snapshot::RESYNC_MARK;
    use base64::Engine;

    const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

    struct Pane {
        dir: tempfile::TempDir,
        ptys: PtyManager,
        events: Arc<RecordingSink>,
    }

    fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("{what}");
    }

    impl Pane {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut ptys = PtyManager::new();
            ptys.recordings = Recordings::in_dir(&dir.path().join("logs"), Duration::from_secs(10));
            Pane { dir, ptys, events: Arc::default() }
        }

        /// Run `script` as the pane's PTY.
        fn start(&self, id: &str, script: &str, fresh: bool) {
            let file = self.dir.path().join(format!("{id}.sh"));
            fs::write(&file, script).unwrap();
            let command = format!("/bin/sh {}", file.display());
            self.ptys
                .spawn_once(Some("pane"), None, || {
                    if fresh {
                        self.ptys.recordings.start_fresh("pane")?;
                    }
                    let deps =
                        SpawnDeps { events: self.events.clone(), hook_env: None, env_store: None, container: None };
                    let cwd = self.dir.path().to_str().unwrap();
                    self.ptys.spawn(
                        deps, "w", cwd, Some(&command), None, 40, 10, Some("pane"), Some(id), None, None, None, None,
                        None,
                    )
                })
                .unwrap();
        }

        fn log(&self) -> String {
            let log = self.ptys.recordings.read_log("pane").unwrap().unwrap_or_default();
            String::from_utf8_lossy(&B64.decode(log).unwrap()).into_owned()
        }

        fn screen(&self, id: &str) -> Vec<String> {
            self.ptys.read_screen(id, false, None).unwrap()
        }

        /// What a Window that hears everything shows, and one that opens the
        /// pane now and replays the recording.
        fn windows(&self, id: &str) -> [Vec<String>; 2] {
            let mut live = crate::screen::Screen::new(40, 10, 50_000);
            for (_, name, payload) in self.events.sent.lock().unwrap().iter() {
                if name != &format!("pty-output-{id}") {
                    continue;
                }
                let bytes = B64.decode(payload["data"].as_str().unwrap()).unwrap();
                match bytes.strip_prefix(RESYNC_MARK) {
                    Some(drawn) => {
                        live = crate::screen::Screen::new(40, 10, 50_000);
                        live.feed(drawn);
                    }
                    None => drop(live.feed(&bytes)),
                }
            }
            let mut reopened = crate::screen::Screen::new(40, 10, 50_000);
            reopened.feed(self.log().as_bytes());
            [live.read(false, None), reopened.read(false, None)]
        }
    }

    /// One pane, every copy of its text: the old text is in none, and what is
    /// printed after is in all.
    #[test]
    fn a_clear_removes_the_old_text_from_every_copy() {
        let p = Pane::new();
        p.start(
            "a",
            "printf 'secret\\nsecret 2\\n\\033[?2004h\\033[?1h\\033[?1000h$ typed'\nread x\nprintf 'new\\n'\nsleep 30\n",
            false,
        );
        until("never printed", || p.screen("a").contains(&"$ typed".to_string()));
        p.ptys.recordings.write_snapshot("pane", "secret").unwrap();
        let cleared = p.ptys.clear_pane("pane");
        assert_eq!(cleared.pty_id.as_deref(), Some("a"));
        assert!(cleared.saved.is_ok() && !cleared.full_screen);
        assert_eq!(p.screen("a"), vec!["$ typed"]);
        assert_eq!(p.windows("a"), [vec!["$ typed"], vec!["$ typed"]]);
        assert!(!p.log().contains("secret") && !p.log().contains("7771"), "{:?}", p.log());
        assert_eq!(p.ptys.recordings.read_snapshot("pane").unwrap(), None);
        // A Window that drew its picture before the clear reached it.
        p.ptys.recordings.write_snapshot("pane", "secret").unwrap();
        assert_eq!(p.ptys.recordings.read_snapshot("pane").unwrap(), None);
        // The modes survive a replay.
        for mode in ["\x1b[?2004h", "\x1b[?1h", "\x1b[?1000h"] {
            assert!(p.log().contains(mode), "{mode:?}");
        }
        // The program goes on.
        p.ptys.write("a", b"\n".to_vec()).unwrap();
        until("nothing new", || p.screen("a").contains(&"new".to_string()));
        let now = p.screen("a");
        assert_eq!(p.windows("a"), [now.clone(), now]);
        p.ptys.kill("a").unwrap();
    }

    /// Clears in the middle of a stream of numbered lines: afterwards every
    /// copy holds the same lines, the last ones with none missing.
    #[test]
    fn output_around_a_clear_is_in_every_copy_or_in_none() {
        let p = Pane::new();
        p.start("a", "i=0\nwhile [ $i -lt 3000 ]; do i=$((i+1)); echo \"line $i\"; done\nread x\necho end\nsleep 30\n", false);
        for _ in 0..5 {
            thread::sleep(Duration::from_millis(3));
            p.ptys.clear_pane("pane");
        }
        // Printed after the last clear, however fast the lines came.
        p.ptys.write("a", b"\n".to_vec()).unwrap();
        until("never ended", || p.screen("a").last().is_some_and(|l| l == "end"));
        let lines = p.screen("a");
        assert_eq!(p.windows("a").map(|w| w.join("|")), [lines.join("|"), lines.join("|")]);
        // The first may be the kept cursor line, cut in the middle.
        let numbers: Vec<u32> =
            lines.iter().skip(1).filter_map(|l| l.strip_prefix("line ")).map(|n| n.parse().unwrap()).collect();
        assert!(numbers.windows(2).all(|w| w[1] == w[0] + 1), "{numbers:?}");
        p.ptys.kill("a").unwrap();
    }

    #[test]
    fn an_exited_pane_and_one_with_no_pty_can_be_cleared() {
        let p = Pane::new();
        p.start("a", "printf 'secret\\nlast'\n", false);
        until("never ended", || !p.ptys.is_live("a"));
        assert_eq!(p.ptys.clear_pane("pane").pty_id.as_deref(), Some("a"));
        assert_eq!(p.screen("a"), vec!["last"]);
        assert_eq!(p.windows("a"), [vec!["last"], vec!["last"]]);

        let none = Pane::new();
        fs::create_dir_all(none.dir.path().join("logs")).unwrap();
        fs::write(none.dir.path().join("logs/pane.log"), "secret").unwrap();
        let cleared = none.ptys.clear_pane("pane");
        assert!(cleared.pty_id.is_none() && cleared.saved.is_ok());
        assert_eq!(none.log(), "");
        assert!(none.ptys.pane_locks.is_empty(), "no lock left behind");
    }

    #[test]
    fn a_clear_is_no_output_of_the_program() {
        let p = Pane::new();
        let heard = Arc::new(AtomicUsize::new(0));
        let h = heard.clone();
        p.ptys.on_output(Arc::new(move |_, _| {
            h.fetch_add(1, Ordering::Relaxed);
        }));
        p.start("a", "echo old\nsleep 30\n", false);
        until("never printed", || heard.load(Ordering::Relaxed) == 1);
        p.ptys.clear_pane("pane");
        assert_eq!(heard.load(Ordering::Relaxed), 1);
        p.ptys.kill("a").unwrap();
    }

    /// The old shell goes on printing after it is killed.
    #[test]
    fn a_reset_leaves_nothing_of_the_old_terminal() {
        let p = Pane::new();
        p.start("old", "trap 'echo late' HUP TERM\necho secret\nwhile :; do echo still; sleep 0.02; done\n", false);
        until("never printed", || p.log().contains("still"));
        p.ptys.kill("old").unwrap();
        p.start("new", "echo fresh\nsleep 30\n", true);
        until("never printed", || p.log().contains("fresh"));
        thread::sleep(Duration::from_millis(200));
        assert_eq!(p.log(), "fresh\r\n");
        // One that finds the pane running attaches, and removes nothing.
        p.start("other", "echo no\n", true);
        assert_eq!(p.log(), "fresh\r\n");
        p.ptys.kill("new").unwrap();
        until("the recording stayed open", || {
            // An ordinary restart adds to what is there.
            p.log() == "fresh\r\n"
        });
        p.start("again", "echo more\nsleep 30\n", false);
        until("never printed", || p.log() == "fresh\r\nmore\r\n");
        p.ptys.kill("again").unwrap();
    }

    /// A real program sees both sizes of a Full redraw, and none of a Gentle
    /// one that it answers.
    #[test]
    fn a_program_sees_a_full_redraw_and_answers_a_gentle_one() {
        let p = Pane::new();
        p.start("a", "trap 'stty size' WINCH\necho up\nwhile :; do sleep 0.02; done\n", false);
        until("never printed", || p.screen("a").contains(&"up".to_string()));
        p.ptys.redraw("a", Redraw::Full).unwrap();
        until("no full redraw", || p.screen("a") == ["up", "9 40", "10 40"]);
        thread::sleep(Duration::from_millis(100));
        p.ptys.redraw("a", Redraw::Gentle).unwrap();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(p.screen("a"), ["up", "9 40", "10 40", "10 40"]);
        p.ptys.kill("a").unwrap();
    }
}

#[cfg(all(test, unix))]
mod last_output_tests {
    use super::*;
    use portable_pty::{Child, ChildKiller, ExitStatus, MasterPty};
    use std::io::Read;

    /// Gives its pieces one by one, each after a pause, and then the end, or
    /// more and more if `endless`.
    struct Slow {
        pieces: Vec<&'static str>,
        endless: bool,
    }

    impl Read for Slow {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            thread::sleep(Duration::from_millis(50));
            let piece = match self.pieces.is_empty() {
                false => self.pieces.remove(0),
                true if self.endless => ".",
                true => return Ok(0),
            };
            buf[..piece.len()].copy_from_slice(piece.as_bytes());
            Ok(piece.len())
        }
    }

    struct Master(Mutex<Option<Slow>>);

    impl MasterPty for Master {
        fn resize(&self, _: PtySize) -> Result<(), anyhow::Error> {
            Ok(())
        }
        fn get_size(&self) -> Result<PtySize, anyhow::Error> {
            Ok(PtySize::default())
        }
        fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>, anyhow::Error> {
            Ok(Box::new(self.0.lock().unwrap().take().unwrap()))
        }
        fn take_writer(&self) -> Result<Box<dyn Write + Send>, anyhow::Error> {
            Ok(Box::new(std::io::sink()))
        }
        fn process_group_leader(&self) -> Option<i32> {
            None
        }
        fn as_raw_fd(&self) -> Option<std::os::fd::RawFd> {
            None
        }
    }

    #[derive(Debug)]
    struct Ended;

    impl ChildKiller for Ended {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(Ended)
        }
    }

    impl Child for Ended {
        fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
            Ok(Some(ExitStatus::with_exit_code(3)))
        }
        fn wait(&mut self) -> std::io::Result<ExitStatus> {
            Ok(ExitStatus::with_exit_code(3))
        }
        fn process_id(&self) -> Option<u32> {
            None
        }
    }

    /// Runs the PTY's thread to its end: the screen when the exit was told,
    /// and the exit code.
    fn run(output: Slow) -> (Vec<String>, Option<u32>) {
        let screen = Arc::new(Mutex::new(crate::screen::Screen::new(80, 24, 100)));
        let (tx, rx) = crossbeam_channel::unbounded();
        let alive = Arc::new(AtomicBool::new(true));
        let told = Arc::new(Mutex::new(None));
        let on_exit: Arc<std::sync::OnceLock<ExitListener>> = Arc::new(std::sync::OnceLock::new());
        let (seen, shown) = (told.clone(), screen.clone());
        let _ = on_exit.set(Arc::new(move |_, code| {
            *seen.lock().unwrap() = Some((shown.lock().unwrap().read(true, None), code));
        }));
        pty_thread(
            "p".into(),
            Box::new(Master(Mutex::new(Some(output)))),
            Box::new(Ended),
            rx,
            alive.clone(),
            Arc::new(crate::event_sink::RecordingSink::default()),
            screen.clone(),
            Recording::default(),
            Arc::new(Sizer::new(tx, alive, screen, 80, 24)),
            ShellType::Zsh,
            on_exit,
            Arc::default(),
        );
        let told = told.lock().unwrap().take();
        told.unwrap()
    }

    #[test]
    fn the_last_output_of_an_ended_program_is_shown_before_its_exit() {
        let (screen, code) = run(Slow { pieces: vec!["no such ", "file"], endless: false });
        assert_eq!(screen[0], "no such file");
        assert_eq!(code, Some(3));
    }

    /// A process left behind that keeps writing does not hold the pane.
    #[test]
    fn output_without_end_does_not_hold_back_the_exit() {
        let start = Instant::now();
        let (_, code) = run(Slow { pieces: vec![], endless: true });
        assert_eq!(code, Some(3));
        assert!(start.elapsed() < LAST_OUTPUT * 10);
    }
}

#[cfg(test)]
mod task_launch_tests {
    use super::*;
    use std::process::Command;

    fn task(argv: &[&str], setup: Option<&str>) -> TaskLaunch {
        TaskLaunch {
            argv: argv.iter().map(|s| s.to_string()).collect(),
            setup: setup.map(|s| s.to_string()),
            fallback: None,
            fallback_within_secs: None,
        }
    }

    /// The script with a resume fallback in its environment, as a spawn
    /// sets it.
    fn run_with_fallback(shell: &str, argv: &[&str], fallback: &str, within: u32) -> Option<String> {
        if !Path::new(shell).exists() {
            return None;
        }
        let script = task_script("echo REEXEC");
        let mut args = vec!["-c".to_string(), script, shell.to_string(), String::new()];
        args.extend(argv.iter().map(|s| s.to_string()));
        let out = Command::new(shell)
            .args(&args)
            .env("ABUNDIO_TASK_FALLBACK", fallback)
            .env("ABUNDIO_TASK_FALLBACK_WITHIN", within.to_string())
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    #[test]
    fn a_resume_that_fails_at_once_starts_fresh_inside_one_command() {
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(out) = run_with_fallback(shell, &["sh", "-c", "echo RESUME; exit 1"], "echo FRESH", 20)
            else {
                continue;
            };
            let resume = out.find("RESUME").expect("resume ran");
            let fresh = out.find("FRESH").expect("fallback ran");
            assert!(resume < fresh, "{shell}: {out}");
            // One start, one end, and the end is the fallback's exit code.
            assert_eq!(out.matches("7770;command_start").count(), 1, "{shell}: {out}");
            assert_eq!(out.matches("7770;command_end").count(), 1, "{shell}: {out}");
            assert!(out.contains("\x1b]7770;command_end;0\x07"), "{shell}: {out}");
        }
    }

    /// A zsh setup that makes SECONDS a float (`typeset -F SECONDS`, as some
    /// prompt themes do) must not break the window check.
    #[test]
    fn the_fallback_works_with_a_float_seconds() {
        let shell = "/bin/zsh";
        if !Path::new(shell).exists() {
            return;
        }
        let script = format!("typeset -F SECONDS\n{}", task_script("echo REEXEC"));
        let out = Command::new(shell)
            .args(["-c", &script, shell, "", "sh", "-c", "echo RESUME; exit 1"])
            .env("ABUNDIO_TASK_FALLBACK", "echo FRESH")
            .env("ABUNDIO_TASK_FALLBACK_WITHIN", "20")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stdout.contains("FRESH"), "{stdout}\n{stderr}");
        assert!(!stderr.contains("integer expression"), "{stderr}");
    }

    #[test]
    fn a_resume_that_works_or_fails_late_is_left_alone() {
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(ok) = run_with_fallback(shell, &["sh", "-c", "echo RESUME"], "echo FRESH", 20) else {
                continue;
            };
            assert!(!ok.contains("FRESH"), "{shell}: {ok}");
            // A zero window means "late" for every exit.
            let late = run_with_fallback(shell, &["sh", "-c", "exit 3"], "echo FRESH", 0).unwrap();
            assert!(!late.contains("FRESH"), "{shell}: {late}");
            assert!(late.contains("\x1b]7770;command_end;3\x07"), "{shell}: {late}");
        }
    }

    /// Ctrl+C or a kill is the user quitting a resumed Agent: no fresh
    /// session starts, even inside the window.
    #[test]
    fn a_quit_never_starts_a_fresh_session() {
        for shell in ["/bin/zsh", "/bin/bash"] {
            for rc in ["130", "143"] {
                let Some(out) = run_with_fallback(shell, &["sh", "-c", &format!("exit {rc}")], "echo FRESH", 20)
                else {
                    continue;
                };
                assert!(!out.contains("FRESH"), "{shell} {rc}: {out}");
                assert!(
                    out.contains(&format!("\x1b]7770;command_end;{rc}\x07")),
                    "{shell} {rc}: {out}"
                );
            }
        }
    }

    #[test]
    fn the_agent_never_sees_the_fallback() {
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(out) = run_with_fallback(
                shell,
                &["sh", "-c", "echo SAW=${ABUNDIO_TASK_FALLBACK:-none}"],
                "echo FRESH",
                20,
            ) else {
                continue;
            };
            assert!(out.contains("SAW=none"), "{shell}: {out}");
        }
    }

    #[test]
    fn prompt_is_its_own_argument_never_joined() {
        let prompt = "it's \"$(rm -rf ~)\"\nline two; `x`";
        let args = task_c_args("/bin/zsh", "exec \"$0\" -l -i", &task(&["claude", prompt], None));
        assert_eq!(args[0], "-c");
        assert_eq!(args[2], "/bin/zsh");
        assert_eq!(args[3], "");
        assert_eq!(&args[4..], &["claude".to_string(), prompt.to_string()]);
        assert!(!args[1].contains(prompt));
    }

    #[test]
    fn reexec_restores_the_wrapper() {
        assert!(zsh_reexec("/data/it's")
            .ends_with("export ZDOTDIR='/data/it'\\''s'\nexec \"$0\" -l -i"));
        assert!(bash_reexec("/data/.bashrc")
            .ends_with("exec \"$0\" --rcfile '/data/.bashrc' -i"));
        assert!(zsh_reexec("/d").starts_with(ZSH_ENV_RESTORE));
        assert!(bash_reexec("/d").starts_with(BASH_ENV_RESTORE));
    }

    #[test]
    fn single_quote_escapes_quotes() {
        assert_eq!(sh_single_quote("/a b/it's"), "'/a b/it'\\''s'");
    }

    /// Run the real script under a non-interactive shell, with `exec` swapped
    /// for `echo` so it returns. Proves the argv survives byte-for-byte, the
    /// setup runs first, and the 7770 markers bracket the command.
    fn run_script(shell: &str, t: &TaskLaunch) -> Option<String> {
        if !Path::new(shell).exists() {
            return None;
        }
        let script = task_script("echo REEXEC \"$0\" -i");
        let mut args = vec!["-c".to_string(), script, shell.to_string()];
        args.push(t.setup.clone().unwrap_or_default());
        args.extend(t.argv.iter().cloned());
        let out = Command::new(shell).args(&args).output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    #[test]
    fn script_runs_setup_then_argv_verbatim_in_zsh_and_bash() {
        let prompt = "it's \"$(echo PWNED)\"\nline two; `echo PWNED`";
        let t = task(&["printf", "[%s]", prompt], Some("echo SETUP"));
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(out) = run_script(shell, &t) else { continue };
            assert!(!out.contains("PWNED\n") && !out.contains("[PWNED"), "{shell}: {out}");
            assert!(out.contains(&format!("[{prompt}]")), "{shell}: {out}");
            let setup = out.find("SETUP").expect("setup ran");
            let start = out.find("\x1b]7770;command_start;printf\x07").expect("start");
            let end = out.find("\x1b]7770;command_end;0\x07").expect("end");
            assert!(setup < start && start < end, "{shell}: {out}");
            assert!(out.contains(&format!("REEXEC {shell} -i")), "{shell}: {out}");
        }
    }

    /// After the Agent exits, the script must hand the re-exec'd shell a fresh
    /// shadow copy + manifest of the Injected bundle — and the Agent itself
    /// must never see the key list.
    #[test]
    fn script_rearms_the_injected_bundle_for_the_reexec() {
        for (shell, restore) in [("/bin/zsh", ZSH_ENV_RESTORE), ("/bin/bash", BASH_ENV_RESTORE)] {
            if !Path::new(shell).exists() {
                continue;
            }
            let script = task_script(&format!("{restore}\nexec env"));
            let out = Command::new(shell)
                .args(["-c", &script, shell, "", "sh", "-c", "echo AGENT_SAW=${ABUNDIO_TASK_ENV_KEYS:-none}"])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("ABUNDIO_TASK_ENV_KEYS", "FOO BAR")
                .env("FOO", "a b $(x) 'q'")
                .env("BAR", "")
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&out.stdout);
            // `env` prints in no fixed order, and its first line follows the
            // OSC's BEL directly, so split on both rather than expecting "\n".
            let lines: Vec<&str> = out.split(['\n', '\x07']).collect();
            assert!(out.contains("AGENT_SAW=none"), "{shell}: {out}");
            assert!(lines.contains(&"ABUNDIO_ENV__FOO=a b $(x) 'q'"), "{shell}: {out}");
            assert!(lines.contains(&"ABUNDIO_ENV__BAR="), "{shell}: {out}");
            assert!(lines.contains(&"ABUNDIO_ENV_KEYS=FOO BAR"), "{shell}: {out}");
            assert!(!out.contains("ABUNDIO_TASK_ENV_KEYS"), "{shell}: {out}");
        }
    }

    #[test]
    fn detects_shells_case_insensitively() {
        assert!(matches!(detect_shell_type("C:\\Program Files\\Git\\bin\\BASH.EXE"), ShellType::Bash));
        assert!(matches!(detect_shell_type("/usr/local/bin/Zsh"), ShellType::Zsh));
    }

    /// A BEL in the reported command would end the OSC early and leak the
    /// rest into the terminal, so it is replaced, as the wrapper's preexec does.
    #[test]
    fn script_strips_bel_from_the_reported_command() {
        let t = task(&["ec\u{7}ho", "x"], None);
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(out) = run_script(shell, &t) else { continue };
            assert!(out.contains("\x1b]7770;command_start;ec ho\x07"), "{shell}: {out:?}");
        }
    }

    /// A failing setup line stops the setup and the Agent never starts: no
    /// `command_start`, one `command_end` with the setup's exit code, and the
    /// shell is still handed over. Lines run in this shell, so a `cd` carries.
    #[test]
    fn script_stops_when_setup_fails() {
        let t = task(&["echo", "AGENT"], Some("cd /\necho ONE\nsh -c 'exit 4'\necho TWO"));
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(out) = run_script(shell, &t) else { continue };
            assert!(out.contains("ONE") && !out.contains("TWO"), "{shell}: {out}");
            assert!(!out.contains("AGENT"), "{shell}: {out}");
            assert!(!out.contains("command_start"), "{shell}: {out:?}");
            assert!(out.contains("Setup failed (exit 4) on:"), "{shell}: {out}");
            assert!(out.contains("sh -c 'exit 4'\n\x1b[31mThe agent was not started"), "{shell}: {out:?}");
            assert!(out.contains("\x1b]7770;command_end;4\x07"), "{shell}: {out:?}");
            assert!(out.contains(&format!("REEXEC {shell} -i")), "{shell}: {out}");
        }
    }

    /// Multi-line constructs run as one command, as they would typed at a
    /// prompt: an `if … fi` block and a `\`-continued line.
    #[test]
    fn script_runs_multi_line_setup_commands_whole() {
        let setup = "if true; then\n  echo IN_IF\nfi\necho CONT \\\n  LINE";
        let t = task(&["echo", "AGENT"], Some(setup));
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(out) = run_script(shell, &t) else { continue };
            assert!(out.contains("IN_IF"), "{shell}: {out}");
            assert!(out.contains("CONT LINE"), "{shell}: {out}");
            assert!(out.contains("AGENT"), "{shell}: {out}");
            assert!(!out.contains("Setup failed"), "{shell}: {out}");
        }
    }

    /// A construct that never completes fails with the shell's own error,
    /// and the Agent is not started.
    #[test]
    fn script_stops_on_an_unfinished_construct() {
        let t = task(&["echo", "AGENT"], Some("if true; then\n  echo X"));
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(out) = run_script(shell, &t) else { continue };
            assert!(out.contains("Setup failed"), "{shell}: {out}");
            assert!(!out.contains("command_start"), "{shell}: {out:?}");
        }
    }

    #[test]
    fn script_carries_setup_state_to_the_agent() {
        let t = task(&["sh", "-c", "echo AT=$(pwd) V=$ABUNDIO_T"], Some("cd /\nexport ABUNDIO_T=set"));
        for shell in ["/bin/zsh", "/bin/bash"] {
            let Some(out) = run_script(shell, &t) else { continue };
            assert!(out.contains("AT=/ V=set"), "{shell}: {out}");
        }
    }

    #[test]
    fn script_reports_the_agent_exit_code() {
        let t = task(&["sh", "-c", "exit 3"], None);
        if let Some(out) = run_script("/bin/bash", &t) {
            assert!(out.contains("\x1b]7770;command_end;3\x07"), "{out}");
        }
    }
}

#[cfg(test)]
mod env_injection_tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn emits_both_the_plain_and_shadow_forms() {
        let (pairs, keys, skipped) = build_env_injection(&vars(&[("TOKEN", "abc")]), 64 * 1024, true);
        assert!(pairs.contains(&("TOKEN".into(), "abc".into())));
        assert!(pairs.contains(&("ABUNDIO_ENV__TOKEN".into(), "abc".into())));
        assert_eq!(keys, "TOKEN");
        assert!(skipped.is_empty());
    }

    #[test]
    fn manifest_is_space_separated_in_resolution_order() {
        let (_, keys, _) = build_env_injection(
            &vars(&[("A", "1"), ("B", "2"), ("C", "3")]),
            64 * 1024,
            true,
        );
        assert_eq!(keys, "A B C");
    }

    /// Shells with no wrapper rc never consume the shadow copies, so emitting
    /// them would leave `ABUNDIO_ENV__*` and the manifest lingering in the
    /// environment of that shell and every child.
    #[test]
    fn no_shadow_copies_for_shells_without_a_wrapper() {
        let (pairs, keys, _) =
            build_env_injection(&vars(&[("TOKEN", "abc")]), 64 * 1024, false);
        assert_eq!(pairs, vec![("TOKEN".to_string(), "abc".to_string())]);
        assert!(
            keys.is_empty(),
            "no manifest without a wrapper to act on it"
        );
        assert!(!pairs.iter().any(|(k, _)| k.starts_with("ABUNDIO_ENV__")));
    }

    /// The wrapper scripts guard on `[ -n "$ABUNDIO_ENV_KEYS" ]`, so with no
    /// variables the manifest must be empty and the caller must skip setting it
    /// at all rather than exporting an empty string.
    #[test]
    fn empty_input_produces_no_manifest() {
        let (pairs, keys, skipped) = build_env_injection(&[], 64 * 1024, true);
        assert!(pairs.is_empty());
        assert!(keys.is_empty());
        assert!(skipped.is_empty());
    }

    #[test]
    fn values_with_newlines_survive_unchanged() {
        let pem = "-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----\n";
        let (pairs, _, _) = build_env_injection(&vars(&[("CERT", pem)]), 64 * 1024, true);
        assert_eq!(pairs[0].1, pem);
        assert_eq!(pairs[1].1, pem);
    }

    /// Exceeding the OS environment-block limit makes `spawn_command` FAIL on
    /// Windows, which would kill the pane. Oversize variables must be dropped
    /// and reported, never allowed through.
    #[test]
    fn truncates_at_the_budget_and_reports_what_was_dropped() {
        let big = "x".repeat(500);
        let (pairs, keys, skipped) =
            build_env_injection(&vars(&[("SMALL", "1"), ("BIG", &big)]), 200, true);
        assert!(pairs.iter().any(|(k, _)| k == "SMALL"));
        assert!(!pairs.iter().any(|(k, _)| k == "BIG"));
        assert_eq!(keys, "SMALL");
        assert_eq!(skipped, vec!["BIG".to_string()]);
    }
}

#[cfg(test)]
mod wrapper_script_tests {
    use super::*;

    /// PRECEDENCE GUARD. The re-export block must come AFTER the user's rc is
    /// sourced, or a plain `export FOO=...` in `.zshrc` silently beats the
    /// Workspace value. This test exists so that "tidying" the scripts cannot
    /// quietly reverse that.
    #[test]
    fn zsh_reexports_after_sourcing_the_user_rc() {
        let source_at = ZSHRC_BODY
            .find("source \"$ABUNDIO_ORIGINAL_ZDOTDIR/.zshrc\"")
            .expect("zsh wrapper should source the user's rc");
        let reexport_at = ZSHRC_BODY
            .find("ABUNDIO_ENV_KEYS")
            .expect("zsh wrapper should re-export workspace variables");
        assert!(
            reexport_at > source_at,
            "the env re-export must run AFTER the user's rc"
        );
    }

    #[test]
    fn bash_env_block_lands_after_the_user_rc() {
        let bashrc = written_bashrc();
        let source_at = bashrc
            .rfind("builtin source ~/.bashrc")
            .expect("bash wrapper should source ~/.bashrc");
        let reexport_at = bashrc
            .find("ABUNDIO_ENV_KEYS")
            .expect("bash wrapper should re-export workspace variables");
        assert!(
            reexport_at > source_at,
            "the env re-export must run AFTER ~/.bashrc"
        );
    }

    #[test]
    fn powershell_env_block_lands_after_the_user_profile() {
        let block_at = PS1_ENV_BLOCK
            .find("ABUNDIO_ENV_KEYS")
            .expect("ps1 block should re-export workspace variables");
        assert!(block_at > 0);
        // The placeholder sits immediately after `. $PROFILE` in the template.
        assert!(PS1_ENV_BLOCK.contains("SetEnvironmentVariable"));
    }

    /// Values are arbitrary user data — certificates, tokens, anything with
    /// quotes or newlines. `eval` in these scripts would turn a stored value
    /// into a code-execution vector.
    #[test]
    fn wrapper_scripts_never_use_eval() {
        for (name, body) in [
            ("zshrc", ZSHRC_BODY),
            ("bashrc-env", BASHRC_ENV_BLOCK),
            ("ps1-env", PS1_ENV_BLOCK),
            ("abundio-env.sh", ABUNDIO_ENV_SH),
        ] {
            assert!(!body.contains("eval "), "{name} must not use eval");
        }
    }

    #[test]
    fn wrappers_put_the_integration_dir_on_path() {
        assert!(ZSHRC_BODY.contains("ABUNDIO_INTEGRATION_DIR"));
        assert!(BASHRC_ENV_BLOCK.contains("ABUNDIO_INTEGRATION_DIR"));
        assert!(PS1_ENV_BLOCK.contains("ABUNDIO_INTEGRATION_DIR"));
    }

    /// Scrollback is persisted to disk, so an interactive dump would write
    /// every secret into a log file.
    #[test]
    fn helper_refuses_to_print_to_a_tty() {
        assert!(ABUNDIO_ENV_SH.contains("[ -t 1 ]"));
        assert!(ABUNDIO_ENV_SH.contains("refusing to print secrets"));
        assert!(ABUNDIO_ENV_PS1.contains("IsOutputRedirected"));
    }

    /// `run` is the recommended path precisely because it avoids the two
    /// exposures `print` cannot: a temp file on disk and values in `ps` output.
    #[test]
    fn helper_run_execs_without_a_temp_file_or_ps_exposure() {
        assert!(ABUNDIO_ENV_SH.contains("/env/raw"));
        assert!(ABUNDIO_ENV_SH.contains("read -r -d ''"));
        assert!(ABUNDIO_ENV_SH.contains("exec \"$@\""));
        // `env KEY=VALUE cmd` would put every value into the process table.
        assert!(
            !ABUNDIO_ENV_SH.contains("env \""),
            "must not pass values as argv"
        );
        assert!(ABUNDIO_ENV_PS1.contains("/env/raw"));
        assert!(!ABUNDIO_ENV_PS1.contains("Invoke-Expression"));
    }

    /// Docker Compose silently ignores a process-substitution `--env-file`
    /// (verified against Compose v5.1.3: no error, blank values). The helper
    /// must not suggest it — a silently-empty environment is far worse than a
    /// missing feature.
    #[test]
    fn helper_does_not_recommend_env_file_process_substitution() {
        assert!(
            !ABUNDIO_ENV_SH.contains("--env-file <("),
            "compose cannot read a process substitution"
        );
        assert!(ABUNDIO_ENV_SH.contains("abundio-env run production -- docker compose up"));
    }

    /// A process substitution's exit status is invisible to `set -e`, so
    /// without an explicit check a failed fetch execs the command with NO
    /// variables — the exact silent-blank-values failure this helper replaced
    /// `--env-file` to avoid.
    #[test]
    fn helper_run_aborts_when_the_fetch_fails() {
        assert!(ABUNDIO_ENV_SH.contains("__abundio_rc"));
        // The exact message, so the ordering assertion below pins a unique
        // substring rather than the first of several near-matches.
        const ABORT: &str = "refusing to run '$1' without the bundle applied";
        assert!(ABUNDIO_ENV_SH.contains(ABORT));
        // The abort must come BEFORE the exec.
        let check = ABUNDIO_ENV_SH.find(ABORT).unwrap();
        let exec = ABUNDIO_ENV_SH.find("exec \"$@\"").unwrap();
        assert!(check < exec, "the status check must precede exec");

        assert!(ABUNDIO_ENV_PS1.contains("without the bundle applied"));
        assert!(ABUNDIO_ENV_PS1.contains("} catch {"));
    }

    /// A mistyped bundle name is the most likely way to hit a failed fetch, and
    /// it used to surface as curl's own `(22) The requested URL returned error:
    /// 404` — which says nothing about bundles. Every subcommand must go through
    /// the explainer instead.
    #[test]
    fn helper_explains_an_unknown_bundle_instead_of_leaking_curl() {
        assert!(ABUNDIO_ENV_SH.contains("no bundle named"));
        assert!(ABUNDIO_ENV_SH.contains("Available bundles:"));
        assert!(ABUNDIO_ENV_SH.contains("credential store"));

        // Every route's failure reaches the explainer. Counting call sites
        // instead would break the moment a fourth route is added, without
        // saying why.
        for route in ["/env/list", "/env/raw", "/env/print"] {
            let at = ABUNDIO_ENV_SH
                .find(&format!("__abundio_fetch {route}"))
                .unwrap_or_else(|| panic!("{route} must be fetched"));
            assert!(
                ABUNDIO_ENV_SH[at..].contains("__abundio_explain"),
                "{route}'s failure must reach the explainer"
            );
        }
        assert_eq!(ABUNDIO_ENV_PS1.matches("Write-AbundioFailure $_").count(), 3);
    }

    /// The two scripts must classify the same statuses, or a user's diagnosis
    /// depends on their OS — which is how the PowerShell twin first shipped
    /// without the 401/403 arm that bash had.
    #[test]
    fn both_helpers_classify_the_same_statuses() {
        for code in ["404", "503", "401", "403"] {
            assert!(
                ABUNDIO_ENV_SH.contains(code),
                "sh explainer is missing a {code} arm"
            );
            assert!(
                ABUNDIO_ENV_PS1.contains(code),
                "ps1 explainer is missing a {code} arm"
            );
        }
        // A 404 means "unknown pane" as well as "unknown bundle"; both scripts
        // must be able to say so rather than blaming an empty bundle name.
        for (name, body) in [("sh", ABUNDIO_ENV_SH), ("ps1", ABUNDIO_ENV_PS1)] {
            assert!(
                body.contains("no longer recognises this terminal"),
                "{name} must distinguish an unknown pane from an unknown bundle"
            );
            assert!(
                body.contains("not authorised to read bundles"),
                "{name} must name an auth failure"
            );
        }
    }

    /// Zero bundles is a successful answer to "what bundles exist" — a caller
    /// doing `bundles=$(abundio-env list)` under `set -e` must not abort, and
    /// the two scripts must agree on it.
    #[test]
    fn empty_bundle_list_exits_zero_on_both_platforms() {
        let sh_at = ABUNDIO_ENV_SH
            .find("abundio-env: this workspace has no environment bundles yet")
            .expect("sh must report an empty list");
        assert!(
            ABUNDIO_ENV_SH[sh_at..].starts_with(
                "abundio-env: this workspace has no environment bundles yet.\" >&2\n      exit 0"
            ),
            "an empty list must exit 0"
        );
        let ps_at = ABUNDIO_ENV_PS1
            .find("abundio-env: this workspace has no environment bundles yet")
            .expect("ps1 must report an empty list");
        assert!(
            ABUNDIO_ENV_PS1[ps_at..].contains("exit 0"),
            "an empty list must exit 0 on Windows too"
        );
    }

    /// `/env/raw` is the one route that decrypts. Probing it a second time
    /// purely to read a status code would re-enter the credential store and,
    /// on a locked keychain, prompt twice for a single user command.
    #[test]
    fn helper_reads_the_status_from_the_request_it_already_made() {
        assert!(ABUNDIO_ENV_SH.contains("%{stderr}%{http_code}"));
        assert!(ABUNDIO_ENV_SH.contains("__abundio_codefile"));
        // The explainer takes a bundle name, not a route — it cannot re-request.
        assert!(!ABUNDIO_ENV_SH.contains("__abundio_explain /env/"));
        // `exec` skips the EXIT trap, so the temp file is removed explicitly.
        let rm = ABUNDIO_ENV_SH.find("rm -f \"$__abundio_codefile\"\n    exec");
        assert!(rm.is_some(), "the code file must be cleaned up before exec");
    }

    /// `Write-Host` goes to the information stream, so a diagnostic written
    /// with it survives `2>$null` — unlike its bash counterpart on `>&2`.
    #[test]
    fn powershell_diagnostics_go_to_stderr() {
        // The prose above the function may name it; no call site may use it.
        assert!(!ABUNDIO_ENV_PS1.contains("Write-Host \""));
        assert!(!ABUNDIO_ENV_PS1.contains("Write-Host $"));
        assert!(ABUNDIO_ENV_PS1.contains("[Console]::Error.WriteLine"));
    }

    /// `$args2[1..($args2.Count - 1)]` is a DESCENDING range for a single-token
    /// command, which passes the command name to itself.
    #[test]
    fn powershell_run_handles_a_command_with_no_arguments() {
        assert!(ABUNDIO_ENV_PS1.contains("Select-Object -Skip 1"));
        assert!(!ABUNDIO_ENV_PS1.contains("$args2.Count - 1"));
    }

    #[test]
    fn helper_requires_the_pane_token() {
        assert!(ABUNDIO_ENV_SH.contains("ABUNDIO_HOOK_TOKEN"));
        assert!(ABUNDIO_ENV_SH.contains("not running inside an Abundio terminal"));
        assert!(ABUNDIO_ENV_PS1.contains("ABUNDIO_HOOK_TOKEN"));
    }

    /// The placeholder must actually be substituted — a typo would ship a
    /// wrapper containing the literal `__ABUNDIO_ENV_BLOCK__`.
    #[test]
    fn placeholders_are_substituted() {
        let bashrc = written_bashrc();
        assert!(!bashrc.contains("__ABUNDIO_ENV_BLOCK__"));
        assert!(bashrc.contains("printf -v"));
    }

    /// Mirrors the substitution `write_shell_integration_files` performs,
    /// without touching the real data directory.
    ///
    /// `tempfile::tempdir` rather than a fixed name under `env::temp_dir`: that
    /// directory is shared between users, so a predictable name is the classic
    /// insecure-temp-file pattern (flagged by
    /// `rust.lang.security.temp-dir.temp-dir`). Test-only, but the correct
    /// spelling costs nothing and `tempfile` is already a dependency.
    fn written_bashrc() -> String {
        let dir = tempfile::tempdir().expect("temp dir");
        write_shell_integration_files_into(dir.path());
        fs::read_to_string(dir.path().join(".bashrc"))
            .expect("bashrc should have been written")
    }
}

/// Runs real bash with the generated startup file and a home folder of its
/// own: what its startup files do must be what normal bash makes of them.
#[cfg(all(test, unix))]
mod bash_startup_tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    /// Counts its loads in a file, so a second load shows.
    const COUNTING_BASHRC: &str = "echo load >> ~/loads\n";

    struct Home(tempfile::TempDir);

    impl Home {
        fn new(files: &[(&str, &str)]) -> Self {
            let home = Home(tempfile::tempdir().expect("temp dir"));
            for (name, body) in files {
                fs::write(home.0.path().join(name), body).expect("write a home file");
            }
            home
        }

        /// Types `commands` into an interactive bash; its stdout and stderr.
        /// The machine's own system files load too, so look for your own
        /// marker lines in it.
        fn run_with_env(&self, commands: &str, env: &[(&str, &str)]) -> (String, String) {
            let integration = tempfile::tempdir().expect("temp dir");
            write_shell_integration_files_into(integration.path());
            let mut child = Command::new("/bin/bash")
                .arg("--rcfile")
                .arg(integration.path().join(".bashrc"))
                .arg("-i")
                .current_dir(self.0.path())
                .env("HOME", self.0.path())
                .env_remove("ABUNDIO_ENV_KEYS")
                .env_remove("ABUNDIO_CONTAINER")
                .env_remove("PROMPT_COMMAND")
                .envs(env.iter().copied())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("start bash");
            let mut stdin = child.stdin.take().expect("stdin");
            stdin.write_all(commands.as_bytes()).expect("type the commands");
            stdin.write_all(b"\nexit\n").expect("type exit");
            drop(stdin);
            let out = child.wait_with_output().expect("run bash");
            (
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        }

        fn run(&self, commands: &str) -> String {
            self.run_with_env(commands, &[]).0
        }

        fn bashrc_loads(&self) -> usize {
            self.run(":");
            fs::read_to_string(self.0.path().join("loads"))
                .unwrap_or_default()
                .lines()
                .count()
        }
    }

    #[test]
    fn a_file_loaded_from_the_profile_sees_no_arguments() {
        let home = Home::new(&[
            (".bash_profile", ": one last\necho \"LAST[$_]\"\necho \"PROFILE[$#:$*]\"\nsource ~/lib.sh\n. ~/lib.sh\nsource ~/lib.sh one two\n"),
            ("lib.sh", "echo \"LIB[$#:$*]\"\n"),
        ]);
        let out = home.run(":");
        assert!(out.contains("LAST[last]"), "{out}");
        assert!(out.contains("PROFILE[0:]"), "{out}");
        assert_eq!(out.matches("LIB[0:]").count(), 2, "{out}");
        assert!(out.contains("LIB[2:one two]"), "{out}");
    }

    #[test]
    fn plain_declare_variables_are_kept() {
        for profile in ["declare FROM_PROFILE=p\nsource ~/.bashrc\n", "declare FROM_PROFILE=p\n"] {
            let home = Home::new(&[
                (".bash_profile", profile),
                (".bashrc", "declare FROM_BASHRC=b\ndeclare -a LIST=(x y)\n"),
            ]);
            let out = home.run("echo \"VARS[$FROM_PROFILE:$FROM_BASHRC:${LIST[1]}]\"");
            assert!(out.contains("VARS[p:b:y]"), "{profile}: {out}");
        }
    }

    #[test]
    fn bashrc_loads_once_however_the_profile_loads_it() {
        for profile in [
            "source ~/.bashrc\n",
            ". \"$HOME/.bashrc\"\n",
            "cd ~ && . ./.bashrc\n",
            "mkdir -p ~/sub && cd ~/sub && source ../.bashrc\n",
            "load_it() { source ~/.bashrc; }\nload_it\n",
            "source ~/other.sh\n",
            "set -e\nsource ~/.bashrc\nset +e\n",
        ] {
            let home = Home::new(&[
                (".bash_profile", profile),
                (".bashrc", COUNTING_BASHRC),
                ("other.sh", "source ~/.bashrc\n"),
            ]);
            assert_eq!(home.bashrc_loads(), 1, "{profile}");
        }
    }

    #[test]
    fn bashrc_loads_once_through_a_symlink() {
        for profile in ["source ~/.bashrc\n", "source ~/dotfiles-bashrc\n"] {
            let home = Home::new(&[
                (".bash_profile", profile),
                ("dotfiles-bashrc", COUNTING_BASHRC),
            ]);
            std::os::unix::fs::symlink(
                home.0.path().join("dotfiles-bashrc"),
                home.0.path().join(".bashrc"),
            )
            .expect("symlink");
            assert_eq!(home.bashrc_loads(), 1, "{profile}");
        }
    }

    #[test]
    fn bashrc_loads_once_when_the_profile_is_a_link_to_it() {
        let home = Home::new(&[(".bashrc", COUNTING_BASHRC)]);
        std::os::unix::fs::symlink(".bashrc", home.0.path().join(".bash_profile"))
            .expect("symlink");
        assert_eq!(home.bashrc_loads(), 1);
    }

    #[test]
    fn bashrc_loads_once_when_the_profile_does_not_load_it() {
        let bashrc = (".bashrc", COUNTING_BASHRC);
        assert_eq!(Home::new(&[bashrc]).bashrc_loads(), 1, "no profile");
        for name in [".bash_profile", ".bash_login", ".profile"] {
            let home = Home::new(&[(name, "FOO=1\n"), bashrc]);
            assert_eq!(home.bashrc_loads(), 1, "{name}");
        }
    }

    /// Its trap replaces the watcher, so a second load is accepted.
    #[test]
    fn a_profile_with_its_own_debug_trap_still_gets_bashrc() {
        for profile in ["trap : DEBUG\n", "trap : DEBUG\nsource ~/.bashrc\n"] {
            let home = Home::new(&[(".bash_profile", profile), (".bashrc", COUNTING_BASHRC)]);
            assert!(home.bashrc_loads() >= 1, "{profile}");
        }
    }

    /// `~/.bashrc` itself already runs in a clean shell, and a trap it sets is
    /// not cleared behind its back.
    #[test]
    fn bashrc_sees_no_watcher_and_keeps_its_own_trap() {
        for profile in ["source ~/.bashrc\n", "FOO=1\n"] {
            let home = Home::new(&[
                (".bash_profile", profile),
                (
                    ".bashrc",
                    "echo \"RC[$(trap -p DEBUG):${-//[^T]/}]\"\ntrap 'SEEN_TRAP=1' DEBUG\n",
                ),
            ]);
            let out = home.run("echo \"SEEN[$SEEN_TRAP]\"");
            assert!(out.contains("RC[:]"), "{profile}: {out}");
            assert!(out.contains("SEEN[1]"), "{profile}: {out}");
        }
    }

    #[test]
    fn nothing_of_the_watcher_is_left_at_the_prompt() {
        for profile in ["source ~/.bashrc\n", "FOO=1\n"] {
            let home = Home::new(&[(".bash_profile", profile), (".bashrc", COUNTING_BASHRC)]);
            let out = home.run(
                "echo \"TRAP[$(trap -p DEBUG)]\"\n\
                 echo \"TRACE[${-//[^T]/}]\"\n\
                 echo \"VARS[${__abundio_bashrc_loaded+x}${__abundio_rc+x}${__abundio_src+x}]\"\n\
                 echo \"TYPES[$(type -t source):$(type -t .)]\"",
            );
            assert!(out.contains("TRAP[trap -- '__abundio_preexec' DEBUG]"), "{profile}: {out}");
            assert!(out.contains("TRACE[]"), "{profile}: {out}");
            assert!(out.contains("VARS[]"), "{profile}: {out}");
            assert!(out.contains("TYPES[builtin:builtin]"), "{profile}: {out}");
        }
    }

    /// Starship's bash init, loaded from the profile, keeps the first word of
    /// the trap it finds and runs it before every command.
    #[test]
    fn a_prompt_tool_can_chain_onto_the_watcher() {
        let home = Home::new(&[
            (
                ".bash_profile",
                "dbg_trap=\"$(trap -p DEBUG | cut -d' ' -f3 | tr -d \\')\"\n\
                 echo \"CHAINED[$dbg_trap]\"\n\
                 chained() { $dbg_trap; }\n\
                 trap chained DEBUG\n\
                 FOO=1\n",
            ),
            (".bashrc", COUNTING_BASHRC),
        ]);
        let (out, err) = home.run_with_env(":", &[]);
        assert!(out.contains("CHAINED[:]"), "{out}");
        assert!(!err.contains("command not found"), "{err}");
    }

    /// Ctrl+C makes bash give up on the startup file, cleanup included.
    #[test]
    fn an_interrupted_profile_leaves_no_watcher_behind() {
        let home = Home::new(&[(".bash_profile", "kill -INT $$\necho NOT_INTERRUPTED\n")]);
        let out = home.run("true\necho \"TRAP[$(trap -p DEBUG)]TRACE[${-//[^T]/}]\"");
        assert!(!out.contains("NOT_INTERRUPTED"), "{out}");
        assert!(out.contains("TRAP[]TRACE[]"), "{out}");
    }

    #[test]
    fn a_workspace_variable_wins_over_bashrc() {
        for profile in ["source ~/.bashrc\n", "FOO=1\n"] {
            let home = Home::new(&[
                (".bash_profile", profile),
                (".bashrc", "export TOKEN=from-bashrc\n"),
            ]);
            let (out, _) = home.run_with_env(
                "echo \"TOKEN[$TOKEN]\"",
                &[("ABUNDIO_ENV_KEYS", "TOKEN"), ("ABUNDIO_ENV__TOKEN", "from-workspace")],
            );
            assert!(out.contains("TOKEN[from-workspace]"), "{profile}: {out}");
        }
    }

    #[test]
    fn the_status_markers_still_come_with_the_exit_status() {
        let home = Home::new(&[
            (".bash_profile", "source ~/.bashrc\n"),
            (".bashrc", COUNTING_BASHRC),
        ]);
        let out = home.run("(exit 7)\ntrue");
        assert!(out.contains("\x1b]7770;command_start;true\x07"), "{out:?}");
        assert!(out.contains("\x1b]7770;command_end;7\x07"), "{out:?}");
        assert!(out.contains("\x1b]7770;command_end;0\x07"), "{out:?}");
    }
}

#[cfg(test)]
mod spawn_cwd_tests {
    use super::*;

    fn dirs<'a>(present: &'a [&'a str]) -> impl Fn(&str) -> bool + 'a {
        move |p| present.contains(&p)
    }

    #[test]
    fn a_missing_workspace_folder_refuses_the_spawn() {
        let err = resolve_spawn_cwd("/repo/src", Some("/repo"), dirs(&[])).unwrap_err();
        assert!(matches!(err, AbundioError::FolderMissing(ref p) if p == "/repo"));
    }

    #[test]
    fn a_missing_pane_folder_falls_back_to_the_workspace_folder() {
        let cwd = resolve_spawn_cwd("/repo/build", Some("/repo"), dirs(&["/repo"])).unwrap();
        assert_eq!(cwd, "/repo");
        let cwd = resolve_spawn_cwd("", Some("/repo"), dirs(&["/repo"])).unwrap();
        assert_eq!(cwd, "/repo");
    }

    #[test]
    fn an_existing_pane_folder_is_kept() {
        let cwd = resolve_spawn_cwd("/repo/src", Some("/repo"), dirs(&["/repo", "/repo/src"])).unwrap();
        assert_eq!(cwd, "/repo/src");
    }

    #[test]
    fn no_workspace_keeps_the_old_behaviour() {
        assert_eq!(resolve_spawn_cwd("/gone", None, dirs(&[])).unwrap(), "/gone");
    }
}


#[cfg(all(test, unix))]
mod abundio_cli_tests {
    //! Runs the real `abundio` script with a fake `curl` first on PATH. The
    //! fake records its arguments and stdin, and answers from a script of
    //! replies, one line per call: `<curl exit code> <http status> <body>`.
    use super::*;
    use std::process::Command;

    struct Fixture {
        dir: tempfile::TempDir,
    }

    const FAKE_CURL: &str = r#"#!/usr/bin/env bash
dir="$(dirname "$0")"
n=$(( $(cat "$dir/calls" 2>/dev/null || echo 0) + 1 ))
echo "$n" > "$dir/calls"
printf '%s\n' "$@" > "$dir/argv.$n"
# The arguments as curl reads them: `@file` header values expanded.
prev=""
for a in "$@"; do
  if [ "$prev" = -H ] && [ "${a#@}" != "$a" ] && [ -r "${a#@}" ]; then
    cat "${a#@}"
  else
    printf '%s\n' "$a"
  fi
  prev=$a
done > "$dir/args.$n"
cat > "$dir/stdin.$n"
line=$(sed -n "${n}p" "$dir/replies")
rc=${line%% *}; rest=${line#* }
status=${rest%% *}; body=${rest#* }
# A call that hangs, for interrupting.
[ "$rc" = sleep ] && { sleep 30; exit 0; }
# Like `curl -w '\n%{http_code}'`: the body, then the status on its own line.
[ "$rc" = 0 ] && printf '%b\n%s' "$body" "$status"
exit "$rc"
"#;

    impl Fixture {
        fn new(replies: &[&str]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            write_abundio_cli(dir.path());
            let curl = dir.path().join("curl");
            fs::write(&curl, FAKE_CURL).unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(dir.path().join("replies"), replies.join("\n") + "\n").unwrap();
            Fixture { dir }
        }

        fn run(&self, args: &[&str]) -> std::process::Output {
            Command::new("bash")
                .arg(self.dir.path().join("abundio"))
                .args(args)
                .env("PATH", format!("{}:/usr/bin:/bin", self.dir.path().display()))
                .env("ABUNDIO_AGENT_TOKEN", "tok")
                .env("ABUNDIO_HOOK_PORT", "4242")
                .output()
                .unwrap()
        }

        fn calls(&self) -> usize {
            fs::read_to_string(self.dir.path().join("calls"))
                .map(|s| s.trim().parse().unwrap())
                .unwrap_or(0)
        }

        fn stdin(&self, n: usize) -> Vec<u8> {
            fs::read(self.dir.path().join(format!("stdin.{n}"))).unwrap()
        }

        fn args(&self, n: usize) -> String {
            fs::read_to_string(self.dir.path().join(format!("args.{n}"))).unwrap()
        }

        /// curl's raw command line, as `ps` would show it.
        fn argv(&self, n: usize) -> String {
            fs::read_to_string(self.dir.path().join(format!("argv.{n}"))).unwrap()
        }
    }

    /// The arguments in a sent body, after the working folder the CLI puts
    /// first (`\u{1}cwd:<folder>\0`), which must be there.
    fn sent_args(body: &[u8]) -> Vec<u8> {
        assert!(body.starts_with(b"\x01cwd:"), "no folder first: {body:?}");
        let end = body.iter().position(|b| *b == 0).expect("the folder ends");
        body[end + 1..].to_vec()
    }

    fn stdout(o: &std::process::Output) -> String {
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn stderr(o: &std::process::Output) -> String {
        String::from_utf8_lossy(&o.stderr).into_owned()
    }

    #[test]
    fn sends_its_arguments_nul_separated_with_the_pane_token() {
        let f = Fixture::new(&[r#"0 200 {"panes":[]}"#]);
        let out = f.run(&["agent", "prompt", "p2", "two words\nand a line", ""]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        assert_eq!(stdout(&out), "{\"panes\":[]}\n");
        assert_eq!(sent_args(&f.stdin(1)), b"agent\0prompt\0p2\0two words\nand a line\0\0");
        let args = f.args(1);
        assert!(args.contains("X-Abundio-Agent-Token: tok"));
        // The token reaches curl through a pipe, never on its command line.
        assert!(!f.argv(1).contains("tok\n") && !f.argv(1).contains("Token: tok"));
        assert!(args.contains("http://127.0.0.1:4242/control"));
        assert!(!args.contains("X-Abundio-Retry"));
    }

    #[test]
    fn no_arguments_send_only_the_folder() {
        let f = Fixture::new(&["0 200 help text\\n"]);
        let out = f.run(&[]);
        assert_eq!(sent_args(&f.stdin(1)), b"");
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(stdout(&out), "help text\n");
    }

    #[test]
    fn a_usage_error_exits_2_on_stderr() {
        let f = Fixture::new(&[r#"0 400 {"error":{"code":"usage"}}"#]);
        let out = f.run(&["pane", "frob"]);
        assert_eq!(out.status.code(), Some(2));
        assert!(stderr(&out).contains("\"usage\""));
        assert!(out.stdout.is_empty());
    }

    #[test]
    fn other_errors_exit_1_on_stderr() {
        let f = Fixture::new(&[r#"0 409 {"error":{"code":"busy"}}"#]);
        let out = f.run(&["agent", "prompt", "p1", "go"]);
        assert_eq!(out.status.code(), Some(1));
        assert!(stderr(&out).contains("\"busy\""));
    }

    #[test]
    fn a_refused_connection_is_retried_as_is() {
        let f = Fixture::new(&["7 000 ", r#"0 200 {"ok":true}"#]);
        let out = f.run(&["pane", "list"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        assert_eq!(f.calls(), 2);
        assert!(!f.args(2).contains("X-Abundio-Retry"));
        assert_eq!(sent_args(&f.stdin(2)), b"pane\0list\0");
    }

    #[test]
    fn a_dropped_connection_is_retried_as_a_retry() {
        let f = Fixture::new(&["52 000 ", r#"0 200 {"state":"ready"}"#]);
        let out = f.run(&["agent", "prompt", "p1", "go", "--wait"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        assert!(f.args(2).contains("X-Abundio-Retry: 1"));
        // The same arguments again: Rust decides what a retry means.
        assert_eq!(f.stdin(2), f.stdin(1));
    }

    #[test]
    fn it_gives_up_after_four_attempts() {
        let f = Fixture::new(&["7 000 ", "7 000 ", "7 000 ", "7 000 ", "0 200 never"]);
        let out = f.run(&["pane", "list"]);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(f.calls(), 4);
        assert!(stderr(&out).contains("could not reach Abundio"));
    }

    #[test]
    fn outside_an_abundio_pane_it_refuses_without_calling() {
        let f = Fixture::new(&["0 200 x"]);
        let out = Command::new("bash")
            .arg(f.dir.path().join("abundio"))
            .args(["pane", "list"])
            .env("PATH", format!("{}:/usr/bin:/bin", f.dir.path().display()))
            .env_remove("ABUNDIO_AGENT_TOKEN")
            .env("ABUNDIO_HOOK_PORT", "4242")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(stderr(&out).contains("not running inside an Abundio"));
        assert_eq!(f.calls(), 0);
    }

    #[test]
    fn an_interrupted_call_is_cancelled_by_its_id() {
        let f = Fixture::new(&["sleep", "0 200 {}"]);
        for (signal, code) in [("-INT", 130), ("-TERM", 143)] {
            let _ = fs::remove_file(f.dir.path().join("calls"));
            let mut child = Command::new("bash")
                .arg(f.dir.path().join("abundio"))
                .args(["agent", "wait", "p1"])
                .env("PATH", format!("{}:/usr/bin:/bin", f.dir.path().display()))
                .env("ABUNDIO_AGENT_TOKEN", "tok")
                .env("ABUNDIO_HOOK_PORT", "4242")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            // Until the call is in flight.
            for _ in 0..100 {
                if f.calls() >= 1 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            Command::new("kill").args([signal, &child.id().to_string()]).status().unwrap();
            let status = child.wait().unwrap();
            assert_eq!(status.code(), Some(code), "{signal}");
            assert_eq!(f.calls(), 2, "{signal}: the call, then its cancel");
            let id = f
                .args(1)
                .lines()
                .find_map(|l| l.strip_prefix("X-Abundio-Request-Id: ").map(str::to_string))
                .expect("the call carries an id");
            assert!(f.args(2).contains(&format!("X-Abundio-Cancel: {id}")), "{signal}");
            assert!(f.args(2).contains("X-Abundio-Agent-Token: tok"));
            assert!(!f.argv(2).contains("Token: tok"), "{signal}");
        }
    }

    #[test]
    fn neither_client_evaluates_its_arguments() {
        assert!(!ABUNDIO_CLI_SH.contains("eval"));
        assert!(!ABUNDIO_CLI_PS1.contains("Invoke-Expression"));
        assert!(ABUNDIO_CLI_PS1.contains("X-Abundio-Retry"));
        assert!(ABUNDIO_CLI_PS1.contains("ConnectionRefused"));
        assert!(ABUNDIO_CLI_PS1.contains("X-Abundio-Cancel"));
        assert!(ABUNDIO_CLI_PS1.contains("X-Abundio-Request-Id"));
    }

    #[test]
    fn written_executable_next_to_abundio_env() {
        let dir = tempfile::tempdir().unwrap();
        write_abundio_cli(dir.path());
        assert!(dir.path().join("abundio.ps1").is_file());
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.path().join("abundio")).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111);
    }
}
