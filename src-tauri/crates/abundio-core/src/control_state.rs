//! What Agent control keeps on the Host itself, with or without an app
//! connected (ADR-0100): the **Attention flags** and **Progress lines** of
//! every pane (in memory only), when each Client last sent input, and the
//! lock that keeps one folder from getting two Workspaces.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use serde::Serialize;

/// One pane's **Attention flag** (`abundio notify`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Flag {
    /// Names this one: a Client that saw it does not announce it again.
    pub id: String,
    pub message: String,
    /// Unix milliseconds.
    pub at: i64,
    /// The Agent, as a notification names it.
    pub by: String,
    /// For the user alone to clear: it stays when the Agent starts, works or
    /// leaves, and raises no notification of its own. Put here by the server,
    /// after a restart (ADR-0101) or about a Run, or the Agent's own once a
    /// Run's reminder was typed over it (`keep_flag`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub restart: bool,
}

/// What one pane's Agent shows the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneSignals {
    pub pane_id: String,
    pub workspace_id: String,
    pub flag: Option<Flag>,
    pub progress: Option<String>,
}

#[derive(Default)]
pub struct ControlState {
    signals: Mutex<HashMap<String, PaneSignals>>,
    last_input: Mutex<HashMap<String, Instant>>,
    making: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl ControlState {
    pub fn new() -> Self {
        Self::default()
    }

    /// `client` typed into a terminal: it is where the user is now.
    pub fn note_input(&self, client: &str) {
        lock(&self.last_input).insert(client.to_string(), Instant::now());
    }

    pub fn forget_client(&self, client: &str) {
        lock(&self.last_input).remove(client);
    }

    /// The Client to act in, of those in `connected`: `preferred` if it is
    /// one of them, else the one that last sent input, else any.
    pub fn pick_client(&self, connected: &[String], preferred: &str) -> Option<String> {
        if connected.iter().any(|c| c == preferred) {
            return Some(preferred.to_string());
        }
        let inputs = lock(&self.last_input);
        connected.iter().max_by_key(|c| inputs.get(c.as_str()).copied()).cloned()
    }

    /// Held from the check that a folder is free to the Workspace made for it.
    pub fn making_workspace(&self) -> MutexGuard<'_, ()> {
        lock(&self.making)
    }

    /// Change a pane's signals. The new state when that changed anything.
    fn edit(&self, pane_id: &str, workspace_id: &str, f: impl FnOnce(&mut PaneSignals)) -> Option<PaneSignals> {
        let mut map = lock(&self.signals);
        let before = map.get(pane_id).cloned().unwrap_or(PaneSignals {
            pane_id: pane_id.to_string(),
            workspace_id: workspace_id.to_string(),
            flag: None,
            progress: None,
        });
        let mut now = before.clone();
        f(&mut now);
        if now == before {
            return None;
        }
        if now.flag.is_none() && now.progress.is_none() {
            map.remove(pane_id);
        } else {
            map.insert(pane_id.to_string(), now.clone());
        }
        Some(now)
    }

    pub fn set_flag(&self, pane_id: &str, workspace_id: &str, flag: Flag) -> Option<PaneSignals> {
        self.edit(pane_id, workspace_id, |s| s.flag = Some(flag))
    }

    /// The pane's flag, if any, outlives the Agent's next Turn: Abundio is
    /// about to start that Turn, not the user.
    pub fn keep_flag(&self, pane_id: &str) -> Option<PaneSignals> {
        self.edit(pane_id, "", |s| {
            if let Some(flag) = &mut s.flag {
                flag.restart = true;
            }
        })
    }

    /// Undo `keep_flag` for the flag `id`: that Turn did not start.
    pub fn release_flag(&self, pane_id: &str, id: &str) -> Option<PaneSignals> {
        self.edit(pane_id, "", |s| {
            if let Some(flag) = s.flag.as_mut().filter(|f| f.id == id) {
                flag.restart = false;
            }
        })
    }

    /// As `set_flag`, but only on a pane without one.
    pub fn set_flag_if_none(&self, pane_id: &str, workspace_id: &str, flag: Flag) -> Option<PaneSignals> {
        self.edit(pane_id, workspace_id, |s| {
            s.flag.get_or_insert(flag);
        })
    }

    pub fn set_progress(&self, pane_id: &str, workspace_id: &str, text: Option<String>) -> Option<PaneSignals> {
        self.edit(pane_id, workspace_id, |s| s.progress = text)
    }

    /// Clear a pane's flag; with `id`, only that one: a Client that clears
    /// what it saw never clears a newer one it has not heard of.
    pub fn clear_flag(&self, pane_id: &str, id: Option<&str>) -> Option<PaneSignals> {
        self.edit(pane_id, "", |s| {
            if id.is_none() || s.flag.as_ref().is_some_and(|f| Some(f.id.as_str()) == id) {
                s.flag = None;
            }
        })
    }

