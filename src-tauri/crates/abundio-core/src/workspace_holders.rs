//! Which connected Clients (Windows) have each Workspace open (ADR-0097).
//!
//! One list per Host, used for both a Workspace's terminals and its
//! container: when the last connected Client closes a Workspace, the Host
//! ends every terminal started in it and stops its container. While another
//! Client still has it open, a close only stops showing it in the Window that
//! asked.
//!
//! - A Client is added whenever it opens a Workspace (the Window's
//!   `workspace_set_restore_opened`, and `container_prepare`).
//! - It is dropped when it closes it, and when it goes away. Going away is
//!   not closing: on a Host nothing is stopped then (`drop_client`). The
//!   desktop app, whose PTYs die with their Window, stops the containers
//!   only that Window had open (`take_client`).
//! - A Client that is not connected never counts, even when it is still on
//!   the list: every check takes an `alive` test.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

#[derive(Default)]
pub struct WorkspaceHolders {
    by_workspace: Mutex<HashMap<String, HashSet<String>>>,
}

/// What a close decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseOutcome {
    /// The caller was the last connected Client: its terminals ended.
    Ended,
    /// Another connected Client still has it open: nothing was stopped.
    Kept,
}

impl WorkspaceHolders {
    pub fn new() -> Self {
        Self::default()
    }

    /// `client` has `workspace_id` open.
    pub fn hold(&self, client: &str, workspace_id: &str) {
        self.by_workspace
            .lock()
            .unwrap()
            .entry(workspace_id.to_string())
            .or_default()
            .insert(client.to_string());
    }

    /// Whether a connected Client other than `client` has `workspace_id` open.
    pub fn open_elsewhere(&self, client: &str, workspace_id: &str, alive: impl Fn(&str) -> bool) -> bool {
        self.by_workspace
            .lock()
            .unwrap()
            .get(workspace_id)
            .is_some_and(|set| set.iter().any(|c| c != client && alive(c)))
    }

    /// `client` closes `workspace_id`, in one step: it leaves the list; when
    /// no other connected Client is left on it, the Workspace leaves the list
    /// too and `last` runs, still under the list's lock, so an open of the
    /// same Workspace from another Client waits for it. A Client on the list
    /// that is no longer connected is dropped on the way.
    pub fn close(
        &self,
        client: &str,
        workspace_id: &str,
        alive: impl Fn(&str) -> bool,
        last: impl FnOnce(),
    ) -> CloseOutcome {
        let mut map = self.by_workspace.lock().unwrap();
        if let Some(set) = map.get_mut(workspace_id) {
            set.remove(client);
            set.retain(|c| alive(c));
            if !set.is_empty() {
                return CloseOutcome::Kept;
            }
            map.remove(workspace_id);
        }
        last();
        CloseOutcome::Ended
    }

    /// `client` closes `workspace_id` only if another connected Client
    /// still has it open: then it leaves the list and the answer is `true`.
    /// Otherwise nothing changes (`false`): the caller skipped a warning
    /// because the Workspace was open elsewhere, and that is no longer so.
    pub fn leave_if_kept(&self, client: &str, workspace_id: &str, alive: impl Fn(&str) -> bool) -> bool {
        let mut map = self.by_workspace.lock().unwrap();
        let Some(set) = map.get_mut(workspace_id) else { return false };
        if !set.iter().any(|c| c != client && alive(c)) {
            return false;
        }
        set.remove(client);
        set.retain(|c| alive(c));
        true
    }

    /// `client` went away: it leaves every list. The Workspaces only it had
    /// open, which the desktop app closes with its Window (a Host keeps them
    /// running: it ignores the answer).
    pub fn take_client(&self, client: &str) -> Vec<String> {
        let mut map = self.by_workspace.lock().unwrap();
        let mut left = Vec::new();
        map.retain(|ws, set| {
            if set.remove(client) && set.is_empty() {
                left.push(ws.clone());
                return false;
            }
            !set.is_empty()
        });
        left.sort();
        left
    }

