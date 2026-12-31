//! The host commands, in one place (docs/plans/remote-hosts.md phase 7b):
//! what a Window asks of the Host of its Profile. The desktop app runs them
//! for a local Profile (its `host_call` command) and an Abundio server for a
//! remote one (each request on its connection), so there is one copy of
//! every command, and using the app locally tests the server's code.
//!
//! [`dispatch`] takes the command's name and the arguments the Window passed
//! to `invoke` (camelCase, as Tauri would have read them) and answers with
//! what the command returns, or its error. `commands.json` declares every
//! command routed here (ADR-0089); tests hold it to the branches below and
//! the arguments they read.

use std::collections::HashMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AbundioError;
use crate::event_sink::{ClientId, Events, EventsExt};
use crate::workspace_store::{Tab, TabUpdate, WorkspaceStore, WorkspaceUpdate};

/// What the Host knows of its Clients (the Windows showing its Profiles).
pub trait HostClients: Send + Sync {
    /// Every Client and the Profile it shows.
    fn profiles(&self) -> HashMap<String, String>;
    /// Whether the Client is still there (a spawn for a Window that closed
    /// meanwhile is killed).
    fn is_alive(&self, client: &ClientId) -> bool;
    /// A Window on this Host says which of its Profiles it shows (a remote
    /// Window, phase 7d). The desktop app keeps its own Windows' Profiles
    /// itself, so it has nothing to do here.
    fn set_profile(&self, _client: &ClientId, _profile_id: &str) {}
    /// Who holds a Workspace open (ADR-0097): one per connected app's
    /// Window. Window labels repeat across apps (every app has a `main`), so
    /// a server keys them by connection too; the desktop app's labels are
    /// its own and unique.
    fn holder_key(&self, client: &ClientId) -> String {
        client.as_str().to_string()
    }
    /// Whether the holder `key` (from `holder_key`) is still connected.
    fn holder_alive(&self, key: &str) -> bool {
        self.is_alive(&ClientId::from(key))
    }
    /// Whether a terminal keeps running when its Client goes: on a Host. The
    /// desktop app ends its terminals with their Window.
    fn ptys_outlive_clients(&self) -> bool {
        false
    }
}

/// Everything a host command reaches.
pub struct Host<'a> {
    pub workspaces: &'a WorkspaceStore,
    pub profiles: &'a crate::profile_store::ProfileStore,
    pub ptys: &'a crate::pty_manager::PtyManager,
    pub status: &'a crate::status_store::StatusStore,
    pub layouts: &'a crate::layout_store::LayoutStore,
    pub agents: &'a crate::shell_integration::AgentCommands,
    pub env: Option<&'a crate::env_vars::EnvVarStore>,
    pub hook_env: Option<crate::pty_manager::HookEnv>,
    pub events: &'a Events,
    pub clients: &'a dyn HostClients,
    pub files: &'a crate::file_watcher::FileWatcher,
    pub git: &'a crate::git_scheduler::GitScheduler,
    pub worktrees: &'a crate::worktree_watcher::WorktreeWatcher,
    /// The Removing worktrees (ADR-0068).
    pub removals: &'a crate::worktree_removals::WorktreeRemovals,
    pub search: &'a crate::search::SearchManager,
    pub prompt_actions: &'a crate::prompt_actions::PromptActionStore,
    pub handles: &'a crate::agent_names::HandleReservations,
    /// Once per process: the first Window's start provisions hooks and the
    /// skill; the rest find it done.
    pub hooks_guard: &'a crate::agent_hooks::StartupProvisionGuard,
    pub skill_guard: &'a crate::agent_skills::SkillStartupGuard,
    /// Agent control: the requests waiting on a Window's answer, and who
    /// waits on whom (`control_host.rs`).
    pub pending: &'a crate::control_protocol::PendingRequests,
    pub waits: &'a crate::control_protocol::WaitGraph,
    /// This Host's **Container workspaces** (ADR-0071).
    pub containers: &'a crate::container::Containers,
    /// Which connected Clients have each Workspace open (ADR-0097): the last
    /// one to close it ends its terminals and stops its container.
    pub holders: &'a crate::workspace_holders::WorkspaceHolders,
    /// What Agent control keeps here itself (ADR-0100).
    pub control: &'a crate::control_state::ControlState,
    /// Bringing the Agents back after this server restarted (ADR-0101);
    /// `None` in the desktop app, whose terminals live as long as it does.
    pub bring_back: Option<&'a crate::bring_back::BringBack>,
    /// The **Repeating tasks** and their Runs (ADR-0103).
    pub repeating: &'a std::sync::Arc<crate::repeating_runs::Repeating>,
}

fn bad_args(command: &str, e: serde_json::Error) -> AbundioError {
    AbundioError::InvalidOperation(format!("{command}: bad arguments: {e}"))
}

fn args<T: DeserializeOwned>(command: &str, args: Value) -> Result<T, AbundioError> {
    #[cfg(test)]
    if crate::arg_probe::record::<T>() {
        return Err(AbundioError::InvalidOperation("probe".into()));
    }
    // `invoke` with no arguments sends nothing at all.
    let args = if args.is_null() { Value::Object(Default::default()) } else { args };
    serde_json::from_value(args).map_err(|e| bad_args(command, e))
}

fn json<T: Serialize>(v: T) -> Result<Value, AbundioError> {
    serde_json::to_value(v).map_err(|e| AbundioError::InvalidOperation(e.to_string()))
}

/// The arguments of one command, as a struct read from the Window's camelCase
/// keys: `a!(command, args, { pty_id: String, cols: u16 })`.
macro_rules! a {
    ($cmd:expr, $args:expr, { $($name:ident : $ty:ty),* $(,)? }) => {{
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        #[allow(dead_code)]
        struct A { $($name: $ty),* }
        let a: A = args($cmd, $args)?;
        a
    }};
}

/// The Windows to tell of a change to the Tabs of a Workspace of
/// `profile_id`: every one showing that Profile but `origin`, which made the
/// change itself (`None`: the Host did; tell them all).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TabsChanged {
    workspace_id: String,
    tabs: Vec<Tab>,
}

pub fn send_tabs_changed(
    workspaces: &WorkspaceStore,
    profiles: &HashMap<String, String>,
    events: &Events,
    origin: Option<&ClientId>,
    workspace_id: &str,
    profile_id: &str,
) {
    let nobody = ClientId(String::new());
    let targets = crate::layout_store::broadcast_targets(profiles, profile_id, origin.unwrap_or(&nobody));
    if targets.is_empty() {
        return;
    }
    let tabs = match workspaces.list_tabs(workspace_id) {
        Ok(tabs) => tabs,
        Err(e) => {
            log::warn!("[tabs] cannot list {workspace_id}'s Tabs to send: {e}");
            return;
        }
    };
    let payload = TabsChanged { workspace_id: workspace_id.to_string(), tabs };
    for client in targets {
        events.to_client(&client, "tabs-changed", &payload);
    }
}

/// The Profile's other Windows (on a Host: those of other apps too), which
/// must hear what `client` changed in the Profile's shared state (phase 9).
fn others_on_profile(host: &Host, client: &ClientId, profile_id: &str) -> Vec<ClientId> {
    crate::layout_store::broadcast_targets(&host.clients.profiles(), profile_id, client)
}

/// The Profile's Workspaces changed (made, renamed, moved, deleted): its
/// other Windows read the list again.
fn workspaces_changed(host: &Host, client: &ClientId, profile_id: &str) {
    for target in others_on_profile(host, client, profile_id) {
        host.events.to_client(&target, "workspaces-changed", serde_json::json!({ "profileId": profile_id }));
    }
}

/// Run one host command for `client`. `None` when the command is not one of
/// these.
pub fn dispatch(host: &Host, client: &ClientId, command: &str, raw: Value) -> Option<Result<Value, AbundioError>> {
    run(host, client, command, raw).transpose()
}

