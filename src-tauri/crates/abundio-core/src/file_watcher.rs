use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use crossbeam_channel::{bounded, unbounded, Sender};
use dashmap::DashMap;

use crate::owner_map::OwnerMap;
use notify::event::{AccessKind, AccessMode, ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::Arc;

use crate::change_hub::ChangeHub;
use crate::event_sink::{Events, EventsExt};

use crate::error::AbundioError;
use crate::events::{FsChange, GitChange};

const DEBOUNCE_MS: u64 = 200;
/// Longest a batch may keep growing before it is emitted. Without it, a build
/// or Agent writing more often than every `DEBOUNCE_MS` held every changed path
/// in memory, and sent nothing, until it paused.
const MAX_BATCH_MS: u64 = 1000;

/// How long the drain loop may wait for the next event, given how long the
/// current batch has been open. `None` means the batch is due now.
fn drain_wait(batch_age: Duration) -> Option<Duration> {
    let max = Duration::from_millis(MAX_BATCH_MS);
    if batch_age >= max {
        return None;
    }
    Some(Duration::from_millis(DEBOUNCE_MS).min(max - batch_age))
}

/// Whether the event only says that something was opened, read or closed
/// without writing. inotify (Linux) reports those too, and a git refresh opens
/// files under the folders we watch, so a watcher that reacts to them triggers
/// itself forever. Every watcher callback drops them before its channel.
/// "Closed after writing" is kept: a write through a memory map is reported
/// only that way. It refreshes the folder and the git state; it does not name
/// the file as changed (`classify_kind`).
pub(crate) fn is_access_only(event: &Event) -> bool {
    matches!(event.kind, EventKind::Access(kind)
        if kind != AccessKind::Close(AccessMode::Write))
}

/// Directories whose changes we never forward to the frontend.
fn is_ignored(path: &Path) -> bool {
    path.components().any(|c| {
        matches!(
            c,
            Component::Normal(s)
                if matches!(s.to_str(), Some("node_modules" | ".DS_Store" | "target"))
        )
    })
}

/// Whether the path is inside the `.git` directory.
fn is_git_internal(path: &Path) -> bool {
    path.components().any(|c| {
        matches!(c, Component::Normal(s) if s == ".git")
    })
}

/// Whether the path is the `.git` directory itself (its final component is
/// `.git`), as opposed to something nested inside it. The creation of this
/// directory is the non-git → git transition (`git init` / a fresh clone).
fn is_dot_git_dir(path: &Path) -> bool {
    matches!(path.file_name().and_then(|s| s.to_str()), Some(".git"))
}

/// Whether a `.git` path represents a meaningful ref change (branch switch,
/// commit, merge, rebase) rather than an index/lock refresh. Read-only git
/// commands with `--no-optional-locks` still touch the index occasionally;
/// we don't want those to trigger full git-change events.
fn is_meaningful_git_change(path: &Path) -> bool {
    // Match on path *components*, never on a substring of the rendered path.
    // Two reasons: in a linked worktree these files live under
    // `.git/worktrees/<name>/`, so a `.git/`-prefixed substring never appears;
    // and a forward-slash substring never matches on Windows at all, so a plain
    // branch-ref update would go unnoticed there.
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if matches!(
        name,
        "HEAD" | "MERGE_HEAD" | "REBASE_HEAD" | "CHERRY_PICK_HEAD" | "COMMIT_EDITMSG"
            | "packed-refs"
    ) {
        return true;
    }
    // Anything under a `refs` directory: heads, remotes, tags.
    path.components()
        .any(|c| matches!(c, Component::Normal(s) if s == "refs"))
}

/// The repository's gitdir when it lies *outside* `root_path` — i.e. this
/// workspace is a linked worktree. `None` for a main worktree (whose gitdir is
/// the `.git` directory already covered by the recursive watch) or a non-repo.
/// Resolved once, when the watch is established. Converting a workspace into a
/// worktree (or `git worktree add`-ing it) afterwards is not picked up until the
/// watcher is recreated — acceptable because workspaces are watched on open.
fn external_gitdir(root_path: &str) -> Option<std::path::PathBuf> {
    let repo = git2::Repository::discover(root_path).ok()?;
    let gitdir = repo.path().to_path_buf();
    let root = std::fs::canonicalize(root_path).ok()?;
    let canonical = std::fs::canonicalize(&gitdir).unwrap_or(gitdir);
    if canonical.starts_with(&root) {
        None
    } else {
        Some(canonical)
    }
}

struct WatcherEntry {
    _watcher: RecommendedWatcher,
    stop_tx: Sender<()>,
}

impl Drop for WatcherEntry {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
    }
}

pub struct FileWatcher {
    watchers: DashMap<String, WatcherEntry>,
    /// Window labels holding each watch, so a closed Window's watches stop.
    owners: OwnerMap,
    /// Told of every change too, for backend listeners (the git scheduler).
    hub: Arc<ChangeHub>,
}