    /// The pane's Agent left: what it said goes, not what the server says.
    pub fn agent_left(&self, pane_id: &str) -> Option<PaneSignals> {
        self.edit(pane_id, "", |s| {
            s.flag = s.flag.take().filter(|f| f.restart);
            s.progress = None;
        })
    }

    pub fn has_restart_flag(&self, pane_id: &str) -> bool {
        lock(&self.signals).get(pane_id).is_some_and(|s| s.flag.as_ref().is_some_and(|f| f.restart))
    }

    /// Everything about a pane: it closed.
    pub fn clear_pane(&self, pane_id: &str) -> Option<PaneSignals> {
        self.edit(pane_id, "", |s| {
            s.flag = None;
            s.progress = None;
        })
    }

    /// The Workspace of a pane that shows something.
    pub fn workspace_of(&self, pane_id: &str) -> Option<String> {
        lock(&self.signals).get(pane_id).map(|s| s.workspace_id.clone())
    }

    pub fn progress(&self, pane_id: &str) -> Option<String> {
        lock(&self.signals).get(pane_id).and_then(|s| s.progress.clone())
    }

    /// Every pane's signals in the Workspaces `within`.
    pub fn list(&self, within: impl Fn(&str) -> bool) -> Vec<PaneSignals> {
        let mut out: Vec<PaneSignals> =
            lock(&self.signals).values().filter(|s| within(&s.workspace_id)).cloned().collect();
        out.sort_by(|a, b| a.pane_id.cmp(&b.pane_id));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flag(id: &str) -> Flag {
        Flag { id: id.into(), message: "look".into(), at: 1, by: "Claude 1".into(), restart: false }
    }

    #[test]
    fn a_kept_flag_is_the_same_one_and_stays_when_the_agent_leaves() {
        let s = ControlState::new();
        assert_eq!(s.keep_flag("p"), None);
        s.set_flag("p", "w", flag("f"));
        let kept = s.keep_flag("p").unwrap().flag.unwrap();
        assert_eq!((kept.id.as_str(), kept.message.as_str(), kept.restart), ("f", "look", true));
        assert_eq!(s.keep_flag("p"), None, "no news");
        assert_eq!(s.release_flag("p", "another"), None);
        assert!(!s.release_flag("p", "f").unwrap().flag.unwrap().restart);
        assert!(s.keep_flag("p").is_some());
        assert_eq!(s.agent_left("p"), None);
        assert!(s.set_flag_if_none("p", "w", flag("g")).is_none());
        assert!(s.clear_flag("p", Some("f")).unwrap().flag.is_none());
    }

    #[test]
    fn picks_the_starting_client_then_the_last_to_type_then_any() {
        let s = ControlState::new();
        let all = ["a".to_string(), "b".to_string()];
        assert_eq!(s.pick_client(&all, "b").as_deref(), Some("b"));
        assert!(s.pick_client(&all, "gone").is_some());
        s.note_input("a");
        assert_eq!(s.pick_client(&all, "gone").as_deref(), Some("a"));
        s.note_input("b");
        assert_eq!(s.pick_client(&all, "gone").as_deref(), Some("b"));
        s.forget_client("b");
        assert_eq!(s.pick_client(&all, "gone").as_deref(), Some("a"));
        assert_eq!(s.pick_client(&[], "a"), None);
    }

    #[test]
    fn a_client_clears_only_the_flag_it_saw() {
        let s = ControlState::new();
        assert!(s.set_flag("p", "w", flag("1")).is_some());
        assert_eq!(s.workspace_of("p").as_deref(), Some("w"));
        assert!(s.set_flag("p", "w", flag("2")).is_some());
        assert!(s.clear_flag("p", Some("1")).is_none(), "a newer one is there");
        let now = s.clear_flag("p", Some("2")).unwrap();
        assert_eq!((now.flag, now.workspace_id.as_str()), (None, "w"));
        assert!(s.clear_flag("p", None).is_none(), "nothing left to clear");
    }

    #[test]
    fn what_the_server_says_stays_when_the_agent_leaves() {
        let s = ControlState::new();
        s.set_progress("p", "w", Some("1 of 2".into()));
        s.set_flag("p", "w", Flag { restart: true, ..flag("1") });
        let now = s.agent_left("p").unwrap();
        assert!(now.progress.is_none() && now.flag.is_some_and(|f| f.restart));
        assert!(s.agent_left("p").is_none() && s.has_restart_flag("p"));
        assert!(s.clear_pane("p").is_some(), "a closed pane keeps nothing");
    }

    #[test]
    fn progress_outlives_a_cleared_flag_and_both_go_with_the_pane() {
        let s = ControlState::new();
        s.set_progress("p", "w", Some("1 of 2".into()));
        s.set_flag("p", "w", flag("1"));
        assert_eq!(s.clear_flag("p", None).unwrap().progress.as_deref(), Some("1 of 2"));
        assert_eq!(s.list(|w| w == "w").len(), 1);
        assert!(s.list(|w| w == "other").is_empty());
        assert!(s.clear_pane("p").is_some());
        assert!(s.list(|_| true).is_empty());
        assert_eq!(s.progress("p"), None);
    }
}
