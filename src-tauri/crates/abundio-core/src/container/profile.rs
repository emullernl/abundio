//! **Profile containers** (ADR-0086): one **Shared container** per Profile
//! that its Workspaces run in while **Run all Workspaces in one container**
//! is on. It is an ordinary Shared container (ADR-0084) owned inside by one
//! of its members; the Profile's record (`profile_containers`) holds the
//! switch and the container key, and, while no Workspace is in it, what the
//! owner's record would (it is **parked**: the container itself is removed,
//! its home folder and network are kept).

use serde::{Deserialize, Serialize};

use super::*;
use crate::container_store::ProfileContainer;

/// What turning a Profile's switch off does with its Profile container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OffMode {
    /// Keep it as an ordinary Shared container: nothing restarts. An empty
    /// one is deleted.
    Keep,
    /// Take every member out of containers and delete it with its home.
    RemoveAll,
}

/// One Workspace a switch-on moves, or leaves out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanWorkspace {
    pub workspace_id: String,
    pub name: String,
    /// It had a container of its own, switched off: that container and its
    /// home folder are deleted when it moves in.
    #[serde(default)]
    pub old_container: bool,
    /// Why it is left out; `None`: it moves.
    #[serde(default)]
    pub reason: Option<String>,
    /// Its live terminals, which restart in the container (filled in by
    /// the Host, which knows its PTYs).
    #[serde(default)]
    pub terminals: u32,
    /// The Agents running in them, by handle or kind.
    #[serde(default)]
    pub agents: Vec<String>,
}

/// What turning a Profile's switch on would do (the confirmation).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePlan {
    pub moves: Vec<PlanWorkspace>,
    pub left_out: Vec<PlanWorkspace>,
}

/// A Profile's switch and its Profile container, as Settings ▸ Containers
/// and the New Workspace dialog show them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileContainerState {
    pub profile_id: String,
    pub profile_name: String,
    pub enabled: bool,
    /// Its members' names, oldest first; empty while it waits for one.
    pub members: Vec<String>,
    /// The container's phase; `None` while it has no member.
    pub phase: Option<Phase>,
    pub docker_context: Option<String>,
}

/// The `moved` event: Workspaces whose panes the Windows restart, into the
/// Profile container (`into`) or out of containers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Moved<'a> {
    profile_id: &'a str,
    workspace_ids: &'a [String],
    into: bool,
}

/// The `changed` event's payload: an object, so a remote Host's can say
/// where it came from.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Changed<'a> {
    profile_id: &'a str,
}

/// The event every Window and Settings hear when a Profile's switch or its
/// Profile container's members change.
pub const PROFILE_CONTAINER_CHANGED: &str = "profile-container-changed";
/// The event that asks the Windows to restart moved Workspaces' panes.
pub const PROFILE_CONTAINER_MOVED: &str = "profile-container-moved";

impl Containers {
    /// The Profile container `key` names, if it is one.
    pub(super) fn profile_of_key(&self, key: &str) -> Option<ProfileContainer> {
        self.db().profile_container_by_key(key).ok().flatten()
    }

    /// Whether `ws`'s container is its Profile's Profile container.
    pub fn in_profile_container(&self, ws: &str) -> bool {
        let row = self.row(ws);
        if !row.enabled {
            return false;
        }
        let owner = self.owner(ws);
        self.profile_of_key(self.row(&owner).key()).is_some()
    }

    /// The member that owns the Profile container inside; `None` while it
    /// has no member.
    fn profile_owner(&self, pc: &ProfileContainer) -> Option<String> {
        self.db()
            .container_rows()
            .ok()?
            .into_iter()
            .find(|r| r.enabled && r.shares_with.is_none() && r.key() == pc.docker_key)
            .map(|r| r.workspace_id)
    }

    /// `ws` owns a Profile container that nobody else runs in: when it goes,
    /// the container is parked, not removed.
    pub(super) fn lone_profile_owner(&self, ws: &str) -> bool {
        let row = self.row(ws);
        row.enabled && row.shares_with.is_none() && self.group(ws).len() == 1 && self.profile_of_key(row.key()).is_some()
    }