impl FileWatcher {
    pub fn new(hub: Arc<ChangeHub>) -> Self {
        Self {
            watchers: DashMap::new(),
            owners: OwnerMap::new(),
            hub,
        }
    }

    /// Watch `root_path` on behalf of Window `owner`.
    pub fn start_watching(
        &self,
        events: Events,
        owner: &str,
        root_path: &str,
    ) -> Result<(), AbundioError> {
        self.owners.claim(root_path, owner);
        let result = self.start_watcher(events, root_path);
        if result.is_err() {
            self.owners.release(root_path, owner);
        }
        result
    }

    fn start_watcher(&self, events: Events, root_path: &str) -> Result<(), AbundioError> {
        // Atomic check-and-insert to avoid TOCTOU race condition
        use dashmap::mapref::entry::Entry;
        let entry = self.watchers.entry(root_path.to_string());
        if matches!(entry, Entry::Occupied(_)) {
            return Ok(());
        }
        let vacant = match entry {
            Entry::Vacant(v) => v,
            Entry::Occupied(_) => return Ok(()),
        };

        let (event_tx, event_rx) = unbounded::<Event>();
        let (stop_tx, stop_rx) = bounded::<()>(1);

        // Build the watcher, forwarding raw notify events into the channel
        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            if let Ok(event) = res {
                if !is_access_only(&event) {
                    let _ = event_tx.send(event);
                }
            }
        })
        .map_err(|e| AbundioError::Watcher(e.to_string()))?;

        watcher
            .watch(Path::new(root_path), RecursiveMode::Recursive)
            .map_err(|e| AbundioError::Watcher(e.to_string()))?;

        // A *linked* worktree's gitdir lives at `<repo>/.git/worktrees/<name>/`,
        // outside this workspace folder — so MERGE_HEAD/REBASE_HEAD changes there
        // would never reach the recursive watch above. Without this, finishing a
        // merge with `git merge --continue` (which touches no file in the
        // worktree) leaves the UI believing the merge is still running.
        if let Some(gitdir) = external_gitdir(root_path) {
            // Best-effort: a missing or unreadable gitdir just means no second
            // watch, which is the pre-existing behaviour.
            let _ = watcher.watch(&gitdir, RecursiveMode::Recursive);
        }

        // Spawn debounce thread
        let root = root_path.to_string();
        let hub = self.hub.clone();
        std::thread::spawn(move || {
            debounce_loop(&root, &events, Some(&hub), &event_rx, &stop_rx);
        });

        vacant.insert(WatcherEntry {
            _watcher: watcher,
            stop_tx,
        });

        Ok(())
    }

    /// Watch one file on behalf of Window `owner`: an **Outside file**
    /// (ADR-0067), which no Workspace's recursive watch covers. Its folder is
    /// watched without subfolders and only this file's events are kept, so an
    /// editor's save by rename still arrives. Events go out as `fs-change`
    /// with `root` set to the file's own path. Stopped with `stop_watching`.
    pub fn start_watching_file(
        &self,
        events: Events,
        owner: &str,
        file_path: &str,
    ) -> Result<(), AbundioError> {
        self.owners.claim(file_path, owner);
        let result = self.start_file_watcher(events, file_path);
        if result.is_err() {
            self.owners.release(file_path, owner);
        }
        result
    }

    fn start_file_watcher(&self, events: Events, file_path: &str) -> Result<(), AbundioError> {
        use dashmap::mapref::entry::Entry;
        let vacant = match self.watchers.entry(file_path.to_string()) {
            Entry::Occupied(_) => return Ok(()),
            Entry::Vacant(v) => v,
        };
        let target = PathBuf::from(file_path);
        let parent = match target.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => {
                return Err(AbundioError::Watcher(format!(
                    "Not a file path: {file_path}"
                )))
            }
        };
        // FSEvents reports real paths (`/private/var/…` for `/var/…`), so
        // match the file under its folder's real path too.
        let canonical = std::fs::canonicalize(&parent)
            .ok()
            .and_then(|dir| target.file_name().map(|name| dir.join(name)))
            .filter(|c| *c != target);

        let (event_tx, event_rx) = unbounded::<Event>();
        let (stop_tx, stop_rx) = bounded::<()>(1);
        let filter_target = target.clone();
        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            if let Ok(event) = res {
                if is_access_only(&event) {
                    return;
                }
                if let Some(event) = only_file(event, &filter_target, canonical.as_deref()) {
                    let _ = event_tx.send(event);
                }
            }
        })
        .map_err(|e| AbundioError::Watcher(e.to_string()))?;
        watcher
            .watch(&parent, RecursiveMode::NonRecursive)
            .map_err(|e| AbundioError::Watcher(e.to_string()))?;

        let root = file_path.to_string();
        std::thread::spawn(move || {
            // Not a Workspace root: the git scheduler has nothing to refresh.
            debounce_loop(&root, &events, None, &event_rx, &stop_rx);
        });
        vacant.insert(WatcherEntry {
            _watcher: watcher,
            stop_tx,
        });
        Ok(())
    }

    /// Drop Window `owner`'s hold on the watch, stopping it once no Window
    /// holds it.
    pub fn stop_watching(&self, owner: &str, root_path: &str) {
        if self.owners.release(root_path, owner) {
            // Removing drops the WatcherEntry, which sends the stop signal and drops the watcher
            self.watchers.remove(root_path);
        }
    }

    /// Stop every watch that only Window `owner` held. Called when the Window
    /// is destroyed, since its React cleanup never gets to call `stop_watching`.
    pub fn release_window(&self, owner: &str) {
        for root_path in self.owners.release_owner(owner) {
            self.watchers.remove(&root_path);
        }
    }
}

