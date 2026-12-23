//! **Removing worktrees** (ADR-0068): the Linked worktrees whose folders are
//! being deleted right now, per Profile, kept by the Host so every Window and
//! the quit dialog see the same set.
//!
//! [`run`] is the whole removal. It runs inside the `worktree_remove` host
//! command, which already runs off the UI thread (`host_api::may_block`; on a
//! server each request has its own thread), so the Window does not wait on
//! it: it only holds the promise. The folder is deleted first; only on
//! success does the Host kill the Workspace's PTYs and delete its record
//! (ADR-0017's order), and then every Window of the Profile drops it.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::error::AbundioError;
use crate::event_sink::{ClientId, EventsExt};
use crate::host_api::Host;

/// One removal in flight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Removal {
    pub workspace_id: String,
    pub profile_id: String,
    /// The Worktree set's Primary worktree: where a Window showing the
    /// worktree goes instead.
    pub primary_cwd: String,
    pub worktree_path: String,
}

/// How a removal ended: `error` is `None` on success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalEnd {
    pub workspace_id: String,
    pub error: Option<String>,
}

/// Told of every removal's end, with how many are still running after it.
/// The desktop app's quit (Wait) listens here.
pub type EndListener = Arc<dyn Fn(&RemovalEnd, usize) + Send + Sync>;

/// Told a Workspace id just before its record is deleted. The desktop app
/// closes its File windows here: their rows go with the record.
pub type TeardownListener = Arc<dyn Fn(&str) + Send + Sync>;

/// The set of removals in flight, keyed by Workspace id.
#[derive(Default)]
pub struct WorktreeRemovals {
    in_flight: Mutex<BTreeMap<String, Removal>>,
    on_end: Mutex<Option<EndListener>>,
    on_teardown: Mutex<Option<TeardownListener>>,
}

impl WorktreeRemovals {
    /// Start one. A second removal of the same Workspace is refused.
    pub fn begin(&self, removal: Removal) -> Result<(), AbundioError> {
        let mut set = self.in_flight.lock().unwrap();
        if set.contains_key(&removal.workspace_id) {
            return Err(AbundioError::InvalidOperation(
                "this worktree is already being removed".into(),
            ));
        }
        set.insert(removal.workspace_id.clone(), removal);
        Ok(())
    }

    /// End one, and tell the listener (outside the lock).
    pub fn end(&self, end: &RemovalEnd) -> usize {
        let left = {
            let mut set = self.in_flight.lock().unwrap();
            set.remove(&end.workspace_id);
            set.len()
        };
        let listener = self.on_end.lock().unwrap().clone();
        if let Some(listener) = listener {
            listener(end, left);
        }
        left
    }

    pub fn is_removing(&self, workspace_id: &str) -> bool {
        self.in_flight.lock().unwrap().contains_key(workspace_id)
    }

    /// The removals running for one Profile, in Workspace id order.
    pub fn of_profile(&self, profile_id: &str) -> Vec<Removal> {
        self.in_flight
            .lock()
            .unwrap()
            .values()
            .filter(|r| r.profile_id == profile_id)
            .cloned()
            .collect()
    }

    /// How many are running, in every Profile.
    pub fn count(&self) -> usize {
        self.in_flight.lock().unwrap().len()
    }

    pub fn set_end_listener(&self, listener: EndListener) {
        *self.on_end.lock().unwrap() = Some(listener);
    }