    /// Park the Profile container `rec` owns alone (its Workspace is leaving
    /// or deleted): its settings go to the Profile's record, the container
    /// itself is removed, its home folder and network stay. `false`: `rec`
    /// owns no Profile container, nothing done.
    pub(super) fn park_from(&self, rec: &ContainerRecord) -> bool {
        let key = rec.row.key().to_string();
        let Some(mut pc) = self.profile_of_key(&key) else { return false };
        pc.parked = true;
        pc.copy_skills = rec.row.copy_skills;
        pc.copy_mcp = rec.row.copy_mcp;
        pc.firewall = rec.firewall.clone();
        pc.ports = rec.ports.clone();
        pc.docker_context = rec.context.0.clone();
        pc.docker_context_unknown = rec.context.1;
        if let Err(e) = self.db().put_profile_container(&pc) {
            log::warn!("[container] cannot keep the Profile container: {e}");
            return false;
        }
        let ws = rec.row.workspace_id.as_str();
        let runners = {
            let mut states = self.inner.states.lock().unwrap();
            states.remove(ws).map(|mut st| take_runners(&mut st))
        };
        drop(runners);
        self.inner.forwards.stop(ws);
        hook_tokens().retain(|_, w| w != ws);
        shared_owners().remove(ws);
        self.inner.open.lock().unwrap().remove(ws);
        match self.docker_on(ws, rec.context.0.clone(), rec.context.1, false) {
            Ok(docker) => remove_container_only(&*docker, &rec.row),
            Err(m) => log::warn!("[container] cannot remove the Profile container while parking it: {m}"),
        }
        log::info!("[container] the Profile container of {} waits with no Workspace", pc.profile_id);
        self.inner.events.broadcast(PROFILE_CONTAINER_CHANGED, Changed { profile_id: &pc.profile_id });
        true
    }

    /// `ws`, the Profile container's only member, leaves it but stays: the
    /// container is parked and `ws` gets a record of its own (`enabled`: a
    /// container of its own, made when it next opens; else none).
    pub(super) fn park(&self, ws: &str, enabled: bool) -> Result<(), AbundioError> {
        let Some(rec) = self.rows_of([&ws.to_string()]).pop() else { return Ok(()) };
        let was_open = self.inner.open.lock().unwrap().get(ws).is_some_and(|s| s.contains(ws));
        if !self.park_from(&rec) {
            return Ok(());
        }
        let fresh = ContainerRow {
            workspace_id: ws.to_string(),
            enabled,
            copy_skills: rec.row.copy_skills,
            copy_mcp: rec.row.copy_mcp,
            made_by: rec.row.made_by.clone(),
            docker_key: Some(uuid::Uuid::new_v4().to_string()),
            ..Default::default()
        };
        self.db().put_container_row(&fresh)?;
        self.db().set_container_context(ws, None)?;
        self.db().set_container_firewall(ws, rec.firewall.as_ref())?;
        self.db().set_container_ports(ws, &rec.ports)?;
        if was_open && enabled {
            self.inner.open.lock().unwrap().entry(ws.to_string()).or_default().insert(ws.to_string());
        }
        self.set_phase(ws, if enabled { Phase::Stopped } else { Phase::Off }, None);
        Ok(())
    }

    /// Put `ws` into its Profile's Profile container. `restart`: a running
    /// container is made again at once with its folder (a move through **Run
    /// in**, which the user confirmed); else it joins without a restart and
    /// waits for **Restart the shared container** (a new Workspace).
    pub fn join_profile(&self, ws: &str, restart: bool) -> Result<ContainerInfo, AbundioError> {
        let (profile_id, orchestrator) = self
            .db()
            .workspace_profile(ws)?
            .ok_or_else(|| AbundioError::NotFound(format!("Workspace {ws}")))?;
        if orchestrator {
            return Err(AbundioError::InvalidOperation("the Orchestrator workspace never runs in a container".into()));
        }
        let pc = self.db().profile_container(&profile_id)?.ok_or_else(|| {
            AbundioError::InvalidOperation("this Profile does not run its Workspaces in one container".into())
        })?;
        let root = self.facts(ws)?.root;
        if !Path::new(&root).is_dir() || !mount_value_ok(&root) {
            return Err(AbundioError::InvalidOperation(
                "this Workspace's folder is missing or its path cannot be mounted in a container".into(),
            ));
        }
        match self.profile_owner(&pc) {
            Some(owner) => self.share_with(ws, Some(&owner), restart),
            None => {
                self.adopt(ws, pc)?;
                Ok(self.info(ws))
            }
        }
    }