    /// `client` went away from a Host, or left the Profile: dropped from
    /// every list, nothing stopped.
    pub fn drop_client(&self, client: &str) {
        let _ = self.take_client(client);
    }

    /// The Workspace was deleted.
    pub fn forget_workspace(&self, workspace_id: &str) {
        self.by_workspace.lock().unwrap().remove(workspace_id);
    }

    /// The Clients that have `workspace_id` open (tests, logs).
    pub fn holders_of(&self, workspace_id: &str) -> Vec<String> {
        let mut out: Vec<String> =
            self.by_workspace.lock().unwrap().get(workspace_id).map(|s| s.iter().cloned().collect()).unwrap_or_default();
        out.sort();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: fn(&str) -> bool = |_| true;

    #[test]
    fn the_last_client_to_close_ends_it_and_the_first_keeps_it() {
        let h = WorkspaceHolders::new();
        h.hold("laptop", "ws");
        h.hold("desk", "ws");
        assert!(h.open_elsewhere("laptop", "ws", ALL));
        let mut ran = 0;
        assert_eq!(h.close("laptop", "ws", ALL, || ran += 1), CloseOutcome::Kept);
        assert_eq!(ran, 0, "nothing ends while the desk has it open");
        assert!(!h.open_elsewhere("desk", "ws", ALL));
        assert_eq!(h.close("desk", "ws", ALL, || ran += 1), CloseOutcome::Ended);
        assert_eq!(ran, 1);
        assert!(h.holders_of("ws").is_empty());
    }

    #[test]
    fn a_client_that_is_not_connected_does_not_count() {
        let h = WorkspaceHolders::new();
        h.hold("laptop", "ws");
        h.hold("asleep", "ws");
        let connected = |c: &str| c != "asleep";
        assert!(!h.open_elsewhere("laptop", "ws", connected));
        let mut ran = false;
        assert_eq!(h.close("laptop", "ws", connected, || ran = true), CloseOutcome::Ended);
        assert!(ran);
        // It is gone from the list too: it comes back by opening it again.
        assert!(h.holders_of("ws").is_empty());
    }

    #[test]
    fn a_workspace_nobody_registered_closes() {
        let h = WorkspaceHolders::new();
        let mut ran = false;
        assert_eq!(h.close("laptop", "never", ALL, || ran = true), CloseOutcome::Ended);
        assert!(ran);
    }

    #[test]
    fn going_away_drops_the_client_and_names_what_only_it_had_open() {
        let h = WorkspaceHolders::new();
        h.hold("w1", "a");
        h.hold("w1", "b");
        h.hold("w2", "b");
        assert_eq!(h.take_client("w1"), vec!["a".to_string()]);
        assert_eq!(h.holders_of("b"), vec!["w2".to_string()]);
        h.drop_client("w2");
        assert!(h.holders_of("b").is_empty());
    }

    /// A close that counted on another Client keeping it open changes
    /// nothing once that Client has gone: the caller warns again.
    #[test]
    fn leaving_only_if_kept_changes_nothing_when_the_other_client_left() {
        let h = WorkspaceHolders::new();
        h.hold("laptop", "ws");
        h.hold("desk", "ws");
        let desk_gone = |c: &str| c != "desk";
        assert!(!h.leave_if_kept("laptop", "ws", desk_gone));
        assert_eq!(h.holders_of("ws"), vec!["desk".to_string(), "laptop".to_string()]);
        assert!(!h.leave_if_kept("laptop", "never", ALL));
        assert!(h.leave_if_kept("laptop", "ws", ALL));
        assert_eq!(h.holders_of("ws"), vec!["desk".to_string()]);
    }

    #[test]
    fn a_deleted_workspace_is_forgotten() {
        let h = WorkspaceHolders::new();
        h.hold("w1", "a");
        h.forget_workspace("a");
        assert!(h.holders_of("a").is_empty());
    }
}