    pub fn set_teardown_listener(&self, listener: TeardownListener) {
        *self.on_teardown.lock().unwrap() = Some(listener);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemovalsChanged<'a> {
    profile_id: &'a str,
    removals: Vec<Removal>,
    /// The removal that just ended, if one did: a Window keeps a removed
    /// worktree's row greyed until its Workspace leaves its list.
    #[serde(skip_serializing_if = "Option::is_none")]
    ended: Option<Ended<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Ended<'a> {
    workspace_id: &'a str,
    ok: bool,
}

/// Every Window showing the Profile, the one that started the removal too.
fn profile_windows(host: &Host, profile_id: &str) -> Vec<ClientId> {
    let nobody = ClientId(String::new());
    crate::layout_store::broadcast_targets(&host.clients.profiles(), profile_id, &nobody)
}

fn send_changed(host: &Host, profile_id: &str, ended: Option<Ended>) {
    let payload = RemovalsChanged { profile_id, removals: host.removals.of_profile(profile_id), ended };
    for target in profile_windows(host, profile_id) {
        host.events.to_client(&target, "worktree-removals-changed", &payload);
    }
}

/// Remove the Linked worktree of Workspace `workspace_id`, in the background
/// of the Window that asked. Returns when it has ended.
pub fn run(
    host: &Host,
    workspace_id: &str,
    primary_cwd: &str,
    worktree_path: &str,
) -> Result<(), AbundioError> {
    let profile_id = host
        .workspaces
        .profile_of(workspace_id)?
        .ok_or_else(|| AbundioError::NotFound(format!("workspace {workspace_id}")))?;
    // The Workspace must be the worktree: `finish` deletes it and kills its
    // PTYs once the folder is gone.
    let root = host.workspaces.root_folder(workspace_id)?.unwrap_or_default();
    let same = |p: &str| crate::git_libgit2::canonicalize_lossy(std::path::Path::new(p));
    if same(&root) != same(worktree_path) {
        return Err(AbundioError::InvalidOperation(format!(
            "workspace {workspace_id} is not the worktree {worktree_path}"
        )));
    }
    host.removals.begin(Removal {
        workspace_id: workspace_id.to_string(),
        profile_id: profile_id.clone(),
        primary_cwd: primary_cwd.to_string(),
        worktree_path: worktree_path.to_string(),
    })?;
    send_changed(host, &profile_id, None);
    // A panic below must not leave it in the set for good (the row greyed,
    // Try again refused, Quit waiting forever).
    let guard = EndOnDrop { host, workspace_id, profile_id: &profile_id, armed: true };

    let result = match delete_worktree(host, workspace_id, primary_cwd, worktree_path) {
        // Try again after a removal that deleted the folder and git's record
        // but failed later: nothing is left to delete, only to finish.
        Err(AbundioError::NotFound(_)) if !std::path::Path::new(worktree_path).exists() => Ok(()),
        other => other,
    }
    .and_then(|()| finish(host, workspace_id, &profile_id));
    if let Err(e) = &result {
        log::warn!("[worktree] removing {worktree_path} failed: {e}");
    }

    guard.disarm();
    end_removal(host, workspace_id, &profile_id, result.as_ref().err().map(|e| e.to_string()));
    result
}

/// The folder, then git's record. With the folder already gone, the record is
/// found by what the Host remembers of it: its path may no longer resolve.
fn delete_worktree(
    host: &Host,
    workspace_id: &str,
    primary_cwd: &str,
    worktree_path: &str,
) -> Result<(), AbundioError> {
    use crate::worktree_sync as sync;
    let folder = std::path::Path::new(worktree_path);
    if sync::is_gone(folder) {
        if let Some(origin) = host.workspaces.worktree_origin(workspace_id)? {
            match sync::find_record(&origin, folder) {
                Ok(Some(record)) => {
                    return crate::git_libgit2::prune_worktree_record(&origin.common_dir, &record.name);
                }
                // Git forgot it already. Looking on by name would find
                // another missing worktree's record.
                Ok(None) => return Ok(()),
                Err(_) => {}
            }
        }
    }
    crate::git_libgit2::remove_worktree(primary_cwd, worktree_path)
}

fn end_removal(host: &Host, workspace_id: &str, profile_id: &str, error: Option<String>) {
    let ok = error.is_none();
    host.removals.end(&RemovalEnd { workspace_id: workspace_id.to_string(), error });
    send_changed(host, profile_id, Some(Ended { workspace_id, ok }));
}

/// Ends a removal that unwound before it could end itself.
struct EndOnDrop<'a, 'h> {
    host: &'a Host<'h>,
    workspace_id: &'a str,
    profile_id: &'a str,
    armed: bool,
}

impl EndOnDrop<'_, '_> {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for EndOnDrop<'_, '_> {
    fn drop(&mut self) {
        if self.armed {
            end_removal(self.host, self.workspace_id, self.profile_id, Some("the removal stopped unexpectedly".into()));
        }
    }
}

/// The folder is gone: delete the Workspace record, tell every Window, then
/// kill its PTYs. The record goes before the kill so no Window shows its
/// panes as exited; a PTY's status is forgotten first so its end raises no
/// Error status (and no notification).
pub(crate) fn finish(host: &Host, workspace_id: &str, profile_id: &str) -> Result<(), AbundioError> {
    let listener = host.removals.on_teardown.lock().unwrap().clone();
    if let Some(listener) = listener {
        listener(workspace_id);
    }
    let tabs = host.workspaces.list_tabs(workspace_id).unwrap_or_default();
    let rows = host.containers.rows_of([&workspace_id.to_string()]);
    host.workspaces.delete(workspace_id)?;
    // Nobody has a deleted Workspace open any more (ADR-0097): a Window's
    // close of it that follows must not answer `kept`.
    host.holders.forget_workspace(workspace_id);
    crate::host_api::no_longer_brought_back(host, workspace_id);
    for row in rows {
        host.containers.remove_row(row);
    }
    for tab in &tabs {
        host.layouts.forget(&tab.id);
    }
    for target in profile_windows(host, profile_id) {
        host.events.to_client(
            &target,
            "workspaces-changed",
            serde_json::json!({ "profileId": profile_id }),
        );
    }
    let ids: HashSet<String> = [workspace_id.to_string()].into();
    for pty_id in host.ptys.ptys_of_workspaces(&ids) {
        host.status.remove(&pty_id);
        let _ = host.ptys.kill(&pty_id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removal(id: &str, profile: &str) -> Removal {
        Removal {
            workspace_id: id.into(),
            profile_id: profile.into(),
            primary_cwd: "/repo".into(),
            worktree_path: format!("/repo.worktrees/{id}"),
        }
    }

    #[test]
    fn a_second_removal_of_the_same_workspace_is_refused() {
        let set = WorktreeRemovals::default();
        set.begin(removal("a", "p")).unwrap();
        assert!(set.begin(removal("a", "p")).is_err());
        set.begin(removal("b", "p")).unwrap();
        assert_eq!(set.count(), 2);
    }

    #[test]
    fn end_clears_and_tells_the_listener_how_many_are_left() {
        let set = WorktreeRemovals::default();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        set.set_end_listener(Arc::new(move |end, left| {
            h.lock().unwrap().push((end.workspace_id.clone(), end.error.clone(), left));
        }));
        set.begin(removal("a", "p")).unwrap();
        set.begin(removal("b", "p")).unwrap();
        assert_eq!(set.end(&RemovalEnd { workspace_id: "a".into(), error: Some("EBUSY".into()) }), 1);
        assert!(!set.is_removing("a"));
        assert!(set.is_removing("b"));
        set.end(&RemovalEnd { workspace_id: "b".into(), error: None });
        assert_eq!(
            *heard.lock().unwrap(),
            vec![("a".into(), Some("EBUSY".into()), 1), ("b".into(), None, 0)]
        );
        // Ended, it can be started again (Try again).
        set.begin(removal("a", "p")).unwrap();
    }

    #[test]
    fn of_profile_lists_only_that_profiles_removals() {
        let set = WorktreeRemovals::default();
        set.begin(removal("a", "p")).unwrap();
        set.begin(removal("b", "q")).unwrap();
        assert_eq!(set.of_profile("p"), vec![removal("a", "p")]);
        assert!(set.of_profile("none").is_empty());
    }
}