fn debounce_loop(
    root_path: &str,
    events: &Events,
    hub: Option<&ChangeHub>,
    event_rx: &crossbeam_channel::Receiver<Event>,
    stop_rx: &crossbeam_channel::Receiver<()>,
) {
    // No hub: a single file's watch, not a Workspace tree.
    let whole_tree = hub.is_some();
    let mut pending: HashSet<String> = HashSet::new();
    let mut changed_files: HashSet<String> = HashSet::new();
    let mut removed_files: HashSet<String> = HashSet::new();
    let mut git_changed = false;

    loop {
        // Wait for an event or stop signal
        crossbeam_channel::select! {
            recv(stop_rx) -> _ => break,
            recv(event_rx) -> msg => {
                // Sender gone (watcher dropped): exit instead of spinning on
                // the closed channel.
                let Ok(event) = msg else { return };
                if whole_tree && event.need_rescan() {
                    lost_events(root_path, &mut pending, &mut git_changed);
                }
                collect_parents(
                    &event,
                    &mut pending,
                    &mut changed_files,
                    &mut removed_files,
                    &mut git_changed,
                    whole_tree,
                );
            }
        }

        // Drain any additional events within the debounce window, but emit
        // at least every MAX_BATCH_MS under a constant stream.
        let batch_started = std::time::Instant::now();
        loop {
            let Some(timeout) = drain_wait(batch_started.elapsed()) else {
                break;
            };
            crossbeam_channel::select! {
                recv(stop_rx) -> _ => return,
                recv(event_rx) -> msg => {
                    let Ok(event) = msg else { return };
                    if whole_tree && event.need_rescan() {
                        lost_events(root_path, &mut pending, &mut git_changed);
                    }
                    collect_parents(
                        &event,
                        &mut pending,
                        &mut changed_files,
                        &mut removed_files,
                        &mut git_changed,
                        whole_tree,
                    );
                }
                default(timeout) => break,
            }
        }

        // Emit batched event with root in payload (avoids invalid chars in event name)
        if !pending.is_empty() || !changed_files.is_empty() || !removed_files.is_empty() {
            let paths: Vec<String> = pending.drain().collect();
            // A path removed in this window can also appear in changed (e.g. create+delete).
            // Prefer "removed" semantics: strip any removed path from the changed set.
            for p in &removed_files {
                changed_files.remove(p);
            }
            let changed: Vec<String> = changed_files.drain().collect();
            let removed: Vec<String> = removed_files.drain().collect();
            if let Some(hub) = hub {
                hub.notify(root_path);
            }
            events.broadcast(
                "fs-change",
                FsChange {
                    root: root_path.to_string(),
                    paths,
                    changed_files: changed,
                    removed_files: removed,
                },
            );
        }

        // Both events may fire in the same cycle (e.g. on git commit).
        // The frontend debounce coalesces them, so no double-fetch occurs.
        if git_changed {
            git_changed = false;
            if let Some(hub) = hub {
                hub.notify(root_path);
            }
            events.broadcast(
                "git-change",
                GitChange {
                    root: root_path.to_string(),
                },
            );
        }
    }
}

/// Classifies an `EventKind` into how it should affect the changed/removed
/// file sets. `None` means the event should not touch either set (e.g. a
/// metadata-only touch we don't want to treat as a content change).
fn classify_kind(kind: &EventKind) -> Option<FileChangeClass> {
    match kind {
        EventKind::Create(_) => Some(FileChangeClass::Changed),
        EventKind::Remove(_) => Some(FileChangeClass::Removed),
        EventKind::Modify(ModifyKind::Name(mode)) => match mode {
            RenameMode::From => Some(FileChangeClass::Removed),
            RenameMode::To => Some(FileChangeClass::Changed),
            // `Both` and `Any` carry both source and dest in event.paths;
            // treat as changed and let the consumer handle the pair.
            _ => Some(FileChangeClass::Changed),
        },
        EventKind::Modify(ModifyKind::Data(_)) | EventKind::Modify(ModifyKind::Any) => {
            Some(FileChangeClass::Changed)
        }
        // Metadata-only or other noisy kinds: only dir-listing refresh.
        _ => None,
    }
}

