//! Agent control calls that start, open, close and remove things, carried
//! out by the Host itself (ADR-0100): `pane split`, `agent start`, `tab new`,
//! `pane close`, `worktree new`/`remove` and `workspace add`/`close`/`remove`.
//! None of them needs an app to be connected, and none waits for one that
//! is, but for the three seconds a close gives connected Clients to say they
//! hold unsaved text.
//!
//! A port of what the Window's `handleControlRequest.ts` did, with its
//! answers and error codes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use serde_json::{json, Map, Value};

use crate::agent_defs::AgentDef;
use crate::control_host::{apply_from_rust, owned_panes, send_layout_changed, HostLive, HostEffects};
use crate::control_local::{
    clean_prompt_text, describe_agent, describe_pane, live_facts, load_scope, one_line, pane_label, resolve_target,
    with_effects, workspace_panes, CtlError, Pane, PaneDescription,
};
use crate::control_protocol::{AgentSpec, Caller, Direction, Request, Scope};
use crate::control_spawn::{self as spawn, err, Start};
use crate::event_sink::{ClientId, EventsExt};
use crate::host_api::Host;
use crate::layout_ops::LayoutOp;
use crate::pty_manager::TaskLaunch;
use crate::status_machine::{DotState, Mode};
use crate::workspace_store::WorkspaceWithTabs;

/// How long connected Clients have, together, to say they hold unsaved text.
pub const UNSAVED_LIMIT: Duration = Duration::from_secs(3);

/// How long a Container workspace's container has before an ordinary start
/// gives up, and before `worktree new` does (its container is always new).
const CONTAINER_LIMIT: Duration = Duration::from_secs(30);
const NEW_CONTAINER_LIMIT: Duration = Duration::from_secs(8 * 60);

/// Whether the Host carries out `request` here.
pub fn handles(request: &Request) -> bool {
    matches!(
        request,
        Request::PaneSplit { .. }
            | Request::PaneClose { .. }
            | Request::AgentStart { .. }
            | Request::TabNew { .. }
            | Request::WorktreeNew { .. }
            | Request::WorktreeRemove { .. }
            | Request::WorkspaceAdd { .. }
            | Request::WorkspaceClose { .. }
            | Request::WorkspaceRemove { .. }
    )
}

/// One call being carried out.
struct Work<'a> {
    host: &'a Host<'a>,
    caller: &'a Caller,
    workspace_id: &'a str,
    profile_id: String,
    cancel: &'a Receiver<Value>,
}

pub fn run(
    host: &Host<'_>,
    caller: &Caller,
    scope: &Scope,
    request: &Request,
    cancel: &Receiver<Value>,
) -> Result<Value, CtlError> {
    let profile_id = host
        .workspaces
        .profile_of(&scope.workspace_id)?
        .ok_or_else(|| err("not_found", "that Workspace is gone"))?;
    let w = Work { host, caller, workspace_id: &scope.workspace_id, profile_id, cancel };
    match request {
        Request::PaneSplit { direction, focus } => w.split(*direction, *focus),
        Request::TabNew { name, focus } => {
            let pane = w.open_tab(name.as_deref(), &NewPane::shell(caller))?;
            w.focus(*focus, &pane);
            to_value(w.describe(&pane)?)
        }
        Request::AgentStart { handle, kind, prompt, direction, args, focus, tab, tab_name } => {
            let start = AgentStart { handle, kind, prompt, direction, args, focus: *focus, tab: *tab, tab_name };
            w.start_agent(start)
        }
        Request::PaneClose { target } => {
            let live = HostLive { host };
            let at = load_scope(&live, caller, w.workspace_id)?;
            let pane = resolve_target(target, &at.panes, &at.numbers)?;
            if pane.id() == caller.pane_id {
                return Err(err("not_owner", "an Agent cannot close its own pane; exit instead"));
            }
            let effects = HostEffects { host, profile_id: &w.profile_id };
            with_effects(&effects, &at, pane, "act", || close_pane(host, w.workspace_id, &w.profile_id, pane))?;
            Ok(json!({ "pane": pane_label(at.numbers.get(pane.id()).copied().unwrap_or(0)), "closed": true }))
        }
        Request::WorktreeNew { branch, agent, focus } => w.new_worktree(branch, agent.as_ref(), *focus),
        Request::WorktreeRemove { name, force, workspace_id, primary_cwd, folder, branch } => {
            w.refuse_live_work(name, std::slice::from_ref(workspace_id), *force, "removing")?;
            crate::worktree_removals::run(host, workspace_id, primary_cwd, folder).map_err(remove_failed)?;
            Ok(json!({ "workspace": name, "folder": folder, "branch": branch }))
        }
        Request::WorkspaceAdd { folder, name, other_profiles } => w.add_workspace(folder, name.as_deref(), other_profiles),
        Request::WorkspaceClose { force, .. } => w.close_workspace(*force),
        Request::WorkspaceRemove { name, force, ids, container_ids } => {
            w.remove_workspaces(name, *force, ids, container_ids)
        }
        _ => Err(err("internal", "not a call the Host carries out here")),
    }
}

fn to_value(p: PaneDescription) -> Result<Value, CtlError> {
    serde_json::to_value(p).map_err(|e| err("internal", e.to_string()))
}

/// A reply with a crowded Tab's `hint`, when there is one.
fn with_hint(mut reply: Value, hint: Option<String>) -> Value {
    if let Some(hint) = hint {
        reply["hint"] = json!(hint);
    }
    reply
}

/// The pane a call makes, before it has a terminal.
struct NewPane {
    id: String,
    fields: Map<String, Value>,
    task: Option<TaskLaunch>,
    agent_id: Option<String>,
}

impl NewPane {
    fn plain() -> Self {
        NewPane { id: uuid::Uuid::new_v4().to_string(), fields: Map::new(), task: None, agent_id: None }
    }

    fn shell(caller: &Caller) -> Self {
        let mut pane = NewPane::plain();
        pane.fields.insert("spawnedBy".into(), json!(caller.pane_id));
        pane
    }

    fn agent(caller: &Caller, agent_id: &str, argv: Vec<String>, handle: Option<&str>) -> Self {
        let mut pane = NewPane::shell(caller);
        if let Some(h) = handle {
            pane.fields.insert("agentHandle".into(), json!(h));
        }
        pane.runs(agent_id, argv);
        pane
    }

    /// It starts `agent_id` with `argv`.
    fn runs(&mut self, agent_id: &str, argv: Vec<String>) {
        self.fields.insert("agentId".into(), json!(agent_id));
        self.task = Some(TaskLaunch { argv, setup: None, fallback: None, fallback_within_secs: None });
        self.agent_id = Some(agent_id.to_string());
    }