fn run(host: &Host, client: &ClientId, command: &str, raw: Value) -> Result<Option<Value>, AbundioError> {
    use crate::file_explorer as fe;
    use crate::orchestrator as orch;
    use crate::prompt_actions as pa;
    use crate::git_commands as gc;
    use crate::worktree_commands as wt;
    let c = command;
    let out = match command {
        // ── Terminals ──
        "pty_spawn" => json(pty_spawn(host, client, args(c, raw)?)?)?,
        "pty_write" => {
            let a = a!(c, raw, { pty_id: String, data: String });
            // Typing from a Client whose view has another size: the PTY
            // takes its size first (last-actor sizing, phase 9).
            if let Some((cols, rows)) = host.ptys.sizes.typed(client.as_str(), &a.pty_id) {
                host.ptys.resize(&a.pty_id, cols, rows)?;
            }
            host.control.note_input(client.as_str());
            host.repeating.typed(&a.pty_id, &a.data);
            // As typed in xterm.js: UTF-8 text.
            json(host.ptys.write(&a.pty_id, a.data.into_bytes())?)?
        }
        "pty_resize" => {
            let a = a!(c, raw, { pty_id: String, cols: u16, rows: u16 });
            match host.ptys.sizes.resized(client.as_str(), &a.pty_id, (a.cols, a.rows)) {
                Some((cols, rows)) => json(host.ptys.resize(&a.pty_id, cols, rows)?)?,
                None => json(())?,
            }
        }
        "pty_kill" => json(host.ptys.kill(&a!(c, raw, { pty_id: String }).pty_id)?)?,
        "pty_alive" => json(host.ptys.alive(&a!(c, raw, { pty_ids: Vec<String> }).pty_ids))?,
        "pty_redraw" => {
            json(host.ptys.redraw(&a!(c, raw, { pty_id: String }).pty_id, crate::pty_redraw::Redraw::Gentle)?)?
        }
        "pty_clear" => {
            let a = a!(c, raw, { pane_id: String, redraw: bool });
            json(pty_clear(host, &a.pane_id, a.redraw)?)?
        }
        "pty_read_screen" => {
            let a = a!(c, raw, { pty_id: String, visible: bool, lines: Option<usize> });
            json(host.ptys.read_screen(&a.pty_id, a.visible, a.lines)?)?
        }
        "pty_set_scrollback" => {
            host.ptys.set_scrollback(a!(c, raw, { lines: usize }).lines);
            Value::Null
        }
        "pty_read_log" => json(host.ptys.recordings.read_log(&a!(c, raw, { log_id: String }).log_id)?)?,
        "pty_delete_log" => json(host.ptys.recordings.delete_log(&a!(c, raw, { log_id: String }).log_id)?)?,
        "pty_cleanup_stale_logs" => {
            json(host.ptys.recordings.cleanup_stale_logs(&a!(c, raw, { pane_ids: Vec<String> }).pane_ids)?)?
        }
        "pty_write_snapshot" => {
            let a = a!(c, raw, { pane_id: String, data: String });
            json(host.ptys.recordings.write_snapshot(&a.pane_id, &a.data)?)?
        }
        "pty_read_snapshot" => json(host.ptys.recordings.read_snapshot(&a!(c, raw, { pane_id: String }).pane_id)?)?,
        "default_shell" => json(crate::shell_env::default_shell())?,
        "list_available_shells" => json(crate::shell_env::list_available_shells())?,

        // ── Status ──
        "status_apply" => {
            let a = a!(c, raw, { ops: Vec<crate::status_store::StatusOp> });
            let config = host.status.config();
            let updates: Vec<_> = a.ops.into_iter().filter_map(|op| host.status.run_op(client, op, &config)).collect();
            json(updates)?
        }
        "status_byte_threshold_set" => {
            host.status.set_byte_threshold(a!(c, raw, { bytes: i64 }).bytes);
            Value::Null
        }
        "agent_commands_set" => {
            let a = a!(c, raw, {
                list: Vec<crate::shell_integration::AgentCommand>,
                hooks_enabled: Option<bool>,
                declined: Option<Vec<String>>,
            });
            host.agents.set(a.list);
            if let Some(hooks) = a.hooks_enabled {
                host.agents.set_offer_settings(hooks, &a.declined.unwrap_or_default());
            }
            Value::Null
        }
        // ── Watch offer (docs/plans/watch-offer.md) ──
        "watch_offer_close" => {
            // `watched`: the answer was Enable, so the other panes running
            // the Agent are offered a restart instead. `pane_id`: the pane
            // answered, whose banner closes in every Window showing it. `pane_only`: the
            // answer was about that pane alone (a restart offer's).
            let a = a!(c, raw, {
                agent_id: String,
                pane_id: String,
                snooze: bool,
                watched: Option<bool>,
                pane_only: Option<bool>,
            });
            if a.snooze {
                host.agents.snooze(&a.agent_id);
            }
            host.events.broadcast(
                crate::shell_integration::WATCH_OFFER_CLOSED_EVENT,
                serde_json::json!({
                    "agentId": a.agent_id,
                    "watched": a.watched.unwrap_or(false),
                    "paneId": a.pane_id,
                    "paneOnly": a.pane_only.unwrap_or(false),
                }),
            );
            Value::Null
        }

        // ── Layouts and Tabs ──
        "layout_apply" => {
            let a = a!(c, raw, { tab_id: String, ops: Vec<crate::layout_ops::LayoutOp> });
            let applied = host.layouts.apply(host.workspaces, &a.tab_id, &a.ops, &|id| host.ptys.is_live(id))?;
            if applied.changed {
                let profiles = host.clients.profiles();
                for target in crate::layout_store::broadcast_targets(&profiles, &applied.profile_id, client) {
                    host.events.to_client(&target, "layout-changed", &applied.state);
                }
            }
            json(applied.state)?
        }
        "tab_list" => json(host.workspaces.list_tabs(&a!(c, raw, { workspace_id: String }).workspace_id)?)?,
        "tab_create" => {
            let a = a!(c, raw, { workspace_id: String, name: String });
            let tab = host.workspaces.create_tab(&a.workspace_id, &a.name)?;
            if let Some(profile_id) = host.workspaces.profile_of(&a.workspace_id)? {
                tabs_changed(host, client, &a.workspace_id, &profile_id);
            }
            json(tab)?
        }
        "tab_delete" => {
            let id = a!(c, raw, { id: String }).id;
            host.layouts.forget(&id);
            let owner = host.workspaces.tab_owner(&id)?;
            host.workspaces.delete_tab(&id)?;
            if let Some((workspace_id, profile_id)) = owner {
                tabs_changed(host, client, &workspace_id, &profile_id);
            }
            Value::Null
        }
        "tab_update" => {
            let a = a!(c, raw, { id: String, updates: TabUpdate });
            // A layout written here bypasses the layout store: let it read afresh.
            if a.updates.layout_json.is_some() {
                host.layouts.forget(&a.id);
            }
            let tab_level = a.updates.name.is_some() || a.updates.position.is_some();
            host.workspaces.update_tab(&a.id, a.updates)?;
            if tab_level {
                if let Some((workspace_id, profile_id)) = host.workspaces.tab_owner(&a.id)? {
                    tabs_changed(host, client, &workspace_id, &profile_id);
                }
            }
            Value::Null
        }
        "tab_reorder" => {
            let a = a!(c, raw, { workspace_id: String, ids: Vec<String> });
            let (order, changed) = host.workspaces.reorder_tabs(&a.workspace_id, &a.ids)?;
            if changed {
                if let Some(profile_id) = host.workspaces.profile_of(&a.workspace_id)? {
                    tabs_changed(host, client, &a.workspace_id, &profile_id);
                }
            }
            json(order)?
        }

        // ── Workspaces ──
        "workspace_list" => json(host.workspaces.list(&a!(c, raw, { profile_id: String }).profile_id)?)?,
        "workspace_create" => {
            let a = a!(c, raw, { name: String, root_folder: String, profile_id: String });
            let made = {
                let _making = host.control.making_workspace();
                create_workspace(host, &a.name, &a.root_folder, &a.profile_id)?
            };
            workspaces_changed(host, client, &a.profile_id);
            json(made)?
        }
        "workspace_update" => {
            let a = a!(c, raw, { id: String, updates: WorkspaceUpdate });
            if let Some(folder) = &a.updates.root_folder {
                if let Some(profile_id) = host.workspaces.profile_of(&a.id)? {
                    crate::workspace_folders::enforce(&folder_check(host, folder, &profile_id, Some(&a.id))?)?;
                }
            }
            let before = a.updates.root_folder.as_ref().and_then(|_| host.containers.folder_of(&a.id));
            host.workspaces.update(&a.id, a.updates)?;
            // A container mounts the folder it was made for (ADR-0071).
            if before.is_some_and(|b| host.containers.folder_of(&a.id).is_some_and(|now| now != b)) {
                host.containers.folder_changed(&a.id);
            }
            if let Some(profile_id) = host.workspaces.profile_of(&a.id)? {
                workspaces_changed(host, client, &profile_id);
            }
            json(())?
        }
        "workspace_delete" => {
            let id = a!(c, raw, { id: String }).id;
            json(delete_workspace(host, Some(client), &id)?)?
        }
        // **Close workspace** (ADR-0097): what the Window's warning needs to
        // know first, then the close itself, decided again under the lock.
        "workspace_close_check" => json(close_check(host, client, &a!(c, raw, { id: String }).id))?,
        "workspace_close" => {
            let a = a!(c, raw, { id: String, forget: bool, only_if_kept: Option<bool> });
            json(if a.only_if_kept.unwrap_or(false) {
                close_workspace_if_kept(host, client, &a.id)
            } else {
                close_workspace(host, client, &a.id, a.forget)
            })?
        }
        // ── Container workspaces (ADR-0071) ──
        "container_get" => json(host.containers.info(&a!(c, raw, { workspace_id: String }).workspace_id))?,
        "container_set_enabled" => {
            let a = a!(c, raw, { workspace_id: String, enabled: bool });
            json(host.containers.set_enabled(&a.workspace_id, a.enabled)?)?
        }
        "container_prepare" => {
            let ws = a!(c, raw, { workspace_id: String }).workspace_id;
            let info = host.containers.prepare(&ws)?;
            host.holders.hold(&host.clients.holder_key(client), &ws);
            json(info)?
        }
        // The Pasted image cache (remote and container image hand-off): the
        // Host picks the folder and name, never the Window.
        "pasted_image_save" => {
            let a = a!(c, raw, { workspace_id: String, png: String });
            json(serde_json::json!({ "path": crate::pasted_images::save(host.containers, &a.workspace_id, &a.png)? }))?
        }
        "container_reset" => json(host.containers.reset(&a!(c, raw, { workspace_id: String }).workspace_id)?)?,
        "container_restart" => json(host.containers.restart(&a!(c, raw, { workspace_id: String }).workspace_id)?)?,
        // **Shared containers** (ADR-0084): run in another Workspace's
        // container, or (`null`) in one of its own again.
        "container_set_shared_with" => {
            let a = a!(c, raw, { workspace_id: String, owner_workspace_id: Option<String> });
            json(host.containers.set_shared_with(&a.workspace_id, a.owner_workspace_id.as_deref())?)?
        }
        "container_copy_now" => {
            host.containers.copy_now(&a!(c, raw, { workspace_id: String }).workspace_id)?;
            Value::Null
        }
        "container_set_copy_skills" => {
            let a = a!(c, raw, { workspace_id: String, copy: bool });
            json(host.containers.set_copy_skills(&a.workspace_id, a.copy)?)?
        }
        "container_set_copy_mcp" => {
            let a = a!(c, raw, { workspace_id: String, copy: bool });
            json(host.containers.set_copy_mcp(&a.workspace_id, a.copy)?)?
        }
        "container_set_firewall" => {
            let a = a!(c, raw, { workspace_id: String, firewall: Option<crate::container_firewall::Firewall> });
            json(host.containers.set_firewall(&a.workspace_id, a.firewall)?)?
        }
        "container_default_firewall" => json(host.containers.default_firewall()?)?,
        "container_set_default_firewall" => {
            let a = a!(c, raw, { firewall: crate::container_firewall::Firewall });
            json(host.containers.set_default_firewall(a.firewall)?)?
        }
        "container_blocked_sites" => json(host.containers.blocked_sites(&a!(c, raw, { workspace_id: String }).workspace_id))?,
        "container_set_port" => {
            let a = a!(c, raw, { workspace_id: String, port: u16, forwarded: Option<bool> });
            json(match a.forwarded {
                Some(on) => host.containers.set_port(&a.workspace_id, a.port, on)?,
                None => host.containers.forget_port(&a.workspace_id, a.port)?,
            })?
        }
        "container_set_port_policy" => {
            let a = a!(c, raw, { workspace_id: String, policy: crate::container_store::PortPolicy });
            json(host.containers.set_port_policy(&a.workspace_id, a.policy)?)?
        }
        "container_log" => json(host.containers.log_lines(&a!(c, raw, { workspace_id: String }).workspace_id))?,
        "container_agent_versions" => json(host.containers.agent_versions(&a!(c, raw, { workspace_id: String }).workspace_id)?)?,
        "container_update_agents" => json(host.containers.update_agents(&a!(c, raw, { workspace_id: String }).workspace_id)?)?,
        "container_dockerfiles" => json(host.containers.dockerfiles(&a!(c, raw, { workspace_id: String }).workspace_id))?,
        "container_inherit" => {
            let a = a!(c, raw, { workspace_id: String, from_workspace_id: String, made_by: Option<String> });
            json(host.containers.inherit(&a.workspace_id, &a.from_workspace_id, a.made_by.as_deref())?)?
        }
        // **Profile containers** (ADR-0086).
        "container_join_profile" => {
            let a = a!(c, raw, { workspace_id: String, restart: bool });
            json(host.containers.join_profile(&a.workspace_id, a.restart)?)?
        }
        "profile_container_get" => {
            let id = a!(c, raw, { profile_id: String }).profile_id;
            let name = host.profiles.list()?.into_iter().find(|p| p.id == id).map(|p| p.name).unwrap_or_default();
            json(host.containers.profile_state(&id, &name)?)?
        }
        "profile_container_list" => {
            let mut out = Vec::new();
            for p in host.profiles.list()? {
                out.push(host.containers.profile_state(&p.id, &p.name)?);
            }
            json(out)?
        }
        "profile_container_plan" => {
            let id = a!(c, raw, { profile_id: String }).profile_id;
            let mut plan = host.containers.profile_plan(&id)?;
            let all = host.workspaces.list(&id)?;
            for m in &mut plan.moves {
                if let Some(w) = all.iter().find(|w| w.workspace.id == m.workspace_id) {
                    (m.terminals, m.agents) = live_terminals(host, &w.tabs);
                }
            }
            json(plan)?
        }
        "profile_container_enable" => {
            json(host.containers.profile_enable(&a!(c, raw, { profile_id: String }).profile_id)?)?
        }
        "profile_container_disable" => {
            let a = a!(c, raw, { profile_id: String, mode: crate::container::OffMode });
            json(host.containers.profile_disable(&a.profile_id, a.mode)?)?
        }
        "docker_contexts" => json(host.containers.docker_contexts()?)?,
        "container_context_usage" => json(host.containers.context_usage()?)?,
        "docker_check" => json(host.containers.docker_check())?,
        "workspace_folder_check" => {
            let a = a!(c, raw, { root_folder: String, profile_id: String });
            json(folder_check(host, &a.root_folder, &a.profile_id, None)?)?
        }
        "workspace_missing_folders" => {
            let rows = host.workspaces.folder_rows(&a!(c, raw, { profile_id: String }).profile_id)?;
            json(crate::workspace_store::missing_ids(rows, |p| std::path::Path::new(p).is_dir()))?
        }
        "workspace_reorder" => {
            let ids = a!(c, raw, { ids: Vec<String> }).ids;
            host.workspaces.reorder_workspaces(&ids)?;
            if let Some(profile_id) = ids.first().map(|id| host.workspaces.profile_of(id)).transpose()?.flatten() {
                workspaces_changed(host, client, &profile_id);
            }
            json(())?
        }
        "workspace_restore_set" => json(host.workspaces.restore_set(&a!(c, raw, { profile_id: String }).profile_id)?)?,
        "workspace_set_restore_active" => {
            let a = a!(c, raw, { profile_id: String, id: Option<String> });
            json(host.workspaces.set_restore_active(&a.profile_id, a.id.as_deref())?)?
        }
        // Every way into Opened passes here (`markWorkspaceOpened`), so this
        // is where a Client is put on the Workspace's holders (ADR-0097).
        "workspace_set_restore_opened" => {
            let a = a!(c, raw, { id: String, opened: bool });
            if a.opened {
                host.holders.hold(&host.clients.holder_key(client), &a.id);
            }
            let set = json(host.workspaces.set_restore_opened(&a.id, a.opened)?)?;
            if let Some(b) = host.bring_back {
                if a.opened {
                    b.try_now(&a.id);
                } else {
                    b.drop_workspace(host, &a.id);
                }
            }
            set
        }
        // ── Files ──
        "fs_list_dir" => json(fe::fs_list_dir(a!(c, raw, { path: String }).path)?)?,
        "fs_home_dir" => json(fe::fs_home_dir()?)?,
        "fs_roots" => json(fe::fs_roots()?)?,
        "fs_list_files" => {
            let a = a!(c, raw, { root_path: String, max_files: Option<usize> });
            json(fe::fs_list_files(a.root_path, a.max_files)?)?
        }
        "fs_index_workspace_files" => {
            json(fe::fs_index_workspace_files(a!(c, raw, { root_path: String }).root_path)?)?
        }
        "fs_read_file" => json(fe::fs_read_file(a!(c, raw, { path: String }).path)?)?,
        "fs_write_file" => {
            let a = a!(c, raw, { path: String, content: String });
            json(fe::fs_write_file(a.path, a.content)?)?
        }
        "fs_file_exists" => json(fe::fs_file_exists(a!(c, raw, { path: String }).path)?)?,
        "fs_path_kinds" => json(fe::fs_path_kinds(a!(c, raw, { paths: Vec<String> }).paths)?)?,
        "fs_create_file" => json(fe::fs_create_file(a!(c, raw, { path: String }).path)?)?,
        "fs_create_folder" => json(fe::fs_create_folder(a!(c, raw, { path: String }).path)?)?,
        "fs_rename" => {
            let a = a!(c, raw, { from: String, to: String });
            json(fe::fs_rename(a.from, a.to)?)?
        }
        "fs_delete" => json(fe::fs_delete(a!(c, raw, { path: String }).path)?)?,
        "fs_search" => {
            let params = a!(c, raw, { params: crate::search::SearchQuery }).params;
            json(crate::search::fs_search(host.search, host.events, client, params)?)?
        }
        "fs_search_cancel" => {
            json(crate::search::fs_search_cancel(host.search, &a!(c, raw, { search_id: String }).search_id)?)?
        }
        "fs_watch_start" => {
            let root = a!(c, raw, { root_path: String }).root_path;
            host.files.start_watching(host.events.clone(), client.as_str(), &root)?;
            // A start sent just before the Window closed would hold a watch
            // nothing releases: let go if the Window is already gone.
            if !host.clients.is_alive(client) {
                host.files.stop_watching(client.as_str(), &root);
            }
            Value::Null
        }
        "fs_watch_file_start" => {
            let path = a!(c, raw, { path: String }).path;
            host.files.start_watching_file(host.events.clone(), client.as_str(), &path)?;
            if !host.clients.is_alive(client) {
                host.files.stop_watching(client.as_str(), &path);
            }
            Value::Null
        }
        "fs_watch_file_stop" => {
            host.files.stop_watching(client.as_str(), &a!(c, raw, { path: String }).path);
            Value::Null
        }
        "fs_watch_stop" => {
            host.files.stop_watching(client.as_str(), &a!(c, raw, { root_path: String }).root_path);
            Value::Null
        }

        // ── Git ──
        "git_changed_files" => {
            let a = a!(c, raw, { cwd: String, base_branch: Option<String> });
            json(gc::git_changed_files(a.cwd, a.base_branch)?)?
        }
        "git_repo_slug" => json(gc::git_repo_slug(a!(c, raw, { cwd: String }).cwd)?)?,
        "git_snapshot_worktree" => json(gc::git_snapshot_worktree(a!(c, raw, { cwd: String }).cwd)?)?,
        "git_diff_trees" => {
            let a = a!(c, raw, { cwd: String, start_oid: String, end_oid: String });
            json(gc::git_diff_trees(a.cwd, a.start_oid, a.end_oid)?)?
        }
        "git_fetch_bundle" => {
            let a = a!(c, raw, { cwd: String, base_branch: Option<String> });
            json(gc::git_fetch_bundle(a.cwd, a.base_branch)?)?
        }
        "git_file_diff" => {
            let a = a!(c, raw, { cwd: String, file_path: String, section: String, base_branch: Option<String> });
            json(gc::git_file_diff(a.cwd, a.file_path, a.section, a.base_branch)?)?
        }
        "git_commit_files" => {
            let a = a!(c, raw, { cwd: String, oid: String });
            json(gc::git_commit_files(a.cwd, a.oid)?)?
        }
        "git_commit_file_diff" => {
            let a = a!(c, raw, { cwd: String, oid: String, file_path: String });
            json(gc::git_commit_file_diff(a.cwd, a.oid, a.file_path)?)?
        }
        "git_conflict_file" => {
            let a = a!(c, raw, { cwd: String, file_path: String });
            json(gc::git_conflict_file(a.cwd, a.file_path)?)?
        }
        "git_stage_path" => {
            let a = a!(c, raw, { cwd: String, file_path: String });
            json(gc::git_stage_path(a.cwd, a.file_path)?)?
        }
        "git_branch_info" => json(gc::git_branch_info(a!(c, raw, { cwd: String }).cwd)?)?,
        "git_status_fingerprint" => json(gc::git_status_fingerprint(a!(c, raw, { cwd: String }).cwd)?)?,
        "git_list_branches" => json(gc::git_list_branches(a!(c, raw, { cwd: String }).cwd)?)?,
        "git_workspaces_summary" => {
            let requests = a!(c, raw, { requests: Vec<gc::WorkspaceGitRequest> }).requests;
            let ids: Vec<String> = requests.iter().map(|r| r.workspace_id.clone()).collect();
            let summaries = gc::git_workspaces_summary(requests);
            // While the folders are there to say it (`worktree_sync.rs`).
            for id in ids {
                if let Err(e) = crate::worktree_sync::remember(host, &id) {
                    log::warn!("[worktree] cannot remember {id}'s repository: {e}");
                }
            }
            json(summaries)?
        }
        "git_scheduler_start" => {
            let a = a!(c, raw, { workspace_id: String, root_path: String, base_branch: Option<String> });
            host.git.start(host.events.clone(), client.as_str(), a.workspace_id.clone(), a.root_path, a.base_branch);
            // See `fs_watch_start`.
            if !host.clients.is_alive(client) {
                host.git.stop(client.as_str(), &a.workspace_id);
            }
            Value::Null
        }
        "git_fetch_upstream" => {
            let a = a!(c, raw, { cwd: String, background: Option<bool> });
            let outcome =
                crate::git_upstream::fetch_upstream(&a.cwd, a.background.unwrap_or(false))?;
            if let crate::git_upstream::FetchOutcome::Fetched { common_dir } = &outcome {
                host.git.refresh_repo(common_dir);
            }
            json(outcome)?
        }
        "git_pull_ff" => {
            let cwd = a!(c, raw, { cwd: String }).cwd;
            let outcome = crate::git_upstream::pull_ff(&cwd)?;
            // The fetch may have moved every worktree's counts, and the pull
            // moved this one's HEAD.
            if let Some(common) = crate::git_upstream::common_dir(&cwd) {
                host.git.refresh_repo(&common);
            }
            json(outcome)?
        }
        "git_scheduler_stop" => {
            host.git.stop(client.as_str(), &a!(c, raw, { workspace_id: String }).workspace_id);
            Value::Null
        }

        // ── Worktrees ──
        "list_repo_worktrees" => json(wt::list_repo_worktrees(a!(c, raw, { cwd: String }).cwd)?)?,
        "worktree_add" => {
            let a = a!(c, raw, { primary_cwd: String, branch: String, path: String });
            json(wt::worktree_add(a.primary_cwd, a.branch, a.path)?)?
        }
        "worktree_remove" => {
            let a = a!(c, raw, { primary_cwd: String, worktree_path: String, workspace_id: Option<String> });
            match a.workspace_id {
                // Remove worktree: a Removing worktree, finished here (ADR-0068).
                Some(id) => json(crate::worktree_removals::run(host, &id, &a.primary_cwd, &a.worktree_path)?)?,
                // A failed create's clean-up: no Workspace yet.
                None => json(wt::worktree_remove(a.primary_cwd, a.worktree_path)?)?,
            }
        }
        "worktree_removals_list" => {
            json(host.removals.of_profile(&a!(c, raw, { profile_id: String }).profile_id))?
        }
        "worktrees_drop_removed" => {
            json(crate::worktree_sync::drop_removed(host, &a!(c, raw, { profile_id: String }).profile_id)?)?
        }
        "worktree_dirty" => json(wt::worktree_dirty(a!(c, raw, { cwd: String }).cwd)?)?,
        "worktree_watch_set" => {
            let dirs = a!(c, raw, { common_dirs: Vec<String> }).common_dirs;
            host.worktrees.set_watched(host.events, client.as_str(), dirs);
            Value::Null
        }
        // ── Environment variables ──
        c if c.starts_with("env_") => return env(host, c, raw).map(Some),

        // ── Agents ──
        "list_installed_agent_commands" => {
            json(crate::agent_registry::list_installed_agent_commands(a!(c, raw, { commands: Vec<String> }).commands))?
        }
        "agents_path_is_resolved" => json(crate::agent_registry::agents_path_is_resolved())?,
        "agents_claim_seeding" => json(crate::agent_registry::agents_claim_seeding(host.workspaces)?)?,
        "agents_commit_seeding" => json(crate::agent_registry::agents_commit_seeding(host.workspaces)?)?,
        "agent_hook_status" => json(crate::agent_hooks::agent_hook_status()?)?,
        "agent_hooks_provision" => {
            let a = a!(c, raw, { enabled: bool, enabled_agents: Vec<String> });
            json(crate::agent_hooks::provision(a.enabled, &a.enabled_agents)?)?
        }
        "agent_hooks_provision_startup" => {
            let a = a!(c, raw, { enabled: bool, enabled_agents: Vec<String> });
            if host.hooks_guard.claim() {
                // The invisible path: leave a breadcrumb where a dev can see it.
                log::info!("startup hook provisioning: enabled={}, agents={:?}", a.enabled, a.enabled_agents);
                if let Err(e) = crate::agent_hooks::provision(a.enabled, &a.enabled_agents) {
                    log::warn!("startup hook provisioning failed: {e}");
                    return Err(e);
                }
            }
            Value::Null
        }
        "ensure_agent_hooks" => {
            let a = a!(c, raw, { agent_id: String, enabled: bool });
            json(crate::agent_hooks::ensure_agent_hooks(&a.agent_id, a.enabled)?)?
        }
        "agent_skill_provision" => {
            let a = a!(c, raw, { enabled: bool, enabled_agents: Vec<String> });
            let paths = crate::agent_skills::SkillPaths::for_user()?;
            json(crate::agent_skills::provision_at(&paths, a.enabled, &a.enabled_agents)?)?
        }
        "agent_skill_provision_startup" => {
            let a = a!(c, raw, { enabled: bool, enabled_agents: Vec<String> });
            if host.skill_guard.claim() {
                log::info!("startup skill provisioning: enabled={}", a.enabled);
                let paths = crate::agent_skills::SkillPaths::for_user()?;
                if let Err(e) = crate::agent_skills::provision_at(&paths, a.enabled, &a.enabled_agents) {
                    log::warn!("startup skill provisioning: {e}");
                    return Err(e);
                }
            }
            Value::Null
        }
        "agent_skill_status" => json(crate::agent_skills::status_at(&crate::agent_skills::SkillPaths::for_user()?))?,
        "agent_handle_check" => {
            let a = a!(c, raw, { workspace_id: String, pane_id: String, handle: String });
            json(host.handles.check(host.workspaces, &a.workspace_id, &a.pane_id, &a.handle)?)?
        }
        "agent_handle_default" => {
            let a = a!(c, raw, { workspace_id: String, pane_id: String, prefix: Option<String> });
            json(host.handles.take_default(host.workspaces, &a.workspace_id, &a.pane_id, a.prefix.as_deref())?)?
        }
        // ── Host settings (ADR-0064) ──
        "host_settings_get" => json(crate::host_settings::get(host.workspaces)?)?,
        "host_settings_set" => {
            let settings = a!(c, raw, { settings: crate::host_settings::HostSettings }).settings;
            let agents_before = crate::host_settings::get(host.workspaces).ok().flatten().map(|s| s.enabled_builtins());
            crate::host_settings::set(host.workspaces, &settings)?;
            // An Allow list lets in the sites of the Agents switched on.
            if agents_before.as_ref() != Some(&settings.enabled_builtins()) {
                host.containers.agents_changed();
            }
            if let Some(b) = host.bring_back.filter(|_| !settings.brings_agents_back()) {
                b.drop_all(host);
            }
            settings.apply_to(host.agents);
            if let Some(n) = settings.scrollback {
                host.ptys.set_scrollback(n);
            }
            // Every Client of this Host, the one that changed them too: its
            // other Windows and Settings follow.
            host.events.broadcast(crate::host_settings::CHANGED_EVENT, &settings);
            Value::Null
        }
        "agent_control_enabled" => json(crate::control_protocol::enabled(host.workspaces))?,
        "agent_control_set_enabled" => {
            let on = a!(c, raw, { enabled: bool }).enabled;
            json(host.workspaces.set_setting(crate::control_protocol::SETTING_KEY, if on { "1" } else { "0" })?)?
        }

        // ── Prompt actions ──
        // The Orchestrator's suggested questions, on this computer (Prompt
        // actions are this computer's, ADR-0064), whatever the Orchestrator's
        // Host.
        "prompt_actions_seed_orchestrator" => {
            if host.prompt_actions.seed_orchestrator_actions()? {
                crate::prompt_actions::broadcast(host.events);
            }
            Value::Null
        }
        "prompt_actions_list" => json(pa::prompt_actions_list(host.prompt_actions)?)?,
        "prompt_action_create" => {
            let action = a!(c, raw, { action: pa::PromptActionCreate }).action;
            json(pa::prompt_action_create(host.events, host.prompt_actions, action)?)?
        }
        "prompt_action_update" => {
            let a = a!(c, raw, { id: String, updates: pa::PromptActionUpdate });
            json(pa::prompt_action_update(host.events, host.prompt_actions, a.id, a.updates)?)?
        }
        "prompt_action_delete" => {
            json(pa::prompt_action_delete(host.events, host.prompt_actions, a!(c, raw, { id: String }).id)?)?
        }
        "prompt_actions_reorder" => {
            json(pa::prompt_actions_reorder(host.events, host.prompt_actions, a!(c, raw, { ids: Vec<String> }).ids)?)?
        }

        // ── Notes and statistics ──
        "note_get" => json(host.workspaces.note(&a!(c, raw, { workspace_id: String }).workspace_id)?)?,
        // A save names the revision it was made from; an outdated one is
        // refused and answered with the note as it is (ADR-0100).
        "note_set" => {
            use crate::workspace_store::NoteSave;
            let a = a!(c, raw, { workspace_id: String, content: String, base_revision: i64 });
            match host.workspaces.save_note(&a.workspace_id, &a.content, Some(a.base_revision))? {
                NoteSave::Outdated(note) => json(serde_json::json!({ "saved": false, "note": note }))?,
                NoteSave::Saved { revision } => {
                    if let Some(profile_id) = host.workspaces.profile_of(&a.workspace_id)? {
                        for target in others_on_profile(host, client, &profile_id) {
                            host.events.to_client(
                                &target,
                                "note-changed",
                                serde_json::json!({
                                    "workspaceId": a.workspace_id, "content": a.content, "revision": revision,
                                }),
                            );
                        }
                    }
                    json(serde_json::json!({ "saved": true, "revision": revision }))?
                }
            }
        }
        "telemetry_record_turn" => {
            let a = a!(c, raw, {
                turn: crate::workspace_store::AgentTurnRecord,
                tokens: Option<crate::turn_tokens::FinishedTurn>,
            });
            host.workspaces.record_agent_turn(&a.turn)?;
            // The Window or the app closed on a Turn still at work. Its Agent
            // is stopped in the middle of a reply, or works on with nobody to
            // see the end (a remote Host): what it used so far is a part.
            let cut_off = a.turn.end_reason.as_deref() == Some("app_quit");
            if let Some(finished) = a.tokens.filter(|_| !cut_off) {
                let containers = host.containers.clone();
                let events = host.events.clone();
                let id = a.turn.id;
                crate::turn_tokens::finish(
                    host.status.turns().clone(),
                    crate::turn_tokens::Place { containers: containers.clone(), workspace_id: a.turn.workspace_id },
                    (a.turn.pty_id, a.turn.agent_id),
                    finished,
                    move |models| match containers.db().set_turn_tokens(&id, models) {
                        Ok(()) => events.broadcast(crate::turn_tokens::SAVED_EVENT, ()),
                        Err(e) => log::warn!("[tokens] cannot save a Turn's tokens: {e}"),
                    },
                );
            }
            json(())?
        }
        "telemetry_models" => {
            let a = a!(c, raw, { profile_id: String, from_ms: i64, to_ms: i64, agent_ids: Option<Vec<String>>, workspace_ids: Option<Vec<String>> });
            let filter = crate::workspace_store::TurnFilter::new(a.agent_ids, a.workspace_ids);
            json(host.workspaces.agent_turn_models(&a.profile_id, a.from_ms, a.to_ms, &filter)?)?
        }
        "telemetry_list_turns" => {
            let a = a!(c, raw, { profile_id: String, from_ms: i64, to_ms: i64, agent_ids: Option<Vec<String>>, workspace_ids: Option<Vec<String>> });
            let filter = crate::workspace_store::TurnFilter::new(a.agent_ids, a.workspace_ids);
            json(host.workspaces.list_agent_turns(&a.profile_id, a.from_ms, a.to_ms, &filter)?)?
        }
        "telemetry_totals" => {
            let a = a!(c, raw, { profile_id: String, from_ms: i64, to_ms: i64, agent_ids: Option<Vec<String>>, workspace_ids: Option<Vec<String>> });
            let filter = crate::workspace_store::TurnFilter::new(a.agent_ids, a.workspace_ids);
            json(host.workspaces.agent_turn_totals(&a.profile_id, a.from_ms, a.to_ms, &filter)?)?
        }
        "telemetry_buckets" => {
            let a = a!(c, raw, {
                profile_id: String,
                from_ms: i64,
                to_ms: i64,
                bucket: String,
                group_by: String,
                agent_ids: Option<Vec<String>>,
                workspace_ids: Option<Vec<String>>,
            });
            json(host.workspaces.agent_turn_buckets(
                &a.profile_id,
                a.from_ms,
                a.to_ms,
                crate::workspace_store::Bucket::parse(&a.bucket)?,
                crate::workspace_store::GroupBy::parse(&a.group_by)?,
                &crate::workspace_store::TurnFilter::new(a.agent_ids, a.workspace_ids),
            )?)?
        }
        "telemetry_dimensions" => {
            let a = a!(c, raw, { profile_id: String, from_ms: i64, to_ms: i64 });
            json(host.workspaces.agent_turn_dimensions(&a.profile_id, a.from_ms, a.to_ms)?)?
        }

        // ── The Orchestrator ──
        "orchestrator_ensure" => {
            let profile_id = a!(c, raw, { profile_id: String }).profile_id;
            json(orch::orchestrator_ensure(host.events, host.workspaces, host.prompt_actions, profile_id)?)?
        }
        "orchestrator_folder_get" => {
            json(orch::orchestrator_folder_get(host.workspaces, a!(c, raw, { profile_id: String }).profile_id)?)?
        }
        "orchestrator_folder_set" => {
            let a = a!(c, raw, { profile_id: String, path: Option<String> });
            json(orch::orchestrator_folder_set(host.events, host.workspaces, a.profile_id, a.path)?)?
        }
        "orchestrator_agent_get" => {
            json(orch::orchestrator_agent_get(host.workspaces, a!(c, raw, { profile_id: String }).profile_id)?)?
        }
        "orchestrator_agent_set" => {
            let a = a!(c, raw, { profile_id: String, agent_id: Option<String> });
            json(orch::orchestrator_agent_set(host.workspaces, a.profile_id, a.agent_id)?)?
        }
        "orchestrator_tabs_list" => {
            json(orch::orchestrator_tabs_list(host.workspaces, a!(c, raw, { profile_id: String }).profile_id)?)?
        }
        "orchestrator_tab_add" => {
            let a = a!(c, raw, { profile_id: String, tab: crate::workspace_store::NewOrchestratorTab });
            json(orch::orchestrator_tab_add(host.workspaces, a.profile_id, a.tab)?)?
        }
        "orchestrator_tab_add_dropped" => {
            if !orch::may_add_dropped_tab(client.as_str()) {
                return Err(AbundioError::InvalidOperation(
                    "Only a Profile window opens dropped files".to_string(),
                ));
            }
            let a = a!(c, raw, { profile_id: String, workspace_id: String, path: String });
            json(orch::orchestrator_tab_add_dropped(host.workspaces, a.profile_id, a.workspace_id, a.path)?)?
        }
        "orchestrator_tab_remove" => {
            let a = a!(c, raw, { profile_id: String, id: String });
            json(orch::orchestrator_tab_remove(host.workspaces, a.profile_id, a.id)?)?
        }
        "orchestrator_tab_select" => {
            let a = a!(c, raw, { profile_id: String, id: Option<String> });
            json(orch::orchestrator_tab_select(host.workspaces, a.profile_id, a.id)?)?
        }
        "orchestrator_tab_reorder" => {
            let a = a!(c, raw, { profile_id: String, ids: Vec<String> });
            json(orch::orchestrator_tab_reorder(host.workspaces, a.profile_id, a.ids)?)?
        }
        "orchestrator_tab_set_view" => {
            let a = a!(c, raw, { profile_id: String, id: String, view: crate::workspace_store::MarkdownView });
            json(orch::orchestrator_tab_set_view(host.workspaces, a.profile_id, a.id, a.view)?)?
        }
        "orchestrator_tab_set_pdf_position" => {
            let a = a!(c, raw, { profile_id: String, id: String, position: crate::pdf_position::PdfPosition });
            json(orch::orchestrator_tab_set_pdf_position(host.workspaces, a.profile_id, a.id, a.position)?)?
        }
        // ── A Host's GitHub account (ADR-0095): asked by the desktop's PR
        // poller only for repositories this computer's account cannot see.
        "pr_host_fetch" => {
            let a = a!(c, raw, { repositories: Vec<String>, recheck_auth: Option<bool> });
            json(crate::gh_commands::host_pr_fetch(a.repositories, a.recheck_auth.unwrap_or(false)))?
        }
        "pr_host_mark_read" => {
            let a = a!(c, raw, { thread_id: String });
            json(crate::gh_commands::mark_thread_read(&a.thread_id))?
        }
        // ── Agent control: the Window's side of a call ──
        "agent_control_reply" => {
            let a = a!(c, raw, { id: String, reply: Value });
            // Only the Window the request was sent to may answer it.
            json(host.pending.reply_from(client.as_str(), &a.id, a.reply))?
        }
        // ── Attention flags and Progress lines (ADR-0100) ──
        "repeating_tasks_list" => {
            json(crate::repeating_runs::list(host, &a!(c, raw, { profile_id: String }).profile_id)?)?
        }
        "repeating_task_runs" => {
            let a = a!(c, raw, { workspace_id: String, task_id: String });
            json(crate::repeating_runs::runs(host, &a.workspace_id, &a.task_id)?)?
        }
        "repeating_task_create" => {
            let a = a!(c, raw, { workspace_id: String, task: crate::repeating_store::TaskInput });
            json(crate::repeating_runs::create(host, &a.workspace_id, a.task, None)?)?
        }
        "repeating_task_update" => {
            let a = a!(c, raw, { workspace_id: String, task_id: String, task: crate::repeating_store::TaskInput });
            json(crate::repeating_runs::update(host, &a.workspace_id, &a.task_id, a.task, None)?)?
        }
        "repeating_task_act" => {
            let a = a!(c, raw, { workspace_id: String, task_id: String, action: crate::repeating_runs::Action });
            json(crate::repeating_runs::act(host, &a.workspace_id, &a.task_id, a.action, None)?)?
        }
        "repeating_notices_claim" => {
            json(host.workspaces.take_repeating_notices(&a!(c, raw, { profile_id: String }).profile_id)?)?
        }
        "agent_signals_list" => {
            json(crate::control_signals::list(host, &a!(c, raw, { profile_id: String }).profile_id))?
        }
        "agent_signal_clear" => {
            let a = a!(c, raw, { profile_id: String, pane_id: String, flag_id: Option<String> });
            crate::control_signals::clear(host, &a.profile_id, &a.pane_id, a.flag_id.as_deref());
            Value::Null
        }
        // What the last restart of this server did (ADR-0101).
        "server_restart_get" => json(host.bring_back.and_then(|b| b.summary(host)))?,
        "server_restart_claim" => {
            let id = a!(c, raw, { id: String }).id;
            json(host.bring_back.and_then(|b| b.claim(host, &id)))?
        }
        "server_restart_notify" => {
            let id = a!(c, raw, { id: String }).id;
            json(host.bring_back.is_some_and(|b| b.claim_notification(&id)))?
        }
        "agent_control_pane_closed" => {
            // A pane closed: tell every Window (ADR-0055); its Spawned panes
            // may sit in Workspaces other Windows hold. Only a Window showing
            // a Profile holds panes.
            if host.clients.profiles().contains_key(client.as_str()) {
                let pane_id = a!(c, raw, { pane_id: String }).pane_id;
                if let (Some(now), Some(profile)) =
                    (host.control.clear_pane(&pane_id), host.clients.profiles().get(client.as_str()))
                {
                    crate::control_signals::changed(host, profile, &now);
                }
                host.events.broadcast("agent-control-pane-closed", serde_json::json!({ "paneId": pane_id }));
            }
            Value::Null
        }
        // ── Remote profiles (phase 7d): the Host's own Profiles ──
        "server_profile_list" => json(host.profiles.list()?)?,
        "server_profile_create" => {
            let profile = host.profiles.create(&a!(c, raw, { name: String }).name)?;
            host.events.broadcast("profiles-changed", ());
            json(profile)?
        }
        "server_profile_rename" => {
            let a = a!(c, raw, { id: String, name: String });
            let name = a.name.trim();
            if name.is_empty() {
                return Err(AbundioError::InvalidOperation("a Profile needs a name".into()));
            }
            host.profiles.update(&a.id, crate::profile_store::ProfileUpdate { name: Some(name.to_string()) })?;
            host.events.broadcast("profiles-changed", ());
            Value::Null
        }
        // Settings ▸ Profiles for a Host (phase 10d-3): never while a Window
        // shows it; its panes stop (here they outlive every Window), its
        // Workspaces go with it, never their folders.
        "server_profile_delete" => {
            let id = a!(c, raw, { id: String }).id;
            if host.clients.profiles().values().any(|p| p == &id) {
                return Err(AbundioError::InvalidOperation(
                    "a Window shows this Profile; close it there first".into(),
                ));
            }
            let workspaces: std::collections::HashSet<String> =
                host.workspaces.list(&id)?.into_iter().map(|w| w.workspace.id).collect();
            let orchestrator = host.workspaces.orchestrator_folder_of(&id).ok().flatten().filter(|f| {
                let rows = host.workspaces.all_folders().unwrap_or_default();
                !crate::workspace_folders::holds_work(&rows, std::path::Path::new(f))
            });
            // Their containers go too, only once the delete is allowed (it is
            // refused for the last Profile). Their records go with the rows.
            let containers = host.containers.rows_of(&workspaces);
            let profile_container = host.workspaces.profile_container(&id).ok().flatten();
            host.profiles.delete(&id)?;
            for row in containers {
                host.containers.remove_row(row);
            }
            // Its **Profile container** goes with it (ADR-0086); one with
            // members went with its owner's record above.
            if let Some(pc) = profile_container.filter(|pc| pc.parked) {
                host.containers.remove_parked(&pc);
            }
            for ws in &workspaces {
                no_longer_brought_back(host, ws);
            }
            for pty in host.ptys.ptys_of_workspaces(&workspaces) {
                let _ = host.ptys.kill(&pty);
            }
            if let Some(folder) = orchestrator {
                crate::orchestrator::forget_folder_at(&crate::app_paths::shared_root(), std::path::Path::new(&folder));
            }
            host.events.broadcast("profiles-changed", ());
            Value::Null
        }
        // Agent control for an Agent on the calling Client's computer
        // (ADR-0065): its answer as the `abundio` command would get it.
        "control_call" => {
            let a = a!(c, raw, { argv: Vec<String>, label: String, owner: String, request_id: Option<String>, plain_shell: Option<bool> });
            let plain = a.plain_shell.unwrap_or(false);
            let answer =
                crate::control_host::call_from_client(host, client, a.argv, &a.label, &a.owner, plain, a.request_id);
            serde_json::json!({ "status": answer.status, "body": answer.body })
        }
        // An owner on the Client's computer closed (`owner`), or the Client
        // left the Profile (none): its panes here become ordinary.
        "control_owner_gone" => {
            let a = a!(c, raw, { owner: Option<String> });
            // No owner: the Client left the Profile, which closes nothing
            // (ADR-0097); it no longer has its Workspaces open.
            if a.owner.is_none() {
                host.holders.drop_client(&host.clients.holder_key(client));
            }
            json(crate::control_host::owner_gone(host, client, a.owner.as_deref()))?
        }
        "control_cancel" => {
            let a = a!(c, raw, { owner: String, request_id: String });
            json(crate::control_host::cancel_from_client(host, client, &a.owner, &a.request_id))?
        }
        "client_profile_set" => {
            let a = a!(c, raw, { profile_id: String, time_zone: Option<String> });
            host.clients.set_profile(client, &a.profile_id);
            if let Some(zone) = a.time_zone {
                crate::repeating_control::note_client_time_zone(host, &zone);
            }
            Value::Null
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

/// One live PTY of a Workspace and its status, for the close warning
/// (`workspace_close_check`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosePty {
    pub pty_id: String,
    /// `None`: the Host has no status for it (yet).
    pub state: Option<crate::status_machine::DotState>,
    pub mode: Option<crate::status_machine::Mode>,
    pub shell_command_running: bool,
}

/// What closing a Workspace would do, asked before the Window warns
/// (ADR-0097): whether another connected Client has it open (then nothing
/// stops, and there is nothing to warn about) and the status of each of its
/// live PTYs, from the Host's own status store, since a Window has none for
/// panes it never showed.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseCheck {
    pub open_elsewhere: bool,
    pub ptys: Vec<ClosePty>,
}

/// Make a Workspace for a folder that is there (ADR-0079): one per folder in
/// a Profile, never an Orchestrator folder (GLOSSARY.md). The caller holds
/// `ControlState::making_workspace` and tells the Windows.
pub fn create_workspace(
    host: &Host,
    name: &str,
    folder: &str,
    profile_id: &str,
) -> Result<crate::workspace_store::WorkspaceWithTabs, AbundioError> {
    if !std::path::Path::new(folder).is_dir() {
        return Err(AbundioError::FolderMissing(folder.to_string()));
    }
    crate::workspace_folders::enforce(&folder_check(host, folder, profile_id, None)?)?;
    let made = host.workspaces.create(name, folder, profile_id)?;
    // Now, while its folder is there: it may be removed before any
    // git summary.
    if let Err(e) = crate::worktree_sync::remember(host, &made.workspace.id) {
        log::warn!("[worktree] cannot remember the repository of {folder}: {e}");
    }
    Ok(made)
}

/// Remove a Workspace for `client` (`None`: the Host does it itself, and
/// every Client is told).
pub fn delete_workspace(host: &Host, client: Option<&ClientId>, id: &str) -> Result<(), AbundioError> {
    let profile_id = host.workspaces.profile_of(id)?;
    // Its container, home volume, network and fence go with it, once
    // the delete is done; its record goes with the row, so read first.
    let rows = host.containers.rows_of([&id.to_string()]);
    host.workspaces.delete(id)?;
    for row in rows {
        host.containers.remove_row(row);
    }
    // Its terminals end with it, whoever had it open (ADR-0097), as a
    // worktree removal's do (`worktree_removals::finish`).
    host.holders.forget_workspace(id);
    no_longer_brought_back(host, id);
    end_ptys_of(host, id);
    if let Some(profile_id) = profile_id {
        workspaces_changed(host, client.unwrap_or(&ClientId(String::new())), &profile_id);
    }
    Ok(())
}

/// An Agent's `workspace close` (ADR-0100): it closes for everyone, whoever
/// has it open. The user's closes keep ADR-0097 (`close_workspace`).
pub fn close_for_everyone(host: &Host, workspace_id: &str) -> Result<(), AbundioError> {
    host.workspaces.set_restore_opened(workspace_id, false)?;
    host.holders.forget_workspace(workspace_id);
    no_longer_brought_back(host, workspace_id);
    end_ptys_of(host, workspace_id);
    if host.containers.info(workspace_id).enabled {
        host.containers.stop(workspace_id);
    }
    Ok(())
}

fn alive_test<'h>(host: &'h Host) -> impl Fn(&str) -> bool + 'h {
    move |c: &str| host.clients.holder_alive(c)
}

