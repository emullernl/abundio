//! The core of **Agent control** (ADR-0054), with no Tauri: who is calling
//! ([`ControlTokens`]), what they asked ([`parse_args`], [`Request`]), the
//! answers, the scope of a call across the Profile (ADR-0055), the requests
//! waiting on a Window ([`PendingRequests`]) and the graph of who waits on
//! whom ([`WaitGraph`]). `agent_control.rs` serves `/control` on top of it in
//! the desktop app; the headless server will too (docs/plans/remote-hosts.md
//! phase 6).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crossbeam_channel::{bounded, Receiver, Sender};
use dashmap::DashMap;
use serde::Serialize;
use serde_json::{json, Value};

/// Who made an Agent control call: the PTY whose token it carried.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Caller {
    pub pty_id: String,
    pub pane_id: String,
    pub workspace_id: String,
    /// The Window that spawned the PTY, which owns its Workspace.
    #[serde(skip)]
    pub window_label: String,
    /// A caller that is not one of this Host's panes (an Agent on the
    /// computer of a Client that joined this Profile, ADR-0065), as the
    /// Control badge names it: `Agent One@<that computer's name>`. Its
    /// `pane_id` and `pty_id` are an id of its own, never a pane here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// An outside caller whose pane runs a plain shell: the user typed the
    /// call. For a pane here the status store knows.
    #[serde(skip)]
    pub plain_shell: bool,
}

/// The names of outside callers (ADR-0065) by their caller id, as last
/// seen: a pane one starts here records only the id as its owner, and
/// listings name it from here. In memory: those panes end with the server.
static OUTSIDE_NAMES: std::sync::LazyLock<std::sync::Mutex<HashMap<String, String>>> =
    std::sync::LazyLock::new(Default::default);

impl Caller {
    /// An Agent on a Client's computer (ADR-0065), not one of this Host's
    /// panes: its `workspace_id` is only a stand-in, never its own.
    pub fn is_outside(&self) -> bool {
        self.label.is_some()
    }
}

pub fn note_outside_name(id: &str, label: &str) {
    OUTSIDE_NAMES.lock().unwrap().insert(id.to_string(), label.to_string());
}

pub fn outside_name(id: &str) -> Option<String> {
    OUTSIDE_NAMES.lock().unwrap().get(id).cloned()
}

/// Per-PTY Agent control tokens. One is issued at spawn and given to the PTY
/// as `ABUNDIO_AGENT_TOKEN`; it is revoked when the PTY exits or is killed.
/// Unlike the hook token, it differs in every PTY, which is what makes "only
/// the app's own Panes, only their own Workspace" real.
///
/// Lookup is by hash, not a constant-time compare. The token is 256 random
/// bits; a hash-map probe leaks nothing that would let a caller guess it a
/// byte at a time.
#[derive(Default)]
pub struct ControlTokens {
    by_token: DashMap<String, Caller>,
    by_pty: DashMap<String, String>,
}

impl ControlTokens {
    /// The Window holding `workspace_id`, read off any live PTY of it. None
    /// when no PTY of it lives: it is not Opened, or it is Opened with every
    /// pane exited or not yet spawned. Both are safe to route to the caller's
    /// Window, because a Profile is open in at most one Window: an Opened
    /// Workspace of the caller's Profile is always in the caller's Window, and
    /// opening it again there does nothing.
    pub fn window_for_workspace(&self, workspace_id: &str) -> Option<String> {
        self.by_token
            .iter()
            .find(|e| e.value().workspace_id == workspace_id)
            .map(|e| e.value().window_label.clone())
    }

    /// Issue a token for `caller`, replacing any earlier token of its PTY.
    pub fn issue(&self, caller: Caller) -> String {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        if let Some((_, old)) = self.by_pty.remove(&caller.pty_id) {
            self.by_token.remove(&old);
        }
        self.by_pty.insert(caller.pty_id.clone(), token.clone());
        self.by_token.insert(token.clone(), caller);
        token
    }

    pub fn lookup(&self, token: &str) -> Option<Caller> {
        self.by_token.get(token).map(|c| c.clone())
    }

    /// Revoke whatever token the PTY holds (it was killed).
    pub fn revoke_pty(&self, pty_id: &str) {
        if let Some((_, token)) = self.by_pty.remove(pty_id) {
            self.by_token.remove(&token);
        }
    }

    /// Revoke one specific token (its PTY exited). A newer token issued to the
    /// same pty id since then is left alone.
    pub fn revoke_token(&self, token: &str) {
        if let Some((_, caller)) = self.by_token.remove(token) {
            self.by_pty
                .remove_if(&caller.pty_id, |_, current| current == token);
        }
    }
}

// ── Requests waiting for their Window's reply ──

#[derive(Default)]
pub struct PendingRequests {
    /// Pending id → (where its reply goes, the Window it was sent to).
    waiting: DashMap<String, (Sender<Value>, String)>,
    /// (caller's PTY, the CLI's id for a call) → (pending id, Window), while
    /// it waits. The CLI picks its id, so it is keyed by the PTY too: another
    /// pane sending the same id can neither replace nor cancel this entry.
    by_client: DashMap<(String, String), (String, String)>,
}

impl PendingRequests {
    /// Remember which pending request a CLI call is waiting on.
    pub fn track_client(&self, client_id: &str, id: &str, pty_id: &str, window: &str) {
        self.by_client.insert(
            (pty_id.to_string(), client_id.to_string()),
            (id.to_string(), window.to_string()),
        );
    }

    /// Forget the call, if the entry is still the one for pending `id`.
    pub fn untrack_client(&self, client_id: &str, pty_id: &str, id: &str) {
        self.by_client
            .remove_if(&(pty_id.to_string(), client_id.to_string()), |_, (pending, _)| pending == id);
    }

    /// The CLI was interrupted: end the wait it started, if `pty_id` started
    /// it. Returns the Window to tell, and the pending id.
    pub fn cancel_client(&self, client_id: &str, pty_id: &str) -> Option<(String, String)> {
        let (_, (id, window)) = self.by_client.remove(&(pty_id.to_string(), client_id.to_string()))?;
        self.complete(
            &id,
            json!({ "error": { "code": "cancelled", "message": "the call was interrupted" } }),
        );
        Some((window, id))
    }

    /// A request about to be sent to `window`, which alone may answer it.
    pub fn register(&self, window: &str) -> (String, Receiver<Value>) {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = bounded(1);
        self.waiting.insert(id.clone(), (tx, window.to_string()));
        (id, rx)
    }

    /// End a wait from Rust's side (a cancel). `false` if nothing waits for
    /// it any more.
    pub fn complete(&self, id: &str, reply: Value) -> bool {
        match self.waiting.remove(id) {
            Some((_, (tx, _))) => tx.try_send(reply).is_ok(),
            None => false,
        }
    }

    /// Deliver a Window's reply. Only the Window the request was sent to may
    /// answer it; any other (a File window, another Profile's Window) is
    /// ignored and the request keeps waiting. `false` if nothing was
    /// delivered.
    pub fn reply_from(&self, window: &str, id: &str, reply: Value) -> bool {
        match self.waiting.remove_if(id, |_, (_, to)| to == window) {
            Some((_, (tx, _))) => tx.try_send(reply).is_ok(),
            None => false,
        }
    }

    pub fn forget(&self, id: &str) {
        self.waiting.remove(id);
    }
}

// ── Who waits on whom ──

/// Open waits, as edges from the waiting pane to the pane it waits on. A pane
/// may hold several waits at once (an Agent can run commands in the
/// background), so edges are kept per wait id.
#[derive(Default)]
pub struct WaitGraph {
    edges: Mutex<HashMap<String, (String, String)>>,
    /// The terminals that wait, one entry per open wait, those carried to a
    /// Joined profile's Host included (no edges: their other end is no pane of
    /// this computer). By terminal, not pane: a wait can outlive the terminal
    /// it was made in, and says nothing of the pane's next one.
    waiting: Mutex<Vec<String>>,
}

/// A wait that is open until this is dropped.
pub struct OpenWait<'a> {
    graph: &'a WaitGraph,
    pty_id: String,
}

impl Drop for OpenWait<'_> {
    fn drop(&mut self) {
        let mut waiting = self.graph.waiting.lock().unwrap();
        if let Some(i) = waiting.iter().position(|p| *p == self.pty_id) {
            waiting.swap_remove(i);
        }
    }
}

impl WaitGraph {
    /// Add the wait `id` from `from` to `to` and return `true`, unless it would close a loop:
    /// `to` already waits, directly or through others, on `from`. Waiting on
    /// yourself is a loop too.
    pub fn try_add(&self, id: &str, from: &str, to: &str) -> bool {
        let mut edges = self.edges.lock().unwrap();
        if reaches(&edges, to, from) {
            return false;
        }
        edges.insert(id.to_string(), (from.to_string(), to.to_string()));
        true
    }

    pub fn remove(&self, id: &str) {
        self.edges.lock().unwrap().remove(id);
    }

    /// The terminal `pty_id` begins to wait on a pane, here or elsewhere.
    pub fn open_wait(&self, pty_id: &str) -> OpenWait<'_> {
        self.waiting.lock().unwrap().push(pty_id.to_string());
        OpenWait { graph: self, pty_id: pty_id.to_string() }
    }

    /// Whether the terminal has a wait open.
    pub fn is_waiting(&self, pty_id: &str) -> bool {
        self.waiting.lock().unwrap().iter().any(|p| p == pty_id)
    }
}

/// Whether `target` can be reached from `start` by following wait edges.
pub fn reaches(edges: &HashMap<String, (String, String)>, start: &str, target: &str) -> bool {
    let mut stack = vec![start.to_string()];
    let mut seen = std::collections::HashSet::new();
    while let Some(node) = stack.pop() {
        if node == target {
            return true;
        }
        if !seen.insert(node.clone()) {
            continue;
        }
        for (from, to) in edges.values() {
            if *from == node {
                stack.push(to.clone());
            }
        }
    }
    false
}

// ── The command line ──

/// A pane addressed by an Agent: its **Pane number** or its Agent's
/// **Agent handle**.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum Target {
    Pane(u32),
    Handle(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    Right,
    Down,
}

/// What `agent wait --until` waits for. `Settled` is Ready, Waiting or Error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Until {
    Settled,
    Ready,
    Waiting,
    Error,
}

/// One parsed `abundio` call. Serialised as the `request` of an
/// `agent-control-request` event, tagged by `op`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Request {
    #[serde(rename = "pane.list")]
    PaneList,
    #[serde(rename = "pane.current")]
    PaneCurrent,
    #[serde(rename = "pane.read", rename_all = "camelCase")]
    PaneRead {
        target: Target,
        lines: Option<u32>,
        visible: bool,
    },
    #[serde(rename = "pane.split", rename_all = "camelCase")]
    PaneSplit {
        direction: Option<Direction>,
        focus: bool,
    },
    #[serde(rename = "pane.run", rename_all = "camelCase")]
    PaneRun { target: Target, command: String },
    #[serde(rename = "pane.close", rename_all = "camelCase")]
    PaneClose { target: Target },
    #[serde(rename = "agent.list")]
    AgentList,
    #[serde(rename = "agent.start", rename_all = "camelCase")]
    AgentStart {
        handle: Option<String>,
        kind: String,
        prompt: Option<String>,
        direction: Option<Direction>,
        args: Vec<String>,
        /// Move keyboard focus to the new pane. Off by default: the user is
        /// usually typing to the caller.
        focus: bool,
        /// Open it in a new Tab instead of splitting the caller.
        tab: bool,
        /// The new Tab's name (only with `tab`); else a default.
        tab_name: Option<String>,
    },
    #[serde(rename = "agent.prompt", rename_all = "camelCase")]
    AgentPrompt {
        target: Target,
        text: String,
        wait: bool,
        /// `None` means no limit. Filled with the default by [`parse_args`].
        timeout_ms: Option<u64>,
    },
    #[serde(rename = "agent.wait", rename_all = "camelCase")]
    AgentWait {
        target: Target,
        until: Until,
        timeout_ms: Option<u64>,
    },
    #[serde(rename = "agent.sendKeys", rename_all = "camelCase")]
    AgentSendKeys { target: Target, keys: Vec<String> },
    #[serde(rename = "agent.rename", rename_all = "camelCase")]
    AgentRename {
        target: Target,
        handle: Option<String>,
    },
    /// A shell in a new Tab.
    #[serde(rename = "tab.new", rename_all = "camelCase")]
    TabNew { name: Option<String>, focus: bool },
    /// Rename the caller's own Tab (`target: None`), or the Tab holding
    /// `target`'s pane.
    #[serde(rename = "tab.rename", rename_all = "camelCase")]
    TabRename { name: String, target: Option<Target> },
    /// Every Workspace of the caller's Profile. Answered by Rust alone.
    #[serde(rename = "workspace.list")]
    WorkspaceList,
    /// Close another Workspace of the caller's Profile, as the Left
    /// sidebar's Close Workspace does. Routed by [`close_scope`], never by
    /// `--workspace`. `force` closes over Busy PTYs and Waiting Agents, never
    /// over unsaved edits.
    #[serde(rename = "workspace.close", rename_all = "camelCase")]
    WorkspaceClose { name: String, force: bool },
    /// Add a Workspace for a folder of the caller's Profile, as New
    /// Workspace does but opened in the background (ADR-0079). Rust checks
    /// before the Window sees it: `folder` is then absolute and real, `name`
    /// the name to give it (the argument, else `None`: the folder's), and
    /// `other_profiles` the Profiles that also have a Workspace there.
    #[serde(rename = "workspace.add", rename_all = "camelCase")]
    WorkspaceAdd {
        folder: String,
        name: Option<String>,
        #[serde(default)]
        other_profiles: Vec<String>,
    },
    /// Remove a Workspace of the caller's Profile, as the sidebar's Remove
    /// does: its row goes, no file or folder does (ADR-0079). A main folder
    /// takes its linked worktree Workspaces with it. Rust fills `ids` (the
    /// target first) before the Window sees it. `force` removes over Busy
    /// PTYs and Waiting Agents, never over unsaved edits.
    #[serde(rename = "workspace.remove", rename_all = "camelCase")]
    WorkspaceRemove {
        name: String,
        force: bool,
        #[serde(default)]
        ids: Vec<String>,
        /// Those of `ids` that are **Container workspaces**: their container
        /// and its home volume go with them.
        #[serde(default)]
        container_ids: Vec<String>,
    },
    /// Show the user a file of a Workspace (ADR-0058): in a **File window**
    /// (`window`), or in a Tab of the file's Workspace, or, from the
    /// Orchestrator, in an **Orchestrator tab**. Rust resolves `path` (the
    /// argument, against the caller's folder) and checks it is inside the
    /// Workspace before the Window sees it: `path` is then absolute and
    /// `rel` Workspace-relative.
    #[serde(rename = "file.open", rename_all = "camelCase")]
    FileOpen {
        path: String,
        #[serde(default)]
        rel: String,
        window: bool,
        focus: bool,
        line: Option<u32>,
        diff: bool,
        preview: bool,
        commit: Option<String>,
    },
    /// The **Run report** of the caller's own pane.
    #[serde(rename = "task.report", rename_all = "camelCase")]
    TaskReport {
        report: crate::repeating_store::Report,
        text: String,
    },
    /// The **Repeating tasks** of a Workspace, or (`all`) of the Profile.
    #[serde(rename = "task.list", rename_all = "camelCase")]
    TaskList { all: bool },
    /// One of them and its last `runs` Runs. `task`, here and below, is an
    /// id or a name until Rust has found the task, and then its id.
    #[serde(rename = "task.show", rename_all = "camelCase")]
    TaskShow { task: String, runs: usize },
    #[serde(rename = "task.create", rename_all = "camelCase")]
    TaskCreate { edit: Box<TaskEdit> },
    #[serde(rename = "task.update", rename_all = "camelCase")]
    TaskUpdate { task: String, edit: Box<TaskEdit> },
    #[serde(rename = "task.act", rename_all = "camelCase")]
    TaskAct {
        task: String,
        action: crate::repeating_runs::Action,
    },
    /// Set the caller's **Attention flag**.
    #[serde(rename = "notify", rename_all = "camelCase")]
    Notify { message: String },
    /// Set (`Some`) or clear the caller's **Progress line**.
    #[serde(rename = "progress", rename_all = "camelCase")]
    Progress { text: Option<String> },
    /// A git worktree as a new Workspace, optionally with an Agent in it.
    #[serde(rename = "worktree.new", rename_all = "camelCase")]
    WorktreeNew {
        branch: String,
        agent: Option<AgentSpec>,
        focus: bool,
    },
    /// Remove the **Linked worktree** of another Workspace of the Profile:
    /// its folder, git's record and the Workspace; the branch stays. Rust
    /// finds it, fills everything but `name` and `force`, and makes the git
    /// checks; the Window checks busy work and unsaved edits.
    #[serde(rename = "worktree.remove", rename_all = "camelCase")]
    WorktreeRemove {
        name: String,
        force: bool,
        #[serde(default)]
        workspace_id: String,
        /// The repository's main folder (its git folder when it has none).
        #[serde(default)]
        primary_cwd: String,
        #[serde(default)]
        folder: String,
        /// The branch that is kept; `None` when on no branch.
        #[serde(default)]
        branch: Option<String>,
    },
    #[serde(rename = "notes.read")]
    NotesRead,
    #[serde(rename = "notes.append", rename_all = "camelCase")]
    NotesAppend { text: String },
    /// Replace the whole note.
    #[serde(rename = "notes.write", rename_all = "camelCase")]
    NotesWrite { text: String },
    /// Replace the one place `old` appears in the note's text; an empty
    /// `new` deletes it.
    #[serde(rename = "notes.edit", rename_all = "camelCase")]
    NotesEdit { old: String, new: String },
    /// Wait for a line of new output matching `pattern` (a Rust `regex`).
    #[serde(rename = "pane.watch", rename_all = "camelCase")]
    PaneWatch {
        target: Target,
        pattern: String,
        ignore_case: bool,
        timeout_ms: Option<u64>,
    },
}

/// The Agent `worktree new --agent` starts in the new Workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSpec {
    pub kind: String,
    pub prompt: Option<String>,
    pub handle: Option<String>,
    pub args: Vec<String>,
}

/// What `task create` and `task update` say of a **Repeating task**; `None`:
/// not mentioned.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEdit {
    pub text: Option<String>,
    pub name: Option<String>,
    pub schedule: Option<TaskSchedule>,
    /// **Working hours**; `Some(None)`: without them.
    pub hours: Option<Option<TaskHours>>,
    pub runner: Option<TaskRunner>,
    /// `Some(None)`: without one, here and below.
    pub max_runs: Option<Option<u32>>,
    /// A clock time, `YYYY-MM-DD HH:MM`.
    pub ends: Option<Option<String>>,
    pub time_limit_minutes: Option<Option<u32>>,
    pub time_zone: Option<String>,
}

/// A schedule as given: `update` may give a part of the set times.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TaskSchedule {
    Every { minutes: u32 },
    BackToBack { pause_minutes: u32 },
    Times { time: Option<String>, days: Option<Vec<u8>> },
}

/// Working hours as given: times as `HH:MM`, days as numbers (0: Sunday).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskHours {
    pub days: Vec<u8>,
    pub from: String,
    pub to: String,
}

/// Where the Runs happen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum TaskRunner {
    /// A new Tab each, with an Agent of this kind.
    Kind(String),
    /// An existing Agent.
    Agent(Target),
    /// A new Tab each, with the kind the task has.
    NewTab,
}