    fn node(&self) -> Value {
        let mut node = self.fields.clone();
        node.insert("type".into(), json!("terminal"));
        node.insert("id".into(), json!(self.id));
        node.insert("ptyId".into(), json!(""));
        Value::Object(node)
    }
}

/// A pane and the Tab it is in.
struct Placed {
    workspace_id: String,
    tab_id: String,
    pane_id: String,
}

/// Starts panes for one Profile, for an Agent's call or for a **Run** of a
/// Repeating task (ADR-0103): one way to do it, with or without an app.
pub(crate) struct Starter<'a> {
    pub host: &'a Host<'a>,
    pub profile_id: &'a str,
    /// The Client the terminal counts as (`control_spawn::owner_label`).
    pub owner: &'a str,
    pub size: (u16, u16),
    pub cancel: &'a Receiver<Value>,
}

impl Starter<'_> {
    fn start(
        &self,
        workspace_id: &str,
        pane: &NewPane,
        cwd: Option<&str>,
        typed: Option<String>,
        replaces: Option<&str>,
        place: impl FnOnce() -> Result<(), CtlError>,
    ) -> Result<String, CtlError> {
        spawn::await_container(self.host, workspace_id, CONTAINER_LIMIT, self.cancel)?;
        spawn::start(
            self.host,
            Start {
                workspace_id,
                pane_id: &pane.id,
                cwd,
                size: self.size,
                owner: self.owner,
                task: pane.task.clone(),
                agent_id: pane.agent_id.as_deref(),
                typed,
                replaces,
            },
            place,
        )
    }

    fn open_tab(&self, workspace_id: &str, name: Option<&str>, pane: &NewPane) -> Result<Placed, CtlError> {
        let store = self.host.workspaces;
        let name = match name {
            Some(n) => n.to_string(),
            None => next_tab_name(&store.list_tabs(workspace_id)?.into_iter().map(|t| t.name).collect::<Vec<_>>()),
        };
        let tab_id = std::cell::RefCell::new(None::<String>);
        let started = self.start(workspace_id, pane, None, None, None, || {
            let tab = store.create_tab_with(workspace_id, &name, &pane.node().to_string())?;
            *tab_id.borrow_mut() = Some(tab.id);
            Ok(())
        });
        let tab_id = tab_id.into_inner();
        let undo = |e: CtlError| {
            if let Some(id) = &tab_id {
                self.host.layouts.forget(id);
                let _ = store.delete_tab(id);
            }
            e
        };
        let pty = started.map_err(undo)?;
        let tab_id = tab_id.clone().ok_or_else(|| err("internal", "the new Tab has no pane"))?;
        spawn::publish_pty(self.host, &tab_id, &pane.id, &pty)?;
        tabs_changed(self.host, workspace_id, self.profile_id);
        Ok(Placed { workspace_id: workspace_id.to_string(), tab_id, pane_id: pane.id.clone() })
    }

    /// `def` started as `argv` in a new background Tab called `name`, in the
    /// pane `pane_id`. Its PTY.
    pub fn agent_in_new_tab(
        &self,
        workspace_id: &str,
        pane_id: &str,
        name: &str,
        def: &AgentDef,
        argv: Vec<String>,
    ) -> Result<String, CtlError> {
        let mut pane = NewPane::plain();
        pane.id = pane_id.to_string();
        pane.runs(&def.id, argv);
        let placed = self.open_tab(workspace_id, Some(name), &pane)?;
        self.pty_of_named(&placed.workspace_id, &placed.pane_id, def)
    }

    /// `def` started as `argv` in `at`, in place of what runs there now, with
    /// a fresh session. Its PTY.
    pub fn agent_in_pane(
        &self,
        workspace_id: &str,
        at: &Pane,
        def: &AgentDef,
        argv: Vec<String>,
    ) -> Result<String, CtlError> {
        let mut pane = NewPane::plain();
        pane.id = at.id().to_string();
        pane.runs(&def.id, argv);
        let mut unset = vec!["agentSessionId".to_string()];
        // Another Agent's name says the wrong thing.
        if at.str("agentId") != Some(def.id.as_str()) {
            unset.push("agentHandle".into());
        }
        let patch = LayoutOp::Patch { id: pane.id.clone(), set: pane.fields.clone(), unset };
        let old = self.host.ptys.pty_of_pane(at.id());
        let pty = self.start(workspace_id, &pane, at.str("cwd"), None, old.as_deref(), || {
            spawn::edit_quietly(self.host, &at.tab_id, &|_| vec![patch.clone()]).map(|_| ())
        })?;
        if let Some(old) = old.filter(|old| *old != pty) {
            self.host.status.remove(&old);
        }
        spawn::publish_pty(self.host, &at.tab_id, at.id(), &pty)?;
        self.pty_of_named(workspace_id, at.id(), def)
    }

    fn pty_of_named(&self, workspace_id: &str, pane_id: &str, def: &AgentDef) -> Result<String, CtlError> {
        let pane = spawn::find_pane(self.host, workspace_id, pane_id)
            .ok_or_else(|| err("not_found", "the new pane closed again"))?;
        name_agent(self.host, workspace_id, &pane, def)?;
        Ok(pane.pty_id().unwrap_or("").to_string())
    }
}

fn tabs_changed(host: &Host<'_>, workspace_id: &str, profile_id: &str) {
    crate::host_api::send_tabs_changed(
        host.workspaces,
        &host.clients.profiles(),
        host.events,
        None,
        workspace_id,
        profile_id,
    );
}

/// Give a pane without a handle its **Default handle** (ADR-0055).
fn name_agent(host: &Host<'_>, workspace_id: &str, pane: &Pane, def: &AgentDef) -> Result<(), CtlError> {
    if pane.str("agentHandle").is_some() {
        return Ok(());
    }
    let handle = host.handles.take_default(host.workspaces, workspace_id, pane.id(), def.prefix())?;
    let mut set = Map::new();
    set.insert("agentHandle".into(), json!(handle));
    let op = LayoutOp::Patch { id: pane.id().to_string(), set, unset: vec![] };
    apply_from_rust(host, &pane.tab_id, &[op])?;
    Ok(())
}

struct AgentStart<'a> {
    handle: &'a Option<String>,
    kind: &'a str,
    prompt: &'a Option<String>,
    direction: &'a Option<Direction>,
    args: &'a [String],
    focus: bool,
    tab: bool,
    tab_name: &'a Option<String>,
}

/// An Agent ready to be started: checked, its hooks registered.
struct ReadyAgent {
    def: AgentDef,
    argv: Vec<String>,
}