fn close_check(host: &Host, client: &ClientId, workspace_id: &str) -> CloseCheck {
    let ids: std::collections::HashSet<String> = [workspace_id.to_string()].into();
    let mut ptys: Vec<ClosePty> = host
        .ptys
        .ptys_of_workspaces(&ids)
        .into_iter()
        .filter(|id| host.ptys.is_live(id))
        .map(|pty_id| {
            let view = host.status.view(&pty_id);
            ClosePty {
                state: view.as_ref().map(|v| v.state),
                mode: view.as_ref().map(|v| v.mode),
                shell_command_running: view.is_some_and(|v| v.shell_command_running),
                pty_id,
            }
        })
        .collect();
    ptys.sort_by(|a, b| a.pty_id.cmp(&b.pty_id));
    CloseCheck { open_elsewhere: host.holders.open_elsewhere(&host.clients.holder_key(client), workspace_id, alive_test(host)), ptys }
}

/// A closed or removed Workspace's Agents are not started any more
/// (ADR-0101).
pub(crate) fn no_longer_brought_back(host: &Host, workspace_id: &str) {
    if let Some(b) = host.bring_back {
        b.drop_workspace(host, workspace_id);
    }
}

/// End every PTY started in `workspace_id`. Each status goes first, so the
/// end raises no Error status and no notification in any Window.
fn end_ptys_of(host: &Host, workspace_id: &str) {
    let ids: std::collections::HashSet<String> = [workspace_id.to_string()].into();
    for pty_id in host.ptys.ptys_of_workspaces(&ids) {
        host.status.remove(&pty_id);
        let _ = host.ptys.kill(&pty_id);
    }
}