/// Limits on what an Agent may show the user (ADR-0056), in characters.
pub const NOTIFY_MAX: usize = 200;

pub const PROGRESS_MAX: usize = 80;

/// Notes text per `notes append`, and per side of `notes edit`, in bytes.
pub const NOTES_APPEND_MAX: usize = 4096;

/// A whole note given to `notes write`, in bytes.
pub const NOTES_WRITE_MAX: usize = 65536;

pub const PATTERN_MAX: usize = 500;

/// What a command line asks for: a request, or help text.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    Request(Request),
    Help(String),
}

/// Default limit for `--wait` calls: 30 minutes.
pub const DEFAULT_WAIT_TIMEOUT_MS: u64 = 30 * 60 * 1000;

/// Whether `s` is a valid **Agent handle**: `[a-z][a-z0-9_-]{0,31}`, and never
/// shaped like a Pane number (`p` then digits only), so the two cannot clash.
/// An Agent handle as stored and shown (ADR-0055), or None when `s` is not
/// one: trimmed, inner runs of spaces made one, 1–32 characters, starting
/// with a letter, then ASCII letters, digits, spaces, `-` and `_`; never
/// anything that reads as a Pane number (`p3`, `P3`, `p007`).
pub fn normalize_handle(s: &str) -> Option<String> {
    if s.chars().any(|c| c.is_control()) {
        return None;
    }
    let name = s.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let len = name.chars().count();
    if len == 0 || len > 32 {
        return None;
    }
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '_')
    {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    // `p0` and `p007` are not valid Pane numbers, but they look like one.
    if matches!(lower.strip_prefix('p'), Some(d) if !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some(name)
}

/// Whether `s` is already a handle in its stored form.
pub fn valid_handle(s: &str) -> bool {
    normalize_handle(s).as_deref() == Some(s)
}

/// The form handles are matched and kept unique by: lowercase, with every
/// run of spaces and dashes made one `-`. "Agent Two", "agent-two" and
/// "AGENT  two" are the same handle.
pub fn handle_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.trim().chars() {
        if c == ' ' || c == '-' {
            gap = true;
            continue;
        }
        if gap && !out.is_empty() {
            out.push('-');
        }
        gap = false;
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// `p12` → 12. Anything else, including `p0` and `p`, is not a Pane number.
pub fn parse_pane_number(s: &str) -> Option<u32> {
    let digits = s.strip_prefix('p').or_else(|| s.strip_prefix('P'))?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|n| *n > 0)
}

pub fn parse_target(s: &str) -> Result<Target, String> {
    if let Some(n) = parse_pane_number(s) {
        return Ok(Target::Pane(n));
    }
    if let Some(h) = normalize_handle(s) {
        return Ok(Target::Handle(h));
    }
    Err(format!(
        "{s:?} is neither a Pane number (p1, p2, …) nor an Agent handle"
    ))
}

/// The logical key names `agent send-keys` accepts.
pub fn valid_key(s: &str) -> bool {
    const NAMED: &[&str] = &[
        "enter", "esc", "tab", "shift+tab", "backspace", "delete", "space", "up", "down", "left",
        "right", "home", "end", "pageup", "pagedown",
    ];
    if NAMED.contains(&s) {
        return true;
    }
    match s.strip_prefix("ctrl+") {
        Some(rest) => rest.len() == 1 && rest.as_bytes()[0].is_ascii_lowercase(),
        None => false,
    }
}

pub fn parse_direction(s: &str) -> Result<Direction, String> {
    match s {
        "right" => Ok(Direction::Right),
        "down" => Ok(Direction::Down),
        _ => Err(format!("--direction must be right or down, not {s:?}")),
    }
}

/// `--timeout <ms>`: `0` means no limit.
pub fn parse_timeout(s: &str) -> Result<Option<u64>, String> {
    match s.parse::<u64>() {
        Ok(0) => Ok(None),
        Ok(ms) => Ok(Some(ms)),
        Err(_) => Err(format!("--timeout takes milliseconds, not {s:?}")),
    }
}

/// Splits a command's arguments into positionals and flags. Flags in
/// `with_value` take the next argument; the rest are switches. After `--`,
/// everything is positional and is returned separately. A flag in
/// [`REPEATABLE`] may be given many times; its values are kept in order.
pub struct Args<'a> {
    positional: Vec<&'a str>,
    flags: HashMap<&'static str, Option<&'a str>>,
    repeated: Vec<&'a str>,
    passthrough: Vec<&'a str>,
}

/// `--agent-arg <value>`: one argument for the new Agent, the way to pass them
/// that works in every shell. PowerShell consumes a bare `--` given to a
/// script itself (its end-of-parameters token), so `-- <agent args>` cannot
/// work there unless the `--` is quoted.
pub const REPEATABLE: &str = "--agent-arg";

impl<'a> Args<'a> {
    fn value(&self, flag: &str) -> Option<&'a str> {
        self.flags.get(flag).copied().flatten()
    }
}

pub fn split_args<'a>(
    args: &'a [String],
    with_value: &[&'static str],
    switches: &[&'static str],
) -> Result<Args<'a>, String> {
    if with_value.contains(&REPEATABLE) {
        let rest: Vec<&'static str> = with_value.iter().copied().filter(|f| *f != REPEATABLE).collect();
        split_args_inner(args, &rest, switches, Some(REPEATABLE))
    } else {
        split_args_inner(args, with_value, switches, None)
    }
}

pub fn split_args_inner<'a>(
    args: &'a [String],
    with_value: &[&'static str],
    switches: &[&'static str],
    repeat: Option<&'static str>,
) -> Result<Args<'a>, String> {
    let mut out = Args {
        positional: Vec::new(),
        flags: HashMap::new(),
        repeated: Vec::new(),
        passthrough: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            out.passthrough = args[i + 1..].iter().map(String::as_str).collect();
            break;
        }
        if repeat == Some(a) {
            let value = args
                .get(i + 1)
                .ok_or_else(|| format!("{a} needs a value"))?;
            out.repeated.push(value.as_str());
            i += 2;
            continue;
        }
        if let Some(name) = with_value.iter().find(|f| **f == a) {
            let value = args
                .get(i + 1)
                .ok_or_else(|| format!("{a} needs a value"))?;
            out.flags.insert(name, Some(value.as_str()));
            i += 2;
            continue;
        }
        if let Some(name) = switches.iter().find(|f| **f == a) {
            out.flags.insert(name, None);
            i += 1;
            continue;
        }
        if a.starts_with("--") {
            return Err(format!("unknown option {a}"));
        }
        out.positional.push(a);
        i += 1;
    }
    Ok(out)
}

pub fn expect_positionals(args: &Args, min: usize, max: usize, usage: &str) -> Result<(), String> {
    let n = args.positional.len();
    if n < min || n > max {
        return Err(format!("usage: {usage}"));
    }
    Ok(())
}

/// Parse an `abundio` command line (without the program name). An `Err` is a
/// usage error, which the CLI reports with exit code 2.
pub fn parse_args(argv: &[String]) -> Result<Parsed, String> {
    let group = argv.first().map(String::as_str);
    let command = argv.get(1).map(String::as_str);
    let rest = if argv.len() > 2 { &argv[2..] } else { &[] };
    match (group, command) {
        (None, _) | (Some("help" | "--help" | "-h"), None) => Ok(Parsed::Help(help(None))),
        (Some("help"), Some(g)) => Ok(Parsed::Help(help(Some(g)))),
        (Some(g @ ("pane" | "agent" | "tab" | "workspace" | "notes" | "worktree" | "file" | "task")), None | Some("--help" | "-h" | "help")) => {
            Ok(Parsed::Help(help(Some(g))))
        }
        (Some("pane"), Some(c)) => parse_pane(c, rest).map(Parsed::Request),
        (Some("agent"), Some(c)) => parse_agent(c, rest).map(Parsed::Request),
        (Some("tab"), Some(c)) => parse_tab(c, rest).map(Parsed::Request),
        (Some("workspace"), Some("list")) => {
            if !rest.is_empty() {
                return Err("usage: abundio workspace list".into());
            }
            Ok(Parsed::Request(Request::WorkspaceList))
        }
        (Some("workspace"), Some("close")) => {
            let a = split_args(rest, &[], &["--force"])?;
            expect_positionals(&a, 1, 1, "abundio workspace close <name> [--force]")?;
            let name = a.positional[0].trim();
            if name.is_empty() {
                return Err("usage: abundio workspace close <name> [--force]".into());
            }
            Ok(Parsed::Request(Request::WorkspaceClose {
                name: name.to_string(),
                force: a.flags.contains_key("--force"),
            }))
        }
        (Some("workspace"), Some("add")) => {
            let usage = "abundio workspace add <folder> [--name <name>]";
            let a = split_args(rest, &["--name"], &[])?;
            expect_positionals(&a, 1, 1, usage)?;
            let folder = a.positional[0].trim();
            if folder.is_empty() {
                return Err(format!("usage: {usage}"));
            }
            let name = match a.flags.get("--name").copied().flatten() {
                Some(n) if n.trim().is_empty() => return Err("--name needs a name".into()),
                Some(n) => Some(n.trim().to_string()),
                None => None,
            };
            Ok(Parsed::Request(Request::WorkspaceAdd {
                folder: folder.to_string(),
                name,
                other_profiles: Vec::new(),
            }))
        }
        (Some("workspace"), Some("remove")) => {
            let usage = "abundio workspace remove <name> [--force]";
            let a = split_args(rest, &[], &["--force"])?;
            expect_positionals(&a, 1, 1, usage)?;
            let name = a.positional[0].trim();
            if name.is_empty() {
                return Err(format!("usage: {usage}"));
            }
            Ok(Parsed::Request(Request::WorkspaceRemove {
                name: name.to_string(),
                force: a.flags.contains_key("--force"),
                ids: Vec::new(),
                container_ids: Vec::new(),
            }))
        }
        (Some("workspace"), Some(c)) => Err(format!(
            "unknown command `workspace {c}`; run `abundio help workspace`"
        )),
        (Some("task"), Some(c)) => parse_task(c, rest).map(Parsed::Request),
        (Some("notify"), _) => parse_notify(&argv[1..]).map(Parsed::Request),
        (Some("progress"), _) => parse_progress(&argv[1..]).map(Parsed::Request),
        (Some("worktree"), Some("new")) => parse_worktree_new(rest).map(Parsed::Request),
        (Some("worktree"), Some("remove")) => {
            let usage = "abundio worktree remove <name> [--force]";
            let a = split_args(rest, &[], &["--force"])?;
            expect_positionals(&a, 1, 1, usage)?;
            let name = a.positional[0].trim();
            if name.is_empty() {
                return Err(format!("usage: {usage}"));
            }
            Ok(Parsed::Request(Request::WorktreeRemove {
                name: name.to_string(),
                force: a.flags.contains_key("--force"),
                workspace_id: String::new(),
                primary_cwd: String::new(),
                folder: String::new(),
                branch: None,
            }))
        }
        (Some("worktree"), Some(c)) => Err(format!(
            "unknown command `worktree {c}`; run `abundio help worktree`"
        )),
        (Some("notes"), Some(c)) => parse_notes(c, rest).map(Parsed::Request),
        (Some("file"), Some("open")) => parse_file_open(rest).map(Parsed::Request),
        (Some("file"), Some(c)) => Err(format!(
            "unknown command `file {c}`; run `abundio help file`"
        )),
        (Some(g), _) => Err(format!("unknown command {g:?}; run `abundio help`")),
    }
}

pub fn parse_pane(command: &str, rest: &[String]) -> Result<Request, String> {
    match command {
        "list" | "current" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 0, 0, &format!("abundio pane {command}"))?;
            Ok(if command == "list" {
                Request::PaneList
            } else {
                Request::PaneCurrent
            })
        }
        "read" => {
            let usage = "abundio pane read <pane> [--lines N] [--visible]";
            let a = split_args(rest, &["--lines"], &["--visible"])?;
            expect_positionals(&a, 1, 1, usage)?;
            let lines = match a.flags.get("--lines").copied().flatten() {
                Some(v) => Some(
                    v.parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| format!("--lines takes a positive number, not {v:?}"))?,
                ),
                None => None,
            };
            Ok(Request::PaneRead {
                target: parse_target(a.positional[0])?,
                lines,
                visible: a.flags.contains_key("--visible"),
            })
        }
        "watch" => {
            let usage = "abundio pane watch <pane> --match <regex> [-i] [--timeout <ms>]";
            let a = split_args(rest, &["--match", "--timeout"], &["-i"])?;
            expect_positionals(&a, 1, 1, usage)?;
            let pattern = a
                .flags
                .get("--match")
                .copied()
                .flatten()
                .ok_or_else(|| format!("--match is required; usage: {usage}"))?;
            if pattern.is_empty() {
                return Err("--match is empty".into());
            }
            if pattern.chars().count() > PATTERN_MAX {
                return Err(format!("--match can have at most {PATTERN_MAX} characters"));
            }
            Ok(Request::PaneWatch {
                target: parse_target(a.positional[0])?,
                pattern: pattern.to_string(),
                ignore_case: a.flags.contains_key("-i"),
                timeout_ms: wait_timeout(&a)?,
            })
        }
        "split" => {
            let a = split_args(rest, &["--direction"], &["--focus"])?;
            expect_positionals(&a, 0, 0, "abundio pane split [--direction right|down] [--focus]")?;
            Ok(Request::PaneSplit {
                direction: a
                    .flags
                    .get("--direction")
                    .copied()
                    .flatten()
                    .map(parse_direction)
                    .transpose()?,
                focus: a.flags.contains_key("--focus"),
            })
        }
        "run" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 2, 2, "abundio pane run <pane> <command>")?;
            let command = a.positional[1];
            if command.trim().is_empty() {
                return Err("the command is empty".into());
            }
            if command.contains('\n') || command.contains('\r') {
                return Err("the command must be one line".into());
            }
            Ok(Request::PaneRun {
                target: parse_target(a.positional[0])?,
                command: command.to_string(),
            })
        }
        "close" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 1, 1, "abundio pane close <pane>")?;
            Ok(Request::PaneClose {
                target: parse_target(a.positional[0])?,
            })
        }
        other => Err(format!(
            "unknown command `pane {other}`; run `abundio help pane`"
        )),
    }
}

pub fn parse_agent(command: &str, rest: &[String]) -> Result<Request, String> {
    match command {
        "list" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 0, 0, "abundio agent list")?;
            Ok(Request::AgentList)
        }
        "start" => {
            let usage = "abundio agent start --kind <agent> [--handle <h>] [--prompt <text>] [--direction right|down | --tab [--tab-name <name>]] [--focus] [--agent-arg <arg>]... [-- <agent args>]";
            let a = split_args(
                rest,
                &["--kind", "--handle", "--prompt", "--direction", "--tab-name", REPEATABLE],
                &["--focus", "--tab"],
            )?;
            let tab = a.flags.contains_key("--tab");
            let tab_name = match a.flags.get("--tab-name").copied().flatten() {
                Some(_) if !tab => return Err("--tab-name needs --tab".into()),
                Some(n) => Some(check_tab_name(n)?),
                None => None,
            };
            if tab && a.flags.contains_key("--direction") {
                return Err("--direction is for a split; a new Tab has none".into());
            }
            expect_positionals(&a, 0, 0, usage)?;
            let kind = a
                .flags
                .get("--kind")
                .copied()
                .flatten()
                .ok_or_else(|| format!("--kind is required; usage: {usage}"))?;
            if kind.is_empty() {
                return Err("--kind is empty".into());
            }
            let handle = match a.flags.get("--handle").copied().flatten() {
                Some(h) => Some(normalize_handle(h).ok_or_else(|| invalid_handle(h))?),
                None => None,
            };
            let agent_args: Vec<&str> = a.repeated.iter().chain(&a.passthrough).copied().collect();
            if agent_args.iter().any(|s| s.chars().any(char::is_control)) {
                return Err("agent arguments must not contain control characters".into());
            }
            Ok(Request::AgentStart {
                handle,
                kind: kind.to_string(),
                prompt: a.flags.get("--prompt").copied().flatten().map(str::to_string),
                direction: a
                    .flags
                    .get("--direction")
                    .copied()
                    .flatten()
                    .map(parse_direction)
                    .transpose()?,
                args: agent_args.iter().map(|s| s.to_string()).collect(),
                focus: a.flags.contains_key("--focus"),
                tab,
                tab_name,
            })
        }
        "prompt" => {
            let usage = "abundio agent prompt <agent> <text> [--wait] [--timeout <ms>]";
            let a = split_args(rest, &["--timeout"], &["--wait"])?;
            expect_positionals(&a, 2, 2, usage)?;
            if a.positional[1].trim().is_empty() {
                return Err("the prompt is empty".into());
            }
            let wait = a.flags.contains_key("--wait");
            let timeout_ms = match a.flags.get("--timeout").copied().flatten() {
                Some(_) if !wait => return Err("--timeout needs --wait".into()),
                Some(v) => parse_timeout(v)?,
                None => Some(DEFAULT_WAIT_TIMEOUT_MS),
            };
            Ok(Request::AgentPrompt {
                target: parse_target(a.positional[0])?,
                text: a.positional[1].to_string(),
                wait,
                timeout_ms: if wait { timeout_ms } else { None },
            })
        }
        "wait" => {
            let usage =
                "abundio agent wait <agent> [--until settled|ready|waiting|error] [--timeout <ms>]";
            let a = split_args(rest, &["--until", "--timeout"], &[])?;
            expect_positionals(&a, 1, 1, usage)?;
            let until = match a.flags.get("--until").copied().flatten() {
                None | Some("settled") => Until::Settled,
                Some("ready") => Until::Ready,
                Some("waiting") => Until::Waiting,
                Some("error") => Until::Error,
                Some(other) => {
                    return Err(format!(
                        "--until must be settled, ready, waiting or error, not {other:?}"
                    ))
                }
            };
            Ok(Request::AgentWait {
                target: parse_target(a.positional[0])?,
                until,
                timeout_ms: match a.flags.get("--timeout").copied().flatten() {
                    Some(v) => parse_timeout(v)?,
                    None => Some(DEFAULT_WAIT_TIMEOUT_MS),
                },
            })
        }
        "send-keys" => {
            let a = split_args(rest, &[], &[])?;
            if a.positional.len() < 2 {
                return Err("usage: abundio agent send-keys <agent|pane> <key>...".into());
            }
            // Every key is checked before any is sent.
            if let Some(bad) = a.positional[1..].iter().find(|k| !valid_key(k)) {
                return Err(format!(
                    "unknown key {bad:?}; keys are enter, esc, tab, shift+tab, backspace, delete, space, up, down, left, right, home, end, pageup, pagedown and ctrl+<letter>"
                ));
            }
            Ok(Request::AgentSendKeys {
                target: parse_target(a.positional[0])?,
                keys: a.positional[1..].iter().map(|s| s.to_string()).collect(),
            })
        }
        "rename" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 1, 2, "abundio agent rename <agent> [<handle>]")?;
            let handle = match a.positional.get(1) {
                Some(h) => Some(normalize_handle(h).ok_or_else(|| invalid_handle(h))?),
                None => None,
            };
            Ok(Request::AgentRename {
                target: parse_target(a.positional[0])?,
                handle,
            })
        }
        other => Err(format!(
            "unknown command `agent {other}`; run `abundio help agent`"
        )),
    }
}