impl Work<'_> {
    fn home(&self) -> bool {
        self.workspace_id == self.caller.workspace_id
    }

    fn size(&self) -> (u16, u16) {
        self.host.ptys.size_of(&self.caller.pty_id).unwrap_or(spawn::DEFAULT_SIZE)
    }

    fn owner(&self) -> Result<String, CtlError> {
        spawn::owner_label(self.host, &self.profile_id, &self.caller.window_label)
    }

    /// `--focus`: the Client the caller's own terminal belongs to shows the
    /// new pane. With none connected there is nobody to move.
    fn focus(&self, focus: bool, pane: &Placed) {
        if !focus {
            return;
        }
        let clients = spawn::connected(self.host, &self.profile_id);
        let Some(client) = self.host.control.pick_client(&clients, &self.caller.window_label) else { return };
        self.host.events.to_client(
            &ClientId(client),
            "agent-control-effect",
            json!({
                "type": "focus", "workspaceId": pane.workspace_id, "tabId": pane.tab_id, "paneId": pane.pane_id,
            }),
        );
    }

    fn describe(&self, pane: &Placed) -> Result<PaneDescription, CtlError> {
        let live = HostLive { host: self.host };
        let scope = load_scope(&live, self.caller, &pane.workspace_id)?;
        let found = scope
            .panes
            .iter()
            .find(|p| p.id() == pane.pane_id)
            .ok_or_else(|| err("not_found", "the new pane closed again"))?;
        Ok(describe_pane(&scope, found, &live_facts(&live, found)))
    }

    /// Start `pane`'s terminal, `place` writing it into the layout first.
    fn start(
        &self,
        workspace_id: &str,
        pane: &NewPane,
        typed: Option<String>,
        place: impl FnOnce() -> Result<(), CtlError>,
    ) -> Result<String, CtlError> {
        crate::repeating_control::note_started(self.host, self.caller, &pane.id)?;
        self.starter(&self.owner()?).start(workspace_id, pane, None, typed, None, place)
    }

    fn starter<'s>(&'s self, owner: &'s str) -> Starter<'s> {
        Starter { host: self.host, profile_id: &self.profile_id, owner, size: self.size(), cancel: self.cancel }
    }

    /// A Tab at the end of the Tab bar with `pane` in it, running. The
    /// user's view does not change.
    fn open_tab(&self, name: Option<&str>, pane: &NewPane) -> Result<Placed, CtlError> {
        self.open_tab_in(self.workspace_id, name, pane)
    }

    fn open_tab_in(&self, workspace_id: &str, name: Option<&str>, pane: &NewPane) -> Result<Placed, CtlError> {
        crate::repeating_control::note_started(self.host, self.caller, &pane.id)?;
        self.starter(&self.owner()?).open_tab(workspace_id, name, pane)
    }

    fn tabs_changed(&self, workspace_id: &str) {
        tabs_changed(self.host, workspace_id, &self.profile_id);
    }

    /// Split the caller's own pane.
    fn split_caller(&self, direction: Option<Direction>, pane: &NewPane) -> Result<(Placed, Option<String>), CtlError> {
        let Some(own) = spawn::find_pane(self.host, &self.caller.workspace_id, &self.caller.pane_id) else {
            if self.caller.is_outside() {
                return Err(err(
                    "unsupported",
                    "you have no pane on this Host to split beside; start it in a new Tab instead (agent start --tab)",
                ));
            }
            return Err(err("not_found", "your pane is no longer open"));
        };
        let (cols, rows) = self.size();
        let side = direction.unwrap_or(if cols >= 2 * rows { Direction::Right } else { Direction::Down });
        let along = if matches!(side, Direction::Right) { "vertical" } else { "horizontal" };
        let split_id = uuid::Uuid::new_v4().to_string();
        let hint = {
            let tabs = self.host.workspaces.list_tabs(self.workspace_id)?;
            let there = workspace_panes(&tabs).iter().filter(|p| p.tab_id == own.tab_id).count();
            crowd_hint(there, cols, rows, side)
        };
        let ops = |layout: &Value| -> Vec<LayoutOp> {
            let Some(target) = node_of(layout, own.id()) else { return Vec::new() };
            vec![LayoutOp::Replace {
                id: own.id().to_string(),
                node: json!({
                    "type": "split", "id": split_id, "direction": along, "ratio": 0.5,
                    "first": target, "second": pane.node(),
                }),
            }]
        };
        let started = self.start(self.workspace_id, pane, None, || {
            if spawn::edit_quietly(self.host, &own.tab_id, &ops)? {
                Ok(())
            } else {
                Err(err("not_found", "your pane is no longer open"))
            }
        });
        let pty = match started {
            Ok(pty) => pty,
            Err(e) => {
                // A pane with no terminal is not left behind.
                let _ = self.host.layouts.edit(
                    self.host.workspaces,
                    &own.tab_id,
                    &|layout| without_pane(layout, &pane.id).map(|l| vec![LayoutOp::Set { layout: l }]).unwrap_or_default(),
                    &|id| self.host.ptys.is_live(id),
                );
                return Err(e);
            }
        };
        spawn::publish_pty(self.host, &own.tab_id, &pane.id, &pty)?;
        let placed =
            Placed { workspace_id: self.workspace_id.to_string(), tab_id: own.tab_id.clone(), pane_id: pane.id.clone() };
        Ok((placed, hint))
    }

    fn split(&self, direction: Option<Direction>, focus: bool) -> Result<Value, CtlError> {
        let pane = NewPane::shell(self.caller);
        // In another Workspace there is no caller pane to split, and its
        // layout is not the caller's to rearrange: a Tab of its own instead.
        let (placed, hint) =
            if self.home() { self.split_caller(direction, &pane)? } else { (self.open_tab(None, &pane)?, None) };
        self.focus(focus, &placed);
        Ok(with_hint(to_value(self.describe(&placed)?)?, hint))
    }

    /// Everything about an Agent that can be refused before anything is made.
    fn ready_agent(
        &self,
        kind: &str,
        prompt: Option<&str>,
        extra: &[String],
        handle: Option<&str>,
        pane_id: &str,
    ) -> Result<ReadyAgent, CtlError> {
        let (def, argv) = spawn::agent_argv(self.host, kind, prompt, extra)?;
        spawn::check_shell(self.host)?;
        if let Some(handle) = handle {
            let checked = self.host.handles.check(self.host.workspaces, self.workspace_id, pane_id, handle)?;
            if let crate::agent_names::HandleCheck::Refused { code, message, .. } = checked {
                return Err(err(code, message));
            }
        }
        spawn::ensure_hooks(self.host, &def.id);
        Ok(ReadyAgent { def, argv })
    }

    fn start_agent(&self, r: AgentStart<'_>) -> Result<Value, CtlError> {
        let prompt = r.prompt.as_deref().map(clean_prompt_text);
        // Refused before the caller's Tab changes.
        let own_pane = uuid::Uuid::new_v4().to_string();
        let ready = self.ready_agent(r.kind, prompt.as_deref(), r.args, r.handle.as_deref(), &own_pane)?;
        let mut pane = NewPane::agent(self.caller, &ready.def.id, ready.argv, r.handle.as_deref());
        // The id the name was checked, and is held, for.
        pane.id = own_pane;
        let (placed, hint) = if r.tab || !self.home() {
            let name = r.tab_name.clone().unwrap_or_else(|| tab_name_for(prompt.as_deref(), r.handle.as_deref(), &ready.def));
            (self.open_tab(Some(&name), &pane)?, None)
        } else {
            self.split_caller(*r.direction, &pane)?
        };
        self.focus(r.focus, &placed);
        Ok(with_hint(describe_agent(&self.agent_is_up(&placed, &ready.def)?), hint))
    }

    /// The Agent started in `pane` runs, and has a handle: as `agent list`
    /// shows it.
    fn agent_is_up(&self, pane: &Placed, def: &AgentDef) -> Result<PaneDescription, CtlError> {
        let node = spawn::find_pane(self.host, &pane.workspace_id, &pane.pane_id)
            .ok_or_else(|| err("not_found", "the new pane closed again"))?;
        spawn::await_agent(self.host, node.pty_id().unwrap_or(""), self.cancel)?;
        name_agent(self.host, &pane.workspace_id, &node, def)?;
        self.describe(pane)
    }

    // ── Worktrees ──

    fn new_worktree(&self, branch: &str, spec: Option<&AgentSpec>, focus: bool) -> Result<Value, CtlError> {
        let host = self.host;
        // Nothing is made for a desktop Window that is no longer there.
        self.owner()?;
        let no_repo = || {
            err(
                "unsupported",
                "this Workspace is not in a git repository whose main worktree is a Workspace of this Profile",
            )
        };
        let root = host.workspaces.root_folder(self.workspace_id)?.ok_or_else(no_repo)?;
        let primary_id = spawn::main_worktree(host, self.workspace_id, &root).ok_or_else(no_repo)?;
        let primary = host
            .workspaces
            .list_work(&self.profile_id)?
            .into_iter()
            .find(|w| w.workspace.id == primary_id)
            .ok_or_else(no_repo)?
            .workspace;
        let worktrees = crate::worktree_commands::list_repo_worktrees(primary.root_folder.clone()).unwrap_or_default();
        if let Some(used) = worktrees.iter().find(|e| e.branch.as_deref() == Some(branch)) {
            return Err(err(
                "branch_in_use",
                format!("the branch \"{branch}\" is already checked out in {}", used.path),
            ));
        }
        let folder = worktree_folder(Path::new(&primary.root_folder), branch);
        let own_pane = uuid::Uuid::new_v4().to_string();
        let prompt = spec.and_then(|s| s.prompt.as_deref()).map(clean_prompt_text);
        let ready = match spec {
            Some(s) => Some(self.ready_agent(&s.kind, prompt.as_deref(), &s.args, s.handle.as_deref(), &own_pane)?),
            None => None,
        };

        // A Workspace left from an earlier worktree here, its folder gone: it
        // is used again, and never deleted if this fails.
        let had = workspace_at(host, &self.profile_id, &folder.to_string_lossy()).map(|w| w.workspace.id);
        let entry = crate::git_libgit2::add_worktree(&primary.root_folder, branch, &folder.to_string_lossy()).map_err(|e| {
            let why = e.to_string();
            let code = if why.to_lowercase().contains("exist") { "exists" } else { "internal" };
            err(code, format!("could not create the worktree: {why}"))
        })?;
        let mut made: Option<String> = None;
        let setup: Vec<String> =
            primary.worktree_setup_commands.lines().map(one_line).filter(|l| !l.is_empty()).collect();
        let started = self.fill_worktree(&entry.path, &primary_id, &setup, spec, prompt.as_deref(), ready.as_ref(), &mut made);
        // The name was held under an id of its own: the Workspace's first pane
        // may be used, whose id was not known yet. It is in the layout by now.
        host.handles.release(&own_pane);
        let (ws, placed) = match started {
            Ok(done) => done,
            Err(e) => return Err(self.undo_worktree(&primary.root_folder, &entry.path, made, had, e)),
        };
        let mut reply = json!({ "workspace": ws.workspace.name, "folder": ws.workspace.root_folder, "branch": branch });
        if let Some(placed) = &placed {
            self.focus(focus, placed);
        } else if focus {
            if let Some(p) = workspace_panes(&ws.tabs).first() {
                let at = Placed { workspace_id: ws.workspace.id.clone(), tab_id: p.tab_id.clone(), pane_id: p.id().into() };
                self.focus(true, &at);
            }
        }
        if let (Some(placed), Some(ready)) = (&placed, &ready) {
            reply["agent"] = describe_agent(&self.agent_is_up(placed, &ready.def)?);
        }
        Ok(reply)
    }

    /// The new worktree's Workspace, open, its Agent (or its setup) started.
    /// `made` is set once a Workspace was made for it here.
    #[allow(clippy::too_many_arguments)]
    fn fill_worktree(
        &self,
        path: &str,
        primary_id: &str,
        setup: &[String],
        spec: Option<&AgentSpec>,
        prompt: Option<&str>,
        ready: Option<&ReadyAgent>,
        made: &mut Option<String>,
    ) -> Result<(WorkspaceWithTabs, Option<Placed>), CtlError> {
        let host = self.host;
        let (ws, new) = adopt_folder(host, &self.profile_id, path)?;
        let id = ws.workspace.id.clone();
        if new {
            *made = Some(id.clone());
        }
        let was_open = !new && in_use(host, &id);
        // A worktree of a Container workspace gets a container of its own
        // (ADR-0072), before anything starts in it.
        if was_open && !host.workspaces.container_enabled(&id)? {
            let boxed = |ws: &str| host.workspaces.container_enabled(ws).unwrap_or(true);
            if boxed(&self.caller.workspace_id) || boxed(primary_id) {
                return Err(err(
                    "internal",
                    "that worktree's Workspace is open and runs on the Host, so an Agent in a container cannot start there",
                ));
            }
        } else {
            host.containers.inherit(&id, primary_id, Some(&self.caller.workspace_id)).map_err(|e| {
                err("container", format!("The worktree's workspace could not be made a container ({e})."))
            })?;
        }
        spawn::await_container(host, &id, NEW_CONTAINER_LIMIT, self.cancel)?;

        let pane = match (ready, spec) {
            (Some(ready), Some(spec)) => {
                let mut pane = NewPane::agent(self.caller, &ready.def.id, ready.argv.clone(), spec.handle.as_deref());
                if let (Some(task), false) = (pane.task.as_mut(), setup.is_empty()) {
                    task.setup = Some(setup.join("\n"));
                }
                Some((pane, tab_name_for(prompt, spec.handle.as_deref(), &ready.def)))
            }
            _ => None,
        };
        let placed = match pane {
            // Somebody works there already: a Tab of its own.
            Some((mut pane, name)) if was_open => {
                if let Some(task) = pane.task.as_mut() {
                    task.setup = None;
                }
                Some(self.open_tab_in(&id, Some(&name), &pane)?)
            }
            Some((mut pane, name)) => {
                let first = workspace_panes(&ws.tabs).into_iter().next();
                match first {
                    Some(first) => {
                        pane.id = first.id().to_string();
                        host.workspaces.update_tab(
                            &first.tab_id,
                            crate::workspace_store::TabUpdate { name: Some(name), ..Default::default() },
                        )?;
                        // What the pane remembers of an Agent before this one.
                        let unset = ["agentSessionId", "agentHandle"]
                            .into_iter()
                            .filter(|k| !pane.fields.contains_key(*k))
                            .map(String::from)
                            .collect();
                        let patch = LayoutOp::Patch { id: pane.id.clone(), set: pane.fields.clone(), unset };
                        let pty = self.start(&id, &pane, None, || {
                            spawn::edit_quietly(host, &first.tab_id, &|_| vec![patch.clone()]).map(|_| ())
                        })?;
                        spawn::publish_pty(host, &first.tab_id, &pane.id, &pty)?;
                        self.tabs_changed(&id);
                        Some(Placed { workspace_id: id.clone(), tab_id: first.tab_id, pane_id: pane.id })
                    }
                    None => Some(self.open_tab_in(&id, Some(&name), &pane)?),
                }
            }
            // No Agent: its first shell runs the setup commands.
            None if !was_open && !setup.is_empty() => {
                if let Some(first) = workspace_panes(&ws.tabs).into_iter().next() {
                    let mut pane = NewPane::shell(self.caller);
                    pane.id = first.id().to_string();
                    let pty = self.start(&id, &pane, Some(setup.join("\r")), || Ok(()))?;
                    spawn::publish_pty(host, &first.tab_id, &pane.id, &pty)?;
                }
                None
            }
            None => None,
        };
        // Last, so a worktree that is taken back changes no Workspace it had.
        inherit_base_branch(host, &id, primary_id);
        spawn::announce_open(host, &self.profile_id, &id)?;
        let now = host.workspaces.list_work(&self.profile_id)?.into_iter().find(|w| w.workspace.id == id);
        Ok((now.unwrap_or(ws), placed))
    }

    /// `worktree new` failed after git made the worktree: nothing of it is
    /// kept. A folder that cannot be cleaned up is named in the error.
    /// `had`: the Workspace this folder had before; it stays, closed.
    fn undo_worktree(
        &self,
        primary: &str,
        path: &str,
        made: Option<String>,
        had: Option<String>,
        why: CtlError,
    ) -> CtlError {
        // A Workspace the user (or the worktree watcher) had is theirs, and
        // so is what runs in it.
        let ours = match &made {
            Some(_) => true,
            None => workspace_at(self.host, &self.profile_id, path)
                .is_none_or(|w| !is_open(self.host, &self.profile_id, &w.workspace.id)),
        };
        if !ours {
            return CtlError { message: format!("{}. The worktree is kept in {path}", why.message), ..why };
        }
        let mut left = Vec::new();
        if let Some(w) = workspace_at(self.host, &self.profile_id, path) {
            let id = &w.workspace.id;
            let ended = if had.as_ref() == Some(id) {
                crate::host_api::close_for_everyone(self.host, id)
            } else {
                crate::host_api::delete_workspace(self.host, None, id)
            };
            if let Err(e) = ended {
                left.push(format!("its Workspace could not be removed ({e})"));
            }
        }
        if let Err(e) = crate::git_libgit2::remove_worktree(primary, path) {
            left.push(format!("the folder {path} could not be removed ({e})"));
        }
        if left.is_empty() {
            return why;
        }
        CtlError { message: format!("{}. Left behind: {}", why.message, left.join("; ")), ..why }
    }

    // ── Workspaces ──

    fn add_workspace(&self, folder: &str, name: Option<&str>, other_profiles: &[String]) -> Result<Value, CtlError> {
        let host = self.host;
        let worktrees = crate::worktree_commands::list_repo_worktrees(folder.to_string()).unwrap_or_default();
        let focal = crate::control_protocol::focal_folder(Path::new(folder), &worktrees);
        let focal_text = focal.to_string_lossy().into_owned();
        let made = {
            let _making = host.control.making_workspace();
            let name = match name {
                Some(n) => n.to_string(),
                None => {
                    let name = crate::control_protocol::folder_name(&focal);
                    let clash = host
                        .workspaces
                        .list_work(&self.profile_id)?
                        .into_iter()
                        .find(|w| w.workspace.name.to_lowercase() == name.to_lowercase());
                    if let Some(c) = clash {
                        return Err(err(
                            "name_taken",
                            format!(
                                "a Workspace is already called {:?} (in {}); pick another name with --name",
                                c.workspace.name, c.workspace.root_folder
                            ),
                        ));
                    }
                    name
                }
            };
            crate::host_api::create_workspace(host, &name, &focal_text, &self.profile_id).map_err(add_error)?
        };
        let id = made.workspace.id.clone();

        // The Profile's switch puts it in the Profile container (ADR-0086).
        let mut note = None;
        let profile_name = host.profiles.list()?.into_iter().find(|p| p.id == self.profile_id).map(|p| p.name);
        let into = host
            .containers
            .profile_state(&self.profile_id, profile_name.as_deref().unwrap_or(""))
            .is_ok_and(|s| s.enabled);
        if into {
            match host.containers.join_profile(&id, false) {
                Ok(info) if info.needs_restart => {
                    note = Some("it joined the running Profile container, which does not see its folder yet: its terminals start once the user restarts that container; ask the user".to_string())
                }
                Ok(_) => {}
                Err(e) => note = Some(format!("it runs on the host, not in the Profile container: {e}")),
            }
        }
        // A linked worktree compares against its main worktree's base branch,
        // and so do its siblings, which take it from this one.
        if let Some(main) = spawn::main_worktree(host, &id, &focal_text) {
            inherit_base_branch(host, &id, &main);
        }
        // The repository's other worktrees come along, not opened (ADR-0017).
        let mut siblings = Vec::new();
        let real: Vec<_> = worktrees.iter().filter(|e| e.exists).collect();
        if real.len() >= 2 {
            for e in real.iter().filter(|e| Path::new(&e.path) != focal) {
                if let Some(name) = add_sibling(host, &self.profile_id, &e.path, &id) {
                    siblings.push(name);
                }
            }
        }
        spawn::announce_open(host, &self.profile_id, &id)?;

        let mut reply = json!({ "workspace": made.workspace.name, "folder": made.workspace.root_folder });
        if let Some(note) = note {
            reply["note"] = json!(note);
        }
        if !other_profiles.is_empty() {
            reply["otherProfiles"] = json!(other_profiles);
        }
        if !siblings.is_empty() {
            reply["worktrees"] = json!(siblings);
        }
        Ok(reply)
    }

    /// `workspace close` closes it for everyone: its terminals end, whoever
    /// has it open, and it leaves the restore list. The user's own closes
    /// keep the rules of ADR-0097.
    fn close_workspace(&self, force: bool) -> Result<Value, CtlError> {
        let host = self.host;
        let id = self.workspace_id;
        if id == self.caller.workspace_id && !self.caller.is_outside() {
            return Err(err("own_workspace", "you cannot close your own Workspace; that would stop you too"));
        }
        let name = host.workspaces.workspace_name(id)?.ok_or_else(|| err("not_found", "that Workspace is gone"))?;
        if !is_open(host, &self.profile_id, id) {
            return Ok(json!({ "workspace": name, "closed": true, "alreadyClosed": true }));
        }
        self.refuse_live_work(&name, &[id.to_string()], force, "closing")?;
        crate::host_api::close_for_everyone(host, id)?;
        spawn::tell(
            host,
            &self.profile_id,
            "workspaces-changed",
            &json!({ "profileId": self.profile_id, "closed": [id] }),
        );
        Ok(json!({ "workspace": name, "closed": true }))
    }

    fn remove_workspaces(
        &self,
        name: &str,
        force: bool,
        ids: &[String],
        container_ids: &[String],
    ) -> Result<Value, CtlError> {
        let host = self.host;
        if ids.is_empty() || (!self.caller.is_outside() && ids.contains(&self.caller.workspace_id)) {
            return Err(err("own_workspace", "you cannot remove your own Workspace; that would stop you too"));
        }
        self.refuse_live_work(name, ids, force, "removing")?;
        let (mut removed, mut boxed, mut failed, mut why) = (Vec::new(), Vec::new(), Vec::new(), None);
        for id in ids {
            let Some(name) = host.workspaces.workspace_name(id)? else { continue };
            match crate::host_api::delete_workspace(host, None, id) {
                Ok(()) => {
                    if container_ids.contains(id) {
                        boxed.push(name.clone());
                    }
                    removed.push(name);
                }
                Err(e) => {
                    failed.push(name);
                    why = Some(e);
                }
            }
        }
        if let (true, Some(e)) = (removed.is_empty(), why) {
            return Err(e.into());
        }
        let mut reply = json!({ "removed": removed });
        if !boxed.is_empty() {
            reply["containersRemoved"] = json!(boxed);
        }
        if !failed.is_empty() {
            reply["failed"] = json!(failed);
        }
        Ok(reply)
    }

    /// Refuse a close or removal the user would have been asked about: text
    /// a connected Client has not saved, always; live work, unless forced.
    fn refuse_live_work(&self, name: &str, ids: &[String], force: bool, doing: &str) -> Result<(), CtlError> {
        let unsaved = ask_unsaved(self.host, self.caller, &self.profile_id, ids)?;
        if !unsaved.is_empty() {
            return Err(err(
                "unsaved",
                format!(
                    "the Workspace {name:?} has unsaved edits ({}); ask the user to save or discard them. --force does not override this",
                    unsaved.join(", ")
                ),
            ));
        }
        // Looked at last: an Agent may have started a Turn meanwhile.
        let busy = live_work(self.host, ids)?;
        if force || busy.is_empty() {
            return Ok(());
        }
        Err(err(
            "busy",
            format!(
                "the Workspace {name:?} has live work ({}); {doing} stops it. Add --force only if the user asked",
                busy.join("; ")
            ),
        ))
    }
}