/// What a close did: `ended` (the caller was the last connected Client),
/// `kept` (another still has it open, so nothing stopped) or, for a close
/// asked `onlyIfKept`, `wouldEnd` (no other connected Client has it open any
/// more, so nothing changed and the caller must decide again).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CloseAnswer {
    Ended,
    Kept,
    WouldEnd,
}

/// **Close workspace** for a caller that skipped its warning because the
/// check said another Client has it open (ADR-0097): the caller leaves the
/// list only while that is still so, decided under the holders' lock.
/// Otherwise nothing changes and the answer is `wouldEnd`, so a Window warns
/// again and Agent control refuses without `--force`: terminals the check
/// said would be kept never end unasked.
pub fn close_workspace_if_kept(host: &Host, client: &ClientId, workspace_id: &str) -> CloseAnswer {
    if host.holders.leave_if_kept(&host.clients.holder_key(client), workspace_id, alive_test(host)) {
        CloseAnswer::Kept
    } else {
        CloseAnswer::WouldEnd
    }
}

/// **Close workspace** for `client` (ADR-0097), in one step under the
/// holders' lock: the caller leaves the list; if another connected Client
/// is still on it, nothing else changes. Otherwise every PTY of the
/// Workspace ends, it leaves the restore list when `forget` (a Profile
/// switch keeps it there), and its container stops, after the lock, since
/// that waits on Docker. A Workspace that is gone (a worktree removal ran
/// first) closes with nothing to end.
pub fn close_workspace(host: &Host, client: &ClientId, workspace_id: &str, forget: bool) -> CloseAnswer {
    let outcome = host.holders.close(&host.clients.holder_key(client), workspace_id, alive_test(host), || {
        no_longer_brought_back(host, workspace_id);
        end_ptys_of(host, workspace_id);
        if forget {
            if let Err(e) = host.workspaces.set_restore_opened(workspace_id, false) {
                log::warn!("[close] cannot take {workspace_id} off its restore list: {e}");
            }
        }
    });
    match outcome {
        crate::workspace_holders::CloseOutcome::Kept => CloseAnswer::Kept,
        crate::workspace_holders::CloseOutcome::Ended => {
            if host.containers.info(workspace_id).enabled {
                host.containers.stop(workspace_id);
            }
            CloseAnswer::Ended
        }
    }
}

