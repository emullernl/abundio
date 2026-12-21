//! Live-sync watcher for git worktrees. Watches each distinct repository's
//! common git dir for `git worktree add/remove` activity (which lands under
//! `.git/worktrees/`) and emits a debounced `worktrees-changed` event so the
//! frontend can reconcile its Workspace list against disk. One watcher per
//! repo; the watched set is the union of every Window's active-Profile repos.
//! See ADR-0017.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use dashmap::DashMap;
use notify::event::{EventKind, ModifyKind};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use crate::event_sink::{Events, EventsExt};

use crate::error::AbundioError;
use crate::file_watcher::is_access_only;

const DEBOUNCE_MS: u64 = 400;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct WorktreesChanged {
    common_dir: String,
}

/// A running watch. Its thread owns the watcher, so that it can start
/// watching `worktrees/` whenever that folder is made; stopping it drops both.
struct WatchEntry {
    stop_tx: Sender<()>,
}

impl Drop for WatchEntry {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
    }
}

pub struct WorktreeWatcher {
    /// common git dir → live watcher (the union across Windows).
    watchers: DashMap<String, WatchEntry>,
    /// window label → that Window's desired set of common git dirs.
    per_window: DashMap<String, HashSet<String>>,
}

impl WorktreeWatcher {
    pub fn new() -> Self {
        Self {
            watchers: DashMap::new(),
            per_window: DashMap::new(),
        }
    }

    /// Record this Window's desired watch set and reconcile the live watchers
    /// to the union across all Windows.
    pub fn set_watched(&self, events: &Events, window_label: &str, common_dirs: Vec<String>) {
        self.per_window
            .insert(window_label.to_string(), common_dirs.into_iter().collect());
        self.reconcile(events);
    }

    /// Drop a closed Window's contribution and reconcile.
    pub fn forget_window(&self, events: &Events, window_label: &str) {
        if self.per_window.remove(window_label).is_some() {
            self.reconcile(events);
        }
    }

    fn reconcile(&self, events: &Events) {
        let union: HashSet<String> = self
            .per_window
            .iter()
            .flat_map(|e| e.value().iter().cloned().collect::<Vec<_>>())
            .collect();

        // Drop watchers no longer desired by any Window.
        let existing: Vec<String> = self.watchers.iter().map(|e| e.key().clone()).collect();
        for key in existing {
            if !union.contains(&key) {
                self.watchers.remove(&key);
            }
        }
        // Start watchers for newly desired repos.
        for dir in union {
            if self.watchers.contains_key(&dir) {
                continue;
            }
            if let Err(e) = self.start_one(events.clone(), &dir) {
                eprintln!("[abundio] worktree watch failed for {dir}: {e}");
            }
        }
    }

    fn start_one(&self, events: Events, common_dir: &str) -> Result<(), AbundioError> {
        let path = Path::new(common_dir);
        if !path.exists() {
            return Ok(());
        }
        let (event_tx, event_rx) = unbounded::<Event>();
        let (stop_tx, stop_rx) = bounded::<()>(1);

        let mut watcher =
            notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
                if let Ok(event) = res {
                    // Listing the worktrees, the answer to our own event,
                    // opens the folders watched here.
                    if !is_access_only(&event) {
                        let _ = event_tx.send(event);
                    }
                }
            })
            .map_err(|e| AbundioError::Watcher(e.to_string()))?;

        // Watch the common git dir NON-recursively (catches the `worktrees/`
        // dir being created on a standalone bootstrap, or removed), plus the
        // `worktrees/` dir itself when it exists (per-worktree add/remove are
        // its direct children). Avoids a recursive watch over all of `.git`,
        // which on Linux inotify would consume a watch slot per object/ref/log
        // subdir. Git makes `worktrees/` with the first linked worktree and
        // deletes it with the last, so `debounce_loop` watches it again
        // whenever it is made. See ADR-0017.
        watcher
            .watch(path, RecursiveMode::NonRecursive)
            .map_err(|e| AbundioError::Watcher(e.to_string()))?;
        let mut worktrees_dir = WorktreesDir { path: path.join("worktrees"), watched: false };
        worktrees_dir.watch(&mut watcher);

        let common = common_dir.to_string();
        std::thread::spawn(move || {
            debounce_loop(&common, &events, &event_rx, &stop_rx, &mut watcher, &mut worktrees_dir);
        });

        self.watchers.insert(common_dir.to_string(), WatchEntry { stop_tx });
        Ok(())
    }
}

