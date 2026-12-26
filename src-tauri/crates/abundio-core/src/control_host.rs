//! **Agent control** (ADR-0054): an Agent in one Pane driving other Panes of
//! its Workspace through the `abundio` command.
//!
//! Rust checks and routes; the Window carries the call out. A request arrives
//! on the hook server's `/control` route with the caller's per-pane token. The
//! token alone says who is calling ([`ControlTokens`]); the request's argv is
//! parsed here ([`parse_args`]), the setting is checked, and the request is
//! sent to the Window (a Client of this Host) that owns the caller's Workspace as an
//! `agent-control-request` event. The Window answers with the
//! `agent_control_reply` command, which completes the waiting HTTP thread
//! ([`PendingRequests`]).
//!
//! Every wait passes through here, so Rust keeps the graph of who is waiting
//! on whom ([`WaitGraph`]) and refuses a wait that would close a loop.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};
use crate::event_sink::{ClientId, EventsExt};
use crate::host_api::Host;

pub use crate::control_protocol::*;

use crate::error::AbundioError;
use crate::pane_facts::PaneFacts;
use crate::status_store::StoreView;
use crate::workspace_store::WorkspaceWithTabs;


/// What `workspace close <name>` closes. Never the caller's own Workspace,
/// and never opened for the call. A Missing folder is no reason to refuse: closing starts nothing.
fn close_scope(host: &Host<'_>, caller: &Caller, name: &str) -> Result<Scope, Answer> {
    let store = host.workspaces;
    let target = workspace_in_profile(store, caller, name)?;
    close_scope_for(caller, &target)
}

/// Every Workspace of the caller's Profile, as resolution needs them, and
/// the Profile's id.
pub(crate) fn profile_rows(host: &Host<'_>, caller: &Caller) -> Result<(String, Vec<WorkspaceRow>), Answer> {
    let store = host.workspaces;
    let profile = store
        .profile_of(&caller.workspace_id)
        .map_err(|e| error_answer(500, "internal", &e.to_string()))?
        .ok_or_else(|| error_answer(409, "not_found", "your Workspace no longer exists"))?;
    let rows = store
        .list_work(&profile)
        .map_err(|e| error_answer(500, "internal", &e.to_string()))?
        .into_iter()
        .map(|w| WorkspaceRow {
            id: w.workspace.id,
            name: w.workspace.name,
            folder: w.workspace.root_folder,
        })
        .collect();
    Ok((profile, rows))
}

/// `workspace add`, checked (ADR-0079): carried out by the caller's own
/// Window, with the folder made absolute and every refusal already made.
fn add_scope(
    host: &Host<'_>,
    caller: &Caller,
    cwd: Option<&str>,
    folder: &str,
    name: Option<String>,
) -> Result<(Request, Scope), Answer> {
    // A container pane reaches only what its Agents made (ADR-0072).
    if container_reach(host, caller).is_some() {
        return Err(container_scope_answer());
    }
    let path = add_folder_path(folder, cwd, caller.is_outside())?;
    let (profile, rows) = profile_rows(host, caller)?;
    let shown = path.to_string_lossy().into_owned();
    let check = crate::workspace_folders::check(
        host.workspaces,
        &crate::app_paths::shared_root(),
        &shown,
        &profile,
        None,
    )
    .map_err(|e| error_answer(500, "internal", &e.to_string()))?;
    // Without --name it is named after the folder it gets, which worktree
    // expansion may move to its worktree's top, as the Window will.
    let wanted = name.clone().unwrap_or_else(|| {
        let worktrees = crate::worktree_commands::list_repo_worktrees(shown.clone()).unwrap_or_default();
        folder_name(&focal_folder(&path, &worktrees))
    });
    if let Some(answer) = add_refusal(&path, &wanted, &check, &rows) {
        return Err(answer);
    }
    Ok((
        Request::WorkspaceAdd {
            folder: shown,
            name,
            other_profiles: check.other_profiles,
        },
        Scope::home(caller),
    ))
}

/// `workspace remove`, checked (ADR-0079): the set it removes, found with
/// git, none of it the caller's own, out of a container's reach, or being
/// removed as a worktree.
fn remove_scope(
    host: &Host<'_>,
    caller: &Caller,
    name: &str,
    force: bool,
) -> Result<(Request, Scope), Answer> {
    let (_, rows) = profile_rows(host, caller)?;
    let target = pick_workspace(&rows, name)
        .cloned()
        .map_err(|(code, msg)| error_answer(409, code, &msg))?;
    // A Missing folder has no worktrees to list: no cascade, and no refusal.
    let worktrees = crate::worktree_commands::list_repo_worktrees(target.folder.clone()).unwrap_or_default();
    let set = remove_set(&target, &rows, &worktrees);
    let reach = container_reach(host, caller);
    for row in &set {
        if let Some(answer) = refusal_within(reach.as_deref(), &row.id) {
            return Err(answer);
        }
        if host.removals.is_removing(&row.id) {
            return Err(error_answer(
                409,
                "workspace_removing",
                &format!("the Workspace {:?} is being removed", row.name),
            ));
        }
    }
    let scope = remove_scope_for(caller, &set)?;
    let container_ids = set
        .iter()
        .filter(|r| host.workspaces.container_enabled(&r.id).unwrap_or(false))
        .map(|r| r.id.clone())
        .collect();
    Ok((
        Request::WorkspaceRemove {
            name: target.name.clone(),
            force,
            ids: set.into_iter().map(|r| r.id).collect(),
            container_ids,
        },
        scope,
    ))
}