/// The longest Tab name an Agent may set, in characters.
pub const TAB_NAME_MAX: usize = 64;

/// A Tab name an Agent gives: trimmed, one line, no control characters,
/// 1–[`TAB_NAME_MAX`] characters.
pub fn check_tab_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("the Tab name is empty".into());
    }
    if name.chars().any(char::is_control) {
        return Err("a Tab name must be one line with no control characters".into());
    }
    if name.chars().count() > TAB_NAME_MAX {
        return Err(format!("a Tab name can have at most {TAB_NAME_MAX} characters"));
    }
    Ok(name.to_string())
}

pub fn parse_tab(command: &str, rest: &[String]) -> Result<Request, String> {
    match command {
        "new" => {
            let a = split_args(rest, &["--name"], &["--focus"])?;
            expect_positionals(&a, 0, 0, "abundio tab new [--name <name>] [--focus]")?;
            Ok(Request::TabNew {
                name: a
                    .flags
                    .get("--name")
                    .copied()
                    .flatten()
                    .map(check_tab_name)
                    .transpose()?,
                focus: a.flags.contains_key("--focus"),
            })
        }
        "rename" => {
            let a = split_args(rest, &["--tab"], &[])?;
            expect_positionals(&a, 1, 1, "abundio tab rename <name> [--tab <pane|agent>]")?;
            Ok(Request::TabRename {
                name: check_tab_name(a.positional[0])?,
                target: a
                    .flags
                    .get("--tab")
                    .copied()
                    .flatten()
                    .map(parse_target)
                    .transpose()?,
            })
        }
        other => Err(format!(
            "unknown command `tab {other}`; run `abundio help tab`"
        )),
    }
}

/// One line of text for the user: trimmed, no control characters, 1–`max`
/// characters.
pub fn one_line(what: &str, s: &str, max: usize) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err(format!("the {what} is empty"));
    }
    if s.chars().any(char::is_control) {
        return Err(format!("the {what} must be one line with no control characters"));
    }
    if s.chars().count() > max {
        return Err(format!("the {what} can have at most {max} characters"));
    }
    Ok(s.to_string())
}

/// Text that may span lines: newlines and tabs allowed, other control
/// characters (escape sequences) not.
pub fn multi_line(what: &str, s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err(format!("the {what} is empty"));
    }
    if s.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err(format!("the {what} must not contain control characters"));
    }
    Ok(s.replace("\r\n", "\n").replace('\r', "\n"))
}

pub fn wait_timeout(a: &Args) -> Result<Option<u64>, String> {
    match a.flags.get("--timeout").copied().flatten() {
        Some(v) => parse_timeout(v),
        None => Ok(Some(DEFAULT_WAIT_TIMEOUT_MS)),
    }
}

pub fn parse_task(command: &str, rest: &[String]) -> Result<Request, String> {
    use crate::repeating_store::Report;
    match command {
        "done" => {
            let a = split_args(rest, &[], &["--last"])?;
            expect_positionals(&a, 1, 1, "abundio task done [--last] <summary>")?;
            Ok(Request::TaskReport {
                report: if a.flags.contains_key("--last") { Report::Last } else { Report::Done },
                text: multi_line("summary", a.positional[0])?,
            })
        }
        "failed" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 1, 1, "abundio task failed <reason>")?;
            Ok(Request::TaskReport { report: Report::Failed, text: multi_line("reason", a.positional[0])? })
        }
        "wait" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 2, 2, "abundio task wait <seconds> <reason>")?;
            Ok(Request::TaskReport {
                report: Report::Wait { seconds: wait_seconds(a.positional[0])? },
                text: multi_line("reason", a.positional[1])?,
            })
        }
        "list" => {
            let a = task_args(rest, &[], &["--all"])?;
            expect_positionals(&a, 0, 0, "abundio task list [--all]")?;
            Ok(Request::TaskList { all: a.flags.contains_key("--all") })
        }
        "show" => {
            let a = task_args(rest, &["--runs"], &[])?;
            expect_positionals(&a, 1, 1, "abundio task show <task> [--runs <n>]")?;
            let kept = crate::repeating_store::RUNS_KEPT as usize;
            let runs = match a.value("--runs") {
                None => 10,
                Some(n) => whole(n)
                    .map(|n| n as usize)
                    .filter(|n| (1..=kept).contains(n))
                    .ok_or_else(|| format!("--runs takes a number from 1 to {kept}, not {n:?}"))?,
            };
            Ok(Request::TaskShow { task: task_ref(&a)?, runs })
        }
        "create" => {
            let a = task_args(rest, TASK_VALUES, &["--back-to-back"])?;
            expect_positionals(
                &a,
                1,
                1,
                "abundio task create <text> --every <n>m|h|d | --at HH:MM [--days <days>] | --back-to-back [--pause <n>m|h|d]; \
                 quote the text, and see `abundio help task` for more options",
            )?;
            let mut edit = task_edit(&a)?;
            edit.text = Some(multi_line("text", a.positional[0])?);
            match &edit.schedule {
                None => {
                    return Err("say when it runs, with one of: --every <n>m|h|d, --at HH:MM [--days <days>], \
                                or --back-to-back [--pause <n>m|h|d]"
                        .into())
                }
                Some(TaskSchedule::Times { time: None, .. }) => {
                    return Err("--days needs --at HH:MM, the time on those days".into())
                }
                Some(TaskSchedule::Times { .. }) => {}
                Some(_) => time_zone_is_used(&edit)?,
            }
            Ok(Request::TaskCreate { edit: Box::new(edit) })
        }
        "update" => {
            let values: Vec<&'static str> = TASK_VALUES.iter().copied().chain(["--prompt"]).collect();
            let switches = ["--back-to-back", "--new-tab", "--no-hours", "--no-max-runs", "--no-end", "--no-time-limit"];
            let a = task_args(rest, &values, &switches)?;
            expect_positionals(&a, 1, 1, "abundio task update <task> <what to change>; new text goes after --prompt")?;
            let mut edit = task_edit(&a)?;
            edit.text = a.value("--prompt").map(|t| multi_line("text", t)).transpose()?;
            if edit == TaskEdit::default() {
                return Err("say what to change, for example --every 2h or --max-runs 5; see `abundio help task`".into());
            }
            if matches!(edit.schedule, Some(TaskSchedule::Every { .. } | TaskSchedule::BackToBack { .. })) {
                time_zone_is_used(&edit)?;
            }
            Ok(Request::TaskUpdate { task: task_ref(&a)?, edit: Box::new(edit) })
        }
        "pause" | "resume" | "run" | "stop" | "delete" => {
            use crate::repeating_runs::Action;
            let a = task_args(rest, &[], &[])?;
            expect_positionals(&a, 1, 1, &format!("abundio task {command} <task>"))?;
            let action = match command {
                "pause" => Action::Pause,
                "resume" => Action::Resume,
                "run" => Action::RunNow,
                "stop" => Action::Stop,
                _ => Action::Delete,
            };
            Ok(Request::TaskAct { task: task_ref(&a)?, action })
        }
        other => Err(format!("unknown command `task {other}`; run `abundio help task`")),
    }
}

/// The options with a value of `task create` and `task update`.
const TASK_VALUES: &[&str] = &[
    "--name", "--kind", "--agent", "--every", "--at", "--days", "--pause", "--hours", "--max-runs", "--ends", "--time-limit",
    "--time-zone",
];

/// [`split_args`], where an option given twice is refused: a task has one
/// time a day, and dropping the other silently would miss Runs.
fn task_args<'a>(
    rest: &'a [String],
    with_value: &[&'static str],
    switches: &[&'static str],
) -> Result<Args<'a>, String> {
    let a = split_args(rest, with_value, switches)?;
    if !a.passthrough.is_empty() {
        return Err("nothing can follow `--` here".into());
    }
    let mut seen: Vec<&str> = Vec::new();
    let mut words = rest.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let valued = with_value.contains(&word);
        if !valued && !switches.contains(&word) {
            continue;
        }
        if seen.contains(&word) {
            let hint = if word == "--at" { "; for two times a day, make two tasks" } else { "" };
            return Err(format!("{word} given twice{hint}"));
        }
        seen.push(word);
        if valued {
            words.next();
        }
    }
    Ok(a)
}

fn task_ref(a: &Args) -> Result<String, String> {
    match a.positional[0].trim() {
        "" => Err("name the task by its id or name; see `abundio task list`".into()),
        task => Ok(task.to_string()),
    }
}

fn whole(text: &str) -> Option<u32> {
    text.parse().ok().filter(|_| text.bytes().all(|b| b.is_ascii_digit()))
}

/// `15m`, `2h` or `1d` in minutes, at least one.
fn duration_minutes(flag: &str, text: &str) -> Result<u32, String> {
    let wrong = || format!("{flag} takes a whole number with m, h or d, such as 30m, 2h or 1d, not {text:?}");
    let (at, unit) = text.char_indices().last().ok_or_else(wrong)?;
    let minutes = match unit {
        'm' => 1,
        'h' => 60,
        'd' => 1440,
        _ => return Err(wrong()),
    };
    whole(&text[..at]).filter(|n| *n > 0).and_then(|n| n.checked_mul(minutes)).ok_or_else(wrong)
}

/// `daily`, `weekdays`, `weekends` or a list of days, as numbers (0: Sunday).
fn weekdays(flag: &str, text: &str) -> Result<Vec<u8>, String> {
    const NAMES: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];
    let text = text.trim().to_lowercase();
    let mut days = match text.as_str() {
        "daily" => (0..7).collect(),
        "weekdays" => (1..6).collect(),
        "weekends" => vec![0, 6],
        list => list
            .split(',')
            .map(|d| {
                let d = d.trim();
                let day = NAMES.iter().position(|n| *n == d || n[..3] == *d);
                day.map(|n| n as u8).ok_or_else(|| {
                    format!("{flag} takes daily, weekdays, weekends or a list such as mon,wed; {d:?} is none of these")
                })
            })
            .collect::<Result<Vec<u8>, _>>()?,
    };
    days.sort_unstable();
    days.dedup();
    Ok(days)
}

/// A time of 24 hours as `HH:MM`, also when given as `9:00`.
fn clock_time(text: &str) -> Option<String> {
    chrono::NaiveTime::parse_from_str(text.trim(), "%H:%M").ok().map(|t| t.format("%H:%M").to_string())
}

/// `--hours`: `[days] HH:MM-HH:MM`; without days, every day.
fn working_hours(text: &str) -> Result<TaskHours, String> {
    let wrong = || {
        format!("--hours takes \"[days] HH:MM-HH:MM\", such as \"weekdays 09:00-18:00\" or \"22:00-06:00\", not {text:?}")
    };
    // The dash its own text has is fine too, and so are spaces around it.
    let (start, to) = text.trim().split_once(['-', '–']).ok_or_else(wrong)?;
    let start = start.trim_end();
    let (days, from) = start.rsplit_once(char::is_whitespace).unwrap_or(("daily", start));
    Ok(TaskHours {
        from: clock_time(from).ok_or_else(wrong)?,
        to: clock_time(to).ok_or_else(wrong)?,
        days: weekdays("--hours", days)?,
    })
}

/// `--ends` as `YYYY-MM-DD HH:MM`; a date alone is the end of that day.
fn end_text(text: &str) -> Result<String, String> {
    let t = text.trim();
    let full = if t.len() == 10 { format!("{t} 23:59") } else { t.replacen('T', " ", 1) };
    chrono::NaiveDateTime::parse_from_str(&full, "%Y-%m-%d %H:%M")
        .ok()
        .filter(|_| full.len() == 16)
        .map(|_| full)
        .ok_or_else(|| format!("--ends takes a date, YYYY-MM-DD, or \"YYYY-MM-DD HH:MM\", not {text:?}"))
}

/// Everything `task create` and `task update` share.
fn task_edit(a: &Args) -> Result<TaskEdit, String> {
    let has = |flag: &str| a.flags.contains_key(flag);
    let one_of = |flags: &[&str], why: &str| {
        let given: Vec<&str> = flags.iter().copied().filter(|f| has(f)).collect();
        if given.len() > 1 { Err(format!("{} cannot go together: {why}", given.join(" and "))) } else { Ok(()) }
    };
    one_of(&["--every", "--at", "--back-to-back"], "a task has one schedule, so give only one")?;
    one_of(&["--every", "--days"], "--days is for a task at set times (--at HH:MM)")?;
    one_of(&["--back-to-back", "--days"], "--days is for a task at set times (--at HH:MM)")?;
    one_of(&["--hours", "--days"], "the days go in --hours, such as --hours \"mon,wed 09:00-18:00\"")?;
    one_of(&["--hours", "--at"], "working hours are for --every and --back-to-back")?;
    one_of(&["--hours", "--no-hours"], "give only one of them")?;
    one_of(&["--kind", "--agent", "--new-tab"], "give only one of them")?;
    one_of(&["--max-runs", "--no-max-runs"], "give only one of them")?;
    one_of(&["--ends", "--no-end"], "give only one of them")?;
    one_of(&["--time-limit", "--no-time-limit"], "give only one of them")?;
    if has("--pause") && !has("--back-to-back") {
        return Err("--pause is the time between two back-to-back runs; add --back-to-back".into());
    }
    let schedule = if let Some(n) = a.value("--every") {
        Some(TaskSchedule::Every { minutes: duration_minutes("--every", n)? })
    } else if has("--back-to-back") {
        let pause = a.value("--pause").map(|n| duration_minutes("--pause", n)).transpose()?;
        Some(TaskSchedule::BackToBack { pause_minutes: pause.unwrap_or(0) })
    } else if has("--at") || has("--days") {
        let time = |t: &str| {
            clock_time(t).ok_or_else(|| format!("--at takes a time of 24 hours, such as 09:00, not {t:?}"))
        };
        Some(TaskSchedule::Times {
            time: a.value("--at").map(time).transpose()?,
            days: a.value("--days").map(|d| weekdays("--days", d)).transpose()?,
        })
    } else {
        None
    };
    let max_runs = |n: &str| {
        whole(n).filter(|n| *n > 0).ok_or_else(|| format!("--max-runs takes a whole number from 1, not {n:?}"))
    };
    let runner = match (a.value("--kind"), a.value("--agent")) {
        (Some(kind), _) => Some(TaskRunner::Kind(one_line("kind", kind, 64)?)),
        (_, Some(agent)) => Some(TaskRunner::Agent(parse_target(agent)?)),
        _ => has("--new-tab").then_some(TaskRunner::NewTab),
    };
    Ok(TaskEdit {
        text: None,
        name: a.value("--name").map(|n| one_line("name", n, crate::repeating_store::NAME_MAX)).transpose()?,
        schedule,
        hours: or_none(a.value("--hours").map(working_hours).transpose()?, has("--no-hours")),
        runner,
        max_runs: or_none(a.value("--max-runs").map(max_runs).transpose()?, has("--no-max-runs")),
        ends: or_none(a.value("--ends").map(end_text).transpose()?, has("--no-end")),
        time_limit_minutes: or_none(
            a.value("--time-limit").map(|n| duration_minutes("--time-limit", n)).transpose()?,
            has("--no-time-limit"),
        ),
        time_zone: a.value("--time-zone").map(|z| one_line("time zone", z, 64)).transpose()?,
    })
}

fn or_none<T>(given: Option<T>, without: bool) -> Option<Option<T>> {
    given.map(Some).or(without.then_some(None))
}

/// A task without set times uses a time zone only for its working hours and
/// its end.
fn time_zone_is_used(edit: &TaskEdit) -> Result<(), String> {
    if edit.time_zone.is_some() && !matches!(edit.ends, Some(Some(_))) && !matches!(edit.hours, Some(Some(_))) {
        return Err("--time-zone is for --at, --hours and --ends; this has none of them".into());
    }
    Ok(())
}

/// How long `task wait` asks to wait: whole seconds, up to four weeks.
fn wait_seconds(text: &str) -> Result<u32, String> {
    use crate::repeating_schedule::MAX_WAIT_SECONDS;
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let seconds = text.parse::<u32>().ok().filter(|s| digits && (1..=MAX_WAIT_SECONDS).contains(s));
    seconds.ok_or_else(|| {
        format!("the wait must be a whole number of seconds from 1 to {MAX_WAIT_SECONDS} (4 weeks), not {text:?}")
    })
}

pub fn parse_notify(rest: &[String]) -> Result<Request, String> {
    let a = split_args(rest, &[], &[])?;
    expect_positionals(&a, 1, 1, "abundio notify <message>")?;
    Ok(Request::Notify {
        message: one_line("message", a.positional[0], NOTIFY_MAX)?,
    })
}

pub fn parse_file_open(rest: &[String]) -> Result<Request, String> {
    let usage = "abundio file open <path> [--tab | --window] [--focus] [--line <n>] [--diff | --preview | --commit <sha>]";
    let a = split_args(
        rest,
        &["--line", "--commit"],
        &["--tab", "--window", "--focus", "--diff", "--preview"],
    )?;
    expect_positionals(&a, 1, 1, usage)?;
    let path = a.positional[0].trim();
    if path.is_empty() {
        return Err(format!("usage: {usage}"));
    }
    let window = a.flags.contains_key("--window");
    if window && a.flags.contains_key("--tab") {
        return Err("--tab and --window: pick one".into());
    }
    let line = match a.flags.get("--line").copied().flatten() {
        None => None,
        Some(v) => Some(
            v.parse::<u32>()
                .ok()
                .filter(|n| *n >= 1)
                .ok_or_else(|| format!("--line needs a line number from 1, not {v:?}"))?,
        ),
    };
    let commit = match a.flags.get("--commit").copied().flatten() {
        None => None,
        Some(c) => {
            let ok = (4..=64).contains(&c.len()) && c.chars().all(|ch| ch.is_ascii_hexdigit());
            if !ok {
                return Err(format!("--commit needs a commit id (hex), not {c:?}"));
            }
            Some(c.to_ascii_lowercase())
        }
    };
    let diff = a.flags.contains_key("--diff");
    let preview = a.flags.contains_key("--preview");
    if commit.is_some() && (diff || preview) {
        return Err("--commit shows the file as that commit changed it; leave out --diff and --preview".into());
    }
    if diff && preview {
        return Err("--diff and --preview: pick one".into());
    }
    Ok(Request::FileOpen {
        path: path.to_string(),
        rel: String::new(),
        window,
        focus: a.flags.contains_key("--focus"),
        line,
        diff,
        preview,
        commit,
    })
}

/// The folder a relative `file open` path is resolved against: the
/// caller's own folder when it names a file of its own Workspace, else (with
/// `--workspace`) none, so it resolves against the target Workspace's folder
/// (the caller's folder is never inside another Workspace).
pub fn file_base<'a>(target_ws: &str, caller_ws: &str, cwd: Option<&'a str>) -> Option<&'a Path> {
    if target_ws == caller_ws {
        cwd.map(Path::new)
    } else {
        None
    }
}