// ── Closing a pane ──

/// Close `pane` as the user would: its node goes (its Tab too when it was
/// the last pane), its terminal ends, and panes it owned become ordinary.
pub(crate) fn close_pane(host: &Host<'_>, workspace_id: &str, profile_id: &str, pane: &Pane) -> Result<(), CtlError> {
    let is_live = |id: &str| host.ptys.is_live(id);
    let last = std::cell::Cell::new(false);
    let gone = std::cell::Cell::new(false);
    let applied = host.layouts.edit(
        host.workspaces,
        &pane.tab_id,
        &|layout| {
            if node_of(layout, pane.id()).is_none() {
                gone.set(true);
                return Vec::new();
            }
            match without_pane(layout, pane.id()) {
                Some(layout) => vec![LayoutOp::Set { layout }],
                None => {
                    last.set(true);
                    Vec::new()
                }
            }
        },
        &is_live,
    )?;
    if gone.get() {
        return Err(err("not_found", "that pane is no longer open"));
    }
    if last.get() {
        // A Workspace always has a Tab.
        if host.workspaces.list_tabs(workspace_id)?.len() <= 1 {
            host.workspaces.create_tab(workspace_id, crate::workspace_store::FIRST_TAB_NAME)?;
        }
        host.layouts.forget(&pane.tab_id);
        host.workspaces.delete_tab(&pane.tab_id)?;
        crate::host_api::send_tabs_changed(
            host.workspaces,
            &host.clients.profiles(),
            host.events,
            None,
            workspace_id,
            profile_id,
        );
    } else {
        send_layout_changed(host, &applied);
    }
    // As the terminal is now: it may have been restarted since.
    let running = host.ptys.pty_of_pane(pane.id()).or_else(|| pane.pty_id().map(str::to_string));
    if let Some(pty) = running {
        host.status.remove(&pty);
        let _ = host.ptys.kill(&pty);
    }
    let _ = host.ptys.recordings.delete_log(pane.id());
    if let Some(now) = host.control.clear_pane(pane.id()) {
        crate::control_signals::changed(host, profile_id, &now);
    }
    release_owned(host, profile_id, pane.id());
    host.events.broadcast("agent-control-pane-closed", json!({ "paneId": pane.id() }));
    Ok(())
}