/// `worktree remove`, checked: another Workspace of the Profile that is a
/// **Linked worktree**, nothing of it lost that git can tell. Found by what
/// the Host remembers when its folder is already gone or half deleted.
pub(crate) fn worktree_remove_scope(
    host: &Host<'_>,
    caller: &Caller,
    name: &str,
    force: bool,
) -> Result<(Request, Scope), Answer> {
    use crate::worktree_sync as sync;
    let (_, rows) = profile_rows(host, caller)?;
    let target = pick_workspace(&rows, name)
        .cloned()
        .map_err(|(code, msg)| error_answer(409, code, &msg))?;
    let refuse = |code: &str, message: String| Err(error_answer(409, code, &message));
    if target.id == caller.workspace_id && !caller.is_outside() {
        return refuse(
            "own_workspace",
            "you cannot remove your own worktree; that would stop you too".into(),
        );
    }
    if let Some(answer) = container_refusal(host, caller, &target.id) {
        return Err(answer);
    }
    if host.removals.is_removing(&target.id) {
        return refuse("workspace_removing", format!("the worktree {:?} is already being removed", target.name));
    }

    let folder = Path::new(&target.folder);
    // The deletion refuses it too; nothing is read through such a link.
    if crate::container::leaves_container_by_link(folder) {
        return refuse(
            "not_a_worktree",
            "that Workspace's folder goes through a link inside a folder a container can write, so it is not deleted; --force does not override this. Ask the user".into(),
        );
    }
    // The folder goes for everyone, so nobody else may be using it: another
    // Profile may share it, and a Workspace may sit on a folder inside it.
    let everyone = host
        .workspaces
        .all_folders()
        .map_err(|e| error_answer(500, "internal", &e.to_string()))?;
    let others: Vec<_> = everyone
        .iter()
        .filter(|r| r.id != target.id && crate::workspace_folders::is_within(Path::new(&r.root_folder), folder))
        .collect();
    if !caller.is_outside() && others.iter().any(|r| r.id == caller.workspace_id) {
        return refuse(
            "own_workspace",
            "your own Workspace's folder is inside that worktree; removing it would stop you too".into(),
        );
    }
    if !others.is_empty() {
        let mine: Vec<_> = rows.iter().filter(|r| others.iter().any(|o| o.id == r.id)).collect();
        let who = match mine.first() {
            Some(r) => format!("the Workspace {:?} uses a folder in that worktree; `abundio workspace remove` it first", r.name),
            None => "a Workspace of another Profile uses that worktree's folder. Ask the user".into(),
        };
        return refuse("folder_taken", format!("{who}. --force does not override this"));
    }
    let gone = sync::is_gone(folder);
    let remembered = host.workspaces.worktree_origin(&target.id).unwrap_or_default();
    let origin = match (sync::origin_of(folder), remembered) {
        (Some(now), _) => Some(now),
        // No longer readable as a worktree: gone, or left half deleted by a
        // removal that failed, which git still lists.
        (None, Some(known)) if gone || matches!(sync::find_record(&known, folder), Ok(Some(_))) => Some(known),
        _ => None,
    };
    let Some(origin) = origin else {
        return refuse(
            "not_a_worktree",
            format!(
                "the Workspace {:?} is not a linked git worktree; `abundio workspace remove` takes it off the list without deleting its folder",
                target.name
            ),
        );
    };
    let common = Path::new(&origin.common_dir);
    let record = match sync::find_record(&origin, folder) {
        Ok(r) => r,
        // Forced: another record is broken, so look past the ones that are.
        Err(_) if force => sync::find_readable_record(&origin, folder),
        Err(e) => return refuse("state_unknown", format!("cannot read that worktree's repository ({e})")),
    };
    let mut branch = None;
    if let Some(record) = &record {
        if sync::is_locked(common, &record.name) {
            return refuse(
                "locked",
                "that worktree is locked with `git worktree lock`; --force does not override this. Ask the user".into(),
            );
        }
        branch = sync::kept_branch(common, &record.name);
        if !force {
            match sync::nested_worktrees(common, &record.name, folder) {
                Ok(inside) if inside.is_empty() => {}
                Ok(inside) => {
                    return refuse(
                        "contains_worktree",
                        format!(
                            "another worktree is inside that folder and would be deleted too: {}. Remove it first, or add --force only if the user asked",
                            inside.join(", ")
                        ),
                    )
                }
                Err(e) => return refuse("state_unknown", format!("cannot read that worktree's repository ({e})")),
            }
            if sync::has_submodules(common, &record.name) {
                return refuse(
                    "submodules",
                    "that worktree has submodules, and commits made in them go with it unless they were pushed. Add --force only if the user asked".into(),
                );
            }
        }
    }
    if !force && !gone {
        if let Some((code, why)) = sync::loss_refusal(folder) {
            return refuse(code, format!("{why}. Add --force only if the user asked"));
        }
    }

    // The main folder as its own Workspace spells it, so the Window can take
    // the user there.
    let main = git2::Repository::open(common)
        .ok()
        .and_then(|r| r.workdir().map(Path::to_path_buf))
        .filter(|p| p.is_dir());
    let primary_cwd = match main {
        Some(main) => {
            let key = crate::workspace_folders::folder_key(&main);
            rows.iter()
                .find(|r| crate::workspace_folders::folder_key(Path::new(&r.folder)) == key)
                .map(|r| r.folder.clone())
                .unwrap_or_else(|| crate::git_libgit2::canonicalize_lossy(&main))
        }
        None => origin.common_dir.clone(),
    };
    let scope = close_scope_for(caller, &target)?;
    Ok((
        Request::WorktreeRemove {
            name: target.name,
            force,
            workspace_id: target.id,
            primary_cwd,
            folder: target.folder,
            branch,
        },
        scope,
    ))
}

fn host_path_of(host: &Host<'_>, workspace_id: &str, path: String) -> String {
    if !cfg!(windows) {
        return path;
    }
    host.containers.host_path(workspace_id, &path).unwrap_or(path)
}

/// Refuse a call from a **Container workspace**'s pane that names any other
/// Workspace than its own or one its Agents made (ADR-0072). `None`: allowed.
fn container_refusal(host: &Host<'_>, caller: &Caller, target: &str) -> Option<Answer> {
    refusal_within(container_reach(host, caller).as_deref(), target)
}

/// Refused unless `target` is within `reach` (`None`: everything is).
pub(crate) fn refusal_within(reach: Option<&[String]>, target: &str) -> Option<Answer> {
    if reach.is_none_or(|reach| reach.iter().any(|w| w == target)) {
        return None;
    }
    Some(container_scope_answer())
}

fn container_scope_answer() -> Answer {
    error_answer(
        403,
        "container_scope",
        "this pane runs in a container, so it reaches only its own Workspace and the worktrees it made",
    )
}

/// The Workspaces a **Container workspace**'s pane reaches: its own and the
/// ones its Agents made (ADR-0072). `None`: not a container pane, so its
/// whole Profile.
pub(crate) fn container_reach(host: &Host<'_>, caller: &Caller) -> Option<Vec<String>> {
    reach_of(host.workspaces, &caller.workspace_id)
}

/// `container_reach` from the store. Fails closed: when the store cannot
/// say whether the Workspace runs in a container, it counts as one, and when
/// it cannot list the worktrees it made, it reaches only its own.
fn reach_of(store: &crate::workspace_store::WorkspaceStore, workspace_id: &str) -> Option<Vec<String>> {
    if let Ok(false) = store.container_enabled(workspace_id) {
        return None;
    }
    // Every Workspace of its container (a **Shared container**'s members,
    // ADR-0084), and the Container workspaces any of them made.
    let group = store.container_group(workspace_id).unwrap_or_else(|_| vec![workspace_id.to_string()]);
    let mut reach = group.clone();
    for ws in &group {
        reach.extend(store.containers_made_by(ws).unwrap_or_default());
    }
    if !reach.iter().any(|w| w == workspace_id) {
        reach.push(workspace_id.to_string());
    }
    reach.sort();
    reach.dedup();
    Some(reach)
}

/// Where a call naming `workspace` goes, for `caller`.
fn resolve_scope(host: &Host<'_>, caller: &Caller, workspace: Option<&str>) -> Result<Scope, Answer> {
    let Some(name) = workspace else {
        return Ok(Scope::home(caller));
    };
    let store = host.workspaces;
    let target = workspace_in_profile(store, caller, name)?;
    if target.id == caller.workspace_id {
        return Ok(Scope::home(caller));
    }
    // A Removing worktree's folder is on its way out (ADR-0068).
    if host.removals.is_removing(&target.id) {
        return Err(error_answer(
            409,
            "workspace_removing",
            &format!("the Workspace {:?} is being removed", target.name),
        ));
    }
    // Nothing new starts in a Missing folder (ADR-0053).
    if !std::path::Path::new(&target.folder).is_dir() {
        return Err(error_answer(
            409,
            "folder_missing",
            &format!("the Workspace {:?} has lost its folder ({})", target.name, target.folder),
        ));
    }
    Ok(Scope {
        // Opened nowhere: the Host opens it first, in the background.
        open: !crate::control_work::in_use(host, &target.id),
        workspace_id: target.id,
        window_label: caller.window_label.clone(),
        client_id: None,
    })
}

fn workspace_list_answer(host: &Host<'_>, caller: &Caller) -> Answer {
    let store = host.workspaces;
    let profile = store.profile_of(&caller.workspace_id).ok().flatten().unwrap_or_default();
    let is_open = |ws: &str| crate::control_work::is_open(host, &profile, ws);
    // A container pane is not told of Workspaces it cannot reach.
    let reach = container_reach(host, caller);
    let within = |ws: &str| reach.as_ref().is_none_or(|r| r.iter().any(|w| w == ws));
    match crate::control_protocol::workspace_listing_within(store, caller, &is_open, &within) {
        Ok(mut v) => {
            v["appConnected"] = json!(!crate::control_spawn::connected(host, &profile).is_empty());
            // Then each Joined profile's Host's, by their `@host` names
            // (ADR-0065); never for a caller that is not this computer's.
            if caller.label.is_none() && reach.is_none() {
                if let (Some(f), Some(list)) = (FORWARD.get(), v.get_mut("workspaces").and_then(Value::as_array_mut)) {
                    list.extend(f.joined_workspaces(host, caller));
                }
            }
            Answer {
                status: 200,
                body: v.to_string(),
            }
        }
        Err(e) => error_answer(500, "internal", &e.to_string()),
    }
}

/// How long a connected Client has to show a file.
const FILE_OPEN_LIMIT: Duration = Duration::from_secs(10);