#[derive(Copy, Clone)]
enum FileChangeClass {
    Changed,
    Removed,
}

/// Keeps only `target`'s part of an event from its folder's watch, under the
/// path it was asked for (`canonical` is the same file under its folder's
/// real path). A rename *away* from the file reads as its removal, so the
/// pane says it is gone instead of re-reading a file that is not there.
fn only_file(event: Event, target: &Path, canonical: Option<&Path>) -> Option<Event> {
    let is_target = |p: &PathBuf| p == target || canonical.is_some_and(|c| p == c);
    if !event.paths.iter().any(is_target) {
        return None;
    }
    let renamed_away = match event.kind {
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            event.paths.first().is_some_and(is_target)
                && !event.paths.iter().skip(1).any(is_target)
        }
        // FSEvents reports each side of a rename alone, as `Any`: the file
        // was renamed away when it is no longer there.
        EventKind::Modify(ModifyKind::Name(RenameMode::Any | RenameMode::From)) => {
            !target.exists()
        }
        _ => false,
    };
    let kind = if renamed_away {
        EventKind::Remove(notify::event::RemoveKind::File)
    } else {
        event.kind
    };
    Some(Event {
        kind,
        paths: vec![target.to_path_buf()],
        attrs: event.attrs,
    })
}

/// The system dropped events (a burst overflowed its queue) and cannot say
/// which: list the root again and refresh the git state, or the last state
/// shown could be one from the middle of the burst. Only for a Workspace tree:
/// a single file's watch and the worktree watch see one or two folders without
/// their subfolders, far too little to fill the queue.
fn lost_events(root_path: &str, pending: &mut HashSet<String>, git_changed: &mut bool) {
    pending.insert(root_path.to_string());
    *git_changed = true;
}