/// Every pane of the Profile that `owner` started becomes an ordinary one.
fn release_owned(host: &Host<'_>, profile_id: &str, owner: &str) {
    for w in host.workspaces.list(profile_id).unwrap_or_default() {
        for tab in &w.tabs {
            let Ok(tree) = serde_json::from_str::<Value>(&tab.layout_json) else { continue };
            let mut ids = Vec::new();
            owned_panes(&tree, &|by| by == owner, &mut ids);
            let ops: Vec<LayoutOp> = ids
                .into_iter()
                .map(|id| LayoutOp::Patch { id, set: Map::new(), unset: vec!["spawnedBy".into()] })
                .collect();
            if !ops.is_empty() {
                let _ = apply_from_rust(host, &tab.id, &ops);
            }
        }
    }
}

// ── Workspaces ──

/// Whether something runs in a Workspace or a Client has it open. One only
/// on the restore list does not count: nothing of it was started, for example
/// with reopening at start turned off, so a call to it opens it first.
pub fn in_use(host: &Host<'_>, workspace_id: &str) -> bool {
    host.ptys.control_tokens().window_for_workspace(workspace_id).is_some()
        || !host.holders.holders_of(workspace_id).is_empty()
}

/// Whether a Workspace is Opened in its Profile, with or without an app.
pub fn is_open(host: &Host<'_>, profile_id: &str, workspace_id: &str) -> bool {
    in_use(host, workspace_id)
        || host
            .workspaces
            .restore_set(profile_id)
            .is_ok_and(|s| s.opened.iter().any(|w| w == workspace_id))
}