/// `file open`, the one call a Client carries out (ADR-0100): the one that
/// started the caller's terminal if it is still connected, else the one the
/// user typed in last, else any showing the Profile. With none, or one that
/// does not answer (its computer asleep), the Agent is told that no app is
/// available. An interrupted CLI ends the wait.
fn ask_client_to_open(host: &Host<'_>, caller: &Caller, scope: &Scope, request: &Request) -> Answer {
    let file = match request {
        Request::FileOpen { rel, .. } => rel.as_str(),
        _ => "",
    };
    let no_app = |why: &str| {
        error_answer(
            503,
            "no_app",
            &format!(
                "{why}, so the file was not shown. Tell the user about it with `abundio notify`, for example: abundio notify \"Please look at {file}\""
            ),
        )
    };
    let profile = host.workspaces.profile_of(&scope.workspace_id).ok().flatten().unwrap_or_default();
    let clients = crate::control_spawn::connected(host, &profile);
    let Some(client) = host.control.pick_client(&clients, &caller.window_label) else {
        return no_app("no Abundio app is connected");
    };
    let value = match serde_json::to_value(request) {
        Ok(v) => v,
        Err(e) => return error_answer(500, "internal", &e.to_string()),
    };
    let pending = host.pending;
    // A Tab or File window needs its Workspace open. An Orchestrator tab
    // shows the file of a closed one (ADR-0058).
    if scope.open && !orchestrator_tab(host, caller, request) {
        let (id, cancel) = pending.register(&client);
        if let Some(call) = &scope.client_id {
            pending.track_client(call, &id, &caller.pty_id, &client);
        }
        let opened = open_scope(host, &profile, caller, scope, &cancel);
        if let Some(call) = &scope.client_id {
            pending.untrack_client(call, &caller.pty_id, &id);
        }
        pending.forget(&id);
        if let Err(e) = opened {
            return ctl_error_answer(e);
        }
    }
    let (id, rx) = pending.register(&client);
    if let Some(call) = &scope.client_id {
        pending.track_client(call, &id, &caller.pty_id, &client);
    }
    let _ = emit_to(host, &client, "agent-control-request", ControlEvent { id: &id, caller, target: scope, request: &value });
    let reply = wait_for_reply(&rx, Some(FILE_OPEN_LIMIT), WINDOW_CHECK_EVERY, || {
        host.clients.is_alive(&ClientId::from(client.as_str()))
    });
    if let Some(call) = &scope.client_id {
        pending.untrack_client(call, &caller.pty_id, &id);
    }
    pending.forget(&id);
    match reply {
        Reply::Answer(v) => answer_from_reply(v),
        Reply::WindowGone => no_app("the Abundio app disconnected before it answered"),
        Reply::TimedOut => {
            let _ = emit_to(host, &client, "agent-control-cancel", json!({ "id": id }));
            no_app("the connected Abundio app did not answer within 10 seconds (its computer may be asleep)")
        }
    }
}

/// Whether `file open` lands in an **Orchestrator tab** (`fileOpenPlace` in
/// `fileOpen.ts`).
fn orchestrator_tab(host: &Host<'_>, caller: &Caller, request: &Request) -> bool {
    matches!(request, Request::FileOpen { window: false, .. })
        && host
            .workspaces
            .kind_of(&caller.workspace_id)
            .is_ok_and(|k| k.as_deref() == Some("orchestrator"))
}

/// Open the closed Workspace a call is for, in the background (ADR-0055).
pub(crate) fn open_scope(
    host: &Host<'_>,
    profile_id: &str,
    caller: &Caller,
    scope: &Scope,
    cancel: &crossbeam_channel::Receiver<Value>,
) -> Result<(), crate::control_local::CtlError> {
    use crate::control_spawn as spawn;
    let size = host.ptys.size_of(&caller.pty_id).unwrap_or(spawn::DEFAULT_SIZE);
    let owner = spawn::owner_label(host, profile_id, &caller.window_label)?;
    spawn::open_workspace(host, profile_id, &scope.workspace_id, &owner, size, cancel)
}

/// Send `event` to one Window (a Client of this Host).
fn emit_to(host: &Host<'_>, label: &str, event: &str, payload: impl serde::Serialize) -> Result<(), ()> {
    host.events.to_client(&ClientId::from(label), event, payload);
    Ok(())
}

/// What the user sees of a call, drawn by every Client showing the Profile.
/// Never waited for: with none connected nothing is drawn.
pub struct HostEffects<'a> {
    pub host: &'a Host<'a>,
    pub profile_id: &'a str,
}

impl HostEffects<'_> {
    fn send(&self, payload: Value) {
        crate::control_spawn::tell(self.host, self.profile_id, "agent-control-effect", &payload);
    }
}

impl crate::control_local::Effects for HostEffects<'_> {
    fn begin(&self, caller_pane: &str, target_pane: &str, by: &str, kind: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.send(json!({
            "type": "begin", "id": id, "callerPaneId": caller_pane,
            "targetPaneId": target_pane, "by": by, "kind": kind,
        }));
        id
    }
    fn end(&self, id: &str) {
        self.send(json!({ "type": "end", "id": id }));
    }
    /// What a keystroke does to the pane's status, done here: a Client that
    /// shows the pane may be asleep, or there may be none. A prompt is not
    /// sent to a Waiting Agent, and a Working one stays so.
    fn input(&self, pane_id: &str, _data: &str) {
        let was_restart = self.host.control.has_restart_flag(pane_id);
        if let Some(now) = self.host.control.clear_flag(pane_id, None) {
            if was_restart {
                crate::bring_back::seen(self.host, pane_id);
            }
            crate::control_signals::changed(self.host, self.profile_id, &now);
        }
        self.keystroke(pane_id);
    }
}

/// What Abundio types by itself (a Run's reminder): as [`HostEffects`], but
/// the pane's Attention flag stays, because the user has not seen it.
pub struct OwnEffects<'a>(pub HostEffects<'a>);

impl crate::control_local::Effects for OwnEffects<'_> {
    fn begin(&self, caller_pane: &str, target_pane: &str, by: &str, kind: &str) -> String {
        self.0.begin(caller_pane, target_pane, by, kind)
    }
    fn end(&self, id: &str) {
        self.0.end(id)
    }
    fn input(&self, pane_id: &str, _data: &str) {
        self.0.keystroke(pane_id)
    }
}

impl HostEffects<'_> {
    fn keystroke(&self, pane_id: &str) {
        use crate::status_machine::{DotState, Key, StatusEvent};
        let Some(pty) = self.host.ptys.pty_of_pane(pane_id) else { return };
        let settled = self
            .host
            .status
            .view(&pty)
            .is_some_and(|v| v.pre_error_state.is_some() || matches!(v.state, DotState::Ready | DotState::Error));
        if !settled {
            return;
        }
        let event = StatusEvent::Keystroke { key: Key::Other, now: chrono::Utc::now().timestamp_millis() };
        if let Some(update) = self.host.status.apply_from_host(&pty, event, &self.host.status.config()) {
            for watcher in self.host.status.watchers(&pty) {
                self.host.events.to_client(&watcher, "status-updates", vec![update.clone()]);
            }
        }
    }
}

fn ctl_error_answer(e: crate::control_local::CtlError) -> Answer {
    Answer {
        status: 409,
        body: json!({ "error": { "code": e.code, "message": e.message } }).to_string(),
    }
}

/// The pane `target` names in the call's Workspace, read in Rust.
fn resolve_in_rust(host: &Host<'_>, caller: &Caller, scope: &Scope, target: &Target) -> Result<String, Answer> {
    let live = HostLive { host };
    crate::control_local::resolve(&live, caller, &scope.workspace_id, target).map_err(ctl_error_answer)
}

/// Which part of the Host carries a call out.
enum Doer {
    /// Reads, typing and renames (`control_local.rs`).
    Local,
    /// Starting, opening, closing and removing (`control_work.rs`).
    Work,
    /// `notify` and `progress` (`control_signals.rs`).
    Signals,
    /// The Workspace notes (`notes_control.rs`).
    Notes,
    /// `pane watch` (`pane_watch.rs`).
    Watch,
    /// `task done`, `task wait` and `task failed` (`repeating_runs.rs`), and
    /// managing the Repeating tasks (`repeating_control.rs`).
    Task,
}