fn collect_parents(
    event: &Event,
    pending: &mut HashSet<String>,
    changed_files: &mut HashSet<String>,
    removed_files: &mut HashSet<String>,
    git_changed: &mut bool,
    whole_tree: bool,
) {
    let class = classify_kind(&event.kind);
    let is_create = matches!(event.kind, EventKind::Create(_));
    for path in &event.paths {
        // A Workspace tree skips build output and git's own files; a file the
        // user chose (`start_watching_file`) is never skipped.
        if whole_tree && is_ignored(path) {
            continue;
        }
        if whole_tree && is_git_internal(path) {
            if is_meaningful_git_change(path) {
                *git_changed = true;
            } else if is_create && is_dot_git_dir(path) {
                // `git init` (or a fresh clone) just created the repo's `.git`
                // dir — the non-git → git transition. FSEvents may coalesce the
                // burst of inner-file creates into a single event on the dir
                // itself, which wouldn't match `is_meaningful_git_change`, so
                // recognize it here to trigger a git refresh.
                *git_changed = true;
            }
            continue;
        }
        // Add the parent directory (the directory whose listing changed)
        if let Some(parent) = path.parent() {
            pending.insert(parent.to_string_lossy().to_string());
        }
        // Route the file path itself
        if let Some(class) = class {
            let s = path.to_string_lossy().to_string();
            match class {
                FileChangeClass::Changed => {
                    changed_files.insert(s);
                }
                FileChangeClass::Removed => {
                    removed_files.insert(s);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::EventKind;
    use std::path::PathBuf;

    fn ev(kind: EventKind, paths: &[&str]) -> Event {
        let mut e = Event::new(kind);
        e.paths = paths.iter().map(PathBuf::from).collect();
        e
    }

    #[test]
    fn only_file_keeps_the_target_and_drops_its_neighbours() {
        let target = Path::new("/dl/notes.txt");
        let data = EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Any));
        assert!(only_file(ev(data, &["/dl/other.txt"]), target, None).is_none());
        let kept = only_file(ev(data, &["/dl/other.txt", "/dl/notes.txt"]), target, None).unwrap();
        assert_eq!(kept.paths, vec![PathBuf::from("/dl/notes.txt")]);
    }

    #[test]
    fn only_file_matches_the_real_path_and_reports_the_asked_one() {
        let target = Path::new("/var/dl/notes.txt");
        let real = Path::new("/private/var/dl/notes.txt");
        let created = EventKind::Create(notify::event::CreateKind::File);
        let kept = only_file(ev(created, &["/private/var/dl/notes.txt"]), target, Some(real)).unwrap();
        assert_eq!(kept.paths, vec![PathBuf::from("/var/dl/notes.txt")]);
    }

    #[test]
    fn only_file_reads_a_save_by_rename_as_a_change_and_a_move_away_as_removal() {
        let target = Path::new("/dl/notes.txt");
        let both = EventKind::Modify(ModifyKind::Name(RenameMode::Both));
        // An editor writes a temporary file, then renames it over the file.
        let saved = only_file(ev(both, &["/dl/.notes.txt.swp", "/dl/notes.txt"]), target, None).unwrap();
        assert!(matches!(classify_kind(&saved.kind), Some(FileChangeClass::Changed)));
        // The file itself moved somewhere else.
        let moved = only_file(ev(both, &["/dl/notes.txt", "/dl/old.txt"]), target, None).unwrap();
        assert!(matches!(classify_kind(&moved.kind), Some(FileChangeClass::Removed)));
    }

    #[test]
    fn a_chosen_file_is_kept_even_under_build_output() {
        let event = ev(
            EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Any)),
            &["/other/target/report.txt"],
        );
        let (mut pending, mut changed, mut removed, mut git) =
            (HashSet::new(), HashSet::new(), HashSet::new(), false);
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git, true);
        assert!(changed.is_empty());
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git, false);
        assert!(changed.contains("/other/target/report.txt"));
    }

    #[test]
    fn only_file_reads_a_lone_rename_of_a_gone_file_as_removal() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("gone.txt");
        let any = EventKind::Modify(ModifyKind::Name(RenameMode::Any));
        let e = only_file(ev(any, &[target.to_str().unwrap()]), &target, None).unwrap();
        assert!(matches!(classify_kind(&e.kind), Some(FileChangeClass::Removed)));
        std::fs::write(&target, "x").unwrap();
        let e = only_file(ev(any, &[target.to_str().unwrap()]), &target, None).unwrap();
        assert!(matches!(classify_kind(&e.kind), Some(FileChangeClass::Changed)));
    }

    #[test]
    fn a_file_watch_needs_a_folder() {
        let watcher = FileWatcher::new(Arc::new(ChangeHub::default()));
        let sink: Events = Arc::new(crate::event_sink::RecordingSink::default());
        assert!(watcher.start_watching_file(sink, "w", "notes.txt").is_err());
        assert!(watcher.watchers.is_empty());
    }

    #[test]
    fn drain_wait_debounces_then_caps_the_batch() {
        let ms = Duration::from_millis;
        // A fresh batch waits the normal debounce for the next event.
        assert_eq!(drain_wait(ms(0)), Some(ms(DEBOUNCE_MS)));
        // Near the cap it waits only for what is left.
        assert_eq!(drain_wait(ms(MAX_BATCH_MS - 50)), Some(ms(50)));
        // At or past the cap the batch is emitted, however busy the stream.
        assert_eq!(drain_wait(ms(MAX_BATCH_MS)), None);
        assert_eq!(drain_wait(ms(MAX_BATCH_MS * 5)), None);
    }

    #[test]
    fn git_internal_detected() {
        assert!(is_git_internal(Path::new("/projects/myapp/.git/HEAD")));
        assert!(is_git_internal(Path::new("/projects/myapp/.git/refs/heads/main")));
        assert!(!is_git_internal(Path::new("/projects/myapp/src/main.rs")));
    }

    #[test]
    fn dot_git_dir_detected() {
        assert!(is_dot_git_dir(Path::new("/projects/myapp/.git")));
        // Children of `.git` are not the dir itself.
        assert!(!is_dot_git_dir(Path::new("/projects/myapp/.git/HEAD")));
        assert!(!is_dot_git_dir(Path::new("/projects/myapp/src/main.rs")));
    }

    #[test]
    fn meaningful_git_change_matches_main_worktree_paths() {
        assert!(is_meaningful_git_change(Path::new("/p/app/.git/HEAD")));
        assert!(is_meaningful_git_change(Path::new("/p/app/.git/MERGE_HEAD")));
        assert!(is_meaningful_git_change(Path::new("/p/app/.git/REBASE_HEAD")));
        assert!(is_meaningful_git_change(Path::new("/p/app/.git/CHERRY_PICK_HEAD")));
        assert!(is_meaningful_git_change(Path::new("/p/app/.git/packed-refs")));
        assert!(is_meaningful_git_change(Path::new("/p/app/.git/refs/heads/main")));
        assert!(is_meaningful_git_change(Path::new(
            "/p/app/.git/refs/remotes/origin/main"
        )));
        assert!(is_meaningful_git_change(Path::new("/p/app/.git/refs/tags/v1")));
    }

    #[test]
    fn meaningful_git_change_matches_refs_by_component_not_substring() {
        // Built up componentwise so the assertion holds on Windows too, where a
        // rendered path uses backslashes and a "/refs/" substring never matches.
        let mut p = std::path::PathBuf::from("C:");
        for part in ["repo", ".git", "refs", "heads", "feature"] {
            p.push(part);
        }
        assert!(is_meaningful_git_change(&p));

        // A file merely *named* refs is not a ref directory.
        let mut not_refs = std::path::PathBuf::from("/p/app/.git");
        not_refs.push("refs.lock");
        assert!(!is_meaningful_git_change(&not_refs));
    }

    #[test]
    fn meaningful_git_change_matches_linked_worktree_paths() {
        // A linked worktree's gitdir is `<repo>/.git/worktrees/<name>/`, so the
        // old `.git/MERGE_HEAD` substring never matched and finishing a merge
        // there left the UI stale.
        assert!(is_meaningful_git_change(Path::new(
            "/p/app/.git/worktrees/feat-x/MERGE_HEAD"
        )));
        assert!(is_meaningful_git_change(Path::new(
            "/p/app/.git/worktrees/feat-x/REBASE_HEAD"
        )));
        assert!(is_meaningful_git_change(Path::new(
            "/p/app/.git/worktrees/feat-x/HEAD"
        )));
    }

    #[test]
    fn meaningful_git_change_still_ignores_the_index() {
        // Read-only git commands touch the index constantly; forwarding those
        // would reintroduce the churn the filter exists to suppress.
        assert!(!is_meaningful_git_change(Path::new("/p/app/.git/index")));
        assert!(!is_meaningful_git_change(Path::new("/p/app/.git/index.lock")));
        assert!(!is_meaningful_git_change(Path::new(
            "/p/app/.git/worktrees/feat-x/index"
        )));
        assert!(!is_meaningful_git_change(Path::new("/p/app/.git/config")));
    }

    #[test]
    fn external_gitdir_is_none_for_a_main_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        std::process::Command::new("git")
            .args(["init"])
            .current_dir(root)
            .output()
            .unwrap();
        // The gitdir is `<root>/.git`, already covered by the recursive watch.
        assert!(external_gitdir(root).is_none());
    }

    #[test]
    fn external_gitdir_is_some_for_a_linked_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let git = |args: &[&str], cwd: &str| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .output()
                .unwrap();
        };
        git(&["init"], root);
        git(&["config", "user.email", "t@example.com"], root);
        git(&["config", "user.name", "T"], root);
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        git(&["add", "."], root);
        git(&["commit", "-m", "init"], root);

        let linked = dir.path().join("wt");
        git(
            &["worktree", "add", linked.to_str().unwrap(), "-b", "feat"],
            root,
        );

        let found = external_gitdir(linked.to_str().unwrap());
        assert!(found.is_some(), "linked worktree gitdir should be external");
        let found = found.unwrap();
        assert!(
            found.to_string_lossy().contains("worktrees"),
            "expected a worktrees gitdir, got {found:?}"
        );
    }

    #[test]
    fn collect_parents_git_init_triggers_git_change() {
        // `git init` surfaced as the creation of the `.git` directory itself
        // (FSEvents coalescing the inner-file burst). This is the non-git → git
        // transition and must trigger a git refresh.
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Create(notify::event::CreateKind::Folder),
            paths: vec![PathBuf::from("/projects/myapp/.git")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(git_changed);
        // The `.git` dir itself is not surfaced as a normal file/dir change.
        assert!(pending.is_empty());
        assert!(changed.is_empty());
    }

    #[test]
    fn collect_parents_git_dir_removal_does_not_trigger_git_change() {
        // Only *creation* of `.git` is the init signal; a removal (or any other
        // event) on the dir must not be mistaken for it here.
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Remove(notify::event::RemoveKind::Folder),
            paths: vec![PathBuf::from("/projects/myapp/.git")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(!git_changed);
    }

    #[test]
    fn is_ignored_does_not_include_git() {
        // .git paths are handled separately via is_git_internal, not ignored
        assert!(!is_ignored(Path::new("/projects/myapp/.git/HEAD")));
    }

    #[test]
    fn is_ignored_node_modules() {
        assert!(is_ignored(Path::new("/projects/myapp/node_modules/lodash/index.js")));
    }

    #[test]
    fn is_ignored_target_directory() {
        assert!(is_ignored(Path::new("/projects/myapp/target/debug/build")));
    }

    #[test]
    fn is_ignored_ds_store() {
        assert!(is_ignored(Path::new("/projects/myapp/.DS_Store")));
    }

    #[test]
    fn is_ignored_normal_paths() {
        assert!(!is_ignored(Path::new("/projects/myapp/src/main.rs")));
        assert!(!is_ignored(Path::new("/projects/myapp/package.json")));
        assert!(!is_ignored(Path::new("/projects/myapp/src/components/App.tsx")));
    }

    fn empty_sets() -> (HashSet<String>, HashSet<String>, HashSet<String>, bool) {
        (HashSet::new(), HashSet::new(), HashSet::new(), false)
    }

    #[test]
    fn collect_parents_adds_parent_dirs() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Create(notify::event::CreateKind::File),
            paths: vec![PathBuf::from("/projects/myapp/src/main.rs")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(pending.contains("/projects/myapp/src"));
        assert_eq!(pending.len(), 1);
        assert!(changed.contains("/projects/myapp/src/main.rs"));
        assert!(removed.is_empty());
        assert!(!git_changed);
    }

    #[test]
    fn collect_parents_deduplicates() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Create(notify::event::CreateKind::File),
            paths: vec![
                PathBuf::from("/projects/myapp/src/a.rs"),
                PathBuf::from("/projects/myapp/src/b.rs"),
            ],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert_eq!(pending.len(), 1);
        assert!(pending.contains("/projects/myapp/src"));
        assert_eq!(changed.len(), 2);
    }

    #[test]
    fn collect_parents_routes_git_changes() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Modify(notify::event::ModifyKind::Data(
                notify::event::DataChange::Content,
            )),
            paths: vec![
                PathBuf::from("/projects/myapp/.git/HEAD"),
                PathBuf::from("/projects/myapp/src/main.rs"),
            ],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert_eq!(pending.len(), 1);
        assert!(pending.contains("/projects/myapp/src"));
        assert!(changed.contains("/projects/myapp/src/main.rs"));
        assert!(!changed.iter().any(|p| p.contains(".git")));
        assert!(git_changed);
    }

    #[test]
    fn collect_parents_handles_root_path() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Create(notify::event::CreateKind::File),
            paths: vec![PathBuf::from("/file.txt")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(pending.contains("/"));
        assert!(changed.contains("/file.txt"));
        assert!(!git_changed);
    }

    #[test]
    fn collect_parents_modify_data_is_changed() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Modify(notify::event::ModifyKind::Data(
                notify::event::DataChange::Content,
            )),
            paths: vec![PathBuf::from("/projects/myapp/src/main.rs")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(changed.contains("/projects/myapp/src/main.rs"));
        assert!(removed.is_empty());
    }

    #[test]
    fn collect_parents_remove_is_removed() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Remove(notify::event::RemoveKind::File),
            paths: vec![PathBuf::from("/projects/myapp/src/main.rs")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(removed.contains("/projects/myapp/src/main.rs"));
        assert!(changed.is_empty());
        // Parent dir refresh still happens.
        assert!(pending.contains("/projects/myapp/src"));
    }

    #[test]
    fn collect_parents_rename_from_is_removed() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Modify(ModifyKind::Name(RenameMode::From)),
            paths: vec![PathBuf::from("/projects/myapp/src/old.rs")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(removed.contains("/projects/myapp/src/old.rs"));
        assert!(changed.is_empty());
    }

    #[test]
    fn collect_parents_rename_to_is_changed() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            paths: vec![PathBuf::from("/projects/myapp/src/new.rs")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(changed.contains("/projects/myapp/src/new.rs"));
        assert!(removed.is_empty());
    }

    #[test]
    fn collect_parents_ignored_paths_skipped() {
        let (mut pending, mut changed, mut removed, mut git_changed) = empty_sets();
        let event = Event {
            kind: EventKind::Create(notify::event::CreateKind::File),
            paths: vec![PathBuf::from("/projects/myapp/node_modules/lodash/index.js")],
            attrs: Default::default(),
        };
        collect_parents(&event, &mut pending, &mut changed, &mut removed, &mut git_changed, true);
        assert!(pending.is_empty());
        assert!(changed.is_empty());
        assert!(removed.is_empty());
    }

    #[test]
    fn git_internal_matches_git_dir_itself() {
        // is_git_internal matches the `.git` directory itself, not just its children.
        // This is intentional — changes to `.git` are a valid git-change signal.
        assert!(is_git_internal(Path::new("/projects/myapp/.git")));
    }

    #[test]
    fn access_only_events_are_told_from_changes() {
        use notify::event::{CreateKind, DataChange, MetadataKind, RemoveKind};
        let only_access = |kind| is_access_only(&ev(kind, &["/p/a.txt"]));
        for kind in [
            AccessKind::Any,
            AccessKind::Read,
            AccessKind::Open(AccessMode::Any),
            AccessKind::Open(AccessMode::Write),
            AccessKind::Close(AccessMode::Read),
            AccessKind::Close(AccessMode::Any),
        ] {
            assert!(only_access(EventKind::Access(kind)), "{kind:?}");
        }
        for kind in [
            EventKind::Access(AccessKind::Close(AccessMode::Write)),
            EventKind::Create(CreateKind::File),
            EventKind::Modify(ModifyKind::Data(DataChange::Any)),
            EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
            EventKind::Remove(RemoveKind::File),
            EventKind::Any,
            EventKind::Other,
        ] {
            assert!(!only_access(kind), "{kind:?}");
        }
    }

    #[test]
    fn the_loop_ends_when_its_events_stop_coming() {
        let data = EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Any));
        // Closed while waiting for a first event, and while a batch is open.
        for queued in [None, Some(ev(data, &["/p/a.txt"]))] {
            let (event_tx, event_rx) = unbounded::<Event>();
            let (_stop_tx, stop_rx) = bounded::<()>(1);
            let (done_tx, done_rx) = bounded::<()>(1);
            if let Some(event) = queued {
                event_tx.send(event).unwrap();
            }
            drop(event_tx);
            std::thread::spawn(move || {
                let sink: Events = Arc::new(crate::event_sink::RecordingSink::default());
                debounce_loop("/p", &sink, None, &event_rx, &stop_rx);
                let _ = done_tx.send(());
            });
            assert!(done_rx.recv_timeout(Duration::from_secs(5)).is_ok());
        }
    }

    #[test]
    fn lost_events_refresh_the_root_and_the_git_state() {
        let (event_tx, event_rx) = unbounded::<Event>();
        let (stop_tx, stop_rx) = bounded::<()>(1);
        // As inotify reports a full queue: no path.
        let overflow = Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        assert!(!is_access_only(&overflow));
        event_tx.send(overflow).unwrap();
        let sink = Arc::new(Recorder::default());
        let events: Events = sink.clone();
        let worker = std::thread::spawn(move || {
            debounce_loop("/p", &events, Some(&ChangeHub::default()), &event_rx, &stop_rx);
        });
        assert!(heard(&sink, "git-change"));
        stop_tx.send(()).unwrap();
        worker.join().unwrap();
        let sent = sink.sent.lock().unwrap();
        assert_eq!(sent[0].1, "fs-change");
        assert_eq!(sent[0].2["paths"], serde_json::json!(["/p"]));
    }

    fn git(root: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "user.email=t@example.com", "-c", "user.name=T"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    /// A repository with one commit, and its real path.
    fn repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        git(&root, &["init"]);
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.txt"), "hello\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "init"]);
        (dir, root)
    }

    /// Longer than the longest batch, so whatever was going on is sent by then.
    const QUIET: Duration = Duration::from_millis(MAX_BATCH_MS + 1000);

    type Recorder = crate::event_sink::RecordingSink;

    /// Wait until no event comes for `QUIET`, then forget those sent so far.
    fn settle(sink: &Recorder) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let before = sink.events().len();
            std::thread::sleep(QUIET);
            if sink.events().len() == before {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "events never stopped");
        }
        sink.sent.lock().unwrap().clear();
    }

    /// Whether an event called `name` comes.
    fn heard(sink: &Recorder, name: &str) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if sink.events().iter().any(|e| e == name) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[cfg_attr(not(target_os = "linux"), ignore = "waits on real file events; the fault was inotify's")]
    #[test]
    fn reading_a_watched_repository_is_not_a_change() {
        let (_dir, root) = repo();
        let sink = Arc::new(Recorder::default());
        let watcher = FileWatcher::new(Arc::new(ChangeHub::default()));
        watcher.start_watching(sink.clone(), "w", root.to_str().unwrap()).unwrap();
        settle(&sink);

        std::fs::read(root.join("src/a.txt")).unwrap();
        std::fs::read(root.join(".git/HEAD")).unwrap();
        for dir in [".", "src", ".git", ".git/refs/heads"] {
            assert!(std::fs::read_dir(root.join(dir)).unwrap().count() > 0);
        }
        std::thread::sleep(QUIET);
        assert_eq!(sink.events(), Vec::<String>::new());

        std::fs::write(root.join("src/a.txt"), "changed\n").unwrap();
        assert!(heard(&sink, "fs-change"), "a file was written");
        settle(&sink);
        git(&root, &["commit", "-am", "second"]);
        assert!(heard(&sink, "git-change"), "a commit was made");
    }

    #[cfg_attr(not(target_os = "linux"), ignore = "waits on real file events; the fault was inotify's")]
    #[test]
    fn reading_a_watched_single_file_is_not_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::canonicalize(dir.path()).unwrap().join("notes.txt");
        std::fs::write(&file, "one").unwrap();
        let sink = Arc::new(Recorder::default());
        let watcher = FileWatcher::new(Arc::new(ChangeHub::default()));
        watcher.start_watching_file(sink.clone(), "w", file.to_str().unwrap()).unwrap();
        settle(&sink);

        std::fs::read(&file).unwrap();
        std::thread::sleep(QUIET);
        assert_eq!(sink.events(), Vec::<String>::new());

        std::fs::write(&file, "two").unwrap();
        assert!(heard(&sink, "fs-change"), "the file was written");
    }

    #[cfg_attr(not(target_os = "linux"), ignore = "waits on real file events; the fault was inotify's")]
    #[test]
    fn a_git_refresh_does_not_trigger_the_next_one() {
        let (_dir, root) = repo();
        let root_path = root.to_str().unwrap();
        let sink = Arc::new(Recorder::default());
        let hub = Arc::new(ChangeHub::default());
        let watcher = FileWatcher::new(hub.clone());
        let scheduler = crate::git_scheduler::GitScheduler::new(hub);
        watcher.start_watching(sink.clone(), "w", root_path).unwrap();
        scheduler.start(sink.clone(), "w", "ws".into(), root_path.into(), None);
        assert!(heard(&sink, "git-state-ws"), "the first refresh");
        settle(&sink);

        std::thread::sleep(QUIET);
        assert_eq!(sink.events(), Vec::<String>::new());

        // Still refreshes on a real change, and then goes quiet again.
        std::fs::write(root.join("src/a.txt"), "changed\n").unwrap();
        assert!(heard(&sink, "git-state-ws"), "a file was written");
        settle(&sink);
    }
}