/// Where `path` (as given, absolute or relative to `cwd`) is inside the
/// Workspace folder `root`: the absolute path and the Workspace-relative one,
/// both with `/`. The file must exist, except for `commit` (a file a commit
/// deleted is gone from the folder). `Err((code, message))` otherwise.
pub fn resolve_workspace_file(
    root: &Path,
    cwd: Option<&Path>,
    path: &str,
    must_exist: bool,
) -> Result<(String, String), (&'static str, String)> {
    let stored_root = root;
    let root = root
        .canonicalize()
        .map_err(|_| ("not_found", "the Workspace's folder is missing".to_string()))?;
    let given = Path::new(path);
    let joined = if given.is_absolute() {
        given.to_path_buf()
    } else {
        cwd.map(Path::to_path_buf).unwrap_or_else(|| root.clone()).join(given)
    };
    // Lexically: `..` and `.` resolved without touching the disk, so a path
    // that does not exist (a deleted file, for --commit) still resolves.
    let mut clean = std::path::PathBuf::new();
    for c in joined.components() {
        match c {
            std::path::Component::ParentDir => {
                clean.pop();
            }
            std::path::Component::CurDir => {}
            other => clean.push(other.as_os_str()),
        }
    }
    // Resolved for real (symlinks) as far as it exists, the rest as given:
    // inside-or-outside is decided before existence, so a refusal never says
    // whether a file outside the Workspace exists.
    let mut existing = clean.as_path();
    let mut tail = Vec::new();
    let base = loop {
        if let Ok(p) = existing.canonicalize() {
            break p;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                existing = parent;
            }
            _ => break existing.to_path_buf(),
        }
    };
    let real = tail.iter().rev().fold(base, |p, n| p.join(n));
    let rel = real
        .strip_prefix(&root)
        .map_err(|_| ("outside_workspace", format!("{path} is not inside the Workspace's folder")))?;
    if rel.as_os_str().is_empty() {
        return Err(("not_a_file", format!("{path} is the Workspace's folder, not a file")));
    }
    if must_exist && !real.exists() {
        return Err(("not_found", format!("no such file: {path}")));
    }
    if must_exist && !real.is_file() {
        return Err(("not_a_file", format!("{path} is not a file")));
    }
    let slash = |p: &Path| p.to_string_lossy().replace('\\', "/");
    // The absolute path rebuilt on the Workspace's folder as stored, not the
    // canonical one: no Windows `\\?\` prefix, and byte for byte what the
    // rest of the app (Explorer, File panes) uses for the same file, even
    // where the stored folder is a symlink or differs in case.
    let absolute = stored_root.join(rel);
    Ok((absolute.to_string_lossy().into_owned(), slash(rel)))
}

pub fn parse_progress(rest: &[String]) -> Result<Request, String> {
    let usage = "abundio progress <text> | abundio progress --clear";
    let a = split_args(rest, &[], &["--clear"])?;
    let clear = a.flags.contains_key("--clear");
    match (clear, a.positional.as_slice()) {
        (true, []) => Ok(Request::Progress { text: None }),
        (false, [t]) => Ok(Request::Progress {
            text: Some(one_line("progress line", t, PROGRESS_MAX)?),
        }),
        _ => Err(format!("usage: {usage}")),
    }
}

/// Git's practical branch-name rules, as `isValidBranch` in
/// `lib/worktreePath.ts` (both tested against one table).
pub fn valid_branch(b: &str) -> bool {
    if b.is_empty() || b == "@" || b.chars().any(char::is_whitespace) {
        return false;
    }
    if b.chars().any(|c| c.is_control() || "~^:?*[\\".contains(c)) {
        return false;
    }
    if b.contains("..") || b.contains("@{") || b.contains("//") {
        return false;
    }
    if b.starts_with('/') || b.starts_with('-') || b.ends_with('/') || b.ends_with('.') || b.ends_with(".lock") {
        return false;
    }
    !b.split('/').any(|c| c.starts_with('.') || c.ends_with(".lock"))
}

pub fn parse_worktree_new(rest: &[String]) -> Result<Request, String> {
    let usage = "abundio worktree new <branch> [--agent <kind> [--prompt <text>] [--handle <h>] [--agent-arg <arg>]...] [--focus]";
    let a = split_args(rest, &["--agent", "--prompt", "--handle", REPEATABLE], &["--focus"])?;
    expect_positionals(&a, 1, 1, usage)?;
    let branch = a.positional[0].trim();
    if !valid_branch(branch) {
        return Err(format!("{branch:?} is not a valid git branch name"));
    }
    let kind = a.flags.get("--agent").copied().flatten();
    let prompt = a.flags.get("--prompt").copied().flatten();
    let handle = a.flags.get("--handle").copied().flatten();
    if kind.is_none() && (prompt.is_some() || handle.is_some() || !a.repeated.is_empty() || !a.passthrough.is_empty()) {
        return Err("--prompt, --handle and agent arguments need --agent <kind>".into());
    }
    let agent = match kind {
        None => None,
        Some(k) if k.trim().is_empty() => return Err("--agent is empty".into()),
        Some(k) => {
            let args: Vec<String> = a.repeated.iter().chain(&a.passthrough).map(|s| s.to_string()).collect();
            if args.iter().any(|s| s.chars().any(char::is_control)) {
                return Err("agent arguments must not contain control characters".into());
            }
            Some(AgentSpec {
                kind: k.trim().to_string(),
                prompt: prompt.map(str::to_string),
                handle: match handle {
                    Some(h) => Some(normalize_handle(h).ok_or_else(|| invalid_handle(h))?),
                    None => None,
                },
                args,
            })
        }
    };
    Ok(Request::WorktreeNew {
        branch: branch.to_string(),
        agent,
        focus: a.flags.contains_key("--focus"),
    })
}

pub fn parse_notes(command: &str, rest: &[String]) -> Result<Request, String> {
    match command {
        "read" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 0, 0, "abundio notes read")?;
            Ok(Request::NotesRead)
        }
        "append" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 1, 1, "abundio notes append <text>")?;
            let text = multi_line("text", a.positional[0])?;
            if text.len() > NOTES_APPEND_MAX {
                return Err(format!("at most {NOTES_APPEND_MAX} bytes per append"));
            }
            Ok(Request::NotesAppend { text })
        }
        "write" => {
            let a = split_args(rest, &[], &[])?;
            expect_positionals(&a, 1, 1, "abundio notes write <text>")?;
            let text = multi_line("text", a.positional[0])?;
            if text.len() > NOTES_WRITE_MAX {
                return Err(format!("at most {NOTES_WRITE_MAX} bytes per note"));
            }
            Ok(Request::NotesWrite { text })
        }
        "edit" => {
            const USAGE: &str = "usage: abundio notes edit --old <text> --new <text>";
            let a = split_args(rest, &["--old", "--new"], &[])?;
            expect_positionals(&a, 0, 0, "abundio notes edit --old <text> --new <text>")?;
            let (Some(Some(old)), Some(Some(new))) = (a.flags.get("--old"), a.flags.get("--new")) else {
                return Err(USAGE.into());
            };
            // Not trimmed: the old text is matched exactly as given.
            let old = old.replace("\r\n", "\n").replace('\r', "\n");
            if old.trim().is_empty() {
                return Err("--old is empty; quote the text to change".into());
            }
            let new = if new.trim().is_empty() { String::new() } else { multi_line("--new text", new)? };
            if old.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t')) {
                return Err("--old must not contain control characters".into());
            }
            if old.len() > NOTES_APPEND_MAX || new.len() > NOTES_APPEND_MAX {
                return Err(format!("at most {NOTES_APPEND_MAX} bytes for --old and for --new"));
            }
            Ok(Request::NotesEdit { old, new })
        }
        other => Err(format!(
            "unknown command `notes {other}`; run `abundio help notes`"
        )),
    }
}

pub fn invalid_handle(h: &str) -> String {
    format!(
        "{h:?} is not a valid Agent handle: up to 32 characters, starting with a letter, then letters, digits, spaces, '-' or '_', and not p followed by digits (that is a Pane number)"
    )
}

pub fn help(group: Option<&str>) -> String {
    const PANE: &str = "\
Panes (only those of your own Workspace):
  abundio pane list                       every pane, with its number, Agent and status
  abundio pane current                    the pane you are running in
  abundio pane read <pane> [--lines N] [--visible]
                                          the pane's text as drawn
  abundio pane split [--direction right|down] [--focus]
                                          a new shell pane beside yours
  abundio pane run <pane> <command>       run a one-line command in an idle shell
  abundio pane close <pane>               close a pane (never your own)
  abundio pane watch <pane> --match <regex> [-i] [--timeout <ms>]
                                          wait for a line of new output matching a
                                          regex (Rust syntax: no lookaround or
                                          backreferences); prints that line
";
    const AGENT: &str = "\
Agents:
  abundio agent list                      every Agent in your Workspace
  abundio agent start --kind <agent> [--handle <h>] [--prompt <text>]
                      [--direction right|down | --tab [--tab-name <name>]]
                      [--focus] [--agent-arg <arg>]... [-- <agent args>]
                                          start an Agent in a new pane, or with --tab
                                          in a new Tab of its own; pass the Agent its
                                          own arguments one --agent-arg each (works in
                                          every shell) or all after --
  abundio agent prompt <agent> <text> [--wait] [--timeout <ms>]
                                          send a prompt; --wait returns when it settles
  abundio agent wait <agent> [--until settled|ready|waiting|error] [--timeout <ms>]
  abundio agent send-keys <agent|pane> <key>...
                                          enter, esc, tab, ctrl+c, up, …
  abundio agent rename <agent> [<handle>] set or clear an Agent handle
";
    const WORKSPACE: &str = "\
Workspaces:
  abundio workspace list                  every Workspace of your Profile: name, folder,
                                          branch, whether it is open, and its Agents;
                                          \"appConnected\" says whether an Abundio app
                                          shows the Profile now
  abundio workspace close <name> [--force]
                                          close another Workspace in every Abundio
                                          app: its terminals stop, its row and files
                                          stay. Refused while an Agent is working
                                          or waiting, or a command runs, unless --force;
                                          always refused over unsaved edits
  abundio workspace add <folder> [--name <name>]
                                          add a Workspace for a folder (relative to
                                          your folder), as New Workspace does, opened
                                          in the background; named after the folder
                                          unless --name is given
  abundio workspace remove <name> [--force]
                                          take another Workspace off the list, as the
                                          sidebar's Remove does: its terminals stop, no
                                          file or folder is deleted; a main folder takes
                                          its worktree Workspaces with it. Refused like
                                          close; only remove Workspaces you added or
                                          the user asked you to remove
  abundio worktree new <branch> [--agent <kind> [--prompt <text>] [--handle <h>]
                      [--agent-arg <arg>]...] [--focus]
                                          a git worktree of your repository as a new
                                          Workspace, opened in the background, with an
                                          Agent of yours in it (Agents only)
  abundio worktree remove <name> [--force]
                                          delete another Workspace's git worktree: its
                                          folder and the Workspace go, the branch stays.
                                          Refused over uncommitted changes, commits no
                                          branch holds and live work, unless --force;
                                          always refused over unsaved edits. Waits for
                                          the end, at most 30 minutes; Ctrl+C ends the
                                          wait, not the deletion. Only remove worktrees
                                          you made or the user named, and use --force
                                          only when the user asks
";
    const YOU: &str = "\
You and the user (Agents only, about your own pane):
  abundio notify <message>                ask the user to come and look at your pane;
                                          kept for them when no app is connected
  abundio progress <text> | --clear       a short line saying what you are doing
";
    const TASK: &str = "\
Repeating tasks (a task Abundio starts again and again; <task> is its id, or its
name in the Workspace):
  abundio task list [--all]               those of your Workspace, or of the whole
                                          Profile
  abundio task show <task> [--runs <n>]   one task, and how its last runs went (10
                                          unless you say; at most 50 are kept)
  abundio task create <text> <schedule> [--name <name>]
                      [--kind <agent> | --agent <handle|pane>] [<limits>]
                                          it is active at once. Each run gets a new Tab
                                          with an Agent of your kind, or of --kind;
                                          --agent uses one that is there already, whose
                                          conversation each run replaces
  abundio task update <task> [--prompt <text>] [--name <name>] [<schedule>]
                      [--kind <agent> | --agent <handle|pane> | --new-tab] [<limits>]
                      [--no-hours] [--no-max-runs] [--no-end] [--no-time-limit]
                                          change only what you give; it counts from the
                                          next run. --kind also makes each run a new Tab
  abundio task pause|resume|run|stop|delete <task>
                                          run starts one now; stop ends the run going on
  <schedule> is one of:
    --every <n>m|h|d                      counted from start to start; the first is now
    --at HH:MM [--days <days>]            daily (the default), weekdays, weekends, or a
                                          list such as mon,wed
    --back-to-back [--pause <n>m|h|d]     the next starts when the last one ended
  the first and the last may have working hours, outside which no run starts by itself:
    --hours \"[days] HH:MM-HH:MM\"         such as \"weekdays 09:00-18:00\"; days as for
                                          --days, every day without them; 22:00-06:00
                                          goes on past midnight
  <limits> are any of:
    --max-runs <n>  --time-limit <n>m|h|d (per run)
    --ends YYYY-MM-DD | \"YYYY-MM-DD HH:MM\" (a date alone: the end of that day)
  --time-zone <name>, such as Europe/Amsterdam, is for --at, --hours and --ends; without
  it they follow the clock of the user's computer. In an update, --at, --days and
  --time-zone each keep the rest of the set times; --every and --back-to-back keep the
  working hours, and --at drops them.
  Only create opens a closed Workspace. During a run its Agent, and the helpers it
  started, can list and show tasks, and update or pause only the task of that run
  (in_run).

The end of a run (only from the pane of a run Abundio started, about that run):
  abundio task done <summary>             this Run is done; its Tab closes after your Turn
  abundio task done --last <summary>      done, and nothing is left for a later Run: the
                                          Repeating task ends
  abundio task wait <seconds> <reason>    there was nothing to do: the next Run starts after
                                          that time (1 to 2419200 seconds), or after the
                                          task's own pause if longer; back-to-back tasks only
  abundio task failed <reason>            this Run could not be done
";
    const NOTES: &str = "\
Notes (the Workspace's shared notes):
  abundio notes read                      the notes as text
  abundio notes append <text>             add paragraphs, \"- \" bullets or \"- [ ] \" items
                                          at the end, signed with your name
  abundio notes edit --old <text> --new <text>
                                          change the one place <text> appears, as
                                          `notes read` prints it; empty --new deletes
                                          it. Write **bold**, *italic*, ~~strike~~,
                                          \"- \" bullets and \"- [ ] \" items as read
                                          shows them; two spaces of indent nest.
  abundio notes write <text>              replace the whole note, in the same form
";
    const FILE: &str = "\
Files (show the user a file of a Workspace):
  abundio file open <path> [--tab | --window] [--focus] [--line <n>]
                    [--diff | --preview | --commit <sha>]
                                          <path> is absolute, or relative to your folder
                                          (with --workspace: to that Workspace's folder);
                                          it must be inside the Workspace. --tab (the default) opens it in a
                                          new Tab of that Workspace; from the Orchestrator,
                                          in the Orchestrator's own tabs. --window opens a
                                          window of its own. --diff shows its uncommitted
                                          changes, --preview opens markdown rendered (it
                                          does by default, unless the user set it to open as
                                          text), --line shows the source at that line,
                                          --commit the file as that commit changed it.
                                          Nothing moves the user's focus unless --focus:
                                          use it only when they asked to see the file.
                                          The one command that needs a connected app:
                                          with none it fails with no_app.
";
    const TAB: &str = "\
Tabs:
  abundio tab new [--name <name>] [--focus]
                                          a shell in a new Tab
  abundio tab rename <name> [--tab <pane|agent>]
                                          rename your own Tab, or the Tab holding that
                                          pane
";
    const HEAD: &str = "\
abundio: control the panes and Agents of your Profile's Workspaces.

<pane> is a Pane number (p1, p2, …). <agent> is an Agent handle or a Pane number.
A handle is matched ignoring case, a space and a dash alike; quote one with spaces
(\"Agent Two\" and agent-two are the same Agent).
Every command prints one JSON object. --timeout is in milliseconds; 0 means no limit;
the default for waits is 30 minutes. A new pane leaves the user's keyboard focus
where it is; pass --focus to move it there, but only when the user asks for that.
A split in a crowded Tab still happens, and its reply carries a \"hint\": next time,
open the Agent with --tab.
Every command acts on your own Workspace; add --workspace <name> to act on another
of your Profile (see `abundio workspace list`). A closed one is opened for the call
(of the task commands only for create), which starts its Agents: do that only when
the user asks. A new pane there always
gets a Tab of its own.

";
    match group {
        Some("pane") => PANE.to_string(),
        Some("agent") => AGENT.to_string(),
        Some("tab") => TAB.to_string(),
        Some("workspace" | "worktree") => WORKSPACE.to_string(),
        Some("notify" | "progress") => YOU.to_string(),
        Some("task") => TASK.to_string(),
        Some("notes") => NOTES.to_string(),
        Some("file") => FILE.to_string(),
        _ => format!("{HEAD}{PANE}\n{AGENT}\n{TAB}\n{WORKSPACE}\n{YOU}\n{TASK}\n{NOTES}\n{FILE}"),
    }
}

/// The CLI puts its working folder first, marked so no real argument can
/// look like it: `\u{1}cwd:<folder>`. Older scripts do not; then there is
/// none, and relative paths resolve against the Workspace's folder.
pub const CWD_MARK: &str = "\u{1}cwd:";

pub fn split_cwd(argv: Vec<String>) -> (Option<String>, Vec<String>) {
    match argv.first().and_then(|a| a.strip_prefix(CWD_MARK)) {
        Some(cwd) => {
            let cwd = (!cwd.is_empty()).then(|| cwd.to_string());
            (cwd, argv[1..].to_vec())
        }
        None => (None, argv),
    }
}

/// The NUL-separated argv the CLI sends (`printf '%s\0' "$@"`).
pub fn split_nul_args(body: &[u8]) -> Result<Vec<String>, String> {
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let trimmed = body.strip_suffix(&[0]).unwrap_or(body);
    trimmed
        .split(|b| *b == 0)
        .map(|part| {
            String::from_utf8(part.to_vec()).map_err(|_| "arguments are not UTF-8".to_string())
        })
        .collect()
}

// ── The setting ──

/// App-global `settings` key for "Let agents control panes". Absent means on.
pub const SETTING_KEY: &str = "agent_control_enabled";

pub fn enabled(store: &crate::workspace_store::WorkspaceStore) -> bool {
    !matches!(store.get_setting(SETTING_KEY), Ok(Some(v)) if v == "0")
}

// ── Answers ──

/// An HTTP answer for the CLI: status 200 prints the body to stdout and exits
/// 0; 400 is a usage error (exit 2); anything else prints to stderr and exits
/// 1.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub body: String,
}

pub fn error_answer(status: u16, code: &str, message: &str) -> Answer {
    Answer {
        status,
        body: json!({ "error": { "code": code, "message": message } }).to_string(),
    }
}

/// Turn a Window's reply into an answer. A reply is either `{ "result": … }`
/// or `{ "error": { "code", "message" } }`.
pub fn answer_from_reply(reply: Value) -> Answer {
    if let Some(err) = reply.get("error") {
        return Answer {
            status: 409,
            body: json!({ "error": err }).to_string(),
        };
    }
    Answer {
        status: 200,
        body: reply.get("result").cloned().unwrap_or(Value::Null).to_string(),
    }
}

/// Whether this request changes something, so a retry after a dropped
/// connection could do it twice. Prompts are the exception the CLI handles:
/// a retried `prompt --wait` becomes a plain wait.
pub fn is_mutating(request: &Request) -> bool {
    !matches!(
        request,
        Request::PaneList
            | Request::WorkspaceList
            | Request::PaneCurrent
            | Request::PaneRead { .. }
            | Request::AgentList
            | Request::AgentWait { .. }
            | Request::NotesRead
            | Request::PaneWatch { .. }
            | Request::TaskList { .. }
            | Request::TaskShow { .. }
            // Saying it twice says the same.
            | Request::TaskReport { .. }
    )
}