impl Default for WorktreeWatcher {
    fn default() -> Self {
        Self::new()
    }
}

/// A repository's `worktrees/` folder and whether it is being watched.
struct WorktreesDir {
    path: PathBuf,
    watched: bool,
}

impl WorktreesDir {
    /// Watch the folder, if it exists. One made again after being deleted is
    /// another folder to inotify and Windows, so the old watch goes first.
    fn watch(&mut self, watcher: &mut RecommendedWatcher) {
        if self.watched {
            let _ = watcher.unwatch(&self.path);
        }
        self.watched =
            self.path.is_dir() && watcher.watch(&self.path, RecursiveMode::NonRecursive).is_ok();
    }

    /// Whether `event` says the folder itself was made, deleted or renamed.
    /// FSEvents (macOS) watches the path, not the folder, so there one watch
    /// outlives them all.
    fn is_replaced_by(&self, event: &Event) -> bool {
        if cfg!(target_os = "macos") && self.watched {
            return false;
        }
        matches!(
            event.kind,
            EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        ) && event.paths.contains(&self.path)
    }
}

/// True if any path in the event references a `worktrees` directory component —
/// i.e. a worktree was added or removed (admin entries live in
/// `<common>/worktrees/<name>`).
fn is_worktree_admin_event(event: &Event) -> bool {
    event.paths.iter().any(|p| {
        p.components()
            .any(|c| matches!(c, Component::Normal(s) if s == "worktrees"))
    })
}