fn doer(request: &Request) -> Option<Doer> {
    match request {
        r if crate::control_local::handles(r) => Some(Doer::Local),
        r if crate::control_work::handles(r) => Some(Doer::Work),
        Request::Notify { .. } | Request::Progress { .. } => Some(Doer::Signals),
        Request::NotesRead | Request::NotesAppend { .. } | Request::NotesWrite { .. } | Request::NotesEdit { .. } => {
            Some(Doer::Notes)
        }
        Request::PaneWatch { .. } => Some(Doer::Watch),
        Request::TaskReport { .. } => Some(Doer::Task),
        r if crate::repeating_control::handles(r) => Some(Doer::Task),
        _ => None,
    }
}

/// Carry a call out here, on the Host. A Workspace Opened nowhere is opened
/// first, in the background, when the call needs its panes.
fn handle_on_host(host: &Host<'_>, caller: &Caller, scope: &Scope, request: &Request, who: Doer) -> Answer {
    let profile_id = host.workspaces.profile_of(&scope.workspace_id).ok().flatten().unwrap_or_default();
    // An interrupted CLI cancels the call through its pending entry.
    let pending = host.pending;
    let (id, cancel) = pending.register(&scope.window_label);
    if let Some(client) = &scope.client_id {
        pending.track_client(client, &id, &caller.pty_id, &scope.window_label);
    }
    let answer = (|| {
        if matches!(request, Request::Notify { .. } | Request::Progress { .. } | Request::WorktreeNew { .. }) {
            crate::control_signals::require_agent(host, caller).map_err(ctl_error_answer)?;
        }
        if scope.open {
            open_scope(host, &profile_id, caller, scope, &cancel).map_err(ctl_error_answer)?;
        }
        match who {
            Doer::Work => crate::control_work::run(host, caller, scope, request, &cancel).map_err(ctl_error_answer),
            Doer::Signals => crate::control_signals::run(host, caller, request)
                .unwrap_or(Ok(Value::Null))
                .map_err(ctl_error_answer),
            Doer::Notes => crate::notes_control::run(host, caller, &scope.workspace_id, request).map_err(ctl_error_answer),
            Doer::Task => match request {
                Request::TaskReport { report, text } => host.repeating.report(host, caller, *report, text).map_err(ctl_error_answer),
                _ => crate::repeating_control::run(host, caller, scope, request, &cancel).map_err(ctl_error_answer),
            },
            Doer::Local | Doer::Watch => wait_or_read(host, caller, scope, request, &profile_id, &cancel),
        }
    })();
    if let Some(client) = &scope.client_id {
        pending.untrack_client(client, &caller.pty_id, &id);
    }
    pending.forget(&id);
    match answer {
        Ok(v) => Answer { status: 200, body: v.to_string() },
        Err(answer) => answer,
    }
}

/// The pane a call waits on, and for how long at most; `None`: it waits on
/// none.
fn wait_of(request: &Request) -> Option<(&Target, Option<u64>)> {
    match request {
        Request::AgentWait { target, timeout_ms, .. }
        | Request::PaneWatch { target, timeout_ms, .. }
        | Request::AgentPrompt { target, wait: true, timeout_ms, .. } => Some((target, *timeout_ms)),
        _ => None,
    }
}

/// The calls that may wait on another pane: a wait that would close a loop
/// of Agents waiting on each other is refused first.
fn wait_or_read(
    host: &Host<'_>,
    caller: &Caller,
    scope: &Scope,
    request: &Request,
    profile_id: &str,
    cancel: &crossbeam_channel::Receiver<Value>,
) -> Result<Value, Answer> {
    let (wait_target, limit) = wait_of(request).unzip();
    let limit = limit.flatten().map(Duration::from_millis);
    let graph = host.waits;
    let wait_id = uuid::Uuid::new_v4().to_string();
    if let Some(target) = wait_target {
        let target_pane = resolve_in_rust(host, caller, scope, target)?;
        if !graph.try_add(&wait_id, &caller.pane_id, &target_pane) {
            return Err(error_answer(
                409,
                "cycle",
                "that Agent is already waiting on you (directly or through others), so this wait would never end",
            ));
        }
    }
    let _open = wait_target.map(|_| graph.open_wait(&caller.pty_id));
    let live = HostLive { host };
    let effects = HostEffects { host, profile_id };
    let outcome = match request {
        Request::PaneWatch { .. } => {
            crate::pane_watch::run(host, &live, &effects, caller, &scope.workspace_id, request, cancel, limit)
        }
        _ => crate::control_local::run(&live, &effects, caller, &scope.workspace_id, request, cancel, limit),
    };
    graph.remove(&wait_id);
    match outcome {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(ctl_error_answer(e)),
        Err(crate::control_local::WaitStop::Cancelled) => {
            Err(error_answer(409, "cancelled", "the call was interrupted"))
        }
        Err(crate::control_local::WaitStop::TimedOut) => Err(error_answer(
            504,
            "timeout",
            "no answer in time; the action may still have happened, so check before retrying",
        )),
    }
}

/// Carry out one parsed request for `caller`. `retry` is set when the CLI is
/// sending the same command again after the connection dropped mid-call.
pub fn handle(
    host: &Host<'_>,
    caller: &Caller,
    scope: &Scope,
    request: Request,
    retry: bool,
) -> Answer {
    if let Request::WorkspaceList = request {
        return workspace_list_answer(host, caller);
    }
    let request = match (retry, request) {
        // The prompt went out the first time; only wait again.
        (
            true,
            Request::AgentPrompt {
                target,
                wait: true,
                timeout_ms,
                ..
            },
        ) => Request::AgentWait {
            target,
            until: Until::Settled,
            timeout_ms,
        },
        (true, r) if is_mutating(&r) => {
            return error_answer(
                409,
                "connection_lost",
                "the connection dropped during this call, so it may already have happened; check before running it again",
            )
        }
        (_, r) => r,
    };
    match doer(&request) {
        Some(who) => handle_on_host(host, caller, scope, &request, who),
        None => ask_client_to_open(host, caller, scope, &request),
    }
}

/// Serve one `/control` request. Runs on its own thread: the hook server's
/// accept loop is sequential, and a wait may last 30 minutes.
fn token_of(request: &tiny_http::Request) -> String {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv("X-Abundio-Agent-Token"))
        .map(|h| h.value.as_str().to_string())
        .unwrap_or_default()
}

/// Answer a `/control` request at once, before a thread is spawned or its
/// body read, when its token belongs to no live pane. Returns the request
/// back when the token is known.
pub fn refuse_unknown(host: &Host<'_>, request: tiny_http::Request) -> Option<tiny_http::Request> {
    let known = host.ptys.control_tokens().lookup(&token_of(&request)).is_some();
    if known {
        return Some(request);
    }
    let answer = error_answer(403, "unauthorized", "not running inside an Abundio pane");
    let header = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
        .expect("static header");
    let _ = request.respond(
        tiny_http::Response::from_string(answer.body)
            .with_status_code(answer.status)
            .with_header(header),
    );
    None
}

pub fn serve(host: &Host<'_>, mut request: tiny_http::Request) {
    const MAX_BODY: u64 = 1024 * 1024;
    let token = token_of(&request);
    let retry = request
        .headers()
        .iter()
        .any(|h| h.field.equiv("X-Abundio-Retry"));
    let header = |name: &'static str| {
        request
            .headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .map(|h| h.value.as_str().to_string())
            .filter(|v| !v.is_empty() && v.len() <= 64)
    };
    let client_id = header("X-Abundio-Request-Id");
    let cancel = header("X-Abundio-Cancel");
    let mut body = Vec::new();
    let _ = request
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut body);

    let (answer, log) = match cancel {
        Some(c) => serve_cancel(host, &token, &c),
        None => serve_inner(host, &token, &body, retry, client_id),
    };
    let ts = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z");
    // Never the prompt or the text read: only who did what, and how it went.
    eprintln!("[{ts}] [abundio:control] {log} status={}", answer.status);

    let content_type = if answer.status == 200 && !answer.body.starts_with('{') {
        "text/plain; charset=utf-8"
    } else {
        "application/json"
    };
    let header = tiny_http::Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes())
        .expect("static header");
    let _ = request.respond(
        tiny_http::Response::from_string(answer.body)
            .with_status_code(answer.status)
            .with_header(header),
    );
}