pub fn op_name(request: &Request) -> String {
    serde_json::to_value(request)
        .ok()
        .and_then(|v| v.get("op").and_then(|o| o.as_str()).map(str::to_string))
        .unwrap_or_default()
}

// ── Reach across the Profile (ADR-0055) ──

/// Take `--workspace <name>` out of `argv` (anywhere before `--`), leaving
/// the command line every parser already knows.
pub fn split_workspace(argv: &[String]) -> Result<(Option<String>, Vec<String>), String> {
    let mut rest = Vec::with_capacity(argv.len());
    let mut workspace = None;
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        if a == "--" {
            rest.extend(argv[i..].iter().cloned());
            break;
        }
        // A value that can be any text is copied as is, so `--agent-arg
        // --workspace` stays the Agent's own argument.
        if matches!(a.as_str(), REPEATABLE | "--prompt" | "--match" | "--old" | "--new") {
            rest.extend(argv[i..(i + 2).min(argv.len())].iter().cloned());
            i += 2;
            continue;
        }
        if a == "--workspace" {
            let name = argv
                .get(i + 1)
                .filter(|n| !n.trim().is_empty())
                .ok_or("--workspace needs a Workspace name; run `abundio workspace list`")?;
            if workspace.is_some() {
                return Err("--workspace given twice".into());
            }
            workspace = Some(name.trim().to_string());
            i += 2;
            continue;
        }
        rest.push(a.clone());
        i += 1;
    }
    Ok((workspace, rest))
}

/// One Workspace of a Profile, as resolution needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceRow {
    pub id: String,
    pub name: String,
    pub folder: String,
}

/// The Workspace `name` names among `rows` (one Profile's), matched exactly
/// but ignoring case. `Err((code, message))` when none or several do.
pub fn pick_workspace<'a>(
    rows: &'a [WorkspaceRow],
    name: &str,
) -> Result<&'a WorkspaceRow, (&'static str, String)> {
    let wanted = name.to_lowercase();
    let hits: Vec<&WorkspaceRow> = rows.iter().filter(|r| r.name.to_lowercase() == wanted).collect();
    match hits.as_slice() {
        [one] => Ok(one),
        [] => {
            let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
            Err((
                "not_found",
                format!(
                    "no Workspace called {name:?} in this Profile; it has: {}",
                    names.join(", ")
                ),
            ))
        }
        many => {
            let folders: Vec<&str> = many.iter().map(|r| r.folder.as_str()).collect();
            Err((
                "ambiguous_workspace",
                format!(
                    "{} Workspaces are called {name:?} (in {}); ask the user to rename one",
                    many.len(),
                    folders.join(", ")
                ),
            ))
        }
    }
}

/// `--workspace` on a command that names its Workspace as its argument
/// (`workspace close <name>`) is a usage error, not a second target.
pub fn refuse_workspace_flag(request: &Request, workspace: Option<&str>) -> Option<Answer> {
    match (request, workspace) {
        (Request::WorkspaceClose { .. }, Some(_)) => Some(error_answer(
            400,
            "usage",
            "name the Workspace to close as the argument: abundio workspace close <name>",
        )),
        (Request::WorkspaceRemove { .. }, Some(_)) => Some(error_answer(
            400,
            "usage",
            "name the Workspace to remove as the argument: abundio workspace remove <name>",
        )),
        (Request::WorktreeRemove { .. }, Some(_)) => Some(error_answer(
            400,
            "usage",
            "name the worktree's Workspace as the argument: abundio worktree remove <name>",
        )),
        (Request::TaskReport { .. }, Some(_)) => {
            Some(error_answer(400, "usage", "a Run is reported from its own pane, without --workspace"))
        }
        (Request::TaskList { all: true }, Some(_)) => Some(error_answer(
            400,
            "usage",
            "--all lists the tasks of every Workspace of your Profile; leave out --all or --workspace",
        )),
        (Request::WorkspaceAdd { .. }, Some(_)) => Some(error_answer(
            400,
            "usage",
            "a new Workspace always joins your own Profile: abundio workspace add <folder>",
        )),
        _ => None,
    }
}

/// The folder `workspace add` names, absolute: as given, or relative to
/// `cwd` (the caller's folder). An outside caller has none, so it must name
/// an absolute folder of this Host (ADR-0079). Not yet checked to exist.
pub fn add_folder_path(given: &str, cwd: Option<&str>, outside: bool) -> Result<PathBuf, Answer> {
    use crate::workspace_folders::clean;
    let given = Path::new(given);
    if given.is_absolute() {
        return Ok(clean(given));
    }
    match cwd {
        Some(cwd) if !outside => Ok(clean(&Path::new(cwd).join(given))),
        _ => Err(error_answer(
            400,
            "usage",
            "name the folder by its absolute path on this computer",
        )),
    }
}

/// What refuses adding a Workspace for `folder` named `name` (ADR-0079):
/// a missing folder, one its Profile already has, an Orchestrator folder,
/// or a name another Workspace of the Profile already has (`rows`).
pub fn add_refusal(
    folder: &Path,
    name: &str,
    check: &crate::workspace_folders::FolderCheck,
    rows: &[WorkspaceRow],
) -> Option<Answer> {
    if !folder.is_dir() {
        return Some(error_answer(
            409,
            "folder_missing",
            &format!("there is no folder {}; create it first", folder.display()),
        ));
    }
    if check.orchestrator {
        return Some(error_answer(
            409,
            "orchestrator_folder",
            "that is the Orchestrator's folder; choose another",
        ));
    }
    if let Some(t) = &check.taken_by {
        return Some(error_answer(
            409,
            "folder_taken",
            &format!(
                "the Workspace {:?} already uses this folder; work there with --workspace {:?}",
                t.name, t.name
            ),
        ));
    }
    let wanted = name.to_lowercase();
    if let Some(r) = rows.iter().find(|r| r.name.to_lowercase() == wanted) {
        return Some(error_answer(
            409,
            "name_taken",
            &format!(
                "a Workspace is already called {:?} (in {}); pick another name with --name",
                r.name, r.folder
            ),
        ));
    }
    None
}

/// The name a new Workspace gets when none is given: its folder's.
pub fn folder_name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| folder.display().to_string())
}

/// The folder a new Workspace for `folder` gets: as New Workspace does
/// (ADR-0017), the top of the worktree holding it when its repository has
/// two or more existing worktrees, else `folder` itself.
pub fn focal_folder(folder: &Path, worktrees: &[crate::git_libgit2::WorktreeEntry]) -> PathBuf {
    use crate::workspace_folders::is_within;
    let real: Vec<_> = worktrees.iter().filter(|e| e.exists).collect();
    if real.len() < 2 {
        return folder.to_path_buf();
    }
    real.iter()
        .filter(|e| is_within(folder, Path::new(&e.path)))
        .max_by_key(|e| e.path.len())
        .map(|e| PathBuf::from(&e.path))
        .unwrap_or_else(|| folder.to_path_buf())
}

/// What `workspace remove <target>` removes: the target first, then, when
/// it is its repository's main folder, the Workspaces of its linked
/// worktrees (`worktrees`, from git), as the sidebar's Remove does.
pub fn remove_set(
    target: &WorkspaceRow,
    rows: &[WorkspaceRow],
    worktrees: &[crate::git_libgit2::WorktreeEntry],
) -> Vec<WorkspaceRow> {
    use crate::workspace_folders::folder_key;
    let mut out = vec![target.clone()];
    let key = |p: &str| folder_key(Path::new(p));
    let is_main = worktrees
        .iter()
        .any(|e| e.is_primary && key(&e.path) == key(&target.folder));
    if !is_main {
        return out;
    }
    for e in worktrees.iter().filter(|e| !e.is_primary) {
        let k = key(&e.path);
        for r in rows {
            if r.id != target.id && key(&r.folder) == k && !out.iter().any(|o| o.id == r.id) {
                out.push(r.clone());
            }
        }
    }
    out
}

/// Where `workspace remove` goes, and the refusal of a set that holds the
/// caller's own Workspace (when it sits in one of the main folder's
/// worktrees, say). Like [`close_scope_for`], never opened for the call.
pub fn remove_scope_for(
    caller: &Caller,
    set: &[WorkspaceRow],
) -> Result<Scope, Answer> {
    let target = &set[0];
    if !caller.is_outside() {
        if let Some(own) = set.iter().find(|r| r.id == caller.workspace_id) {
            let why = if own.id == target.id {
                "you cannot remove your own Workspace; that would stop you too".to_string()
            } else {
                format!(
                    "removing {:?} also removes its worktree Workspace {:?}, which is your own; that would stop you too",
                    target.name, own.name
                )
            };
            return Err(error_answer(409, "own_workspace", &why));
        }
    }
    Ok(Scope {
        workspace_id: target.id.clone(),
        open: false,
        window_label: caller.window_label.clone(),
        client_id: None,
    })
}

/// The pure half of [`close_scope`].
pub fn close_scope_for(
    caller: &Caller,
    target: &WorkspaceRow,
) -> Result<Scope, Answer> {
    // An outside caller's "own" Workspace is a stand-in (ADR-0079).
    if target.id == caller.workspace_id && !caller.is_outside() {
        return Err(error_answer(
            409,
            "own_workspace",
            "you cannot close your own Workspace; that would stop you too",
        ));
    }
    Ok(Scope {
        workspace_id: target.id.clone(),
        open: false,
        window_label: caller.window_label.clone(),
        client_id: None,
    })
}

/// The Workspace `name` names among those of the caller's own Profile. A
/// Workspace of another Profile is never a candidate (ADR-0055).
pub fn workspace_in_profile(
    store: &crate::workspace_store::WorkspaceStore,
    caller: &Caller,
    name: &str,
) -> Result<WorkspaceRow, Answer> {
    let profile = store
        .profile_of(&caller.workspace_id)
        .map_err(|e| error_answer(500, "internal", &e.to_string()))?
        .ok_or_else(|| error_answer(409, "not_found", "your Workspace no longer exists"))?;
    let rows: Vec<WorkspaceRow> = store
        .list_work(&profile)
        .map_err(|e| error_answer(500, "internal", &e.to_string()))?
        .into_iter()
        .map(|w| WorkspaceRow {
            id: w.workspace.id,
            name: w.workspace.name,
            folder: w.workspace.root_folder,
        })
        .collect();
    pick_workspace(&rows, name).cloned().map_err(|(code, msg)| error_answer(409, code, &msg))
}

/// Terminal panes of a layout in tree order, with their Agent and handle.
pub fn terminal_panes(tree: &Value, out: &mut Vec<(String, Option<String>, Option<String>)>) {
    match tree.get("type").and_then(|t| t.as_str()) {
        Some("terminal") => {
            if let Some(id) = tree.get("id").and_then(|v| v.as_str()) {
                let s = |k: &str| tree.get(k).and_then(|v| v.as_str()).map(str::to_string);
                out.push((id.to_string(), s("agentId"), s("agentHandle")));
            }
        }
        Some("split") => {
            for side in ["first", "second"] {
                if let Some(child) = tree.get(side) {
                    terminal_panes(child, out);
                }
            }
        }
        _ => {}
    }
}

/// `workspace list`: every Workspace of the caller's Profile, from the
/// database, with `open` from the live PTYs. Running status is the Windows'
/// to tell (`agent list --workspace <name>`).
pub fn workspace_listing(
    store: &crate::workspace_store::WorkspaceStore,
    caller: &Caller,
    is_open: &dyn Fn(&str) -> bool,
) -> Result<Value, crate::error::AbundioError> {
    workspace_listing_within(store, caller, is_open, &|_| true)
}

/// [`workspace_listing`], only the Workspaces `within` lets the caller
/// reach (a container pane's, ADR-0072).
pub fn workspace_listing_within(
    store: &crate::workspace_store::WorkspaceStore,
    caller: &Caller,
    is_open: &dyn Fn(&str) -> bool,
    within: &dyn Fn(&str) -> bool,
) -> Result<Value, crate::error::AbundioError> {
    let Some(profile) = store.profile_of(&caller.workspace_id)? else {
        return Ok(json!({ "workspaces": [] }));
    };
    let mut out = Vec::new();
    for w in store.list_work(&profile)? {
        if !within(&w.workspace.id) {
            continue;
        }
        let mut panes = Vec::new();
        for tab in &w.tabs {
            if let Ok(tree) = serde_json::from_str::<Value>(&tab.layout_json) {
                terminal_panes(&tree, &mut panes);
            }
        }
        let ids: Vec<String> = panes.iter().map(|(id, _, _)| id.clone()).collect();
        let numbers: HashMap<String, u32> =
            store.pane_numbers(&w.workspace.id, &ids)?.into_iter().collect();
        let agents: Vec<Value> = panes
            .iter()
            .filter(|(_, agent, _)| agent.is_some())
            .map(|(id, agent, handle)| {
                json!({
                    "pane": numbers.get(id).map(|n| format!("p{n}")),
                    "handle": handle,
                    "agent": agent,
                })
            })
            .collect();
        out.push(json!({
            "name": w.workspace.name,
            "folder": w.workspace.root_folder,
            "branch": w.workspace.last_branch,
            "open": is_open(&w.workspace.id),
            "self": w.workspace.id == caller.workspace_id,
            "agents": agents,
        }));
    }
    Ok(json!({ "workspaces": out }))
}

/// The Workspace a call acts on, and the Window that carries it out
/// (ADR-0055). Its own Workspace unless the caller named another with
/// `--workspace`. `open`: the Workspace is not Opened anywhere, so the Window
/// (the caller's) opens it in the background first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub workspace_id: String,
    pub open: bool,
    #[serde(skip)]
    pub window_label: String,
    /// The id the CLI gave this call (`X-Abundio-Request-Id`), so an
    /// interrupted CLI can cancel it.
    #[serde(skip)]
    pub client_id: Option<String>,
}

impl Scope {
    /// The caller's own Workspace, in its own Window.
    pub fn home(caller: &Caller) -> Self {
        Scope {
            workspace_id: caller.workspace_id.clone(),
            open: false,
            window_label: caller.window_label.clone(),
            client_id: None,
        }
    }
}

/// The request event a Window hears.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ControlEvent<'a> {
    pub id: &'a str,
    pub caller: &'a Caller,
    pub target: &'a Scope,
    pub request: &'a Value,
}

/// How often a waiting request checks that its Window still exists.
pub const WINDOW_CHECK_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq)]
pub enum Reply {
    Answer(Value),
    TimedOut,
    WindowGone,
}