fn workspace_at(host: &Host<'_>, profile_id: &str, folder: &str) -> Option<WorkspaceWithTabs> {
    use crate::workspace_folders::folder_key;
    let key = folder_key(Path::new(folder));
    host.workspaces
        .list_work(profile_id)
        .ok()?
        .into_iter()
        .find(|w| folder_key(Path::new(&w.workspace.root_folder)) == key)
}

/// The Profile's Workspace for `folder`: the one it has (the worktree
/// watcher may have been first), else a new one. `true`: made here.
fn adopt_folder(host: &Host<'_>, profile_id: &str, folder: &str) -> Result<(WorkspaceWithTabs, bool), CtlError> {
    let _making = host.control.making_workspace();
    if let Some(w) = workspace_at(host, profile_id, folder) {
        return Ok((w, false));
    }
    let name = crate::control_protocol::folder_name(Path::new(folder));
    Ok((crate::host_api::create_workspace(host, &name, folder, profile_id).map_err(add_error)?, true))
}

/// Another worktree of an added repository, as an unopened Workspace. Its
/// name, or `None` when it is there already or could not be added.
fn add_sibling(host: &Host<'_>, profile_id: &str, folder: &str, from: &str) -> Option<String> {
    let (ws, new) = adopt_folder(host, profile_id, folder)
        .map_err(|e| log::warn!("[control] the worktree {folder} was not added: {}", e.message))
        .ok()?;
    if !new {
        return None;
    }
    if let Err(e) = host.containers.inherit(&ws.workspace.id, from, None) {
        // A worktree of a Container workspace never runs on the Host.
        if host.workspaces.container_enabled(from).unwrap_or(true) {
            log::warn!("[control] the worktree {folder} was not added: {e}");
            let _ = crate::host_api::delete_workspace(host, None, &ws.workspace.id);
            return None;
        }
    }
    inherit_base_branch(host, &ws.workspace.id, from);
    Some(ws.workspace.name)
}