/// The CLI was interrupted (Ctrl+C, or its process killed politely) while a
/// call waited: end that call, so the wait does not outlive it.
fn serve_cancel(host: &Host<'_>, token: &str, client_id: &str) -> (Answer, String) {
    let caller = host.ptys.control_tokens().lookup(token);
    let Some(caller) = caller else {
        return (
            error_answer(403, "unauthorized", "not running inside an Abundio pane"),
            "rejected cancel: bad or missing token".into(),
        );
    };
    let done = host.pending.cancel_client(client_id, &caller.pty_id);
    if let Some((window, id)) = &done {
        let _ = emit_to(host, window.as_str(), "agent-control-cancel", json!({ "id": id }));
    }
    // Not waiting here: perhaps on a Host it was carried to.
    let forwarded = done.is_none() && FORWARD.get().is_some_and(|f| f.cancel(&caller, client_id));
    (
        Answer {
            status: 200,
            body: json!({ "cancelled": done.is_some() || forwarded }).to_string(),
        },
        format!("caller={} op=cancel", caller.pane_id),
    )
}

fn serve_inner(
    host: &Host<'_>,
    token: &str,
    body: &[u8],
    retry: bool,
    client_id: Option<String>,
) -> (Answer, String) {
    let caller = host.ptys.control_tokens().lookup(token);
    let Some(caller) = caller else {
        return (
            error_answer(
                403,
                "unauthorized",
                "not running inside an Abundio pane (no valid ABUNDIO_AGENT_TOKEN)",
            ),
            "rejected: bad or missing token".into(),
        );
    };
    let who = format!("caller={} ws={}", caller.pane_id, caller.workspace_id);
    if body.len() as u64 > 1024 * 1024 {
        return (
            error_answer(413, "too_large", "the arguments are over 1 MB"),
            who,
        );
    }
    let argv = match split_nul_args(body) {
        Ok(a) => a,
        Err(e) => return (error_answer(400, "usage", &e), who),
    };
    let (cwd, argv) = split_cwd(argv);
    // A container pane's folder, as the Host knows it (ADR-0071: the same
    // path on macOS and Linux, translated on Windows).
    let cwd = cwd.map(|c| host_path_of(host, &caller.workspace_id, c));
    // An Agent or Workspace of a Joined profile's Host (ADR-0065): carried
    // there by the desktop app. A server never forwards: a Host's Agents
    // never reach another computer.
    if let (Some(forward), Some((host_name, argv))) = (FORWARD.get(), remote_address(&argv)) {
        // Never from inside a container (ADR-0072).
        if container_reach(host, &caller).is_some() {
            return (container_scope_answer(), format!("{who} op=forward refused"));
        }
        if let Some(answer) = carry(&**forward, host, &caller, &host_name, argv, retry, client_id.clone()) {
            let who = format!("caller={} ws={} op=forward host={host_name}", caller.pane_id, caller.workspace_id);
            return (answer, who);
        }
    }
    run_call(host, &caller, cwd, argv, retry, client_id)
}

/// Let `forward` carry the call. The caller counts as waiting meanwhile if
/// the call is a wait: this computer's wait graph sees nothing else of it.
fn carry(
    forward: &dyn ControlForward,
    host: &Host<'_>,
    caller: &Caller,
    host_name: &str,
    argv: Vec<String>,
    retry: bool,
    client_id: Option<String>,
) -> Option<Answer> {
    let waits = split_workspace(&argv)
        .and_then(|(_, rest)| parse_args(&rest))
        .is_ok_and(|parsed| matches!(&parsed, Parsed::Request(r) if wait_of(r).is_some()));
    let _open = waits.then(|| host.waits.open_wait(&caller.pty_id));
    forward.forward(host, caller, host_name, argv, retry, client_id)
}

/// Carries a call to a Joined profile's Host (the desktop app's, set once
/// at its start; ADR-0065).
pub trait ControlForward: Send + Sync {
    /// `None` when `host_name` is not a Host of the caller's Profile's
    /// Joined profiles: the call is this computer's after all (a Workspace
    /// name may hold an `@`). `retry`: it was sent before, and the
    /// connection dropped.
    fn forward(
        &self,
        host: &Host<'_>,
        caller: &Caller,
        host_name: &str,
        argv: Vec<String>,
        retry: bool,
        request_id: Option<String>,
    ) -> Option<Answer>;
    /// End a forwarded call that is still waiting; whether one was.
    fn cancel(&self, caller: &Caller, request_id: &str) -> bool;
    /// The Workspaces of the caller's Profile's Joined profiles, as
    /// `workspace list` rows named `<name>@<host>`.
    fn joined_workspaces(&self, _host: &Host<'_>, _caller: &Caller) -> Vec<Value> {
        Vec::new()
    }
}

/// A Host's `workspace list` rows as this computer lists them: named
/// `<name>@<host>` so they can be named back, never the caller's own.
pub fn mark_remote_rows(rows: &[Value], host_name: &str) -> Vec<Value> {
    rows.iter()
        .filter_map(|r| {
            let mut r = r.clone();
            let name = r.get("name")?.as_str()?.to_string();
            let obj = r.as_object_mut()?;
            obj.insert("name".into(), Value::String(format!("{name}@{host_name}")));
            obj.insert("host".into(), Value::String(host_name.to_string()));
            obj.insert("online".into(), Value::Bool(true));
            obj.insert("self".into(), Value::Bool(false));
            Some(r)
        })
        .collect()
}

static FORWARD: std::sync::OnceLock<Box<dyn ControlForward>> = std::sync::OnceLock::new();

pub fn set_forward(f: Box<dyn ControlForward>) {
    let _ = FORWARD.set(f);
}

/// `argv` naming a Host's Agent or Workspace (`Agent Two@build-box`,
/// `--workspace app@build-box`): that Host's name and the argv as the Host
/// reads it, the suffix gone. Split at the last `@`; a handle has none of
/// its own.
pub fn remote_address(argv: &[String]) -> Option<(String, Vec<String>)> {
    let split = |s: &str| -> Option<(String, String)> {
        let (name, host) = s.rsplit_once('@')?;
        let (name, host) = (name.trim(), host.trim());
        (!name.is_empty() && !host.is_empty()).then(|| (name.to_string(), host.to_string()))
    };
    let (workspace, rest) = split_workspace(argv).ok()?;
    if let Some((name, host)) = workspace.as_deref().and_then(split) {
        let mut out = argv.to_vec();
        if let Some(i) = out.iter().position(|a| a == "--workspace") {
            out[i + 1] = name;
        }
        return Some((host, out));
    }
    // The target: the argument that, its suffix gone, parses as the call's
    // target handle (an `@` in a prompt or a value never does).
    let target_of = |args: &[String]| -> Option<String> {
        let Ok(Parsed::Request(request)) = parse_args(args) else { return None };
        let value = serde_json::to_value(&request).ok()?;
        handle_of(&value)
    };
    for (i, a) in rest.iter().enumerate() {
        let Some((name, host)) = split(a) else { continue };
        let mut tried = rest.clone();
        tried[i] = name.clone();
        if target_of(&tried).is_some_and(|h| handle_key(&h) == handle_key(&name)) {
            // The same argument in the full argv (`--workspace` absent here).
            let mut out = argv.to_vec();
            let j = out.iter().position(|x| x == a)?;
            out[j] = name;
            return Some((host, out));
        }
    }
    None
}