    /// `ws` takes up the parked Profile container: it becomes its owner,
    /// with the key, context and settings the Profile kept. Its own
    /// container, if any, is removed, as on any join.
    fn adopt(&self, ws: &str, mut pc: ProfileContainer) -> Result<(), AbundioError> {
        let mut row = self.row(ws);
        if row.enabled && row.shares_with.is_none() && self.group(ws).len() > 1 {
            return Err(AbundioError::InvalidOperation(
                "other Workspaces run in this Workspace's container: they must leave it first".into(),
            ));
        }
        if row.shares_with.is_some() {
            self.leave(ws)?;
            row = self.row(ws);
        }
        if row.enabled || row.container.is_some() {
            match self.docker_for(ws) {
                Ok(docker) => {
                    self.stop_now(ws);
                    self.log(ws, "Removing this Workspace's own container and its home folder…");
                    self.remove_docker_things(&*docker, &row);
                }
                Err(m) if row.container.is_some() => {
                    return Err(AbundioError::ContainerUnavailable(format!(
                        "This workspace's own container cannot be removed: {m} Reset container first, then join."
                    )));
                }
                Err(_) => {}
            }
        }
        hook_tokens().retain(|_, w| w != ws);
        let runners = {
            let mut states = self.inner.states.lock().unwrap();
            states.remove(ws).map(|mut st| take_runners(&mut st))
        };
        drop(runners);
        shared_owners().remove(ws);
        let owner_row = ContainerRow {
            workspace_id: ws.to_string(),
            enabled: true,
            copy_skills: pc.copy_skills,
            copy_mcp: pc.copy_mcp,
            made_by: row.made_by.clone(),
            docker_key: Some(pc.docker_key.clone()),
            ..Default::default()
        };
        self.db().put_container_row(&owner_row)?;
        self.db().put_container_context(ws, pc.docker_context.as_deref(), pc.docker_context_unknown)?;
        self.db().set_container_firewall(ws, pc.firewall.as_ref())?;
        self.db().set_container_ports(ws, &pc.ports)?;
        pc.parked = false;
        self.db().put_profile_container(&pc)?;
        self.set_phase(ws, Phase::Stopped, None);
        self.inner.events.broadcast(PROFILE_CONTAINER_CHANGED, Changed { profile_id: &pc.profile_id });
        Ok(())
    }

    /// The Workspaces of `profile_id` a switch-on would move, and those it
    /// leaves out (a folder that is missing or cannot be mounted). Those
    /// already in a container stay as they are and are not listed.
    pub fn profile_plan(&self, profile_id: &str) -> Result<ProfilePlan, AbundioError> {
        let mut plan = ProfilePlan::default();
        for w in self.db().list(profile_id)? {
            let w = w.workspace;
            if w.kind == "orchestrator" {
                continue;
            }
            let row = self.db().container_row(&w.id)?;
            if row.as_ref().is_some_and(|r| r.enabled) {
                continue;
            }
            let old_container = row.as_ref().is_some_and(|r| r.container.is_some());
            let item = |reason: Option<&str>| PlanWorkspace {
                workspace_id: w.id.clone(),
                name: w.name.clone(),
                old_container,
                reason: reason.map(str::to_string),
                terminals: 0,
                agents: Vec::new(),
            };
            if !Path::new(&w.root_folder).is_dir() {
                plan.left_out.push(item(Some("its folder is missing")));
            } else if !mount_value_ok(&w.root_folder) {
                plan.left_out.push(item(Some("its folder's path cannot be mounted in a container")));
            } else {
                plan.moves.push(item(None));
            }
        }
        Ok(plan)
    }

    /// Turn `profile_id`'s switch on: its Profile container is made (empty
    /// until a Workspace opens) and every Workspace the plan moves joins it,
    /// without a restart. Answers what moved and what was left out; the
    /// Windows restart the moved Workspaces' panes (`profile-container-moved`).
    pub fn profile_enable(&self, profile_id: &str) -> Result<ProfilePlan, AbundioError> {
        if self.db().profile_container(profile_id)?.is_none() {
            self.db().put_profile_container(&ProfileContainer::new(profile_id))?;
        }
        let plan = self.profile_plan(profile_id)?;
        let mut done = ProfilePlan { moves: Vec::new(), left_out: plan.left_out };
        for w in plan.moves {
            match self.join_profile(&w.workspace_id, false) {
                Ok(_) => done.moves.push(w),
                Err(e) => {
                    log::warn!("[container] {} could not join the Profile container: {e}", w.name);
                    done.left_out.push(PlanWorkspace { reason: Some(e.to_string()), ..w });
                }
            }
        }
        let ids: Vec<String> = done.moves.iter().map(|w| w.workspace_id.clone()).collect();
        if let Some(first) = ids.first() {
            self.changed(first);
        }
        self.inner.events.broadcast(PROFILE_CONTAINER_MOVED, Moved { profile_id, workspace_ids: &ids, into: true });
        self.inner.events.broadcast(PROFILE_CONTAINER_CHANGED, Changed { profile_id });
        Ok(done)
    }