fn debounce_loop(
    common_dir: &str,
    events: &Events,
    event_rx: &Receiver<Event>,
    stop_rx: &Receiver<()>,
    watcher: &mut RecommendedWatcher,
    worktrees_dir: &mut WorktreesDir,
) {
    let timeout = Duration::from_millis(DEBOUNCE_MS);
    loop {
        let mut relevant;
        let mut replaced;
        crossbeam_channel::select! {
            recv(stop_rx) -> _ => break,
            recv(event_rx) -> msg => {
                // Sender gone (watcher dropped) → exit instead of busy-looping
                // on the disconnected channel.
                let Ok(ev) = msg else { return };
                relevant = is_worktree_admin_event(&ev);
                replaced = worktrees_dir.is_replaced_by(&ev);
            }
        }

        // Coalesce a burst within the debounce window.
        loop {
            crossbeam_channel::select! {
                recv(stop_rx) -> _ => return,
                recv(event_rx) -> msg => {
                    let Ok(ev) = msg else { return };
                    relevant |= is_worktree_admin_event(&ev);
                    replaced |= worktrees_dir.is_replaced_by(&ev);
                }
                default(timeout) => break,
            }
        }

        // Before the event goes out, so that whatever was made in the folder
        // before this watch is covered by the check the event leads to. After
        // the burst, because notify drops a watch by its path when it hears
        // the old folder was deleted.
        if replaced || (relevant && !worktrees_dir.watched) {
            worktrees_dir.watch(watcher);
        }
        if relevant {
            events.broadcast(
                "worktrees-changed",
                WorktreesChanged {
                    common_dir: common_dir.to_string(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::sync::Mutex;

    struct Sink(Mutex<mpsc::Sender<()>>);
    impl crate::event_sink::EventSink for Sink {
        fn broadcast_value(&self, event: &str, _payload: serde_json::Value) {
            assert_eq!(event, "worktrees-changed");
            let _ = self.0.lock().unwrap().send(());
        }
        fn to_client_value(&self, _c: &crate::event_sink::ClientId, _e: &str, _p: serde_json::Value) {}
    }

    struct World {
        _dir: tempfile::TempDir,
        worktrees: PathBuf,
        rx: mpsc::Receiver<()>,
        _watcher: WorktreeWatcher,
    }

    /// A watched git folder that has no `worktrees/` yet.
    fn watched() -> World {
        let dir = tempfile::tempdir().unwrap();
        let common = std::fs::canonicalize(dir.path()).unwrap().join(".git");
        std::fs::create_dir(&common).unwrap();
        let (tx, rx) = mpsc::channel();
        let watcher = WorktreeWatcher::new();
        let events: Events = std::sync::Arc::new(Sink(Mutex::new(tx)));
        watcher.set_watched(&events, "w1", vec![common.to_string_lossy().into_owned()]);
        World { _dir: dir, worktrees: common.join("worktrees"), rx, _watcher: watcher }
    }

    impl World {
        /// Whether `worktrees-changed` comes; then waits until it is quiet.
        fn heard(&self) -> bool {
            let first = self.rx.recv_timeout(Duration::from_secs(10)).is_ok();
            while self.rx.recv_timeout(Duration::from_millis(1000)).is_ok() {}
            first
        }
    }

    #[cfg_attr(not(target_os = "linux"), ignore = "waits on real file events; the fault was inotify's")]
    #[test]
    fn a_removal_is_heard_when_the_worktrees_folder_came_after_the_watch() {
        let w = watched();
        std::fs::create_dir_all(w.worktrees.join("one")).unwrap();
        std::fs::create_dir(w.worktrees.join("two")).unwrap();
        assert!(w.heard(), "the folder was made");
        std::fs::remove_dir(w.worktrees.join("one")).unwrap();
        assert!(w.heard(), "a worktree in it was removed");
    }

    #[cfg_attr(not(target_os = "linux"), ignore = "waits on real file events; the fault was inotify's")]
    #[test]
    fn a_removal_is_heard_after_the_worktrees_folder_was_deleted_and_made_again() {
        let w = watched();
        std::fs::create_dir_all(w.worktrees.join("one")).unwrap();
        assert!(w.heard());
        std::fs::remove_dir_all(&w.worktrees).unwrap();
        assert!(w.heard(), "the last worktree was removed");
        std::fs::create_dir_all(w.worktrees.join("two")).unwrap();
        std::fs::create_dir(w.worktrees.join("three")).unwrap();
        assert!(w.heard(), "made again");
        std::fs::remove_dir(w.worktrees.join("two")).unwrap();
        assert!(w.heard(), "a worktree in the new folder was removed");
        // In one go, too: nothing is heard between the two.
        std::fs::remove_dir_all(&w.worktrees).unwrap();
        std::fs::create_dir_all(w.worktrees.join("four")).unwrap();
        assert!(w.heard());
        std::fs::remove_dir(w.worktrees.join("four")).unwrap();
        assert!(w.heard());
    }

    #[cfg_attr(not(target_os = "linux"), ignore = "waits on real file events; the fault was inotify's")]
    #[test]
    fn reading_the_worktrees_is_not_a_change() {
        let w = watched();
        let one = w.worktrees.join("one");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::write(one.join("HEAD"), "ref: refs/heads/one\n").unwrap();
        assert!(w.heard(), "the folder was made");

        assert_eq!(std::fs::read_dir(&w.worktrees).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(&one).unwrap().count(), 1);
        std::fs::read(one.join("HEAD")).unwrap();
        assert!(w.rx.recv_timeout(Duration::from_secs(2)).is_err(), "only read");

        std::fs::create_dir(w.worktrees.join("two")).unwrap();
        assert!(w.heard(), "a worktree was added");
    }
}