/// The Environment Bundle commands (ADR-0024). Plaintext still crosses only
/// one variable at a time (`env_vars_reveal`).
fn env(host: &Host, c: &str, raw: Value) -> Result<Value, AbundioError> {
    use crate::env_vars_commands as ev;
    if c == "env_retry_key" {
        return json(ev::env_retry_key());
    }
    let store = host
        .env
        .ok_or_else(|| AbundioError::InvalidOperation("environment variables are unavailable on this Host".into()))?;
    match c {
        "env_list" => {
            let a = a!(c, raw, { workspace_id: String, inherit_from_workspace_id: Option<String>, bundle: Option<String> });
            json(ev::env_list(store, a.workspace_id, a.inherit_from_workspace_id, a.bundle)?)
        }
        "env_bundle_create" => {
            let a = a!(c, raw, { workspace_id: String, inherit_from_workspace_id: Option<String>, name: String });
            json(ev::env_bundle_create(store, a.workspace_id, a.inherit_from_workspace_id, a.name)?)
        }
        "env_bundle_rename" => {
            let a = a!(c, raw, { workspace_id: String, from: String, to: String });
            json(ev::env_bundle_rename(store, a.workspace_id, a.from, a.to)?)
        }
        "env_bundle_set_injected" => {
            let a = a!(c, raw, { workspace_id: String, inherit_from_workspace_id: Option<String>, name: String });
            json(ev::env_bundle_set_injected(store, a.workspace_id, a.inherit_from_workspace_id, a.name)?)
        }
        "env_bundle_clear_injected" => {
            json(ev::env_bundle_clear_injected(store, a!(c, raw, { workspace_id: String }).workspace_id)?)
        }
        "env_injected_summary" => {
            let a = a!(c, raw, { workspace_id: String, inherit_from_workspace_id: Option<String> });
            json(ev::env_injected_summary(store, a.workspace_id, a.inherit_from_workspace_id)?)
        }
        "env_bundle_delete" => {
            let a = a!(c, raw, { workspace_id: String, name: String });
            json(ev::env_bundle_delete(store, a.workspace_id, a.name)?)
        }
        "env_vars_upsert" => {
            let a = a!(c, raw, {
                workspace_id: String, inherit_from_workspace_id: Option<String>, bundle: String, name: String, value: String,
            });
            json(ev::env_vars_upsert(store, a.workspace_id, a.inherit_from_workspace_id, a.bundle, a.name, a.value)?)
        }
        "env_vars_upsert_many" => {
            let a = a!(c, raw, {
                workspace_id: String, inherit_from_workspace_id: Option<String>, bundle: String,
                entries: Vec<crate::env_vars::EnvVarInput>,
            });
            json(ev::env_vars_upsert_many(store, a.workspace_id, a.inherit_from_workspace_id, a.bundle, a.entries)?)
        }
        "env_vars_delete" => {
            let a = a!(c, raw, { workspace_id: String, bundle: String, name: String });
            json(ev::env_vars_delete(store, a.workspace_id, a.bundle, a.name)?)
        }
        "env_vars_reveal" => {
            let a = a!(c, raw, {
                workspace_id: String, inherit_from_workspace_id: Option<String>, bundle: String, name: String,
            });
            json(ev::env_vars_reveal(store, a.workspace_id, a.inherit_from_workspace_id, a.bundle, a.name)?)
        }
        "env_vars_reorder" => {
            let a = a!(c, raw, { workspace_id: String, bundle: String, names: Vec<String> });
            json(ev::env_vars_reorder(store, a.workspace_id, a.bundle, a.names)?)
        }
        "env_export_to_path" => {
            let a = a!(c, raw, { workspace_id: String, bundle: String, workspace_name: String, path: String });
            json(ev::env_export_to_path(store, a.workspace_id, a.bundle, a.workspace_name, a.path)?)
        }
        // Asked by the desktop's Rust only, never by a Window.
        "env_export_text" => {
            let a = a!(c, raw, { workspace_id: String, bundle: String, workspace_name: String });
            json(ev::env_export_text(store, a.workspace_id, a.bundle, a.workspace_name)?)
        }
        _ => Err(AbundioError::NotFound(format!("no host command {c}"))),
    }
}

fn tabs_changed(host: &Host, client: &ClientId, workspace_id: &str, profile_id: &str) {
    send_tabs_changed(host.workspaces, &host.clients.profiles(), host.events, Some(client), workspace_id, profile_id);
}