/// A new worktree's Workspace takes the base branch of its repository's main
/// one, once (`inheritBaseBranch` in the Window's store does the same).
/// Failing leaves it on Auto-detect, which is no reason to lose the worktree.
fn inherit_base_branch(host: &Host<'_>, id: &str, from: &str) {
    match host.workspaces.inherit_base_branch(id, from) {
        Ok(Some(base)) => host.git.set_base_branch(host.events.clone(), id, Some(base)),
        Ok(None) => {}
        Err(e) => log::warn!("[control] cannot save the base branch of {id}: {e}"),
    }
}

fn add_error(e: crate::error::AbundioError) -> CtlError {
    if let crate::error::AbundioError::FolderMissing(_) = &e {
        return err("folder_missing", e.to_string());
    }
    let message = e.to_string();
    if let Some((_, rest)) = message.split_once(crate::workspace_folders::FOLDER_TAKEN_CODE) {
        let why = rest.splitn(3, ':').nth(2).unwrap_or(rest).trim();
        return err("folder_taken", format!("{why}; work there with --workspace"));
    }
    if message.contains("Orchestrator's folder") {
        return err("orchestrator_folder", message);
    }
    err("internal", message)
}

fn remove_failed(e: crate::error::AbundioError) -> CtlError {
    let why = e.to_string();
    // On Windows a terminal standing in the folder keeps it from going.
    let hint = if why.contains("could not delete") {
        ". If a terminal there is using the folder, run `abundio workspace close` on it first, then try again. Part of the folder may already be deleted: a second try refused as \"state_unknown\" or \"uncommitted\" needs --force, which is safe here if nobody worked in it since"
    } else {
        ""
    };
    err("remove_failed", format!("{why}{hint}. The Workspace stays in the list"))
}