/// One parsed call of `caller`'s, from either way in: its own pane's token,
/// or a Client carrying it for an Agent on its computer (ADR-0065).
fn run_call(
    host: &Host<'_>,
    caller: &Caller,
    cwd: Option<String>,
    argv: Vec<String>,
    retry: bool,
    client_id: Option<String>,
) -> (Answer, String) {
    let caller = caller.clone();
    let who = format!("caller={} ws={}", caller.pane_id, caller.workspace_id);
    let (workspace, argv) = match split_workspace(&argv) {
        Ok(split) => split,
        Err(e) => return (error_answer(400, "usage", &e), format!("{who} op=usage-error")),
    };
    let request = match parse_args(&argv) {
        Ok(Parsed::Help(text)) => {
            return (
                Answer {
                    status: 200,
                    body: text,
                },
                format!("{who} op=help"),
            )
        }
        Ok(Parsed::Request(r)) => r,
        Err(e) => return (error_answer(400, "usage", &e), format!("{who} op=usage-error")),
    };
    let op = op_name(&request);
    let on = enabled(host.workspaces);
    // An Agent that reports its own Run controls no pane.
    if !on && !matches!(request, Request::TaskReport { .. }) {
        return (
            error_answer(
                403,
                "disabled",
                "Agent control is turned off (Settings ▸ Agents ▸ Let agents control panes)",
            ),
            format!("{who} op={op}"),
        );
    }
    if let Some(answer) = refuse_workspace_flag(&request, workspace.as_deref()) {
        return (answer, format!("{who} op=usage-error"));
    }
    let prepared = match request {
        Request::WorkspaceAdd { folder, name, .. } => {
            add_scope(host, &caller, cwd.as_deref(), &folder, name)
        }
        Request::WorkspaceRemove { name, force, .. } => remove_scope(host, &caller, &name, force),
        Request::WorktreeRemove { name, force, .. } => worktree_remove_scope(host, &caller, &name, force),
        other if crate::repeating_control::handles(&other) => {
            crate::repeating_control::scope(host, &caller, workspace.as_deref(), other)
        }
        other => {
            let scope = match &other {
                Request::WorkspaceClose { name, .. } => close_scope(host, &caller, name),
                _ => resolve_scope(host, &caller, workspace.as_deref()),
            };
            scope.map(|s| (other, s))
        }
    };
    let (request, scope) = match prepared {
        Ok((r, s)) => (r, Scope { client_id, ..s }),
        Err(answer) => return (answer, format!("{who} op={op} target=?")),
    };
    // A pane inside a container reaches its own Workspace and the Container
    // workspaces its Agents made, nothing else (ADR-0072).
    if let Some(answer) = container_refusal(host, &caller, &scope.workspace_id) {
        return (answer, format!("{who} op={op} target=refused"));
    }
    // Nothing new starts or types in a Removing worktree, the caller's own
    // included: its folder is being deleted (ADR-0068). Reads still answer.
    if crate::control_protocol::is_mutating(&request) && host.removals.is_removing(&scope.workspace_id) {
        return (
            error_answer(409, "workspace_removing", "this Workspace's worktree is being removed"),
            format!("{who} op={op} target=?"),
        );
    }
    // A file to show: resolved and checked here, so the Window never sees a
    // path outside the Workspace (ADR-0058).
    let request = match request {
        Request::FileOpen {
            path,
            window,
            focus,
            line,
            diff,
            preview,
            commit,
            ..
        } => {
            let root = host.workspaces.root_folder_of(&scope.workspace_id).ok().flatten();
            let Some(root) = root else {
                return (
                    error_answer(409, "not_found", "that Workspace no longer exists"),
                    format!("{who} op={op}"),
                );
            };
            match resolve_workspace_file(
                Path::new(&root),
                file_base(&scope.workspace_id, &caller.workspace_id, cwd.as_deref()),
                &path,
                commit.is_none(),
            ) {
                Ok((path, rel)) => Request::FileOpen {
                    path,
                    rel,
                    window,
                    focus,
                    line,
                    diff,
                    preview,
                    commit,
                },
                Err((code, message)) => {
                    return (error_answer(400, code, &message), format!("{who} op={op}"))
                }
            }
        }
        other => other,
    };
    let target = if scope.workspace_id == caller.workspace_id {
        String::new()
    } else {
        format!(" target={}{}", scope.workspace_id, if scope.open { " opening" } else { "" })
    };
    let answer = handle(host, &caller, &scope, request, retry);
    (
        answer,
        format!("{who} op={op}{target}{}", if retry { " retry" } else { "" }),
    )
}

// ── Calls a Client carries for an Agent on its computer (ADR-0065) ──

/// The caller id of an outside Agent: unique to the Client that carries it,
/// and never a pane id of this Host. A pane it starts here records it as
/// its owner (`spawnedBy`).
pub fn outside_caller_id(client: &ClientId, owner: &str) -> String {
    format!("outside:{}:{owner}", client_name(client.as_str()))
}

/// The id a Host gives a Client whose app calls it `name`, when another
/// app's Client has that name already (each has a `main` Window).
pub fn second_client(name: &str, connection: u64) -> String {
    format!("{name}@{connection}")
}