/// Wait up to `limit` (`None`: no limit) for a Window's reply, asking
/// `window_alive` every `check_every`. A destroyed Window never answers and
/// nothing else would end the wait, so without this a `--timeout 0` wait
/// whose Window closes would block its thread, and its CLI, for ever.
pub fn wait_for_reply(
    rx: &Receiver<Value>,
    limit: Option<Duration>,
    check_every: Duration,
    window_alive: impl Fn() -> bool,
) -> Reply {
    let deadline = limit.map(|d| std::time::Instant::now() + d);
    loop {
        let slice = match deadline {
            Some(at) => match at.checked_duration_since(std::time::Instant::now()) {
                Some(left) if !left.is_zero() => left.min(check_every),
                _ => return Reply::TimedOut,
            },
            None => check_every,
        };
        match rx.recv_timeout(slice) {
            Ok(v) => return Reply::Answer(v),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return Reply::WindowGone,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if !window_alive() {
                    return Reply::WindowGone;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    fn req(s: &[&str]) -> Request {
        match parse_args(&argv(s)) {
            Ok(Parsed::Request(r)) => r,
            other => panic!("expected a request for {s:?}, got {other:?}"),
        }
    }

    fn usage_err(s: &[&str]) -> String {
        match parse_args(&argv(s)) {
            Err(e) => e,
            other => panic!("expected a usage error for {s:?}, got {other:?}"),
        }
    }

    fn caller(pty: &str) -> Caller {
        Caller {
            pty_id: pty.into(),
            pane_id: format!("pane-{pty}"),
            workspace_id: "ws".into(),
            window_label: "main".into(),
            label: None,
            plain_shell: false,
        }
    }

    // ── file open (ADR-0058) ──

    #[test]
    fn parses_repeating_tasks() {
        let edit = |args: &[&str]| match req(args) {
            Request::TaskCreate { edit } | Request::TaskUpdate { edit, .. } => *edit,
            other => panic!("{other:?}"),
        };
        let schedule = |args: &[&str]| edit(&[&["task", "create", "x"], args].concat()).schedule.unwrap();
        let times = |time: Option<&str>, days: Option<&[u8]>| TaskSchedule::Times {
            time: time.map(str::to_string),
            days: days.map(<[u8]>::to_vec),
        };
        assert_eq!(schedule(&["--every", "90m"]), TaskSchedule::Every { minutes: 90 });
        assert_eq!(schedule(&["--every", "2d"]), TaskSchedule::Every { minutes: 2880 });
        assert_eq!(schedule(&["--back-to-back"]), TaskSchedule::BackToBack { pause_minutes: 0 });
        assert_eq!(schedule(&["--back-to-back", "--pause", "1h"]), TaskSchedule::BackToBack { pause_minutes: 60 });
        assert_eq!(schedule(&["--at", "9:05"]), times(Some("09:05"), None));
        for (days, read) in [
            ("daily", &[0, 1, 2, 3, 4, 5, 6][..]),
            ("weekdays", &[1, 2, 3, 4, 5]),
            ("weekends", &[0, 6]),
            ("wed, Mon,wednesday", &[1, 3]),
        ] {
            assert_eq!(schedule(&["--at", "09:00", "--days", days]), times(Some("09:00"), Some(read)), "{days}");
        }

        let all = edit(&[
            "task", "create", "Check the build\nand fix it", "--every", "1h", "--name", "Build", "--kind", "codex",
            "--max-runs", "5", "--ends", "2027-01-31", "--time-limit", "2h", "--time-zone", "Europe/Amsterdam",
        ]);
        assert_eq!(all, TaskEdit {
            text: Some("Check the build\nand fix it".into()),
            name: Some("Build".into()),
            schedule: Some(TaskSchedule::Every { minutes: 60 }),
            hours: None,
            runner: Some(TaskRunner::Kind("codex".into())),
            max_runs: Some(Some(5)),
            ends: Some(Some("2027-01-31 23:59".into())),
            time_limit_minutes: Some(Some(120)),
            time_zone: Some("Europe/Amsterdam".into()),
        });
        let none = edit(&["task", "update", "Build", "--new-tab", "--no-max-runs", "--no-end", "--no-time-limit"]);
        assert_eq!((none.max_runs, none.ends, none.time_limit_minutes), (Some(None), Some(None), Some(None)));
        assert_eq!(none.runner, Some(TaskRunner::NewTab));
        let hours = |days: &[u8], from: &str, to: &str| {
            Some(Some(TaskHours { days: days.to_vec(), from: from.into(), to: to.into() }))
        };
        for (text, read) in [
            ("weekdays 09:00-18:00", hours(&[1, 2, 3, 4, 5], "09:00", "18:00")),
            (" mon, wed  9:00–18:30 ", hours(&[1, 3], "09:00", "18:30")),
            ("weekends 09:00 - 18:00", hours(&[0, 6], "09:00", "18:00")),
            ("22:00-06:00", hours(&[0, 1, 2, 3, 4, 5, 6], "22:00", "06:00")),
        ] {
            assert_eq!(edit(&["task", "create", "x", "--back-to-back", "--hours", text]).hours, read, "{text}");
            assert_eq!(edit(&["task", "update", "x", "--hours", text, "--time-zone", "UTC"]).hours, read, "{text}");
        }
        assert_eq!(edit(&["task", "update", "Build", "--no-hours"]).hours, Some(None));
        edit(&["task", "create", "x", "--every", "1h", "--hours", "09:00-18:00", "--time-zone", "UTC"]);
        assert_eq!(edit(&["task", "update", "Build", "--days", "mon"]).schedule, Some(times(None, Some(&[1]))));
        assert_eq!(edit(&["task", "update", "Build", "--time-zone", "UTC"]).time_zone.as_deref(), Some("UTC"));
        assert_eq!(edit(&["task", "update", "Build", "--ends", "2027-01-31T08:00"]).ends, Some(Some("2027-01-31 08:00".into())));
        assert_eq!(
            edit(&["task", "update", "Build", "--agent", "codex-1"]).runner,
            Some(TaskRunner::Agent(Target::Handle("codex-1".into())))
        );
        assert_eq!(req(&["task", "show", "Build"]), Request::TaskShow { task: "Build".into(), runs: 10 });
        assert_eq!(req(&["task", "list", "--all"]), Request::TaskList { all: true });
        assert_eq!(
            req(&["task", "run", "Build"]),
            Request::TaskAct { task: "Build".into(), action: crate::repeating_runs::Action::RunNow }
        );
        for read in [&["task", "list"][..], &["task", "show", "x"]] {
            assert!(!is_mutating(&req(read)));
        }
        for change in [&["task", "create", "x", "--every", "1h"][..], &["task", "update", "x", "--name", "y"], &["task", "pause", "x"]] {
            assert!(is_mutating(&req(change)), "never done twice after a dropped connection");
        }
        assert!(refuse_workspace_flag(&req(&["task", "list", "--all"]), Some("api")).is_some());
        assert!(refuse_workspace_flag(&req(&["task", "list"]), Some("api")).is_none());
        // Text that holds the option is not the option.
        let (ws, rest) = split_workspace(&argv(&["task", "update", "x", "--prompt", "--workspace"])).unwrap();
        assert_eq!((ws, rest.len()), (None, 5));
    }

    #[test]
    fn a_wrong_repeating_task_says_what_to_correct() {
        let every: &[&str] = &["--every", "1h"];
        for (args, says) in [
            (&["create", "x"][..], "--every <n>m|h|d"),
            (&["create", "--every", "1h"], "usage: abundio task create"),
            (&["create", " ", "--every", "1h"], "empty"),
            (&["create", "x", "--every", "1h", "--at", "09:00"], "only one"),
            (&["create", "x", "--every", "1h", "--back-to-back"], "only one"),
            (&["create", "x", "--at", "09:00", "--at", "17:00"], "make two tasks"),
            (&["create", "x", "--every", "1h", "--pause", "5m"], "add --back-to-back"),
            (&["create", "x", "--days", "mon"], "--days needs --at"),
            (&["create", "x", "--every", "1h", "--days", "mon"], "set times"),
            (&["create", "x", "--at", "09:00", "--days", "mon,someday"], "\"someday\""),
            (&["create", "x", "--at", "25:00"], "such as 09:00"),
            (&["create", "x", "--every", "0m"], "30m, 2h or 1d"),
            (&["create", "x", "--every", "15"], "30m, 2h or 1d"),
            (&["create", "x", "--every", "+1h"], "30m, 2h or 1d"),
            (&["create", "x", "--every", "4000000d"], "30m, 2h or 1d"),
            (&["create", "x", "--every", "1é"], "30m, 2h or 1d"),
            (&["create", "x", "--every", "1h", "--kind", "codex", "--agent", "p2"], "only one"),
            (&["create", "x", "--every", "1h", "--max-runs", "0"], "from 1"),
            (&["create", "x", "--every", "1h", "--ends", "31-01-2027"], "YYYY-MM-DD"),
            (&["create", "x", "--every", "1h", "--ends", "2027-02-30"], "YYYY-MM-DD"),
            (&["create", "x", "--every", "1h", "--time-zone", "UTC"], "none of them"),
            (&["create", "x", "--hours", "09:00-18:00"], "--every <n>m|h|d"),
            (&["create", "x", "--at", "09:00", "--hours", "09:00-18:00"], "for --every and --back-to-back"),
            (&["create", "x", "--every", "1h", "--no-hours"], "unknown option --no-hours"),
            (&["create", "x", "--every", "1h", "--hours", "09:00"], "weekdays 09:00-18:00"),
            (&["create", "x", "--every", "1h", "--hours", "weekdays"], "weekdays 09:00-18:00"),
            (&["create", "x", "--every", "1h", "--hours", "09:00-24:00"], "weekdays 09:00-18:00"),
            (&["create", "x", "--every", "1h", "--hours", "someday 09:00-18:00"], "--hours takes daily"),
            (&["update", "x", "--days", "mon", "--hours", "09:00-18:00"], "the days go in --hours"),
            (&["update", "x", "--hours", "09:00-18:00", "--no-hours"], "only one"),
            (&["create", "x", "--every", "1h", "--new-tab"], "unknown option --new-tab"),
            (&["create", "x", "--every", "1h", "--name", "a\nb"], "one line"),
            (&["update", "x"], "what to change"),
            (&["update", "x", "new text"], "--prompt"),
            (&["update", "x", "--max-runs", "3", "--no-max-runs"], "only one"),
            (&["update", "x", "--every", "1h", "--time-zone", "UTC"], "none of them"),
            (&["show", "x", "--runs", "51"], "1 to 50"),
            (&["pause"], "usage: abundio task pause <task>"),
            (&["delete", " "], "abundio task list"),
        ] {
            let e = usage_err(&[&["task"], args].concat());
            assert!(e.contains(says), "{args:?}: {e}");
        }
        assert!(matches!(req(&[&["task", "create", "x"], every].concat()), Request::TaskCreate { .. }));
    }

    #[test]
    fn file_open_parses_its_options() {
        match req(&["file", "open", "docs/a.md", "--window", "--focus", "--line", "12"]) {
            Request::FileOpen { path, window, focus, line, diff, preview, commit, .. } => {
                assert_eq!(path, "docs/a.md");
                assert!(window && focus && !diff && !preview);
                assert_eq!(line, Some(12));
                assert_eq!(commit, None);
            }
            other => panic!("{other:?}"),
        }
        match req(&["file", "open", "a.rs", "--commit", "ABC123f"]) {
            Request::FileOpen { commit, window, .. } => {
                assert_eq!(commit.as_deref(), Some("abc123f"));
                assert!(!window);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(op_name(&req(&["file", "open", "a"])), "file.open");
        assert!(is_mutating(&req(&["file", "open", "a"])));
    }

    #[test]
    fn file_open_refuses_what_cannot_go_together() {
        usage_err(&["file", "open"]);
        usage_err(&["file", "open", "a", "b"]);
        usage_err(&["file", "open", "a", "--tab", "--window"]);
        usage_err(&["file", "open", "a", "--diff", "--preview"]);
        usage_err(&["file", "open", "a", "--commit", "abc1", "--diff"]);
        usage_err(&["file", "open", "a", "--commit", "not-hex"]);
        usage_err(&["file", "open", "a", "--line", "0"]);
        usage_err(&["file", "open", "a", "--line", "x"]);
        usage_err(&["file", "shut", "a"]);
        assert!(matches!(parse_args(&argv(&["file"])), Ok(Parsed::Help(_))));
    }

    #[test]
    fn the_cli_folder_rides_in_front_and_is_taken_off() {
        let with = argv(&["\u{1}cwd:/home/me/app", "file", "open", "a"]);
        assert_eq!(split_cwd(with), (Some("/home/me/app".into()), argv(&["file", "open", "a"])));
        let without = argv(&["file", "open", "a"]);
        assert_eq!(split_cwd(without.clone()), (None, without));
    }

    #[test]
    fn a_relative_path_for_another_workspace_resolves_against_its_folder() {
        assert_eq!(file_base("w", "w", Some("/me/app")), Some(Path::new("/me/app")));
        assert_eq!(file_base("other", "w", Some("/me/app")), None);
        // The Orchestrator's folder is in no Workspace: `--workspace other`
        // with `src/a.ts` lands in other's folder.
        // nosemgrep: rust.lang.security.temp-dir.temp-dir -- test scratch folder, random name, no security decision
        let root = std::env::temp_dir().join(format!("abundio-base-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.ts"), "x").unwrap();
        let base = file_base("other", "orchestrator", Some("/data/orchestrator/p/Orchestrator"));
        let (_, rel) = resolve_workspace_file(&root, base, "src/a.ts", true).unwrap();
        assert_eq!(rel, "src/a.ts");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_absolute_path_is_built_on_the_folder_as_stored() {
        // macOS: temp_dir is /var/…, canonically /private/var/…; the app knows
        // the Workspace by the stored form, so the answer must use it too.
        // nosemgrep: rust.lang.security.temp-dir.temp-dir -- test scratch folder, random name, no security decision
        let root = std::env::temp_dir().join(format!("abundio-stored-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.md"), "x").unwrap();
        let (abs, _) = resolve_workspace_file(&root, None, "a.md", true).unwrap();
        assert_eq!(abs, root.join("a.md").to_string_lossy());
        assert!(!abs.starts_with("\\\\?\\"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_file_resolves_inside_its_workspace_only() {
        // nosemgrep: rust.lang.security.temp-dir.temp-dir -- test scratch folder, random name, no security decision
        let root = std::env::temp_dir().join(format!("abundio-file-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.ts"), "x").unwrap();
        let outside = root.with_extension("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), "x").unwrap();

        // Relative to the caller's folder, and absolute.
        let (abs, rel) = resolve_workspace_file(&root, Some(&root.join("src")), "a.ts", true).unwrap();
        assert!(abs.ends_with("/src/a.ts"));
        assert_eq!(rel, "src/a.ts");
        let (_, rel) = resolve_workspace_file(&root, None, "src/a.ts", true).unwrap();
        assert_eq!(rel, "src/a.ts");
        // Out of the folder, by `..` or by an absolute path.
        let out = outside.join("secret");
        assert_eq!(
            resolve_workspace_file(&root, Some(&root), "../x/../../secret", true).unwrap_err().0,
            "outside_workspace"
        );
        assert_eq!(
            resolve_workspace_file(&root, None, out.to_str().unwrap(), true).unwrap_err().0,
            "outside_workspace"
        );
        // Missing, a folder, the root itself.
        assert_eq!(resolve_workspace_file(&root, None, "nope.ts", true).unwrap_err().0, "not_found");
        assert_eq!(resolve_workspace_file(&root, None, "src", true).unwrap_err().0, "not_a_file");
        assert_eq!(resolve_workspace_file(&root, None, ".", true).unwrap_err().0, "not_a_file");
        // A file a commit deleted need not exist.
        let (_, rel) = resolve_workspace_file(&root, None, "src/gone.ts", false).unwrap();
        assert_eq!(rel, "src/gone.ts");
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&outside).ok();
    }

    // ── Tokens ──

    #[test]
    fn a_token_names_its_caller_until_revoked() {
        let tokens = ControlTokens::default();
        let t = tokens.issue(caller("a"));
        assert_eq!(t.len(), 64);
        assert_eq!(tokens.lookup(&t), Some(caller("a")));
        tokens.revoke_pty("a");
        assert_eq!(tokens.lookup(&t), None);
    }

    #[test]
    fn tokens_differ_per_pty() {
        let tokens = ControlTokens::default();
        let a = tokens.issue(caller("a"));
        let b = tokens.issue(caller("b"));
        assert_ne!(a, b);
        assert_eq!(tokens.lookup(&b).unwrap().pty_id, "b");
    }

    #[test]
    fn reissuing_for_a_pty_retires_its_old_token() {
        let tokens = ControlTokens::default();
        let old = tokens.issue(caller("a"));
        let new = tokens.issue(caller("a"));
        assert_eq!(tokens.lookup(&old), None);
        assert!(tokens.lookup(&new).is_some());
    }

    #[test]
    fn revoking_an_old_token_leaves_a_newer_one_of_the_same_pty() {
        // A respawn reuses the pty id: the old PTY thread exiting late must
        // not revoke the new PTY's token.
        let tokens = ControlTokens::default();
        let old = tokens.issue(caller("a"));
        let new = tokens.issue(caller("a"));
        tokens.revoke_token(&old);
        assert!(tokens.lookup(&new).is_some());
        tokens.revoke_token(&new);
        assert_eq!(tokens.lookup(&new), None);
    }

    #[test]
    fn an_unknown_token_names_nobody() {
        let tokens = ControlTokens::default();
        tokens.issue(caller("a"));
        assert_eq!(tokens.lookup(""), None);
        assert_eq!(tokens.lookup("nope"), None);
    }

    // ── Pending requests ──

    #[test]
    fn a_reply_reaches_its_waiting_request_once() {
        let pending = PendingRequests::default();
        let (id, rx) = pending.register("main");
        assert!(pending.reply_from("main", &id, json!({ "result": 1 })));
        assert_eq!(rx.recv().unwrap(), json!({ "result": 1 }));
        assert!(!pending.reply_from("main", &id, json!({ "result": 2 })));
    }

    #[test]
    fn only_the_window_asked_may_reply() {
        let pending = PendingRequests::default();
        let (id, rx) = pending.register("window-a");
        // A File window, or a Window of another Profile, that learnt the id.
        assert!(!pending.reply_from("md-1", &id, json!({ "result": "forged" })));
        assert!(!pending.reply_from("window-b", &id, json!({ "result": "forged" })));
        assert!(rx.try_recv().is_err());
        assert!(pending.reply_from("window-a", &id, json!({ "result": 1 })));
        assert_eq!(rx.recv().unwrap(), json!({ "result": 1 }));
    }

    #[test]
    fn a_reply_after_forgetting_is_dropped() {
        let pending = PendingRequests::default();
        let (id, _rx) = pending.register("main");
        pending.forget(&id);
        assert!(!pending.reply_from("main", &id, json!({})));
    }

    // ── Wait graph ──

    #[test]
    fn waiting_on_yourself_is_a_loop() {
        let g = WaitGraph::default();
        assert!(!g.try_add("w1", "a", "a"));
    }

    #[test]
    fn a_direct_loop_is_refused() {
        let g = WaitGraph::default();
        assert!(g.try_add("w1", "a", "b"));
        assert!(!g.try_add("w2", "b", "a"));
    }

    #[test]
    fn a_three_pane_loop_is_refused() {
        let g = WaitGraph::default();
        assert!(g.try_add("w1", "a", "b"));
        assert!(g.try_add("w2", "b", "c"));
        assert!(!g.try_add("w3", "c", "a"));
        // Not a loop: c may wait on someone else.
        assert!(g.try_add("w4", "c", "d"));
    }

    #[test]
    fn a_finished_wait_no_longer_counts() {
        let g = WaitGraph::default();
        assert!(g.try_add("w1", "a", "b"));
        g.remove("w1");
        assert!(g.try_add("w2", "b", "a"));
    }

    #[test]
    fn a_terminal_is_waiting_only_while_a_wait_of_its_own_is_open() {
        let g = WaitGraph::default();
        assert!(!g.is_waiting("a"));
        let (one, two) = (g.open_wait("a"), g.open_wait("a"));
        assert!(g.is_waiting("a") && !g.is_waiting("b"));
        drop(one);
        assert!(g.is_waiting("a"));
        drop(two);
        assert!(!g.is_waiting("a"));
    }

    #[test]
    fn two_panes_may_wait_on_the_same_one() {
        let g = WaitGraph::default();
        assert!(g.try_add("w1", "a", "c"));
        assert!(g.try_add("w2", "b", "c"));
        assert!(g.try_add("w3", "a", "c"));
    }

    // ── Handles and targets ──

    /// The same table `lib/agentHandle.ts` is tested against.
    #[derive(serde::Deserialize)]
    struct HandleCases {
        valid: Vec<(String, String, String)>,
        invalid: Vec<String>,
    }

    #[test]
    fn handle_grammar_matches_the_shared_table() {
        let cases: HandleCases = serde_json::from_str(include_str!(
            "../../../../src/lib/__tests__/fixtures/handleGrammar.json"
        ))
        .unwrap();
        for (input, normalized, key) in &cases.valid {
            assert_eq!(normalize_handle(input).as_deref(), Some(normalized.as_str()), "{input:?}");
            assert_eq!(handle_key(input), *key, "key of {input:?}");
            assert!(valid_handle(normalized), "{normalized:?} is stored form");
        }
        for bad in &cases.invalid {
            assert_eq!(normalize_handle(bad), None, "{bad:?} should be invalid");
        }
    }

    #[test]
    fn targets_are_pane_numbers_or_handles() {
        assert_eq!(parse_target("p3"), Ok(Target::Pane(3)));
        assert_eq!(parse_target("P3"), Ok(Target::Pane(3)));
        assert_eq!(parse_target("reviewer"), Ok(Target::Handle("reviewer".into())));
        // A quoted name arrives as one argument, spaces and all.
        assert_eq!(parse_target("  Agent   Two "), Ok(Target::Handle("Agent Two".into())));
        assert!(parse_target("p0").is_err());
        assert!(parse_target("").is_err());
    }

    // ── Parsing ──

    #[test]
    fn no_arguments_or_help_prints_help() {
        assert!(matches!(parse_args(&[]), Ok(Parsed::Help(t)) if t.contains("abundio pane list")));
        assert!(matches!(parse_args(&argv(&["--help"])), Ok(Parsed::Help(_))));
        assert!(matches!(parse_args(&argv(&["help", "agent"])), Ok(Parsed::Help(t)) if t.starts_with("Agents")));
        assert!(matches!(parse_args(&argv(&["pane"])), Ok(Parsed::Help(t)) if t.starts_with("Panes")));
    }

    #[test]
    fn pane_commands() {
        assert_eq!(req(&["pane", "list"]), Request::PaneList);
        assert_eq!(req(&["pane", "current"]), Request::PaneCurrent);
        assert_eq!(
            req(&["pane", "read", "p2", "--lines", "120", "--visible"]),
            Request::PaneRead { target: Target::Pane(2), lines: Some(120), visible: true }
        );
        assert_eq!(
            req(&["pane", "split", "--direction", "down"]),
            Request::PaneSplit { direction: Some(Direction::Down), focus: false }
        );
        assert_eq!(
            req(&["pane", "run", "p4", "just test"]),
            Request::PaneRun { target: Target::Pane(4), command: "just test".into() }
        );
        assert_eq!(req(&["pane", "close", "p4"]), Request::PaneClose { target: Target::Pane(4) });
    }

    #[test]
    fn pane_usage_errors() {
        assert!(usage_err(&["pane", "read"]).starts_with("usage:"));
        assert!(usage_err(&["pane", "read", "p1", "--lines", "0"]).contains("--lines"));
        assert!(usage_err(&["pane", "read", "p1", "--lines"]).contains("needs a value"));
        assert!(usage_err(&["pane", "split", "--direction", "left"]).contains("right or down"));
        assert!(usage_err(&["pane", "run", "p1", "a\nb"]).contains("one line"));
        assert!(usage_err(&["pane", "run", "p1", "  "]).contains("empty"));
        assert!(usage_err(&["pane", "list", "--bogus"]).contains("unknown option"));
        assert!(usage_err(&["pane", "frob"]).contains("unknown command"));
        assert!(usage_err(&["nope"]).contains("unknown command"));
    }

    #[test]
    fn tab_commands() {
        assert_eq!(
            req(&["tab", "new"]),
            Request::TabNew { name: None, focus: false }
        );
        assert_eq!(
            req(&["tab", "new", "--name", "Logs", "--focus"]),
            Request::TabNew { name: Some("Logs".into()), focus: true }
        );
        assert_eq!(
            req(&["tab", "rename", "Fix the build"]),
            Request::TabRename { name: "Fix the build".into(), target: None }
        );
        assert_eq!(
            req(&["tab", "rename", "Review", "--tab", "p7"]),
            Request::TabRename { name: "Review".into(), target: Some(Target::Pane(7)) }
        );
        assert_eq!(
            req(&["tab", "rename", "Review", "--tab", "reviewer"]),
            Request::TabRename {
                name: "Review".into(),
                target: Some(Target::Handle("reviewer".into()))
            }
        );
        // Tab names: one line, no control characters, 1–64 characters.
        assert!(usage_err(&["tab", "rename", "  "]).contains("empty"));
        assert!(usage_err(&["tab", "rename", "a\nb"]).contains("one line"));
        assert!(usage_err(&["tab", "new", "--name", "a\u{1b}[2J"]).contains("one line"));
        assert!(usage_err(&["tab", "rename", &"x".repeat(65)]).contains("at most 64"));
        assert!(matches!(
            req(&["tab", "rename", &"é".repeat(64)]),
            Request::TabRename { .. }
        ));
        assert!(usage_err(&["tab", "rename"]).contains("abundio tab rename"));
        assert!(usage_err(&["tab", "close", "p2"]).contains("unknown command `tab close`"));
        // Both change something, so a dropped connection is not retried.
        assert!(is_mutating(&req(&["tab", "new"])));
        assert!(is_mutating(&req(&["tab", "rename", "x"])));
        assert_eq!(op_name(&req(&["tab", "rename", "x"])), "tab.rename");
    }

    // ── Round four (ADR-0056) ──

    #[test]
    fn notify_and_progress() {
        use crate::repeating_store::Report;
        let report = |report, text: &str| Request::TaskReport { report, text: text.into() };
        assert_eq!(req(&["task", "done", "All green\n- two fixed"]), report(Report::Done, "All green\n- two fixed"));
        assert_eq!(req(&["task", "done", "--last", "Nothing left"]), report(Report::Last, "Nothing left"));
        assert_eq!(req(&["task", "done", "Nothing left", "--last"]), report(Report::Last, "Nothing left"));
        assert_eq!(req(&["task", "failed", "No network"]), report(Report::Failed, "No network"));
        assert!(!is_mutating(&report(Report::Done, "x")), "a retry says the same");
        let wait = |seconds| report(Report::Wait { seconds }, "No open items");
        assert_eq!(req(&["task", "wait", "600", "No open items"]), wait(600));
        assert_eq!(req(&["task", "wait", "1", "No open items"]), wait(1));
        assert_eq!(req(&["task", "wait", "2419200", "No open items"]), wait(2_419_200));
        for bad in ["0", "-5", "+5", "1.5", "10m", "", "2419201", "99999999999999999999"] {
            let e = usage_err(&["task", "wait", bad, "x"]);
            assert!(e.contains("whole number of seconds from 1 to 2419200"), "{bad}: {e}");
        }
        assert!(usage_err(&["task", "wait", "600"]).contains("abundio task wait <seconds> <reason>"));
        assert!(usage_err(&["task", "wait", "600", " "]).contains("empty"));
        assert!(usage_err(&["task", "done"]).contains("abundio task done"));
        assert!(usage_err(&["task", "failed", "  "]).contains("empty"));
        assert!(usage_err(&["task", "end"]).contains("`abundio help task`"));
        assert_eq!(req(&["notify", " Tests are green "]), Request::Notify { message: "Tests are green".into() });
        assert!(usage_err(&["notify", &"x".repeat(NOTIFY_MAX + 1)]).contains("at most"));
        assert!(usage_err(&["notify", "a\nb"]).contains("one line"));
        assert_eq!(req(&["progress", "step 2/5"]), Request::Progress { text: Some("step 2/5".into()) });
        assert_eq!(req(&["progress", "--clear"]), Request::Progress { text: None });
        assert!(usage_err(&["progress"]).contains("usage"));
        assert!(usage_err(&["progress", "x", "--clear"]).contains("usage"));
        assert!(usage_err(&["progress", &"x".repeat(PROGRESS_MAX + 1)]).contains("at most"));
    }

    /// The same table `lib/worktreePath.ts` is tested against.
    #[derive(serde::Deserialize)]
    struct BranchCases {
        valid: Vec<String>,
        invalid: Vec<String>,
    }

    #[test]
    fn branch_names_match_the_shared_table() {
        let cases: BranchCases =
            serde_json::from_str(include_str!("../../../../src/lib/__tests__/fixtures/branchNames.json")).unwrap();
        for b in &cases.valid {
            assert!(valid_branch(b), "{b:?} should be valid");
        }
        for b in &cases.invalid {
            assert!(!valid_branch(b), "{b:?} should be invalid");
        }
    }

    #[test]
    fn worktree_new() {
        assert_eq!(
            req(&["worktree", "new", "feat/x"]),
            Request::WorktreeNew { branch: "feat/x".into(), agent: None, focus: false }
        );
        assert_eq!(
            req(&["worktree", "new", "feat/x", "--agent", "claude", "--prompt", "go", "--handle", "builder",
                  "--agent-arg", "--model", "--agent-arg", "o3", "--focus"]),
            Request::WorktreeNew {
                branch: "feat/x".into(),
                agent: Some(AgentSpec {
                    kind: "claude".into(),
                    prompt: Some("go".into()),
                    handle: Some("builder".into()),
                    args: vec!["--model".into(), "o3".into()],
                }),
                focus: true,
            }
        );
        assert!(usage_err(&["worktree", "new", "a..b"]).contains("not a valid git branch"));
        assert!(usage_err(&["worktree", "new", "x", "--prompt", "go"]).contains("need --agent"));
        assert!(usage_err(&["worktree", "new", "x", "--agent", "c", "--handle", "p2"]).contains("not a valid Agent handle"));
        assert!(usage_err(&["worktree", "prune", "x"]).contains("unknown command"));
        assert!(is_mutating(&req(&["worktree", "new", "x"])));
    }

    #[test]
    fn notes() {
        assert_eq!(req(&["notes", "read"]), Request::NotesRead);
        assert_eq!(
            req(&["notes", "append", "done\r\n- [ ] next"]),
            Request::NotesAppend { text: "done\n- [ ] next".into() }
        );
        assert!(usage_err(&["notes", "append", &"x".repeat(NOTES_APPEND_MAX + 1)]).contains("bytes"));
        assert!(usage_err(&["notes", "append", "a\u{7}"]).contains("control characters"));
        assert!(!is_mutating(&Request::NotesRead));
        assert!(is_mutating(&req(&["notes", "append", "x"])));
        assert!(matches!(parse_args(&argv(&["notes"])), Ok(Parsed::Help(t)) if t.contains("notes append")));
        assert_eq!(req(&["notes", "write", "a\r\nb"]), Request::NotesWrite { text: "a\nb".into() });
        assert!(usage_err(&["notes", "write", &"x".repeat(NOTES_WRITE_MAX + 1)]).contains("bytes"));
        assert_eq!(
            req(&["notes", "edit", "--old", " - [ ] run tests", "--new", "- [x] run tests"]),
            Request::NotesEdit { old: " - [ ] run tests".into(), new: "- [x] run tests".into() }
        );
        assert_eq!(
            req(&["notes", "edit", "--new", "", "--old", "drop me"]),
            Request::NotesEdit { old: "drop me".into(), new: String::new() }
        );
        assert!(usage_err(&["notes", "edit", "--old", "x"]).starts_with("usage:"));
        assert!(usage_err(&["notes", "edit", "--old", " ", "--new", "y"]).contains("--old is empty"));
        assert!(is_mutating(&req(&["notes", "edit", "--old", "x", "--new", "y"])));
        assert!(is_mutating(&req(&["notes", "write", "x"])));
        // A value starting with -- is the text, not --workspace.
        let (ws, rest) = split_workspace(&argv(&["notes", "edit", "--old", "--workspace", "--new", "y"])).unwrap();
        assert_eq!(ws, None);
        assert_eq!(rest.len(), 6);
    }

    #[test]
    fn pane_watch() {
        assert_eq!(
            req(&["pane", "watch", "p2", "--match", "ready in \\d+", "-i"]),
            Request::PaneWatch {
                target: Target::Pane(2),
                pattern: "ready in \\d+".into(),
                ignore_case: true,
                timeout_ms: Some(DEFAULT_WAIT_TIMEOUT_MS),
            }
        );
        assert!(usage_err(&["pane", "watch", "p2"]).contains("--match is required"));
        assert!(!is_mutating(&req(&["pane", "watch", "p2", "--match", "x"])));
        // A pattern that looks like Abundio's own option stays the pattern.
        let (ws, rest) = split_workspace(&argv(&["pane", "watch", "p2", "--match", "--workspace"])).unwrap();
        assert_eq!(ws, None);
        assert!(matches!(parse_args(&rest), Ok(Parsed::Request(Request::PaneWatch { ref pattern, .. })) if pattern == "--workspace"));
    }

    #[test]
    fn help_lists_the_new_groups() {
        let Ok(Parsed::Help(all)) = parse_args(&[]) else { panic!() };
        for s in ["abundio notify", "abundio progress", "worktree new", "worktree remove", "notes append", "pane watch"] {
            assert!(all.contains(s), "{s}");
        }
        assert!(matches!(parse_args(&argv(&["help", "task"])), Ok(Parsed::Help(t)) if t.contains("task done --last") && t.contains("task wait <seconds>")));
        assert!(matches!(parse_args(&argv(&["help", "notify"])), Ok(Parsed::Help(t)) if t.contains("abundio progress")));
    }

    #[test]
    fn new_ops_serialise_with_their_names() {
        assert_eq!(op_name(&req(&["progress", "--clear"])), "progress");
        assert_eq!(op_name(&req(&["worktree", "new", "x"])), "worktree.new");
        assert_eq!(op_name(&Request::NotesRead), "notes.read");
        assert_eq!(op_name(&req(&["pane", "watch", "p1", "--match", "x"])), "pane.watch");
        let v = serde_json::to_value(req(&["pane", "watch", "p1", "--match", "x", "-i"])).unwrap();
        assert_eq!(v["ignoreCase"], json!(true));
    }

    #[test]
    fn only_the_callers_own_pty_can_cancel_its_call() {
        let p = PendingRequests::default();
        let (id, rx) = p.register("main");
        p.track_client("c1", &id, "pty-a", "main");
        assert_eq!(p.cancel_client("c1", "pty-b"), None);
        // Another pane picking the same id neither replaces the entry nor
        // removes it when its own call ends.
        let (other, _rx2) = p.register("main");
        p.track_client("c1", &other, "pty-b", "main");
        p.untrack_client("c1", "pty-b", &other);
        p.untrack_client("c1", "pty-a", "not-this-call");
        assert_eq!(p.cancel_client("c1", "pty-a"), Some(("main".into(), id)));
        assert_eq!(rx.try_recv().unwrap()["error"]["code"], json!("cancelled"));
        assert_eq!(p.cancel_client("c1", "pty-a"), None);
    }

    #[test]
    fn a_wait_ends_when_its_window_is_gone() {
        let ms = Duration::from_millis;
        // An answer arrives.
        let (tx, rx) = bounded(1);
        tx.send(json!({"ok": true})).unwrap();
        assert_eq!(wait_for_reply(&rx, None, ms(5), || true), Reply::Answer(json!({"ok": true})));
        // No limit, and the Window closes: the wait still ends.
        let (_tx, rx) = bounded::<Value>(1);
        assert_eq!(wait_for_reply(&rx, None, ms(5), || false), Reply::WindowGone);
        // A limit, Window alive, no answer: a timeout.
        assert_eq!(wait_for_reply(&rx, Some(ms(20)), ms(5), || true), Reply::TimedOut);
    }

    // ── Reach across the Profile (ADR-0055) ──

    #[test]
    fn workspace_option_is_taken_out_anywhere_before_the_passthrough() {
        let (ws, rest) = split_workspace(&argv(&["agent", "prompt", "reviewer", "hi", "--workspace", " api "])).unwrap();
        assert_eq!(ws.as_deref(), Some("api"));
        assert_eq!(rest, argv(&["agent", "prompt", "reviewer", "hi"]));
        let (ws, rest) = split_workspace(&argv(&["--workspace", "web", "agent", "list"])).unwrap();
        assert_eq!(ws.as_deref(), Some("web"));
        assert_eq!(rest, argv(&["agent", "list"]));
        // After `--` it belongs to the Agent's own arguments.
        let (ws, rest) =
            split_workspace(&argv(&["agent", "start", "--kind", "codex", "--", "--workspace", "x"])).unwrap();
        assert_eq!(ws, None);
        assert_eq!(rest.last().map(String::as_str), Some("x"));
        assert!(split_workspace(&argv(&["agent", "list", "--workspace"])).is_err());
        assert!(split_workspace(&argv(&["agent", "list", "--workspace", " "])).is_err());
        assert!(split_workspace(&argv(&["--workspace", "a", "--workspace", "b", "pane", "list"]))
            .unwrap_err()
            .contains("twice"));
    }

    fn rows() -> Vec<WorkspaceRow> {
        [("1", "api", "/src/api"), ("2", "Web", "/src/web"), ("3", "dup", "/a/dup"), ("4", "Dup", "/b/dup")]
            .map(|(id, name, folder)| WorkspaceRow { id: id.into(), name: name.into(), folder: folder.into() })
            .to_vec()
    }

    #[test]
    fn workspaces_are_picked_by_name_ignoring_case() {
        let rows = rows();
        assert_eq!(pick_workspace(&rows, "API").unwrap().id, "1");
        assert_eq!(pick_workspace(&rows, "web").unwrap().id, "2");
        let (code, msg) = pick_workspace(&rows, "dup").unwrap_err();
        assert_eq!(code, "ambiguous_workspace");
        assert!(msg.contains("/a/dup") && msg.contains("/b/dup"));
        let (code, msg) = pick_workspace(&rows, "mobile").unwrap_err();
        assert_eq!(code, "not_found");
        assert!(msg.contains("api, Web"));
        // Exact names only: no prefix matching.
        assert!(pick_workspace(&rows, "ap").is_err());
    }

    #[test]
    fn a_workspace_window_is_read_off_its_live_ptys() {
        let tokens = ControlTokens::default();
        assert_eq!(tokens.window_for_workspace("ws"), None);
        tokens.issue(Caller { window_label: "window-2".into(), ..caller("a") });
        assert_eq!(tokens.window_for_workspace("ws").as_deref(), Some("window-2"));
        assert_eq!(tokens.window_for_workspace("other"), None);
    }

    #[test]
    fn workspace_list_parses_and_is_read_only() {
        assert_eq!(req(&["workspace", "list"]), Request::WorkspaceList);
        assert!(!is_mutating(&Request::WorkspaceList));
        assert!(usage_err(&["workspace", "list", "extra"]).contains("usage"));
        assert!(usage_err(&["workspace", "open", "x"]).contains("unknown command `workspace open`"));
        assert!(matches!(parse_args(&argv(&["workspace"])), Ok(Parsed::Help(t)) if t.starts_with("Workspaces")));
        assert!(matches!(parse_args(&[]), Ok(Parsed::Help(t)) if t.contains("--workspace <name>")));
    }

    #[test]
    fn workspace_close_parses_and_mutates() {
        let close = |name: &str, force: bool| Request::WorkspaceClose { name: name.into(), force };
        assert_eq!(req(&["workspace", "close", "api"]), close("api", false));
        assert_eq!(req(&["workspace", "close", "--force", " api "]), close("api", true));
        assert!(is_mutating(&close("api", false)));
        assert!(usage_err(&["workspace", "close"]).contains("usage"));
        assert!(usage_err(&["workspace", "close", "a", "b"]).contains("usage"));
        assert!(usage_err(&["workspace", "close", "  "]).contains("usage"));
        assert!(usage_err(&["workspace", "close", "a", "--now"]).contains("unknown option"));
        assert_eq!(
            serde_json::to_value(close("api", true)).unwrap(),
            json!({ "op": "workspace.close", "name": "api", "force": true })
        );
        assert!(help(Some("workspace")).contains("workspace close <name>"));
    }

    #[test]
    fn workspace_close_refuses_the_workspace_flag() {
        let argv = argv(&["workspace", "close", "api", "--workspace", "docs"]);
        let (workspace, rest) = split_workspace(&argv).unwrap();
        let Ok(Parsed::Request(request)) = parse_args(&rest) else { panic!("parses") };
        let answer = refuse_workspace_flag(&request, workspace.as_deref()).unwrap();
        assert_eq!(answer.status, 400);
        assert!(answer.body.contains("\"usage\""));
        assert!(refuse_workspace_flag(&request, None).is_none());
        // Every other command still takes --workspace.
        assert!(refuse_workspace_flag(&Request::AgentList, Some("docs")).is_none());
    }

    #[test]
    fn workspace_close_never_targets_the_callers_own_workspace() {
        let me = caller("a");
        let row = |id: &str| WorkspaceRow { id: id.into(), name: id.into(), folder: "/x".into() };
        let own = close_scope_for(&me, &row("ws")).err().unwrap();
        assert_eq!(own.status, 409);
        assert!(own.body.contains("own_workspace"));
        // Never opened for it.
        let there = close_scope_for(&me, &row("api")).unwrap();
        assert_eq!((there.workspace_id.as_str(), there.open), ("api", false));
    }

    #[test]
    fn workspace_add_and_remove_parse_and_mutate() {
        let add = |folder: &str, name: Option<&str>| Request::WorkspaceAdd {
            folder: folder.into(),
            name: name.map(str::to_string),
            other_profiles: vec![],
        };
        assert_eq!(req(&["workspace", "add", "../api"]), add("../api", None));
        assert_eq!(req(&["workspace", "add", "/src/api", "--name", " API "]), add("/src/api", Some("API")));
        assert!(is_mutating(&add("/x", None)));
        assert!(usage_err(&["workspace", "add"]).contains("usage"));
        assert!(usage_err(&["workspace", "add", "a", "b"]).contains("usage"));
        assert!(usage_err(&["workspace", "add", "a", "--name", " "]).contains("--name"));
        assert!(usage_err(&["workspace", "add", "a", "--force"]).contains("unknown option"));

        let remove = |name: &str, force: bool| Request::WorkspaceRemove {
            name: name.into(),
            force,
            ids: vec![],
            container_ids: vec![],
        };
        assert_eq!(req(&["workspace", "remove", "api"]), remove("api", false));
        assert_eq!(req(&["workspace", "remove", "--force", " api "]), remove("api", true));
        assert!(is_mutating(&remove("api", false)));
        assert!(usage_err(&["workspace", "remove"]).contains("usage"));
        assert!(usage_err(&["workspace", "remove", "  "]).contains("usage"));
        assert_eq!(
            serde_json::to_value(remove("api", true)).unwrap(),
            json!({ "op": "workspace.remove", "name": "api", "force": true, "ids": [], "containerIds": [] })
        );
        let h = help(Some("workspace"));
        assert!(h.contains("workspace add <folder>") && h.contains("workspace remove <name>"));
    }

    #[test]
    fn workspace_add_and_remove_refuse_the_workspace_flag() {
        for cmd in [&["workspace", "add", "/x"][..], &["workspace", "remove", "api"][..]] {
            let mut v = cmd.to_vec();
            v.extend(["--workspace", "docs"]);
            let (workspace, rest) = split_workspace(&argv(&v)).unwrap();
            let Ok(Parsed::Request(request)) = parse_args(&rest) else { panic!("parses") };
            let answer = refuse_workspace_flag(&request, workspace.as_deref()).unwrap();
            assert_eq!(answer.status, 400);
        }
    }

    #[test]
    fn workspace_add_reads_its_folder_from_the_callers() {
        let cwd = Some("/src/api");
        assert_eq!(add_folder_path("../web/", cwd, false).unwrap(), PathBuf::from("/src/web"));
        assert_eq!(add_folder_path("/src/./docs", cwd, false).unwrap(), PathBuf::from("/src/docs"));
        // No folder to start from: an outside caller, or an old script.
        assert_eq!(add_folder_path("web", cwd, true).unwrap_err().status, 400);
        assert_eq!(add_folder_path("web", None, false).unwrap_err().status, 400);
        assert_eq!(add_folder_path("/src/web", None, true).unwrap(), PathBuf::from("/src/web"));
        assert_eq!(folder_name(Path::new("/src/web")), "web");
    }

    #[test]
    fn workspace_add_refuses_what_new_workspace_would() {
        use crate::workspace_folders::{FolderCheck, TakenBy};
        let dir = tempfile::tempdir().unwrap();
        let rows = vec![WorkspaceRow { id: "1".into(), name: "API".into(), folder: "/src/api".into() }];
        let code = |a: Option<Answer>| a.map(|a| a.body).unwrap_or_default();
        let ok = FolderCheck::default();
        assert!(add_refusal(dir.path(), "web", &ok, &rows).is_none());
        assert!(code(add_refusal(&dir.path().join("gone"), "web", &ok, &rows)).contains("folder_missing"));
        let orch = FolderCheck { orchestrator: true, ..Default::default() };
        assert!(code(add_refusal(dir.path(), "web", &orch, &rows)).contains("orchestrator_folder"));
        let taken = FolderCheck { taken_by: Some(TakenBy { id: "1".into(), name: "API".into() }), ..Default::default() };
        let body = code(add_refusal(dir.path(), "web", &taken, &rows));
        assert!(body.contains("folder_taken") && body.contains("API"), "{body}");
        // Names are matched as `--workspace` matches them: ignoring case.
        assert!(code(add_refusal(dir.path(), "api", &ok, &rows)).contains("name_taken"));
    }

    #[test]
    fn worktree_remove() {
        let r = req(&["worktree", "remove", "feat x", "--force"]);
        assert!(matches!(&r, Request::WorktreeRemove { name, force: true, .. } if name == "feat x"));
        assert!(matches!(req(&["worktree", "remove", "x"]), Request::WorktreeRemove { force: false, .. }));
        assert!(usage_err(&["worktree", "remove"]).contains("worktree remove <name>"));
        assert!(usage_err(&["worktree", "remove", " "]).contains("worktree remove <name>"));
        assert_eq!(op_name(&r), "worktree.remove");
        assert!(is_mutating(&r), "never run twice after a dropped connection");
        assert_eq!(refuse_workspace_flag(&r, Some("api")).unwrap().status, 400);
        assert!(refuse_workspace_flag(&r, None).is_none());
        // A long deletion is no timeout (a plain call's limit is 45 s).
    }

    #[test]
    fn workspace_remove_takes_a_main_folders_worktrees_along() {
        use crate::git_libgit2::WorktreeEntry;
        let row = |id: &str, folder: &str| WorkspaceRow { id: id.into(), name: id.into(), folder: folder.into() };
        let rows = vec![row("main", "/r/main"), row("wt1", "/r/wt1"), row("other", "/x"), row("wt2", "/r/wt2")];
        let wt = |path: &str, primary: bool| WorktreeEntry { path: path.into(), branch: None, is_primary: primary, exists: true };
        let worktrees = vec![wt("/r/main", true), wt("/r/wt1", false), wt("/r/wt2", false), wt("/r/wt3", false)];
        let ids = |set: Vec<WorkspaceRow>| set.into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(remove_set(&rows[0], &rows, &worktrees)), ["main", "wt1", "wt2"]);
        // A linked worktree goes alone, as does a folder git knows nothing of.
        assert_eq!(ids(remove_set(&rows[1], &rows, &worktrees)), ["wt1"]);
        assert_eq!(ids(remove_set(&rows[2], &rows, &[])), ["other"]);
    }

    #[test]
    fn workspace_add_names_a_folder_after_its_worktree_top() {
        use crate::git_libgit2::WorktreeEntry;
        let wt = |path: &str| WorktreeEntry { path: path.into(), branch: None, is_primary: false, exists: true };
        let two = vec![wt("/r/app"), wt("/r/app-fix")];
        assert_eq!(focal_folder(Path::new("/r/app/src"), &two), PathBuf::from("/r/app"));
        assert_eq!(focal_folder(Path::new("/r/app-fix"), &two), PathBuf::from("/r/app-fix"));
        // One worktree: the folder stays as given, as in New Workspace.
        assert_eq!(focal_folder(Path::new("/r/app/src"), &two[..1]), PathBuf::from("/r/app/src"));
    }

    #[test]
    fn workspace_remove_never_takes_the_callers_own_workspace() {
        let row = |id: &str| WorkspaceRow { id: id.into(), name: id.into(), folder: "/x".into() };
        let me = caller("a"); // in "ws"
        let own = remove_scope_for(&me, &[row("ws")]).err().unwrap();
        assert!(own.body.contains("own_workspace"));
        // Sitting in one of the main folder's worktrees.
        let along = remove_scope_for(&me, &[row("main"), row("ws")]).err().unwrap();
        assert!(along.body.contains("own_workspace") && along.body.contains("main"), "{}", along.body);
        let there = remove_scope_for(&me, &[row("api")]).unwrap();
        assert_eq!((there.workspace_id.as_str(), there.open), ("api", false));
        // An outside caller's "own" Workspace is only a stand-in (ADR-0079).
        let outside = Caller { label: Some("Agent One@laptop".into()), ..caller("a") };
        assert!(remove_scope_for(&outside, &[row("ws")]).is_ok());
        assert!(close_scope_for(&outside, &row("ws")).is_ok());
    }

    #[test]
    fn the_request_event_carries_its_target() {
        let c = caller("a");
        let scope = Scope { workspace_id: "other".into(), open: true, window_label: "main".into(), client_id: None };
        let v = serde_json::to_value(ControlEvent { id: "1", caller: &c, target: &scope, request: &json!({}) }).unwrap();
        assert_eq!(v["target"], json!({ "workspaceId": "other", "open": true }));
        assert_eq!(Scope::home(&c), Scope { workspace_id: "ws".into(), open: false, window_label: "main".into(), client_id: None });
    }

    #[test]
    fn workspace_listing_covers_the_profile_with_its_agents() {
        use crate::workspace_store::{TabUpdate, WorkspaceStore};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let store = WorkspaceStore::new(conn);
        const PID: &str = "00000000-0000-0000-0000-000000000001";
        let api = store.create("api", "/src/api", PID).unwrap();
        let web = store.create("web", "/src/web", PID).unwrap();
        let layout = json!({
            "type": "split", "id": "s", "direction": "vertical", "ratio": 0.5,
            "first": { "type": "terminal", "id": "sh", "ptyId": "" },
            "second": { "type": "terminal", "id": "ag", "ptyId": "", "agentId": "claude", "agentHandle": "Agent One" }
        });
        store
            .update_tab(&web.tabs[0].id, TabUpdate { layout_json: Some(layout.to_string()), ..Default::default() })
            .unwrap();
        let me = Caller { workspace_id: api.workspace.id.clone(), ..caller("a") };
        let web_id = web.workspace.id.clone();
        let v = workspace_listing(&store, &me, &|ws| ws == web_id).unwrap();
        let list = v["workspaces"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["name"], "api");
        assert_eq!(list[0]["self"], true);
        assert_eq!(list[0]["open"], false);
        assert_eq!(list[1]["open"], true);
        // Numbered in tree order, like the Window does: the shell is p1.
        assert_eq!(list[1]["agents"], json!([{ "pane": "p2", "handle": "Agent One", "agent": "claude" }]));
    }

    #[test]
    fn workspace_never_reaches_another_profile() {
        use crate::workspace_store::WorkspaceStore;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        conn.execute("INSERT INTO profiles (id, name, position) VALUES ('p2', 'Other', 1)", []).unwrap();
        let store = WorkspaceStore::new(conn);
        const PID: &str = "00000000-0000-0000-0000-000000000001";
        let api = store.create("api", "/src/api", PID).unwrap();
        let web = store.create("web", "/src/web", PID).unwrap();
        let secret = store.create("secret", "/src/secret", "p2").unwrap();
        // Same name in the other Profile: neither picked nor ambiguous.
        store.create("web", "/src/other-web", "p2").unwrap();
        let me = Caller { workspace_id: api.workspace.id.clone(), ..caller("a") };
        assert_eq!(workspace_in_profile(&store, &me, "web").ok().map(|w| w.id), Some(web.workspace.id.clone()));
        // By name, by id and by folder, the other Profile's Workspace is
        // unknown, as if it did not exist.
        for name in ["secret", secret.workspace.id.as_str(), "/src/secret"] {
            let Err(answer) = workspace_in_profile(&store, &me, name) else {
                panic!("{name} reached another Profile");
            };
            let body: Value = serde_json::from_str(&answer.body).unwrap();
            assert_eq!(body["error"]["code"], json!("not_found"), "{name}");
        }
        // And from the other side.
        let them = Caller { workspace_id: secret.workspace.id.clone(), ..caller("b") };
        assert!(workspace_in_profile(&store, &them, "api").is_err());
    }

    #[test]
    fn tab_help() {
        let Ok(Parsed::Help(text)) = parse_args(&["tab".to_string()]) else {
            panic!("tab alone is help");
        };
        assert!(text.contains("abundio tab rename"));
        let Ok(Parsed::Help(all)) = parse_args(&[]) else { panic!() };
        assert!(all.contains("Tabs:") && all.contains("--tab-name"));
    }

    #[test]
    fn agent_start() {
        assert_eq!(
            req(&["agent", "start", "--kind", "codex", "--handle", "reviewer", "--prompt", "hi", "--", "--model", "x"]),
            Request::AgentStart {
                handle: Some("reviewer".into()),
                kind: "codex".into(),
                prompt: Some("hi".into()),
                direction: None,
                args: vec!["--model".into(), "x".into()],
                focus: false,
                tab: false,
                tab_name: None,
            }
        );
        assert!(matches!(
            req(&["agent", "start", "--kind", "codex", "--focus"]),
            Request::AgentStart { focus: true, .. }
        ));
        assert!(matches!(
            req(&["agent", "start", "--kind", "codex", "--tab", "--tab-name", "  Review  "]),
            Request::AgentStart { tab: true, tab_name: Some(ref n), .. } if n == "Review"
        ));
        assert!(matches!(
            req(&["agent", "start", "--kind", "codex", "--tab"]),
            Request::AgentStart { tab: true, tab_name: None, .. }
        ));
        assert!(usage_err(&["agent", "start", "--kind", "codex", "--tab-name", "x"]).contains("needs --tab"));
        assert!(usage_err(&["agent", "start", "--kind", "codex", "--tab", "--direction", "down"])
            .contains("--direction is for a split"));
        assert!(usage_err(&["agent", "start", "--kind", "codex", "--tab", "--tab-name", " "]).contains("empty"));
        assert!(usage_err(&["agent", "start"]).contains("--kind is required"));
        assert!(usage_err(&["agent", "start", "--kind", "codex", "--handle", "p1"]).contains("not a valid Agent handle"));
        assert!(usage_err(&["agent", "start", "--kind", "codex", "--", "a\u{1b}b"]).contains("control characters"));
    }

    #[test]
    fn agent_args_one_by_one_work_without_a_double_dash() {
        // PowerShell drops a bare `--` before the script sees it.
        let args = |r: Request| match r {
            Request::AgentStart { args, .. } => args,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            args(req(&["agent", "start", "--agent-arg", "--model", "--kind", "codex", "--agent-arg", "o3"])),
            vec!["--model".to_string(), "o3".to_string()]
        );
        // Both together: the --agent-arg ones first, then the rest after `--`.
        assert_eq!(
            args(req(&["agent", "start", "--kind", "codex", "--agent-arg", "-a", "--", "-b"])),
            vec!["-a".to_string(), "-b".to_string()]
        );
        assert!(usage_err(&["agent", "start", "--kind", "codex", "--agent-arg"]).contains("needs a value"));
        assert!(usage_err(&["agent", "start", "--kind", "codex", "--agent-arg", "a\u{7}"]).contains("control characters"));
        // Only `agent start` takes it.
        assert!(usage_err(&["pane", "split", "--agent-arg", "x"]).contains("unknown option"));
        // Not mistaken for Abundio's own --workspace.
        let (ws, rest) =
            split_workspace(&argv(&["agent", "start", "--kind", "codex", "--agent-arg", "--workspace", "--agent-arg", "x"]))
                .unwrap();
        assert_eq!(ws, None);
        let Ok(Parsed::Request(r)) = parse_args(&rest) else { panic!() };
        assert_eq!(args(r), vec!["--workspace".to_string(), "x".to_string()]);
    }

    #[test]
    fn agent_prompt_defaults_and_timeouts() {
        assert_eq!(
            req(&["agent", "prompt", "reviewer", "Review it"]),
            Request::AgentPrompt { target: Target::Handle("reviewer".into()), text: "Review it".into(), wait: false, timeout_ms: None }
        );
        assert_eq!(
            req(&["agent", "prompt", "p2", "go", "--wait"]),
            Request::AgentPrompt { target: Target::Pane(2), text: "go".into(), wait: true, timeout_ms: Some(DEFAULT_WAIT_TIMEOUT_MS) }
        );
        assert_eq!(
            req(&["agent", "prompt", "p2", "go", "--wait", "--timeout", "0"]),
            Request::AgentPrompt { target: Target::Pane(2), text: "go".into(), wait: true, timeout_ms: None }
        );
        assert!(usage_err(&["agent", "prompt", "p2", "go", "--timeout", "5"]).contains("needs --wait"));
        assert!(usage_err(&["agent", "prompt", "p2", ""]).contains("empty"));
        assert!(usage_err(&["agent", "prompt", "p2", "go", "--wait", "--timeout", "soon"]).contains("milliseconds"));
    }

    #[test]
    fn agent_wait_send_keys_rename() {
        assert_eq!(
            req(&["agent", "wait", "reviewer", "--until", "waiting", "--timeout", "1000"]),
            Request::AgentWait { target: Target::Handle("reviewer".into()), until: Until::Waiting, timeout_ms: Some(1000) }
        );
        assert_eq!(
            req(&["agent", "wait", "p1"]),
            Request::AgentWait { target: Target::Pane(1), until: Until::Settled, timeout_ms: Some(DEFAULT_WAIT_TIMEOUT_MS) }
        );
        assert!(usage_err(&["agent", "wait", "p1", "--until", "done"]).contains("--until"));
        assert_eq!(
            req(&["agent", "send-keys", "p1", "esc", "ctrl+c"]),
            Request::AgentSendKeys { target: Target::Pane(1), keys: vec!["esc".into(), "ctrl+c".into()] }
        );
        assert!(usage_err(&["agent", "send-keys", "p1", "esc", "ctrl+1"]).contains("unknown key"));
        assert!(usage_err(&["agent", "send-keys", "p1"]).starts_with("usage:"));
        assert_eq!(
            req(&["agent", "rename", "p1", "reviewer"]),
            Request::AgentRename { target: Target::Pane(1), handle: Some("reviewer".into()) }
        );
        assert_eq!(req(&["agent", "rename", "reviewer"]), Request::AgentRename { target: Target::Handle("reviewer".into()), handle: None });
        assert!(usage_err(&["agent", "rename", "p1", "Bad.Name"]).contains("not a valid"));
        // Capitals and spaces are fine now (ADR-0055); stored trimmed.
        assert_eq!(
            req(&["agent", "rename", "p1", " Agent  Two "]),
            Request::AgentRename { target: Target::Pane(1), handle: Some("Agent Two".into()) }
        );
    }

    #[test]
    fn keys() {
        for k in ["enter", "esc", "shift+tab", "ctrl+c", "pagedown"] {
            assert!(valid_key(k), "{k}");
        }
        for k in ["ctrl+", "ctrl+C", "ctrl+ab", "alt+x", "ESC", ""] {
            assert!(!valid_key(k), "{k}");
        }
    }

    #[test]
    fn requests_serialise_with_an_op_tag() {
        let v = serde_json::to_value(req(&["agent", "prompt", "p2", "go", "--wait"])).unwrap();
        assert_eq!(v["op"], "agent.prompt");
        assert_eq!(v["target"], json!({ "kind": "pane", "value": 2 }));
        assert_eq!(v["timeoutMs"], json!(DEFAULT_WAIT_TIMEOUT_MS));
        let v = serde_json::to_value(req(&["agent", "send-keys", "reviewer", "esc"])).unwrap();
        assert_eq!(v["op"], "agent.sendKeys");
        assert_eq!(v["target"], json!({ "kind": "handle", "value": "reviewer" }));
    }

    #[test]
    fn retries_of_mutating_calls_are_marked() {
        assert!(!is_mutating(&Request::PaneList));
        assert!(!is_mutating(&req(&["agent", "wait", "p1"])));
        assert!(is_mutating(&req(&["pane", "run", "p1", "ls"])));
        assert!(is_mutating(&req(&["agent", "prompt", "p1", "go"])));
    }

    #[test]
    fn nul_separated_arguments() {
        assert_eq!(split_nul_args(b"").unwrap(), Vec::<String>::new());
        assert_eq!(split_nul_args(b"pane\0list\0").unwrap(), argv(&["pane", "list"]));
        // An empty argument survives.
        assert_eq!(split_nul_args(b"a\0\0b\0").unwrap(), argv(&["a", "", "b"]));
        // A newline inside one argument stays inside it.
        assert_eq!(split_nul_args(b"agent\0prompt\0p1\0line1\nline2\0").unwrap()[3], "line1\nline2");
        assert!(split_nul_args(&[0xff, 0]).is_err());
    }

    #[test]
    fn window_replies_become_answers() {
        let ok = answer_from_reply(json!({ "result": { "panes": [] } }));
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body, r#"{"panes":[]}"#);
        let err = answer_from_reply(json!({ "error": { "code": "busy", "message": "Waiting" } }));
        assert_eq!(err.status, 409);
        assert!(err.body.contains(r#""code":"busy""#));
    }

    #[test]
    fn the_setting_defaults_to_on() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let store = crate::workspace_store::WorkspaceStore::new(conn);
        assert!(enabled(&store));
        store.set_setting(SETTING_KEY, "0").unwrap();
        assert!(!enabled(&store));
        store.set_setting(SETTING_KEY, "1").unwrap();
        assert!(enabled(&store));
    }
}