/// What live work the Workspaces `ids` have, as the refusal lists it.
fn live_work(host: &Host<'_>, ids: &[String]) -> Result<Vec<String>, CtlError> {
    let (mut working, mut waiting, mut commands) = (Vec::new(), Vec::new(), Vec::new());
    for id in ids {
        let panes = workspace_panes(&host.workspaces.list_tabs(id)?);
        let pane_ids: Vec<String> = panes.iter().map(|p| p.id().to_string()).collect();
        let numbers: std::collections::HashMap<String, u32> =
            host.workspaces.pane_numbers(id, &pane_ids)?.into_iter().collect();
        let prefix = if ids.len() > 1 {
            format!("{}: ", host.workspaces.workspace_name(id)?.unwrap_or_default())
        } else {
            String::new()
        };
        for p in &panes {
            let Some(pty) = p.pty_id().filter(|pty| host.ptys.is_live(pty)) else { continue };
            let Some(v) = host.status.view(pty) else { continue };
            let n = pane_label(numbers.get(p.id()).copied().unwrap_or(0));
            let label = match p.str("agentHandle") {
                Some(h) => format!("{prefix}{n} {h}"),
                None => format!("{prefix}{n}"),
            };
            match (v.mode, v.state) {
                (Mode::Agent, DotState::Waiting) => waiting.push(label),
                (Mode::Agent, DotState::Working) => working.push(label),
                (Mode::Agent, _) => {}
                _ if v.shell_command_running => commands.push(label),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (what, list) in [("working", working), ("waiting for the user", waiting), ("running a command", commands)] {
        if !list.is_empty() {
            out.push(format!("{what}: {}", list.join(", ")));
        }
    }
    Ok(out)
}

/// The files connected Clients have unsaved text of in the Workspaces
/// `ids`. All are asked at once and have three seconds together: one that is
/// asleep or frozen never holds a close up (ADR-0100). What it had is offered
/// for saving when it is back.
fn ask_unsaved(host: &Host<'_>, caller: &Caller, profile_id: &str, ids: &[String]) -> Result<Vec<String>, CtlError> {
    let request = json!({ "op": "unsaved.check", "workspaceIds": ids });
    let deadline = Instant::now() + UNSAVED_LIMIT;
    let asked: Vec<_> = spawn::connected(host, profile_id)
        .into_iter()
        .map(|client| {
            let (id, answer) = host.pending.register(&client);
            let target = Scope {
                workspace_id: ids.first().cloned().unwrap_or_default(),
                open: false,
                window_label: client.clone(),
                client_id: None,
            };
            let event = crate::control_protocol::ControlEvent { id: &id, caller, target: &target, request: &request };
            host.events.to_client(&ClientId(client), "agent-control-request", event);
            (id, answer)
        })
        .collect();
    let (mut unsaved, mut refused) = (Vec::new(), None);
    for (id, answer) in asked {
        let reply = answer.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok();
        host.pending.forget(&id);
        let Some(reply) = reply else { continue };
        if let Some(message) = reply.pointer("/error/message").and_then(Value::as_str) {
            refused = Some(err("state_unknown", message));
        }
        for f in reply.pointer("/result/unsaved").and_then(Value::as_array).into_iter().flatten() {
            if let Some(f) = f.as_str().map(str::to_string).filter(|f| !unsaved.contains(f)) {
                unsaved.push(f);
            }
        }
    }
    match refused {
        Some(e) if unsaved.is_empty() => Err(e),
        _ => Ok(unsaved),
    }
}

// ── Pure rules ──

fn node_of(tree: &Value, id: &str) -> Option<Value> {
    if tree.get("id").and_then(Value::as_str) == Some(id) {
        return Some(tree.clone());
    }
    ["first", "second"].iter().find_map(|k| node_of(tree.get(k)?, id))
}

/// `tree` without the pane `id`, its sibling taking the split's place;
/// `None` when it was the last one.
fn without_pane(tree: &Value, id: &str) -> Option<Value> {
    if tree.get("type").and_then(Value::as_str) != Some("split") {
        return (tree.get("id").and_then(Value::as_str) != Some(id)).then(|| tree.clone());
    }
    match (without_pane(&tree["first"], id), without_pane(&tree["second"], id)) {
        (Some(first), Some(second)) => {
            let mut out = tree.clone();
            out["first"] = first;
            out["second"] = second;
            Some(out)
        }
        (one, other) => one.or(other),
    }
}

/// "Tab 2": the lowest number no Tab is called by (`tabName.ts`).
fn next_tab_name(names: &[String]) -> String {
    (1u32..).map(|n| format!("Tab {n}")).find(|n| !names.contains(n)).expect("an unused number")
}

/// A Tab named after its Task: one line, at most 30 characters
/// (`taskPrompt.ts`).
pub fn task_tab_name(prompt: &str) -> String {
    const MAX: usize = 30;
    let line: String = prompt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if line.is_empty() {
        return "Task".into();
    }
    if line.chars().count() <= MAX {
        return line;
    }
    format!("{}…", line.chars().take(MAX - 1).collect::<String>().trim_end())
}

fn tab_name_for(prompt: Option<&str>, handle: Option<&str>, def: &AgentDef) -> String {
    match (prompt, handle) {
        (Some(p), _) => task_tab_name(p),
        (None, Some(h)) => h.to_string(),
        (None, None) => def.name.clone(),
    }
}

/// Where a worktree of `branch` goes: `../<repo>.worktrees/<branch>`.
fn worktree_folder(primary: &Path, branch: &str) -> PathBuf {
    let repo = crate::control_protocol::folder_name(primary);
    primary.parent().unwrap_or(primary).join(format!("{repo}.worktrees")).join(branch.replace('/', "-"))
}

/// The hint for a split that leaves the caller's Tab crowded: `panes` were
/// in it before, the split pane was `cols` × `rows`.
fn crowd_hint(panes: usize, cols: u16, rows: u16, side: Direction) -> Option<String> {
    let (cols, rows) = match side {
        Direction::Right => (cols.saturating_sub(1) / 2, rows),
        Direction::Down => (cols, rows.saturating_sub(1) / 2),
    };
    let why = if panes >= 4 {
        format!("this Tab already had {panes} panes")
    } else if cols < 60 || rows < 12 {
        format!("the new panes are only {cols} columns × {rows} rows")
    } else {
        return None;
    };
    Some(format!("{why}; next time, start helpers in a Tab of their own with --tab"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(id: &str) -> Value {
        json!({ "type": "terminal", "id": id, "ptyId": "" })
    }

    #[test]
    fn a_closed_panes_sibling_takes_the_splits_place() {
        let inner = json!({ "type": "split", "id": "t", "direction": "horizontal", "ratio": 0.5, "first": leaf("b"), "second": leaf("c") });
        let tree = json!({ "type": "split", "id": "s", "direction": "vertical", "ratio": 0.3, "first": leaf("a"), "second": inner });
        let now = without_pane(&tree, "b").unwrap();
        assert_eq!(now["second"], leaf("c"));
        assert_eq!(now["ratio"], json!(0.3));
        assert_eq!(without_pane(&tree, "a").unwrap(), inner);
        assert_eq!(without_pane(&leaf("a"), "a"), None, "the Tab's last pane");
        assert_eq!(without_pane(&tree, "x").unwrap(), tree);
    }

    #[test]
    fn a_new_tab_takes_the_lowest_free_number() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(next_tab_name(&names(&["Tab 1", "Tab 3", "server"])), "Tab 2");
        assert_eq!(next_tab_name(&[]), "Tab 1");
    }

    #[test]
    fn a_task_tab_is_named_after_its_first_words() {
        assert_eq!(task_tab_name("  fix\n the   build "), "fix the build");
        assert_eq!(task_tab_name("\u{1b}"), "Task");
        let long = task_tab_name("abcdefghijklmnopqrstuvwxyz abc defghi");
        assert_eq!(long, "abcdefghijklmnopqrstuvwxyz ab…");
    }

    #[test]
    fn a_worktree_goes_beside_its_repository() {
        assert_eq!(worktree_folder(Path::new("/w/app"), "fix/login"), PathBuf::from("/w/app.worktrees/fix-login"));
    }

    #[test]
    fn hints_only_at_a_crowded_tab() {
        assert_eq!(crowd_hint(1, 200, 50, Direction::Right), None);
        assert!(crowd_hint(1, 100, 50, Direction::Right).unwrap().contains("49 columns × 50 rows"));
        assert!(crowd_hint(1, 100, 24, Direction::Down).unwrap().contains("100 columns × 11 rows"));
        assert!(crowd_hint(4, 300, 90, Direction::Right).unwrap().starts_with("this Tab already had 4 panes"));
    }
}