    /// Turn `profile_id`'s switch off. Answers the Workspaces taken out of
    /// containers (only with `RemoveAll`).
    pub fn profile_disable(&self, profile_id: &str, mode: OffMode) -> Result<Vec<String>, AbundioError> {
        let Some(pc) = self.db().profile_container(profile_id)? else { return Ok(Vec::new()) };
        let owner = self.profile_owner(&pc);
        let mut out = Vec::new();
        match (owner, mode) {
            (None, _) => {
                self.db().delete_profile_container(profile_id)?;
                self.remove_parked(&pc);
            }
            (Some(owner), OffMode::Keep) => {
                // An ordinary Shared container from now on: nothing restarts.
                self.db().delete_profile_container(profile_id)?;
                self.changed(&owner);
            }
            (Some(owner), OffMode::RemoveAll) => {
                let members = self.group(&owner);
                let owner_row = self.row(&owner);
                let docker = self.docker_for(&owner);
                self.inner.open.lock().unwrap().remove(&owner);
                self.stop_now(&owner);
                match docker {
                    Ok(docker) => self.remove_docker_things(&*docker, &owner_row),
                    Err(m) => log::warn!("[container] cannot remove the Profile container: {m}"),
                }
                let gone = self.inner.states.lock().unwrap().remove(&owner);
                drop(gone);
                self.db().delete_profile_container(profile_id)?;
                for m in &members {
                    let row = self.row(m);
                    self.db().put_container_row(&ContainerRow {
                        workspace_id: m.clone(),
                        enabled: false,
                        copy_skills: owner_row.copy_skills,
                        copy_mcp: owner_row.copy_mcp,
                        made_by: row.made_by,
                        ..Default::default()
                    })?;
                    self.db().set_container_context(m, None)?;
                    shared_owners().remove(m);
                    self.set_phase(m, Phase::Off, None);
                }
                for m in &members {
                    self.inner.events.broadcast("container-changed", self.info(m));
                }
                out = members;
                self.inner.events.broadcast(
                    PROFILE_CONTAINER_MOVED,
                    Moved { profile_id, workspace_ids: &out, into: false },
                );
            }
        }
        self.inner.events.broadcast(PROFILE_CONTAINER_CHANGED, Changed { profile_id });
        Ok(out)
    }

    /// Remove all a parked Profile container had in Docker: its home folder,
    /// network and builder (its Profile was deleted, or its switch turned off).
    pub fn remove_parked(&self, pc: &ProfileContainer) {
        let row = ContainerRow {
            workspace_id: pc.docker_key.clone(),
            enabled: true,
            docker_key: Some(pc.docker_key.clone()),
            ..Default::default()
        };
        match self.docker_on(&pc.docker_key, pc.docker_context.clone(), pc.docker_context_unknown, false) {
            Ok(docker) => self.remove_docker_things(&*docker, &row),
            Err(m) => log::warn!("[container] cannot remove the Profile container's home folder: {m}"),
        }
        self.inner.states.lock().unwrap().remove(&pc.docker_key);
    }

    /// A Profile's switch and its Profile container.
    pub fn profile_state(&self, profile_id: &str, profile_name: &str) -> Result<ProfileContainerState, AbundioError> {
        let pc = self.db().profile_container(profile_id)?;
        let owner = pc.as_ref().and_then(|pc| self.profile_owner(pc));
        let (members, phase, context) = match (&pc, &owner) {
            (Some(_), Some(owner)) => {
                let names = self
                    .group(owner)
                    .iter()
                    .filter_map(|m| self.db().workspace_name(m).ok().flatten())
                    .collect();
                let info = self.info(owner);
                (names, Some(info.phase), info.docker_context)
            }
            (Some(pc), None) => (Vec::new(), None, pc.docker_context.clone()),
            _ => (Vec::new(), None, None),
        };
        Ok(ProfileContainerState {
            profile_id: profile_id.to_string(),
            profile_name: profile_name.to_string(),
            enabled: pc.is_some(),
            members,
            phase,
            docker_context: context,
        })
    }
}

/// Remove a container itself, never its home folder, network or image.
fn remove_container_only(docker: &dyn Docker, row: &ContainerRow) {
    let key = row.key();
    let labelled = docker.run(
        &s(&[
            "ps",
            "-aq",
            "--filter",
            &format!("label=dev.abundio.workspace={key}"),
            "--filter",
            &format!("label=dev.abundio.install={}", install_id()),
        ]),
        &[],
        None,
    );
    let mut names: Vec<String> =
        labelled.stdout.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    names.extend(row.container.clone());
    names.push(container_name(key));
    names.sort();
    names.dedup();
    for name in &names {
        let _ = docker.run(&s(&["rm", "-f", name]), &[], None);
    }
}