/// What its own app calls a Client. The panes it owns are recorded by that:
/// its connection, and so its id here, may be another one tomorrow.
fn client_name(id: &str) -> &str {
    match id.rsplit_once('@') {
        Some((name, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => id,
    }
}

/// An Agent control call from `client` on behalf of an Agent on its own
/// computer, named `label` there and `owner` (its pane) for ownership. It
/// reaches only the Profile that Client shows, and only while this Host's
/// Agent control is on. `argv` is the `abundio` command's, `--workspace`
/// naming a Workspace of that Profile (by this Host's names); with none, the
/// Profile's first Workspace stands for the caller's own, which an outside
/// caller does not have here. `plain_shell`: the user typed it there.
pub fn call_from_client(
    host: &Host<'_>,
    client: &ClientId,
    argv: Vec<String>,
    label: &str,
    owner: &str,
    plain_shell: bool,
    request_id: Option<String>,
) -> Answer {
    let Some(profile) = host.clients.profiles().get(client.as_str()).cloned() else {
        return error_answer(409, "no_profile", "this Client shows no Profile here");
    };
    let rows = match host.workspaces.list_work(&profile) {
        Ok(r) => r,
        Err(e) => return error_answer(500, "internal", &e.to_string()),
    };
    let named = match split_workspace(&argv) {
        Ok((w, _)) => w,
        Err(e) => return error_answer(400, "usage", &e),
    };
    let home = match &named {
        Some(name) => {
            let rows: Vec<WorkspaceRow> = rows
                .iter()
                .map(|w| WorkspaceRow {
                    id: w.workspace.id.clone(),
                    name: w.workspace.name.clone(),
                    folder: w.workspace.root_folder.clone(),
                })
                .collect();
            match pick_workspace(&rows, name) {
                Ok(row) => row.id.clone(),
                Err((code, msg)) => return error_answer(409, code, &msg),
            }
        }
        // No Workspace named: an Agent named by its handle is found in the
        // whole Profile (handles are unique there, ADR-0055); else the
        // Profile's first Workspace stands for the caller's own.
        None => match handle_home(&rows, &argv).or_else(|| rows.first().map(|w| w.workspace.id.clone())) {
            Some(id) => id,
            None => return error_answer(409, "not_found", "this Profile has no Workspaces"),
        },
    };
    let id = outside_caller_id(client, owner);
    note_outside_name(&id, label);
    let caller = Caller {
        pty_id: id.clone(),
        pane_id: id,
        workspace_id: home.clone(),
        // The Client that carries the call: a file it opens is shown there.
        window_label: client.as_str().to_string(),
        label: Some(label.to_string()),
        plain_shell,
    };
    let (answer, log) = run_call(host, &caller, None, argv, false, request_id);
    let ts = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z");
    eprintln!("[{ts}] [abundio:control] {log} from={} status={}", client.as_str(), answer.status);
    answer
}

/// The handle a serialised request targets (`{"kind":"handle","value":…}`).
fn handle_of(request: &Value) -> Option<String> {
    let t = request.get("target")?;
    (t.get("kind")?.as_str()? == "handle").then(|| t.get("value")?.as_str().map(str::to_string))?
}

/// The Workspace holding the Agent a call targets by handle, if any.
fn handle_home(rows: &[WorkspaceWithTabs], argv: &[String]) -> Option<String> {
    let (_, rest) = split_workspace(argv).ok()?;
    let Ok(Parsed::Request(request)) = parse_args(&rest) else { return None };
    let value = serde_json::to_value(&request).ok()?;
    let handle = handle_of(&value)?;
    let key = handle_key(&handle);
    rows.iter()
        .find(|w| {
            crate::control_local::workspace_panes(&w.tabs)
                .iter()
                .any(|p| p.str("agentHandle").is_some_and(|h| handle_key(h) == key))
        })
        .map(|w| w.workspace.id.clone())
}

/// The panes `owner` owns here (an outside caller of `client`'s, ADR-0065),
/// or with no owner every one an outside caller of `client`'s owns, become
/// ordinary panes: their owner closed, or that Client stopped showing the
/// Profile (Leave). How many did.
pub fn owner_gone(host: &Host<'_>, client: &ClientId, owner: Option<&str>) -> usize {
    let Some(profile) = host.clients.profiles().get(client.as_str()).cloned() else {
        return 0;
    };
    let exact = owner.map(|o| outside_caller_id(client, o));
    let prefix = outside_caller_id(client, "");
    let owned = |by: &str| match &exact {
        Some(id) => by == id,
        None => by.starts_with(&prefix),
    };
    let mut released = 0;
    for w in host.workspaces.list(&profile).unwrap_or_default() {
        for tab in &w.tabs {
            let Ok(tree) = serde_json::from_str::<Value>(&tab.layout_json) else { continue };
            let mut ids = Vec::new();
            owned_panes(&tree, &owned, &mut ids);
            if ids.is_empty() {
                continue;
            }
            let ops: Vec<_> = ids
                .iter()
                .map(|id| crate::layout_ops::LayoutOp::Patch {
                    id: id.clone(),
                    set: Default::default(),
                    unset: vec!["spawnedBy".into()],
                })
                .collect();
            if apply_from_rust(host, &tab.id, &ops).is_ok() {
                released += ids.len();
            }
        }
    }
    released
}

/// The terminal panes of `tree` whose `spawnedBy` passes `owned`.
pub fn owned_panes(tree: &Value, owned: &dyn Fn(&str) -> bool, out: &mut Vec<String>) {
    match tree.get("type").and_then(Value::as_str) {
        Some("terminal") => {
            if tree.get("spawnedBy").and_then(Value::as_str).is_some_and(owned) {
                if let Some(id) = tree.get("id").and_then(Value::as_str) {
                    out.push(id.to_string());
                }
            }
        }
        Some("split") => {
            for k in ["first", "second"] {
                if let Some(n) = tree.get(k) {
                    owned_panes(n, owned, out);
                }
            }
        }
        _ => {}
    }
}

/// The Client's Agent was interrupted while its call waited: end that call.
pub fn cancel_from_client(host: &Host<'_>, client: &ClientId, owner: &str, request_id: &str) -> bool {
    let done = host.pending.cancel_client(request_id, &outside_caller_id(client, owner));
    if let Some((window, id)) = &done {
        let _ = emit_to(host, window.as_str(), "agent-control-cancel", json!({ "id": id }));
    }
    done.is_some()
}

// ── Commands ──







// ── What Agent control reads and writes on the Host (control_local.rs) ──

/// A Tab's layout edit Rust makes itself (Agent control): applied, saved,
/// and sent to every Window of the Profile, the owning one included.
pub fn apply_from_rust(
    host: &Host<'_>,
    tab_id: &str,
    ops: &[crate::layout_ops::LayoutOp],
) -> Result<crate::layout_store::LayoutState, AbundioError> {
    let applied = host.layouts.apply(host.workspaces, tab_id, ops, &|id| host.ptys.is_live(id))?;
    send_layout_changed(host, &applied);
    Ok(applied.state)
}

/// Tell every Window of the Profile of a layout edit Rust made itself.
pub fn send_layout_changed(host: &Host<'_>, applied: &crate::layout_store::Applied) {
    if !applied.changed {
        return;
    }
    let profiles = host.clients.profiles();
    for client in crate::layout_store::broadcast_targets(&profiles, &applied.profile_id, &ClientId(String::new())) {
        host.events.to_client(&client, "layout-changed", &applied.state);
    }
}

/// The Host's live state, as Agent control reads and writes it.
pub struct HostLive<'a> {
    pub host: &'a Host<'a>,
}

impl crate::control_local::Live for HostLive<'_> {
    fn workspaces(&self, caller_workspace: &str) -> Result<Vec<WorkspaceWithTabs>, AbundioError> {
        let Some(profile) = self.host.workspaces.profile_of(caller_workspace)? else {
            return Ok(Vec::new());
        };
        self.host.workspaces.list(&profile)
    }
    fn pane_numbers(&self, workspace_id: &str, pane_ids: &[String]) -> Result<Vec<(String, u32)>, AbundioError> {
        self.host.workspaces.pane_numbers(workspace_id, pane_ids)
    }
    fn view(&self, pty_id: &str) -> Option<StoreView> {
        self.host.status.view(pty_id)
    }
    fn is_live(&self, pty_id: &str) -> bool {
        self.host.ptys.is_live(pty_id)
    }
    fn facts(&self, pane_id: &str) -> PaneFacts {
        let Some(pty) = self.host.ptys.pty_of_pane(pane_id) else { return PaneFacts::default() };
        let own = self.host.ptys.pty_facts(&pty).unwrap_or_default();
        let agent = match self.host.status.pane_agent(&pty) {
            crate::status_store::PaneAgent::Running { agent_id, .. } => agent_id,
            _ => None,
        };
        let settings = crate::host_settings::get(self.host.workspaces).ok().flatten();
        let prefix = agent.as_ref().and_then(|id| {
            crate::agent_defs::of_host(settings.as_ref())
                .into_iter()
                .find(|a| &a.id == id)
                .and_then(|a| a.prefix().map(str::to_string))
        });
        PaneFacts {
            title: own.title,
            cwd: own.cwd,
            command: own.command,
            detected_agent_id: agent,
            progress: self.host.control.progress(pane_id),
            shell_integration_seen: own.shell_integration_seen,
            handle_prefix: prefix,
        }
    }
    fn read_screen(&self, pty_id: &str, visible: bool, lines: Option<usize>) -> Result<Vec<String>, AbundioError> {
        self.host.ptys.read_screen(pty_id, visible, lines)
    }
    fn input_modes(&self, pty_id: &str) -> Option<crate::screen::InputModes> {
        self.host.ptys.input_modes(pty_id)
    }
    fn write(&self, pty_id: &str, bytes: &[u8]) -> Result<(), AbundioError> {
        self.host.ptys.write(pty_id, bytes.to_vec())
    }
    fn check_handle(&self, workspace_id: &str, pane_id: &str, handle: &str) -> Result<crate::agent_names::HandleCheck, AbundioError> {
        self.host.handles.check(self.host.workspaces, workspace_id, pane_id, handle)
    }
    fn take_default_handle(&self, workspace_id: &str, pane_id: &str, prefix: Option<&str>) -> Result<String, AbundioError> {
        self.host.handles.take_default(self.host.workspaces, workspace_id, pane_id, prefix)
    }
    fn patch_pane(&self, tab_id: &str, pane_id: &str, set: serde_json::Map<String, Value>) -> Result<(), AbundioError> {
        let op = crate::layout_ops::LayoutOp::Patch { id: pane_id.to_string(), set, unset: vec![] };
        let state = apply_from_rust(self.host, tab_id, &[op])?;
        if !state.applied {
            return Err(AbundioError::NotFound(state.reason.unwrap_or_else(|| "that pane closed".into())));
        }
        Ok(())
    }
    fn rename_tab(&self, workspace_id: &str, tab_id: &str, name: &str) -> Result<(), AbundioError> {
        self.host.workspaces.update_tab(
            tab_id,
            crate::workspace_store::TabUpdate { name: Some(name.to_string()), ..Default::default() },
        )?;
        if let Some(profile) = self.host.workspaces.profile_of(workspace_id)? {
            crate::host_api::send_tabs_changed(
                self.host.workspaces,
                &self.host.clients.profiles(),
                self.host.events,
                None,
                workspace_id,
                &profile,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    /// What a carried call finds in this computer's wait graph.
    struct Looks(std::sync::Mutex<Vec<bool>>);
    impl ControlForward for Looks {
        fn forward(&self, host: &Host<'_>, caller: &Caller, _: &str, _: Vec<String>, _: bool, _: Option<String>) -> Option<Answer> {
            self.0.lock().unwrap().push(host.waits.is_waiting(&caller.pty_id));
            None
        }
        fn cancel(&self, _: &Caller, _: &str) -> bool {
            false
        }
    }

    #[test]
    fn a_wait_carried_to_a_host_is_open_only_while_it_is_carried() {
        let w = crate::host_api::tests::world();
        let host = crate::host_api::tests::host_of(&w);
        let caller = Caller {
            pty_id: "t1".into(),
            pane_id: "p1".into(),
            workspace_id: "w".into(),
            window_label: "w1".into(),
            label: None,
            plain_shell: false,
        };
        let looks = Looks(Default::default());
        for argv in [
            v(&["agent", "wait", "Two"]),
            v(&["agent", "prompt", "Two", "hi", "--wait", "--workspace", "app"]),
            v(&["pane", "watch", "p2", "--match", "done"]),
            v(&["agent", "prompt", "Two", "hi"]),
            v(&["agent", "list"]),
        ] {
            assert!(carry(&looks, &host, &caller, "box", argv, false, None).is_none());
            assert!(!host.waits.is_waiting("t1"));
        }
        assert_eq!(*looks.0.lock().unwrap(), [true, true, true, false, false]);
    }

    #[test]
    fn typing_of_its_own_leaves_the_flag_and_a_prompt_takes_it() {
        use crate::control_local::Effects;
        let w = crate::host_api::tests::world();
        let host = crate::host_api::tests::host_of(&w);
        let flag = crate::control_state::Flag { id: "f".into(), message: "look".into(), at: 1, by: "Claude 1".into(), restart: false };
        w.control.set_flag("p1", "w", flag);
        OwnEffects(HostEffects { host: &host, profile_id: "p" }).input("p1", "x");
        assert_eq!(w.control.list(|_| true).len(), 1);
        HostEffects { host: &host, profile_id: "p" }.input("p1", "x");
        assert!(w.control.list(|_| true).is_empty());
    }

    /// ADR-0065: a Host's Agent or Workspace is named after the last `@`.
    #[test]
    fn a_host_is_named_after_the_last_at() {
        assert_eq!(
            remote_address(&v(&["agent", "prompt", "Agent Two@build-box", "go"])),
            Some(("build-box".into(), v(&["agent", "prompt", "Agent Two", "go"])))
        );
        assert_eq!(
            remote_address(&v(&["--workspace", "app@build-box", "pane", "list"])),
            Some(("build-box".into(), v(&["--workspace", "app", "pane", "list"])))
        );
        // An @ in a prompt is the prompt's, and a call naming no Host is
        // this computer's.
        assert_eq!(remote_address(&v(&["agent", "prompt", "Reviewer", "mail me@home"])), None);
        assert_eq!(remote_address(&v(&["agent", "list"])), None);
    }

    #[test]
    fn a_second_apps_window_keeps_its_name_as_an_owner() {
        let second = ClientId(second_client("main", 7));
        assert_eq!(second.as_str(), "main@7");
        assert_eq!(outside_caller_id(&second, "p"), "outside:main:p");
        assert_eq!(outside_caller_id(&ClientId("window-1".into()), "p"), "outside:window-1:p");
        assert_eq!(client_name("a@b"), "a@b");
    }

    #[test]
    fn finds_the_panes_an_outside_caller_owns() {
        let tree = json!({ "type": "split", "id": "s",
            "first": { "type": "terminal", "id": "a", "spawnedBy": "outside:window-1:p9" },
            "second": { "type": "split", "id": "t",
                "first": { "type": "terminal", "id": "b", "spawnedBy": "outside:window-1:p7" },
                "second": { "type": "terminal", "id": "c", "spawnedBy": "local-pane" } } });
        let mut all = Vec::new();
        owned_panes(&tree, &|by| by.starts_with("outside:window-1:"), &mut all);
        assert_eq!(all, vec!["a", "b"]);
        let mut one = Vec::new();
        owned_panes(&tree, &|by| by == "outside:window-1:p7", &mut one);
        assert_eq!(one, vec!["b"]);
    }

    fn store_with(names: &[&str]) -> (crate::workspace_store::WorkspaceStore, Vec<String>) {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let store = crate::workspace_store::WorkspaceStore::new(conn);
        let pid = "00000000-0000-0000-0000-000000000001";
        let ids = names
            .iter()
            .map(|n| store.create(n, &format!("/tmp/abundio-reach-{n}"), pid).unwrap().workspace.id)
            .collect();
        (store, ids)
    }

    fn boxed(store: &crate::workspace_store::WorkspaceStore, ws: &str, made_by: Option<&str>) {
        store
            .put_container_row(&crate::container_store::ContainerRow {
                workspace_id: ws.to_string(),
                enabled: true,
                made_by: made_by.map(str::to_string),
                ..Default::default()
            })
            .unwrap();
    }

    /// ADR-0084: a pane of a **Shared container** reaches every member and
    /// what any member made, and nothing else.
    #[test]
    fn a_shared_container_pane_reaches_every_member() {
        let (store, ids) = store_with(&["owner", "member", "made", "other"]);
        let (owner, member, made, other) = (&ids[0], &ids[1], &ids[2], &ids[3]);
        boxed(&store, owner, None);
        store
            .put_container_row(&crate::container_store::ContainerRow {
                workspace_id: member.clone(),
                enabled: true,
                shares_with: Some(owner.clone()),
                ..Default::default()
            })
            .unwrap();
        boxed(&store, made, Some(member));
        boxed(&store, other, None);
        for from in [owner, member] {
            let reach = reach_of(&store, from).unwrap();
            assert!(reach.contains(owner) && reach.contains(member) && reach.contains(made), "{reach:?}");
            assert!(!reach.contains(other), "{reach:?}");
        }
        let reach = reach_of(&store, other).unwrap();
        assert_eq!(reach, vec![other.clone()]);
    }

    /// ADR-0072: a container pane reaches its own Workspace and the Container
    /// workspaces it made; an ordinary pane, its whole Profile.
    #[test]
    fn a_container_pane_reaches_only_its_own_and_what_it_made() {
        let (store, ids) = store_with(&["main", "made", "other"]);
        let (main, made, other) = (&ids[0], &ids[1], &ids[2]);
        assert_eq!(reach_of(&store, main), None, "an ordinary pane");
        boxed(&store, main, None);
        boxed(&store, made, Some(main));
        let reach = reach_of(&store, main).unwrap();
        assert!(reach.contains(main) && reach.contains(made) && !reach.contains(other), "{reach:?}");
        assert!(refusal_within(Some(&reach), main).is_none());
        assert!(refusal_within(Some(&reach), made).is_none(), "a worktree it made");
        let refused = refusal_within(Some(&reach), other).expect("another Workspace is refused");
        assert_eq!(refused.status, 403);
        assert!(refused.body.contains("container_scope"));
        assert!(refusal_within(None, other).is_none(), "an ordinary pane reaches everything");
        // The made worktree's pane does not reach its maker.
        assert!(refusal_within(reach_of(&store, made).as_deref(), main).is_some());
    }

    /// When the store cannot answer, the pane counts as a container's.
    #[test]
    fn the_container_scope_fails_closed_on_a_store_error() {
        let (store, ids) = store_with(&["main"]);
        store.conn.lock().unwrap().execute_batch("DROP TABLE workspace_containers").unwrap();
        assert_eq!(reach_of(&store, &ids[0]), Some(vec![ids[0].clone()]));
    }

    /// `workspace list` from a container pane names only what it reaches.
    #[test]
    fn a_container_panes_workspace_list_is_its_reach() {
        let (store, ids) = store_with(&["main", "other"]);
        boxed(&store, &ids[0], None);
        let caller = Caller {
            pty_id: "p".into(),
            pane_id: "pane".into(),
            workspace_id: ids[0].clone(),
            window_label: "w".into(),
            label: None,
            plain_shell: false,
        };
        let reach = reach_of(&store, &ids[0]);
        let within = |ws: &str| reach.as_ref().is_none_or(|r| r.iter().any(|w| w == ws));
        let v = crate::control_protocol::workspace_listing_within(&store, &caller, &|_| false, &within).unwrap();
        let names: Vec<&str> = v["workspaces"].as_array().unwrap().iter().filter_map(|w| w["name"].as_str()).collect();
        assert_eq!(names, vec!["main"]);
    }

    #[test]
    fn a_hosts_workspaces_are_listed_by_their_at_host_names() {
        let rows = vec![json!({ "name": "app", "open": true, "self": true, "agents": [{ "handle": "Agent Two" }] })];
        let out = mark_remote_rows(&rows, "build-box");
        assert_eq!(out[0]["name"], "app@build-box");
        assert_eq!(out[0]["host"], "build-box");
        assert_eq!(out[0]["self"], false);
        assert_eq!(out[0]["online"], true);
        assert_eq!(out[0]["agents"][0]["handle"], "Agent Two");
    }
}