fn folder_check(
    host: &Host,
    folder: &str,
    profile_id: &str,
    except: Option<&str>,
) -> Result<crate::workspace_folders::FolderCheck, AbundioError> {
    crate::workspace_folders::check(host.workspaces, &crate::app_paths::shared_root(), folder, profile_id, except)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpawnArgs {
    cwd: String,
    cols: u16,
    rows: u16,
    command: Option<String>,
    shell: Option<String>,
    log_id: Option<String>,
    pty_id: Option<String>,
    workspace_name: Option<String>,
    window_label: Option<String>,
    // `workspace_id` selects whose injected Environment Bundle lands in the
    // child's environment. `inherit_from_workspace_id` is the main-worktree
    // Workspace, resolved by the frontend (`inheritSourceWorkspaceId`).
    workspace_id: Option<String>,
    inherit_from_workspace_id: Option<String>,
    // A **New task** launch (ADR-0042): the shell runs the Agent with the
    // Task prompt as a positional argument instead of a typed command.
    task: Option<crate::pty_manager::TaskLaunch>,
    /// The pane's PTY this spawn replaces (a deliberate restart, ADR-0096):
    /// without it, a pane that already runs a PTY gets that one back.
    replaces_pty_id: Option<String>,
    /// **Reset Terminal** (ADR-0099): the new PTY starts with nothing saved of
    /// the old one. An attach removes nothing.
    fresh_log: Option<bool>,
}

/// **Clear Terminal** (ADR-0099). Answers with the PTY whose Windows were told
/// to clear, `None` when the pane has none here. An Agent or a full-screen
/// program is asked to draw its screen again; a shell's prompt is still there.
fn pty_clear(host: &Host, pane: &str, redraw: bool) -> Result<Option<String>, AbundioError> {
    let cleared = host.ptys.clear_pane(pane);
    if let Some(pty) = cleared.pty_id.as_deref().filter(|_| redraw) {
        let agent = host.status.view(pty).is_some_and(|v| v.mode == crate::status_machine::Mode::Agent);
        if agent || cleared.full_screen {
            // Gone meanwhile: nothing to draw.
            let _ = host.ptys.redraw(pty, crate::pty_redraw::Redraw::Full);
        }
    }
    cleared.saved?;
    Ok(cleared.pty_id)
}

fn pty_spawn(host: &Host, client: &ClientId, a: SpawnArgs) -> Result<String, AbundioError> {
    // Never start a Workspace pane in the wrong folder (ADR-0053): refuse a
    // Missing folder, and start in the Workspace folder when only the pane's
    // own remembered folder is gone.
    let root = match a.workspace_id.as_deref() {
        Some(id) => host.workspaces.root_folder(id)?,
        None => None,
    };
    let cwd = crate::pty_manager::resolve_spawn_cwd(&a.cwd, root.as_deref(), |p| std::path::Path::new(p).is_dir())?;
    // No shell asked for: this Host's default (Host settings, ADR-0064).
    let host_shell = match a.shell {
        Some(_) => None,
        None => crate::host_settings::get(host.workspaces).ok().flatten().and_then(|s| s.shell_path),
    };
    let shell = a.shell.as_deref().or(host_shell.as_deref());
    // A Container workspace's pane runs in its container, or not at all
    // (ADR-0071).
    let container = match a.workspace_id.as_deref() {
        Some(id) => host.containers.exec_target(id)?,
        None => None,
    };
    // The server is about to bring this pane's Agent back (ADR-0101): it
    // makes that start, and the caller attaches to it.
    if let (Some(b), Some(pane), None) = (host.bring_back, a.log_id.as_deref(), a.replaces_pty_id.as_deref()) {
        if b.wait_for(pane) == crate::bring_back::Waited::TooLong {
            return Err(AbundioError::Pty("its Agent is still being started; try again in a moment".into()));
        }
    }
    // A pane runs at most one PTY (ADR-0096): the frontend passes the pane
    // id as `log_id`. When the pane already runs one, that id comes back and
    // the caller attaches to it.
    let outcome = host.ptys.spawn_once(a.log_id.as_deref(), a.replaces_pty_id.as_deref(), || {
        if let (Some(pane), Some(true)) = (a.log_id.as_deref(), a.fresh_log) {
            // The old PTY has ended by now: a pane with old text on disk is
            // better than one with no shell. The clear before a reset told
            // the user of it.
            if let Err(e) = host.ptys.recordings.start_fresh(pane) {
                log::warn!("[pty] {pane}: its saved text could not be removed: {e}");
            }
        }
        let pty_id = host.ptys.spawn(
            crate::pty_manager::SpawnDeps {
                events: host.events.clone(),
                hook_env: host.hook_env.clone(),
                env_store: host.env,
                container,
            },
            client.as_str(),
            &cwd,
            a.command.as_deref(),
            shell,
            a.cols,
            a.rows,
            a.log_id.as_deref(),
            a.pty_id.as_deref(),
            a.workspace_name.as_deref(),
            // The Client as this Host knows it: two apps may both call their
            // Window `main`.
            a.window_label.as_deref().map(|_| client.as_str()),
            a.workspace_id.as_deref(),
            a.inherit_from_workspace_id.as_deref(),
            a.task.as_ref(),
        )?;
        // The spawning Client's view has this size.
        host.ptys.sizes.resized(client.as_str(), &pty_id, (a.cols, a.rows));
        // A spawn the Window sent just before it closed can land after its
        // PTYs were killed with it: kill this one too if the Window is gone.
        // Only a PTY this call started: one it attached to is someone else's.
        if !host.clients.is_alive(client) {
            let _ = host.ptys.kill(&pty_id);
        }
        Ok(pty_id)
    })?;
    // An attach leaves the size alone: the Window's reattach sends its own.
    if let crate::pty_manager::PaneSpawn::Attached(id) = &outcome {
        log::info!("pty_spawn: pane {:?} already runs {id}; not starting another", a.log_id);
    }
    let pty_id = outcome.pty_id().to_string();
    Ok(pty_id)
}

/// A Workspace's live terminals and the Agents running in them (the
/// confirmation of a Profile container's switch, ADR-0086).
fn live_terminals(host: &Host, tabs: &[crate::workspace_store::Tab]) -> (u32, Vec<String>) {
    let mut terminals = 0;
    let mut agents = Vec::new();
    for pane in crate::control_local::workspace_panes(tabs) {
        let Some(pty) = pane.pty_id() else { continue };
        if host.ptys.alive(&[pty.to_string()]).is_empty() {
            continue;
        }
        terminals += 1;
        let agent = host.status.view(pty).is_some_and(|v| v.mode == crate::status_machine::Mode::Agent);
        if agent {
            let name = pane
                .node
                .get("agentHandle")
                .or_else(|| pane.node.get("agentId"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("an Agent");
            agents.push(name.to_string());
        }
    }
    (terminals, agents)
}

/// Whether a command may block for long (a `stat` on a hung mount, a
/// keychain prompt, Docker): the desktop runs those off its async runtime.
/// The command table says which (`blocks`, ADR-0089); a name it does not
/// have counts as one that may.
pub fn may_block(command: &str) -> bool {
    #[derive(Deserialize)]
    struct Table {
        handler: HashMap<String, Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        blocks: bool,
    }
    static TABLE: std::sync::OnceLock<HashMap<String, Entry>> = std::sync::OnceLock::new();
    TABLE
        .get_or_init(|| {
            serde_json::from_str::<Table>(COMMANDS_JSON).expect("commands.json, checked by a test").handler
        })
        .get(command)
        .map_or(true, |c| c.blocks)
}

/// Every backend command, declared once; the frontend reads the same file
/// (`src/lib/commands.ts`).
const COMMANDS_JSON: &str = include_str!("../commands.json");

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Clients(HashMap<String, String>);
    impl HostClients for Clients {
        fn profiles(&self) -> HashMap<String, String> {
            self.0.clone()
        }
        fn is_alive(&self, _client: &ClientId) -> bool {
            true
        }
    }

    #[derive(Default)]
    struct Sink(Mutex<Vec<(String, String)>>);
    impl crate::event_sink::EventSink for Sink {
        fn broadcast_value(&self, event: &str, _payload: Value) {
            self.0.lock().unwrap().push(("*".into(), event.into()));
        }
        fn to_client_value(&self, client: &ClientId, event: &str, _payload: Value) {
            self.0.lock().unwrap().push((client.as_str().into(), event.into()));
        }
    }

    pub(crate) struct World {
        pub(crate) workspaces: WorkspaceStore,
        profiles: crate::profile_store::ProfileStore,
        pub(crate) ptys: crate::pty_manager::PtyManager,
        status: crate::status_store::StatusStore,
        layouts: crate::layout_store::LayoutStore,
        agents: crate::shell_integration::AgentCommands,
        sink: Arc<Sink>,
        pub(crate) events: Events,
        clients: Clients,
        files: crate::file_watcher::FileWatcher,
        git: crate::git_scheduler::GitScheduler,
        worktrees: crate::worktree_watcher::WorktreeWatcher,
        removals: crate::worktree_removals::WorktreeRemovals,
        search: crate::search::SearchManager,
        prompt_actions: crate::prompt_actions::PromptActionStore,
        handles: crate::agent_names::HandleReservations,
        hooks_guard: crate::agent_hooks::StartupProvisionGuard,
        skill_guard: crate::agent_skills::SkillStartupGuard,
        pending: crate::control_protocol::PendingRequests,
        waits: crate::control_protocol::WaitGraph,
        pub(crate) containers: crate::container::Containers,
        pub(crate) holders: crate::workspace_holders::WorkspaceHolders,
        pub(crate) control: crate::control_state::ControlState,
        pub(crate) bring_back: Option<Arc<crate::bring_back::BringBack>>,
        pub(crate) repeating: Arc<crate::repeating_runs::Repeating>,
}

    impl World {
        /// How often `event` was sent to a Window.
        pub(crate) fn sent(&self, event: &str) -> usize {
            self.sink.0.lock().unwrap().iter().filter(|(_, e)| e == event).count()
        }
    }

    pub(crate) const PID: &str = "00000000-0000-0000-0000-000000000001";

    pub(crate) fn world() -> World {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let sink = Arc::new(Sink::default());
        let containers = {
            let conn = rusqlite::Connection::open_in_memory().unwrap();
            crate::migrations::run_migrations(&conn).unwrap();
            crate::container::Containers::new(WorkspaceStore::new(conn), sink.clone() as Events, Default::default())
        };
        let profiles_conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&profiles_conn).unwrap();
        World {
            workspaces: WorkspaceStore::new(conn),
            profiles: crate::profile_store::ProfileStore::new(profiles_conn),
            ptys: crate::pty_manager::PtyManager::new(),
            status: Default::default(),
            layouts: crate::layout_store::LayoutStore::new(),
            agents: Default::default(),
            events: sink.clone(),
            sink,
            clients: Clients(HashMap::from([("w1".into(), PID.into()), ("w2".into(), PID.into())])),
            files: crate::file_watcher::FileWatcher::new(Default::default()),
            git: crate::git_scheduler::GitScheduler::new(Default::default()),
            worktrees: crate::worktree_watcher::WorktreeWatcher::new(),
            removals: Default::default(),
            search: crate::search::SearchManager::new(),
            prompt_actions: {
                let conn = rusqlite::Connection::open_in_memory().unwrap();
                crate::migrations::run_migrations(&conn).unwrap();
                crate::prompt_actions::PromptActionStore::new(conn)
            },
            handles: Default::default(),
            hooks_guard: Default::default(),
            skill_guard: Default::default(),
            pending: Default::default(),
            waits: Default::default(),
            containers,
            holders: Default::default(),
            control: Default::default(),
            bring_back: None,
            repeating: Default::default(),
        }
    }

    pub(crate) fn host_of(w: &World) -> Host<'_> {
        Host {
        workspaces: &w.workspaces,
        profiles: &w.profiles,
        ptys: &w.ptys,
        status: &w.status,
        layouts: &w.layouts,
        agents: &w.agents,
        env: None,
        hook_env: None,
        events: &w.events,
        clients: &w.clients,
        files: &w.files,
        git: &w.git,
        worktrees: &w.worktrees,
        removals: &w.removals,
        search: &w.search,
        prompt_actions: &w.prompt_actions,
        handles: &w.handles,
        hooks_guard: &w.hooks_guard,
        skill_guard: &w.skill_guard,
        pending: &w.pending,
        waits: &w.waits,
        containers: &w.containers,
        holders: &w.holders,
        control: &w.control,
        bring_back: w.bring_back.as_deref(),
        repeating: &w.repeating,
    }
    }

    fn call(w: &World, client: &str, command: &str, a: Value) -> Result<Value, AbundioError> {
        dispatch(&host_of(w), &ClientId::from(client), command, a).expect("a host command")
    }

    /// ADR-0065: a Client carries an Agent control call for an Agent on its
    /// own computer; it reaches the Profile that Client shows, while this
    /// Host's Agent control is on.
    #[test]
    fn a_client_carries_agent_control_for_an_agent_on_its_computer() {
        let w = world();
        let run = |client: &str, argv: &[&str]| {
            let v = call(
                &w,
                client,
                "control_call",
                serde_json::json!({ "argv": argv, "label": "Agent One@laptop", "owner": "pane-1" }),
            )
            .unwrap();
            (v["status"].as_u64().unwrap(), v["body"].as_str().unwrap().to_string())
        };
        // No Workspaces yet: nothing stands for the caller's own.
        assert_eq!(run("w1", &["workspace", "list"]).0, 409);
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_string_lossy().to_string();
        call(&w, "w1", "workspace_create", serde_json::json!({ "name": "App", "rootFolder": folder, "profileId": PID })).unwrap();
        let (status, body) = run("w1", &["workspace", "list"]);
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("App"), "{body}");
        // A Workspace of the Profile is named by this Host's names.
        assert_eq!(run("w1", &["--workspace", "Nope", "workspace", "list"]).0, 409);
        // A Client that shows no Profile here reaches nothing.
        let (status, body) = run("w9", &["workspace", "list"]);
        assert_eq!(status, 409);
        assert!(body.contains("no_profile"), "{body}");
        // This Host's switch governs its panes whoever calls.
        w.workspaces.set_setting(crate::control_protocol::SETTING_KEY, "0").unwrap();
        assert_eq!(run("w1", &["workspace", "list"]).0, 403);
    }

    /// ADR-0079: a Workspace is made only for a folder that is there.
    #[test]
    fn workspace_create_refuses_a_missing_folder() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("not-made-yet").to_string_lossy().to_string();
        let err = call(&w, "w1", "workspace_create", serde_json::json!({ "name": "Gone", "rootFolder": gone, "profileId": PID }))
            .unwrap_err();
        assert!(err.to_string().starts_with("Folder not found: "), "{err}");
        let all = call(&w, "w1", "workspace_list", serde_json::json!({ "profileId": PID })).unwrap();
        assert_eq!(all.as_array().unwrap().len(), 0);
    }

    /// ADR-0079: `workspace add` is refused before any Window sees it, with
    /// the reason an Agent can act on.
    #[test]
    fn workspace_add_refusals_reach_the_caller() {
        let w = world();
        let run = |argv: &[&str]| {
            let v = call(
                &w,
                "w1",
                "control_call",
                serde_json::json!({ "argv": argv, "label": "Agent One@laptop", "owner": "pane-1" }),
            )
            .unwrap();
            (v["status"].as_u64().unwrap(), v["body"].as_str().unwrap().to_string())
        };
        let app = tempfile::tempdir().unwrap();
        let app_folder = app.path().to_string_lossy().to_string();
        call(&w, "w1", "workspace_create", serde_json::json!({ "name": "App", "rootFolder": app_folder, "profileId": PID })).unwrap();

        // An outside caller has no folder of its own to start from.
        let (status, body) = run(&["workspace", "add", "some/folder"]);
        assert_eq!(status, 400, "{body}");
        assert!(body.contains("absolute path"), "{body}");

        let missing = app.path().join("nope").to_string_lossy().to_string();
        let (status, body) = run(&["workspace", "add", &missing]);
        assert_eq!(status, 409);
        assert!(body.contains("folder_missing"), "{body}");

        let (status, body) = run(&["workspace", "add", &app_folder]);
        assert_eq!(status, 409);
        assert!(body.contains("folder_taken") && body.contains("App"), "{body}");

        let other = tempfile::tempdir().unwrap();
        let other_folder = other.path().to_string_lossy().to_string();
        let (status, body) = run(&["workspace", "add", &other_folder, "--name", "app"]);
        assert_eq!(status, 409);
        assert!(body.contains("name_taken"), "{body}");

        let orch = tempfile::tempdir().unwrap();
        std::fs::write(orch.path().join(crate::workspace_folders::MARKER), PID).unwrap();
        let (status, body) = run(&["workspace", "add", &orch.path().to_string_lossy()]);
        assert_eq!(status, 409);
        assert!(body.contains("orchestrator_folder"), "{body}");

        let (status, _) = run(&["--workspace", "App", "workspace", "add", &other_folder]);
        assert_eq!(status, 400);
    }

    /// ADR-0072: a Container workspace's caller is told only of its own
    /// Workspace and the ones its Agents made.
    #[test]
    fn a_container_caller_lists_only_the_workspaces_it_reaches() {
        let w = world();
        let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let mut ids = Vec::new();
        for (name, dir) in ["Boxed", "Other", "Made"].iter().zip(&dirs) {
            let folder = dir.path().to_string_lossy().to_string();
            let made = call(&w, "w1", "workspace_create", serde_json::json!({ "name": name, "rootFolder": folder, "profileId": PID }))
                .unwrap();
            ids.push(made["id"].as_str().unwrap().to_string());
        }
        let row = |id: &str, made_by: Option<&str>| crate::container_store::ContainerRow {
            workspace_id: id.to_string(),
            enabled: true,
            made_by: made_by.map(str::to_string),
            ..Default::default()
        };
        w.workspaces.put_container_row(&row(&ids[0], None)).unwrap();
        w.workspaces.put_container_row(&row(&ids[2], Some(&ids[0]))).unwrap();
        let list = |named: &str| {
            let v = call(
                &w,
                "w1",
                "control_call",
                serde_json::json!({ "argv": ["--workspace", named, "workspace", "list"], "label": "Agent One@laptop", "owner": "pane-1" }),
            )
            .unwrap();
            assert_eq!(v["status"].as_u64(), Some(200), "{v}");
            let body: Value = serde_json::from_str(v["body"].as_str().unwrap()).unwrap();
            body["workspaces"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(list("Boxed"), ["Boxed", "Made"]);
        // An ordinary Workspace's caller still sees the whole Profile.
        assert_eq!(list("Other").len(), 3);
    }

    /// ADR-0065: when the owner on the Client's computer closes, or the
    /// Client leaves, the panes it owns here become ordinary.
    #[test]
    fn a_clients_owner_going_releases_its_panes_here() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_string_lossy().to_string();
        let ws = call(&w, "w1", "workspace_create", serde_json::json!({ "name": "App", "rootFolder": folder, "profileId": PID })).unwrap();
        let tab = call(&w, "w1", "tab_create", serde_json::json!({ "workspaceId": ws["id"], "name": "T" })).unwrap();
        let tab_id = tab["id"].as_str().unwrap();
        let layout = serde_json::json!({ "type": "split", "id": "s", "direction": "horizontal", "ratio": 0.5,
            "first": { "type": "terminal", "id": "a", "ptyId": "", "spawnedBy": "outside:w1:p9" },
            "second": { "type": "terminal", "id": "b", "ptyId": "", "spawnedBy": "outside:w1:p7" } });
        w.workspaces.set_tab_layout(tab_id, &layout.to_string()).unwrap();
        // Written behind the layout store's back: it reads it again.
        w.layouts.forget(tab_id);
        let spawned = |id: &str| {
            let t = w.workspaces.list_tabs(ws["id"].as_str().unwrap()).unwrap();
            let t = t.iter().find(|t| t.id == tab_id).unwrap();
            let tree: Value = serde_json::from_str(&t.layout_json).unwrap();
            let node = if id == "a" { &tree["first"] } else { &tree["second"] };
            node.get("spawnedBy").cloned()
        };
        assert_eq!(call(&w, "w1", "control_owner_gone", serde_json::json!({ "owner": "p9" })).unwrap(), 1);
        assert_eq!(spawned("a"), None);
        assert_eq!(spawned("b"), Some(Value::String("outside:w1:p7".into())));
        // Another Client's owner leaving changes nothing of w1's.
        assert_eq!(call(&w, "w2", "control_owner_gone", serde_json::json!({})).unwrap(), 0);
        // w1 leaving releases the rest.
        assert_eq!(call(&w, "w1", "control_owner_gone", serde_json::json!({})).unwrap(), 1);
        assert_eq!(spawned("b"), None);
    }

    fn git(cwd: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git").args(args).current_dir(cwd).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A repository with one Linked worktree, and a Workspace on it.
    fn worktree_world(w: &World) -> (tempfile::TempDir, String, std::path::PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@t.com"]);
        git(&repo, &["config", "user.name", "T"]);
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);
        let primary = repo.to_string_lossy().to_string();
        let wt = dir.path().join("wt");
        crate::git_libgit2::add_worktree(&primary, "feature", &wt.to_string_lossy()).unwrap();
        std::fs::create_dir_all(wt.join("node_modules/x")).unwrap();
        std::fs::write(wt.join("node_modules/x/i.js"), "1").unwrap();
        let ws = call(w, "w1", "workspace_create", serde_json::json!({ "name": "wt", "rootFolder": wt.to_string_lossy(), "profileId": PID })).unwrap();
        w.sink.0.lock().unwrap().clear();
        (dir, primary, wt, ws["id"].as_str().unwrap().to_string())
    }

    #[test]
    fn removing_a_worktree_deletes_its_folder_then_its_workspace_and_tells_every_window() {
        let w = world();
        let (_dir, primary, wt, ws_id) = worktree_world(&w);
        let args = serde_json::json!({ "primaryCwd": primary, "worktreePath": wt.to_string_lossy(), "workspaceId": ws_id });
        call(&w, "w1", "worktree_remove", args).unwrap();
        assert!(!wt.exists());
        assert_eq!(crate::git_libgit2::list_repo_worktrees(&primary).unwrap().len(), 1, "git's record pruned");
        let listed = call(&w, "w1", "workspace_list", serde_json::json!({ "profileId": PID })).unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 0);
        assert_eq!(w.removals.count(), 0);
        let mut heard: Vec<(String, String)> = w.sink.0.lock().unwrap().clone();
        heard.sort();
        let mut want: Vec<(String, String)> = ["w1", "w2"]
            .iter()
            .flat_map(|c| {
                ["worktree-removals-changed", "worktree-removals-changed", "workspaces-changed"]
                    .map(|e| (c.to_string(), e.to_string()))
            })
            .collect();
        want.sort();
        assert_eq!(heard, want, "the starting Window too");
    }

    #[test]
    fn a_failed_removal_leaves_the_folder_and_the_workspace() {
        let w = world();
        let (_dir, primary, wt, ws_id) = worktree_world(&w);
        git(std::path::Path::new(&primary), &["worktree", "lock", &wt.to_string_lossy()]);
        let args = serde_json::json!({ "primaryCwd": primary, "worktreePath": wt.to_string_lossy(), "workspaceId": ws_id });
        let err = call(&w, "w1", "worktree_remove", args).unwrap_err();
        assert!(err.to_string().contains("locked"), "{err}");
        assert!(wt.join("node_modules/x/i.js").exists());
        assert_eq!(crate::git_libgit2::list_repo_worktrees(&primary).unwrap().len(), 2);
        let listed = call(&w, "w1", "workspace_list", serde_json::json!({ "profileId": PID })).unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(w.removals.count(), 0, "ended, so Try again can start it again");
    }

    #[test]
    fn a_removal_names_the_workspace_of_that_worktree() {
        let w = world();
        let (_dir, primary, wt, _ws_id) = worktree_world(&w);
        let other = call(&w, "w1", "workspace_create", serde_json::json!({ "name": "o", "rootFolder": primary, "profileId": PID })).unwrap();
        let args = serde_json::json!({ "primaryCwd": primary, "worktreePath": wt.to_string_lossy(), "workspaceId": other["id"] });
        assert!(call(&w, "w1", "worktree_remove", args).is_err());
        assert!(wt.exists(), "nothing deleted");
        assert_eq!(w.removals.count(), 0);
    }

    #[test]
    fn try_again_after_the_folder_went_finishes_the_removal() {
        let w = world();
        let (_dir, primary, wt, ws_id) = worktree_world(&w);
        // A first try removed the folder and git's record, then failed.
        crate::git_libgit2::remove_worktree(&primary, &wt.to_string_lossy()).unwrap();
        let args = serde_json::json!({ "primaryCwd": primary, "worktreePath": wt.to_string_lossy(), "workspaceId": ws_id });
        call(&w, "w1", "worktree_remove", args).unwrap();
        let listed = call(&w, "w1", "workspace_list", serde_json::json!({ "profileId": PID })).unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 0);
    }

    // ── Worktrees removed outside Abundio (`worktree_sync.rs`) ──

    /// What a Window's git summary does, which is when the Host remembers.
    fn summarize(w: &World, ws_id: &str) {
        let folder = w.workspaces.root_folder(ws_id).unwrap().unwrap();
        let requests = serde_json::json!([{ "workspaceId": ws_id, "cwd": folder, "baseBranch": null }]);
        call(w, "w1", "git_workspaces_summary", serde_json::json!({ "requests": requests })).unwrap();
    }

    fn drop_removed(w: &World) -> Vec<String> {
        serde_json::from_value(
            call(w, "w1", "worktrees_drop_removed", serde_json::json!({ "profileId": PID })).unwrap(),
        )
        .unwrap()
    }

    fn has(w: &World, ws_id: &str) -> bool {
        w.workspaces.root_folder(ws_id).unwrap().is_some()
    }

    #[test]
    fn a_worktree_removed_with_git_while_nobody_watched_is_dropped_for_every_window() {
        let w = world();
        // No summary yet: making the Workspace is enough to remember it.
        let (_dir, primary, wt, ws_id) = worktree_world(&w);
        assert_eq!(drop_removed(&w), Vec::<String>::new(), "still there");
        git(std::path::Path::new(&primary), &["worktree", "remove", "--force", &wt.to_string_lossy()]);
        // A summary taken now has nothing to say, and forgets nothing.
        summarize(&w, &ws_id);
        let closed = Arc::new(Mutex::new(Vec::new()));
        let c = closed.clone();
        w.removals.set_teardown_listener(Arc::new(move |id| c.lock().unwrap().push(id.to_string())));
        w.sink.0.lock().unwrap().clear();
        // Another Window has it open (ADR-0097).
        w.holders.hold("w2", &ws_id);
        assert_eq!(drop_removed(&w), vec![ws_id.clone()]);
        assert!(!has(&w, &ws_id));
        assert!(w.holders.holders_of(&ws_id).is_empty(), "a deleted Workspace keeps no holder");
        assert_eq!(*closed.lock().unwrap(), vec![ws_id.clone()], "its File windows close");
        let mut heard = w.sink.0.lock().unwrap().clone();
        heard.sort();
        assert_eq!(heard, [("w1", "workspaces-changed"), ("w2", "workspaces-changed")].map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(drop_removed(&w), Vec::<String>::new(), "a second Window asks in vain");
        assert_eq!(w.removals.count(), 0);
    }

    #[test]
    fn a_folder_that_is_only_missing_keeps_its_workspace() {
        let w = world();
        let (_dir, _primary, wt, ws_id) = worktree_world(&w);
        summarize(&w, &ws_id);
        std::fs::remove_dir_all(&wt).unwrap();
        assert!(drop_removed(&w).is_empty());
        assert!(has(&w, &ws_id));
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_folder_behind_a_symlink_that_no_longer_resolves_keeps_its_workspace() {
        let w = world();
        let (dir, primary, _wt, _) = worktree_world(&w);
        // A drive, reached through a link; both go when it is unplugged.
        let drive = dir.path().join("drive");
        std::fs::create_dir(&drive).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&drive, &link).unwrap();
        let wt = link.join("wt2");
        git(std::path::Path::new(&primary), &["worktree", "add", "-b", "two", &wt.to_string_lossy()]);
        let ws = call(&w, "w1", "workspace_create", serde_json::json!({ "name": "wt2", "rootFolder": wt.to_string_lossy(), "profileId": PID })).unwrap();
        let ws_id = ws["id"].as_str().unwrap();
        summarize(&w, ws_id);
        assert!(w.workspaces.worktree_origin(ws_id).unwrap().is_some());
        std::fs::remove_dir_all(&drive).unwrap();
        std::fs::remove_file(&link).unwrap();
        assert!(drop_removed(&w).is_empty());
        assert!(has(&w, ws_id));
    }

    #[test]
    fn any_doubt_keeps_the_workspace() {
        let w = world();
        let (dir, primary, wt, ws_id) = worktree_world(&w);
        let git_dir = std::path::Path::new(&primary).join(".git");
        let remove = || git(std::path::Path::new(&primary), &["worktree", "remove", "--force", &wt.to_string_lossy()]);

        // Nothing remembered (a row from before this was recorded).
        w.workspaces.set_worktree_origin(&ws_id, &wt.to_string_lossy(), None).unwrap();
        remove();
        assert!(drop_removed(&w).is_empty());

        git(std::path::Path::new(&primary), &["worktree", "add", &wt.to_string_lossy(), "feature"]);
        summarize(&w, &ws_id);
        remove();
        // Another worktree's record cannot be read.
        let broken = git_dir.join("worktrees/broken");
        std::fs::create_dir_all(&broken).unwrap();
        assert!(drop_removed(&w).is_empty(), "unreadable record");
        std::fs::remove_dir_all(&broken).unwrap();
        // The repository itself is missing, or its folder is an empty one.
        let away = dir.path().join("away");
        std::fs::rename(&git_dir, &away).unwrap();
        assert!(drop_removed(&w).is_empty(), "no repository");
        std::fs::create_dir(&git_dir).unwrap();
        assert!(drop_removed(&w).is_empty(), "an empty folder is no repository");
        std::fs::remove_dir(&git_dir).unwrap();
        std::fs::rename(&away, &git_dir).unwrap();
        // The folder is there, though git does not list it.
        std::fs::create_dir(&wt).unwrap();
        assert!(drop_removed(&w).is_empty(), "folder still there");
        std::fs::remove_dir(&wt).unwrap();
        // Being removed already.
        let claim = crate::worktree_removals::Removal {
            workspace_id: ws_id.clone(),
            profile_id: PID.into(),
            primary_cwd: primary.clone(),
            worktree_path: wt.to_string_lossy().into(),
        };
        w.removals.begin(claim).unwrap();
        assert!(drop_removed(&w).is_empty(), "a removal in progress");
        assert!(w.removals.is_removing(&ws_id), "left to finish");
        w.removals.end(&crate::worktree_removals::RemovalEnd { workspace_id: ws_id.clone(), error: None });
        assert!(has(&w, &ws_id));
        // With every doubt gone, it goes.
        assert_eq!(drop_removed(&w), vec![ws_id]);
    }

    #[test]
    fn what_is_remembered_follows_the_folder() {
        let w = world();
        let (dir, primary, wt, ws_id) = worktree_world(&w);
        let origin = || w.workspaces.worktree_origin(&ws_id).unwrap();
        let update = |folder: &std::path::Path| {
            w.workspaces
                .update(&ws_id, serde_json::from_value(serde_json::json!({ "rootFolder": folder.to_string_lossy() })).unwrap())
                .unwrap()
        };
        summarize(&w, &ws_id);
        let first = origin().expect("a Linked worktree");
        assert_eq!(first.common_dir, crate::git_libgit2::canonicalize_lossy(&std::path::Path::new(&primary).join(".git")));
        // The same folder again changes nothing; another one forgets it.
        update(&wt);
        assert_eq!(origin(), Some(first.clone()));
        update(std::path::Path::new(&primary));
        assert_eq!(origin(), None);
        summarize(&w, &ws_id);
        assert_eq!(origin(), None, "the main folder is no Linked worktree");
        update(&wt);
        summarize(&w, &ws_id);
        assert_eq!(origin(), Some(first.clone()));
        // Git partway through deleting it: `.git` gone, still listed.
        let dot_git = std::fs::read(wt.join(".git")).unwrap();
        std::fs::remove_file(wt.join(".git")).unwrap();
        summarize(&w, &ws_id);
        assert_eq!(origin(), Some(first));
        // Another repository in its place.
        git(&wt, &["init"]);
        summarize(&w, &ws_id);
        assert_eq!(origin(), None);
        // A folder inside a worktree is not the worktree.
        std::fs::remove_dir_all(wt.join(".git")).unwrap();
        std::fs::write(wt.join(".git"), dot_git).unwrap();
        update(&wt.join("node_modules"));
        summarize(&w, &ws_id);
        assert_eq!(origin(), None);
        drop(dir);
    }

    // ── `abundio worktree remove` ──

    fn agent_caller(workspace_id: &str) -> crate::control_protocol::Caller {
        crate::control_protocol::Caller {
            pty_id: "pty".into(),
            pane_id: "pane".into(),
            workspace_id: workspace_id.into(),
            window_label: "w1".into(),
            label: None,
            plain_shell: false,
        }
    }

    /// The refusal's code, or the checked request.
    fn ask(w: &World, caller: &str, name: &str, force: bool) -> Result<Value, String> {
        match crate::control_host::worktree_remove_scope(&host_of(w), &agent_caller(caller), name, force) {
            Ok((request, scope)) => {
                assert_eq!((scope.open, scope.window_label.as_str()), (false, "w1"), "never opened for the call");
                Ok(serde_json::to_value(request).unwrap())
            }
            Err(answer) => {
                let body: Value = serde_json::from_str(&answer.body).unwrap();
                Err(body["error"]["code"].as_str().unwrap().to_string())
            }
        }
    }

    /// `worktree_world` and the Workspace of its main folder, the caller's.
    fn remove_world(w: &World) -> (tempfile::TempDir, String, std::path::PathBuf, String, String) {
        let (dir, primary, wt, ws_id) = worktree_world(w);
        std::fs::write(std::path::Path::new(&primary).join(".git/info/exclude"), "node_modules\n").unwrap();
        let home = call(w, "w1", "workspace_create", serde_json::json!({ "name": "home", "rootFolder": primary, "profileId": PID })).unwrap();
        (dir, primary, wt, ws_id, home["id"].as_str().unwrap().to_string())
    }

    #[test]
    fn an_agent_removes_a_worktree_and_its_branch_stays() {
        let w = world();
        let (_dir, primary, wt, ws_id, home) = remove_world(&w);
        let r = ask(&w, &home, "WT", false).unwrap();
        assert_eq!(r["op"], "worktree.remove");
        assert_eq!(r["workspaceId"], ws_id.as_str());
        assert_eq!(r["branch"], "feature");
        assert_eq!(r["primaryCwd"], primary.as_str(), "as the main folder's Workspace spells it");
        // What the Window then asks for.
        let args = serde_json::json!({ "primaryCwd": r["primaryCwd"], "worktreePath": r["folder"], "workspaceId": r["workspaceId"] });
        call(&w, "w1", "worktree_remove", args).unwrap();
        assert!(!wt.exists() && !has(&w, &ws_id));
        assert_eq!(crate::git_libgit2::list_repo_worktrees(&primary).unwrap().len(), 1);
        git(std::path::Path::new(&primary), &["rev-parse", "--verify", "refs/heads/feature"]);
    }

    #[test]
    fn what_force_never_overrides() {
        let w = world();
        let (dir, primary, wt, ws_id, home) = remove_world(&w);
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        call(&w, "w1", "workspace_create", serde_json::json!({ "name": "plain", "rootFolder": plain.to_string_lossy(), "profileId": PID })).unwrap();
        for force in [false, true] {
            let code = |caller: &str, name: &str| ask(&w, caller, name, force).unwrap_err();
            assert_eq!(code(&ws_id, "wt"), "own_workspace");
            assert_eq!(code(&ws_id, "home"), "not_a_worktree", "a main folder");
            assert_eq!(code(&home, "plain"), "not_a_worktree", "no git at all");
            assert_eq!(code(&home, "nope"), "not_found");
            git(std::path::Path::new(&primary), &["worktree", "lock", &wt.to_string_lossy()]);
            assert_eq!(code(&home, "wt"), "locked");
            git(std::path::Path::new(&primary), &["worktree", "unlock", &wt.to_string_lossy()]);
            let claim = crate::worktree_removals::Removal {
                workspace_id: ws_id.clone(),
                profile_id: PID.into(),
                primary_cwd: primary.clone(),
                worktree_path: wt.to_string_lossy().into(),
            };
            w.removals.begin(claim).unwrap();
            assert_eq!(code(&home, "wt"), "workspace_removing");
            w.removals.end(&crate::worktree_removals::RemovalEnd { workspace_id: ws_id.clone(), error: None });
        }
    }

    #[test]
    fn what_could_be_lost_is_refused_unless_forced() {
        let w = world();
        let (_dir, primary, wt, _ws_id, home) = remove_world(&w);
        let code = || {
            assert!(ask(&w, &home, "wt", true).is_ok(), "--force overrides it");
            ask(&w, &home, "wt", false).err()
        };
        let commit = |text: &str| {
            std::fs::write(wt.join("a.txt"), text).unwrap();
            git(&wt, &["commit", "-am", text]);
        };
        // An untracked file, then a commit on the branch, which stays.
        std::fs::write(wt.join("new.txt"), "1").unwrap();
        assert_eq!(code().as_deref(), Some("uncommitted"));
        std::fs::remove_file(wt.join("new.txt")).unwrap();
        commit("on the branch");
        assert_eq!(code(), None);
        // On no branch: fine where a branch or a tag holds the commit.
        git(&wt, &["checkout", "--detach"]);
        assert_eq!(code(), None);
        assert_eq!(ask(&w, &home, "wt", false).unwrap()["branch"], Value::Null);
        commit("on nothing");
        assert_eq!(code().as_deref(), Some("commits_lost"));
        git(&wt, &["tag", "-a", "kept", "-m", "kept"]);
        assert_eq!(code(), None);
        git(&wt, &["tag", "-d", "kept"]);
        git(&wt, &["update-ref", "refs/remotes/origin/team/x", "HEAD"]);
        assert_eq!(code(), None);
        git(&wt, &["checkout", "feature"]);
        // Halfway through a merge.
        let git_dir = std::path::Path::new(&primary).join(".git/worktrees/wt");
        std::fs::copy(std::path::Path::new(&primary).join(".git/refs/heads/main"), git_dir.join("MERGE_HEAD")).unwrap();
        assert_eq!(code().as_deref(), Some("state_unknown"));
        std::fs::remove_file(git_dir.join("MERGE_HEAD")).unwrap();
        // A state that cannot be read is not "clean".
        std::fs::write(git_dir.join("index"), "not an index").unwrap();
        assert_eq!(code().as_deref(), Some("state_unknown"));
    }

    #[test]
    fn a_worktree_whose_folder_is_gone_is_finished_with_gits_record() {
        let w = world();
        let (_dir, primary, wt, ws_id, home) = remove_world(&w);
        summarize(&w, &ws_id);
        std::fs::remove_dir_all(&wt).unwrap();
        let r = ask(&w, &home, "wt", false).unwrap();
        assert_eq!(r["branch"], "feature");
        let args = serde_json::json!({ "primaryCwd": r["primaryCwd"], "worktreePath": r["folder"], "workspaceId": ws_id });
        call(&w, "w1", "worktree_remove", args).unwrap();
        assert!(!has(&w, &ws_id));
        assert_eq!(crate::git_libgit2::list_repo_worktrees(&primary).unwrap().len(), 1);
    }

    /// A container can write the worktrees folder and git's records, so it
    /// can make both name a folder outside it (ADR-0072).
    #[cfg(unix)]
    #[test]
    fn a_container_cannot_have_a_folder_outside_it_deleted() {
        let w = world();
        let (dir, primary, _wt, _ws_id, home) = remove_world(&w);
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "mine").unwrap();
        let mount = dir.path().join("app.worktrees");
        std::fs::create_dir_all(mount.join("sub")).unwrap();
        crate::container::mark_container_writable(&mount);
        for (name, at) in [("x", "x"), ("nested", "sub/nested")] {
            let wt = mount.join(at);
            git(std::path::Path::new(&primary), &["worktree", "add", "-b", name, &wt.to_string_lossy()]);
            let ws = call(&w, "w1", "workspace_create", serde_json::json!({ "name": name, "rootFolder": wt.to_string_lossy(), "profileId": PID })).unwrap();
            let ws_id = ws["id"].as_str().unwrap().to_string();
            summarize(&w, &ws_id);
            assert!(ask(&w, &home, name, false).is_ok(), "an ordinary one can go");

            let (swapped, target) = if name == "x" {
                (wt.clone(), outside.clone())
            } else {
                std::fs::create_dir(outside.join("nested")).unwrap();
                (mount.join("sub"), outside.join("nested"))
            };
            std::fs::rename(&swapped, dir.path().join(format!("moved-{name}"))).unwrap();
            std::os::unix::fs::symlink(&outside, &swapped).unwrap();
            let record = std::path::Path::new(&primary).join(".git/worktrees").join(name).join("gitdir");
            std::fs::write(record, format!("{}/.git\n", target.display())).unwrap();

            assert_eq!(ask(&w, &home, name, true), Err("not_a_worktree".into()));
            let args = serde_json::json!({ "primaryCwd": primary, "worktreePath": wt.to_string_lossy(), "workspaceId": ws_id });
            assert!(call(&w, "w1", "worktree_remove", args).is_err());
            assert!(target.exists() && outside.join("keep.txt").exists());
            assert!(has(&w, &ws_id));
        }
    }

    #[test]
    fn a_folder_others_use_is_never_deleted() {
        let w = world();
        let (_dir, _primary, wt, _ws_id, home) = remove_world(&w);
        let add = |profile: &str, folder: &std::path::Path| {
            w.workspaces.create("guest", &folder.to_string_lossy(), profile).unwrap().workspace.id
        };
        let refused = |caller: &str, code: &str| {
            for force in [false, true] {
                assert_eq!(ask(&w, caller, "wt", force), Err(code.into()));
            }
        };
        // Another Profile's Workspace on the very same folder.
        w.workspaces.add_test_profile("other");
        let guest = add("other", &wt);
        refused(&home, "folder_taken");
        w.workspaces.delete(&guest).unwrap();
        // One of this Profile on a folder inside it: not for others, nor itself.
        let sub = add(PID, &wt.join("node_modules"));
        refused(&home, "folder_taken");
        refused(&sub, "own_workspace");
        w.workspaces.delete(&sub).unwrap();
        assert!(ask(&w, &home, "wt", false).is_ok());
    }

    #[test]
    fn what_git_status_does_not_show_is_refused_unless_forced() {
        let w = world();
        let (_dir, primary, wt, _ws_id, home) = remove_world(&w);
        let inner = wt.join("node_modules/inner");
        git(std::path::Path::new(&primary), &["worktree", "add", "-b", "inner", &inner.to_string_lossy()]);
        assert_eq!(ask(&w, &home, "wt", false), Err("contains_worktree".into()));
        assert!(ask(&w, &home, "wt", true).is_ok());
        git(std::path::Path::new(&primary), &["worktree", "remove", "--force", &inner.to_string_lossy()]);
        assert!(ask(&w, &home, "wt", false).is_ok());
        let modules = std::path::Path::new(&primary).join(".git/worktrees/wt/modules");
        std::fs::create_dir_all(modules.join("sub")).unwrap();
        assert_eq!(ask(&w, &home, "wt", false), Err("submodules".into()));
        assert!(ask(&w, &home, "wt", true).is_ok());
    }

    #[test]
    fn a_broken_record_hides_neither_the_lock_nor_the_branch_from_force() {
        let w = world();
        let (_dir, primary, wt, _ws_id, home) = remove_world(&w);
        let main = std::path::Path::new(&primary);
        std::fs::create_dir_all(main.join(".git/worktrees/broken")).unwrap();
        assert_eq!(ask(&w, &home, "wt", false), Err("state_unknown".into()));
        assert_eq!(ask(&w, &home, "wt", true).unwrap()["branch"], "feature");
        git(main, &["worktree", "lock", &wt.to_string_lossy()]);
        assert_eq!(ask(&w, &home, "wt", true), Err("locked".into()));
    }

    #[test]
    fn finishing_a_gone_worktree_leaves_another_missing_ones_record() {
        let w = world();
        let (dir, primary, wt, ws_id) = worktree_world(&w);
        summarize(&w, &ws_id);
        let main = std::path::Path::new(&primary);
        git(main, &["worktree", "remove", "--force", &wt.to_string_lossy()]);
        // Git names this one "wt" too, and its drive is unplugged.
        let drive = dir.path().join("drive");
        git(main, &["worktree", "add", "-b", "away", &drive.join("wt").to_string_lossy()]);
        std::fs::remove_dir_all(&drive).unwrap();
        let args = serde_json::json!({ "primaryCwd": primary, "worktreePath": wt.to_string_lossy(), "workspaceId": ws_id });
        call(&w, "w1", "worktree_remove", args).unwrap();
        assert!(!has(&w, &ws_id));
        assert!(main.join(".git/worktrees/wt").exists(), "the other one's record stays");
    }

    #[test]
    fn a_half_deleted_worktree_can_be_removed_with_force() {
        let w = world();
        let (_dir, _primary, wt, ws_id, home) = remove_world(&w);
        summarize(&w, &ws_id);
        std::fs::remove_file(wt.join(".git")).unwrap();
        assert_eq!(ask(&w, &home, "wt", false), Err("state_unknown".into()));
        let r = ask(&w, &home, "wt", true).unwrap();
        let args = serde_json::json!({ "primaryCwd": r["primaryCwd"], "worktreePath": r["folder"], "workspaceId": ws_id });
        call(&w, "w1", "worktree_remove", args).unwrap();
        assert!(!wt.exists() && !has(&w, &ws_id));
    }

    #[test]
    fn a_removal_in_flight_is_listed_for_its_profile() {
        let w = world();
        w.removals
            .begin(crate::worktree_removals::Removal {
                workspace_id: "ws".into(),
                profile_id: PID.into(),
                primary_cwd: "/r".into(),
                worktree_path: "/r.wt".into(),
            })
            .unwrap();
        let listed = call(&w, "w1", "worktree_removals_list", serde_json::json!({ "profileId": PID })).unwrap();
        assert_eq!(listed[0]["workspaceId"], "ws");
        assert_eq!(listed[0]["primaryCwd"], "/r");
    }

    #[test]
    fn runs_workspace_and_tab_commands_and_tells_the_other_windows() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_string_lossy().to_string();
        let ws = call(&w, "w1", "workspace_create", serde_json::json!({ "name": "W", "rootFolder": folder, "profileId": PID })).unwrap();
        let ws_id = ws["id"].as_str().unwrap().to_string();
        // A second Workspace on the same folder is refused.
        let again = call(&w, "w1", "workspace_create", serde_json::json!({ "name": "X", "rootFolder": folder, "profileId": PID }));
        assert!(again.is_err());

        // The Profile's other Window hears of the new Workspace (phase 9).
        assert_eq!(*w.sink.0.lock().unwrap(), vec![("w2".to_string(), "workspaces-changed".to_string())]);
        w.sink.0.lock().unwrap().clear();

        let tab = call(&w, "w1", "tab_create", serde_json::json!({ "workspaceId": ws_id, "name": "T" })).unwrap();
        assert_eq!(tab["name"], "T");
        assert_eq!(*w.sink.0.lock().unwrap(), vec![("w2".to_string(), "tabs-changed".to_string())]);
        w.sink.0.lock().unwrap().clear();
        // A rename, a note and a delete reach it too; never the Window that
        // made them.
        call(&w, "w1", "workspace_update", serde_json::json!({ "id": ws_id, "updates": { "name": "Renamed" } })).unwrap();
        call(&w, "w1", "note_set", serde_json::json!({ "workspaceId": ws_id, "content": "remember", "baseRevision": 0 })).unwrap();
        call(&w, "w1", "workspace_delete", serde_json::json!({ "id": ws_id })).unwrap();
        let heard: Vec<(String, String)> = w.sink.0.lock().unwrap().clone();
        assert_eq!(
            heard,
            [("w2", "workspaces-changed"), ("w2", "note-changed"), ("w2", "workspaces-changed")]
                .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        let listed = call(&w, "w2", "workspace_list", serde_json::json!({ "profileId": PID })).unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 0, "deleted above");
        assert_eq!(call(&w, "w1", "default_shell", Value::Null).unwrap().as_str().map(|s| !s.is_empty()), Some(true));
    }

    #[test]
    fn reordering_tabs_answers_the_order_and_tells_only_the_other_windows() {
        let w = world();
        let ws = w.workspaces.create("W", "/w", PID).unwrap();
        let ws_id = ws.workspace.id;
        let a = ws.tabs[0].id.clone();
        let b = w.workspaces.create_tab(&ws_id, "B").unwrap().id;
        let args = serde_json::json!({ "workspaceId": ws_id, "ids": [b, "nope", a] });
        assert_eq!(call(&w, "w1", "tab_reorder", args.clone()).unwrap(), serde_json::json!([b, a]));
        assert_eq!(*w.sink.0.lock().unwrap(), vec![("w2".to_string(), "tabs-changed".to_string())]);
        w.sink.0.lock().unwrap().clear();
        assert_eq!(call(&w, "w1", "tab_reorder", args).unwrap(), serde_json::json!([b, a]));
        assert!(w.sink.0.lock().unwrap().is_empty(), "the same order again is no news");

        let add = |path: &str| {
            let tab = serde_json::json!({ "workspaceId": ws_id, "kind": "diff", "path": path });
            let made = call(&w, "w1", "orchestrator_tab_add", serde_json::json!({ "profileId": PID, "tab": tab }));
            made.unwrap()["id"].clone()
        };
        let (x, y) = (add("x"), add("y"));
        let args = serde_json::json!({ "profileId": PID, "ids": [y, x] });
        assert_eq!(call(&w, "w1", "orchestrator_tab_reorder", args).unwrap(), serde_json::json!([y, x]));
        assert!(w.sink.0.lock().unwrap().is_empty(), "file tabs have no live message");
    }

    /// Settings ▸ Profiles for a Host (phase 10d-3): rename, and delete
    /// refused while a Window shows it.
    #[test]
    fn a_hosts_profiles_are_renamed_and_deleted_but_never_one_a_window_shows() {
        let w = world();
        let other = call(&w, "w1", "server_profile_create", serde_json::json!({ "name": "Other" })).unwrap();
        let other_id = other["id"].as_str().unwrap().to_string();
        call(&w, "w1", "server_profile_rename", serde_json::json!({ "id": other_id, "name": " Lab " })).unwrap();
        let names: Vec<String> = call(&w, "w1", "server_profile_list", Value::Null)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap().to_string())
            .collect();
        assert!(names.contains(&"Lab".to_string()), "{names:?}");
        assert!(call(&w, "w1", "server_profile_rename", serde_json::json!({ "id": other_id, "name": "  " })).is_err());
        // w1 and w2 show PID: refused.
        let refused = call(&w, "w1", "server_profile_delete", serde_json::json!({ "id": PID })).unwrap_err();
        assert!(refused.to_string().contains("a Window shows this Profile"), "{refused}");
        // Nobody shows the other one: gone.
        call(&w, "w1", "server_profile_delete", serde_json::json!({ "id": other_id })).unwrap();
        let left = call(&w, "w1", "server_profile_list", Value::Null).unwrap();
        assert!(!left.to_string().contains(&other_id));
    }

    #[test]
    fn status_answers_go_to_the_asking_window() {
        let w = world();
        let out = call(
            &w,
            "w1",
            "status_apply",
            serde_json::json!({ "ops": [{ "op": "init", "ptyId": "p", "mode": "agent" }] }),
        )
        .unwrap();
        assert_eq!(out[0]["ptyId"], "p");
        assert_eq!(w.status.owner("p").unwrap().as_str(), "w1");
    }

    #[test]
    fn says_what_is_wrong_with_bad_arguments_and_leaves_others_alone() {
        let w = world();
        let e = call(&w, "w1", "pty_resize", serde_json::json!({ "ptyId": "p" })).unwrap_err();
        assert!(e.to_string().contains("pty_resize: bad arguments"), "{e}");
        assert!(dispatch(&host_of(&w), &ClientId::from("w1"), "open_settings_window", Value::Null).is_none());
    }

    /// The command table's entries of one section.
    fn declared(section: &str) -> serde_json::Map<String, Value> {
        let table: Value = serde_json::from_str(COMMANDS_JSON).unwrap();
        table[section].as_object().unwrap().clone()
    }

    /// Declared as a `namedHost` command, but answered by the server itself
    /// (`abundio-server`'s `main.rs`).
    const THE_SERVERS_OWN: &str = "pty_resync";

    /// The names `run` and `env` have a branch for, read from this file.
    fn branches() -> std::collections::BTreeSet<String> {
        let source = include_str!("host_api.rs");
        branches_in(&source[..source.find("#[cfg(test)]\npub(crate) mod tests").unwrap()])
    }

    fn branches_in(code: &str) -> std::collections::BTreeSet<String> {
        // An arm too long for one line continues with `| "name"` on the next.
        let code = code.replace("\n        | \"", " | \"");
        let quoted = |s: &str| -> Vec<String> { s.split('"').skip(1).step_by(2).map(str::to_string).collect() };
        code.lines()
            .filter_map(|l| {
                let arm = l.strip_prefix("        \"").and_then(|_| l.split_once(" =>")).map(|(names, _)| names);
                arm.or_else(|| l.split_once("if c == ").map(|(_, r)| r))
            })
            .flat_map(quoted)
            .collect()
    }

    #[test]
    fn reads_the_names_of_an_arm_split_over_lines() {
        let code = "        \"one\" => 1,\n        \"two\"\n        | \"three\"\n        | \"four\" => {\n            \"not_a_branch\"\n";
        assert_eq!(branches_in(code).into_iter().collect::<Vec<_>>(), ["four", "one", "three", "two"]);
    }

    #[test]
    fn every_branch_is_declared_and_every_declared_command_has_one() {
        let mut names: std::collections::BTreeSet<String> = declared("handler").keys().cloned().collect();
        names.extend(declared("namedHost").keys().filter(|n| *n != THE_SERVERS_OWN).cloned());
        assert!(names.len() > 100);
        let branches = branches();
        let differ: Vec<_> = branches.symmetric_difference(&names).collect();
        assert!(differ.is_empty(), "only a branch, or only in commands.json: {differ:?}");
        let server = include_str!("../../abundio-server/src/main.rs");
        assert!(server.contains(&format!("command == \"{THE_SERVERS_OWN}\"")));
    }

    #[test]
    fn the_table_declares_the_arguments_each_command_reads() {
        let w = world();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let env = crate::env_vars::EnvVarStore::new(conn);
        let host = Host { env: Some(&env), ..host_of(&w) };
        // Commands that take no arguments run for real: never the ones that
        // reach the user's machine (the keychain, the login shell's PATH,
        // their Agents' and skill folders).
        const REACH_OUT: &[&str] =
            &["env_retry_key", "agents_path_is_resolved", "agent_hook_status", "agent_skill_status"];
        let mut entries = declared("handler");
        entries.extend(declared("namedHost"));
        entries.remove(THE_SERVERS_OWN);
        for (name, entry) in entries {
            let args = entry["args"].as_object().cloned().unwrap_or_default();
            if REACH_OUT.contains(&name.as_str()) {
                assert!(args.is_empty(), "{name}");
                continue;
            }
            let mut known = false;
            let read = crate::arg_probe::arguments_read(|| {
                known = dispatch(&host, &ClientId::from("w1"), &name, Value::Null).is_some();
            });
            assert!(known, "{name}");
            let mut reads: Vec<String> =
                read.iter().map(|a| format!("{}{}", a.name, if a.optional { "?" } else { "" })).collect();
            let mut says: Vec<String> =
                args.iter().filter(|(_, v)| *v != "routing").map(|(k, _)| k.clone()).collect();
            reads.sort();
            says.sort();
            assert_eq!(says, reads, "{name}: what commands.json declares, and what the command reads");

            // A route that looks inside an argument names a field it has.
            let route = &entry["route"];
            let inside = match (route["split"].as_str(), route["arg"].as_str()) {
                (Some(list), _) => route["key"].as_str().map(|key| (list, key)),
                (None, Some(arg)) => arg.split_once('.'),
                _ => None,
            };
            // `ids.0` is a list's first item; a status op is an enum, whose
            // fields serde does not name (`hostRouting.test.ts` covers it).
            if let Some((arg, field)) = inside.filter(|(_, f)| *f != "0" && name != "status_apply") {
                let fields = &read.iter().find(|a| a.name == arg).unwrap().fields;
                assert!(fields.iter().any(|f| f == field), "{name}: {arg} has no {field}, only {fields:?}");
            }
        }
    }

    #[test]
    fn the_table_says_which_commands_may_block() {
        assert!(may_block("fs_read_file"));
        assert!(may_block("workspace_delete"));
        assert!(!may_block("pty_write"));
        assert!(!may_block("status_apply"));
        // Not one of these: off the async runtime, to be safe.
        assert!(may_block("something_new"));
    }
}
