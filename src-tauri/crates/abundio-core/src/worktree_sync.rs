//! Dropping Workspaces whose worktree was removed outside Abundio (ADR-0017,
//! update of 2026-12-19).
//!
//! The Host remembers, per **Linked worktree** Workspace, the repository it
//! belongs to ([`remember`]), because nothing on disk says so once the
//! folder is gone. [`drop_removed`] then deletes a Workspace only when its
//! folder is gone, the repository's worktree list was read completely, and
//! git does not list the worktree. Any doubt keeps it.
//!
//! Git's own files are read here rather than through libgit2, which skips
//! the records it cannot read: here an unreadable record means "keep".

use std::io;
use std::path::{Path, PathBuf};

use crate::error::AbundioError;
use crate::host_api::Host;
use crate::workspace_folders::folder_key;
use crate::worktree_removals::{Removal, RemovalEnd};

/// What ties a folder to its repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeOrigin {
    /// The shared git folder, symlinks resolved.
    pub common_dir: String,
    /// The worktree's path exactly as git recorded it.
    pub git_path: String,
}

/// One of a repository's worktree records (`<common>/worktrees/<name>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub name: String,
    /// Its path exactly as git recorded it.
    pub git_path: String,
    /// The same, absolute.
    pub path: PathBuf,
}

impl WorktreeRecord {
    /// Whether this is the worktree recorded as `git_path`, or the one at
    /// `folder`. The recorded text comes first: a missing folder's symlinks
    /// no longer resolve.
    fn is(&self, git_path: &str, folder: &Path) -> bool {
        if self.git_path == git_path {
            return true;
        }
        let key = folder_key(&self.path);
        key == folder_key(folder)
            || (Path::new(git_path).is_absolute() && key == folder_key(Path::new(git_path)))
    }
}

/// Whether `path` certainly does not exist. Not being able to tell (no
/// permission, a dead mount) is not "gone".
pub fn is_gone(path: &Path) -> bool {
    matches!(path.try_exists(), Ok(false))
}

/// The worktree path a record's `gitdir` file names (it names the worktree's
/// `.git` file), as written.
fn recorded_path(admin: &Path) -> io::Result<String> {
    let text = std::fs::read_to_string(admin.join("gitdir"))?;
    let text = text.trim_end_matches(['\n', '\r']);
    let path = text
        .strip_suffix("/.git")
        .or_else(|| text.strip_suffix("\\.git"))
        .unwrap_or(text);
    if path.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty gitdir record"));
    }
    Ok(path.to_string())
}

/// The repository record of the worktree whose top folder is `folder`, or
/// `None` when `folder` is not (or not readably) one.
pub fn origin_of(folder: &Path) -> Option<WorktreeOrigin> {
    let (admin, common) = admin_of(folder)?;
    let git_path = recorded_path(&admin).ok()?;
    // A copied worktree folder points at the original's record.
    if folder_key(&admin.join(&git_path)) != folder_key(folder) {
        return None;
    }
    Some(WorktreeOrigin {
        common_dir: crate::git_libgit2::canonicalize_lossy(&common),
        git_path,
    })
}

/// A linked worktree's own git folder and its repository's shared one.
fn admin_of(folder: &Path) -> Option<(PathBuf, PathBuf)> {
    let text = std::fs::read_to_string(folder.join(".git")).ok()?;
    let admin = folder.join(text.trim().strip_prefix("gitdir:")?.trim());
    // A submodule's git folder has no `commondir`.
    let common = std::fs::read_to_string(admin.join("commondir")).ok()?;
    let common = admin.join(common.trim());
    Some((admin, common))
}

/// Every worktree record of the repository with the shared git folder
/// `common`. An error when anything about it could not be read.
pub fn list_strict(common: &Path) -> Result<Vec<WorktreeRecord>, AbundioError> {
    // A folder that is no repository (an empty mount point) lists nothing,
    // which must not read as "all removed".
    git2::Repository::open(common).map_err(|e| AbundioError::Git(format!("open repo: {e}")))?;
    let dir = match std::fs::read_dir(common.join("worktrees")) {
        Ok(d) => d,
        // Git deletes the folder with the last linked worktree.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for entry in dir {
        let entry = entry?;
        // A stray file (`.DS_Store`) is no record.
        if entry.file_type()?.is_file() {
            continue;
        }
        let admin = entry.path();
        let git_path = recorded_path(&admin)?;
        out.push(WorktreeRecord {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: admin.join(&git_path),
            git_path,
        });
    }
    Ok(out)
}

/// Git's record of the worktree `origin` at `folder`, if it still has one.
pub fn find_record(origin: &WorktreeOrigin, folder: &Path) -> Result<Option<WorktreeRecord>, AbundioError> {
    let records = list_strict(Path::new(&origin.common_dir))?;
    Ok(records.into_iter().find(|r| r.is(&origin.git_path, folder)))
}

/// [`find_record`] among the records that can be read, skipping the rest.
pub fn find_readable_record(origin: &WorktreeOrigin, folder: &Path) -> Option<WorktreeRecord> {
    std::fs::read_dir(Path::new(&origin.common_dir).join("worktrees"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let git_path = recorded_path(&entry.path()).ok()?;
            Some(WorktreeRecord {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path().join(&git_path),
                git_path,
            })
        })
        .find(|r| r.is(&origin.git_path, folder))
}

/// Remember (or forget) which repository this Workspace's folder belongs to.
/// Nothing is forgotten because the folder is missing, nor while git is
/// partway through deleting it (its `.git` file gone, its record still there).
pub fn remember(host: &Host, workspace_id: &str) -> Result<(), AbundioError> {
    let Some(folder) = host.workspaces.root_folder(workspace_id)? else { return Ok(()) };
    let path = Path::new(&folder);
    if !matches!(path.try_exists(), Ok(true)) {
        return Ok(());
    }
    let known = host.workspaces.worktree_origin(workspace_id)?;
    let now = origin_of(path);
    if now == known {
        return Ok(());
    }
    if let (None, Some(known)) = (&now, &known) {
        let other_repo = matches!(path.join(".git").try_exists(), Ok(true)) && admin_of(path).is_none();
        if !other_repo && !matches!(find_record(known, path), Ok(None)) {
            return Ok(());
        }
    }
    // For this folder only: the user may have changed it meanwhile.
    host.workspaces.set_worktree_origin(workspace_id, &folder, now.as_ref())
}

/// Whether the worktree was removed: its folder is gone, its repository was
/// read completely, and git does not list it.
pub fn was_removed(folder: &Path, origin: &WorktreeOrigin) -> bool {
    if !is_gone(folder) {
        return false;
    }
    let recorded = Path::new(&origin.git_path);
    if recorded.is_absolute() && !is_gone(recorded) {
        return false;
    }
    match find_record(origin, folder) {
        Ok(found) => found.is_none(),
        Err(e) => {
            // Asked on every focus, so said once per reason.
            static SAID: std::sync::Mutex<std::collections::BTreeSet<String>> =
                std::sync::Mutex::new(std::collections::BTreeSet::new());
            let line = format!(
                "keeping {}: the worktrees of {} cannot all be read ({e}); `git worktree prune` there may fix it",
                folder.display(),
                origin.common_dir
            );
            if SAID.lock().unwrap().insert(line.clone()) {
                log::warn!("[worktree] {line}");
            }
            false
        }
    }
}

/// Delete the Workspaces of `profile_id` whose worktree was removed outside
/// Abundio, and tell every Window. Returns their ids. Safe to run twice at
/// once: each is claimed as a Removing worktree first (ADR-0068), so a
/// removal in flight is left alone and one already dropped is skipped.
pub fn drop_removed(host: &Host, profile_id: &str) -> Result<Vec<String>, AbundioError> {
    let mut dropped = Vec::new();
    for (id, folder, origin) in host.workspaces.worktree_origins(profile_id)? {
        if !was_removed(Path::new(&folder), &origin) {
            continue;
        }
        let claim = Removal {
            workspace_id: id.clone(),
            profile_id: profile_id.to_string(),
            primary_cwd: origin.common_dir.clone(),
            worktree_path: folder.clone(),
        };
        if host.removals.begin(claim).is_err() {
            continue;
        }
        // Look again now that nobody else can act on it.
        let result = match host.workspaces.root_folder(&id) {
            Ok(Some(now)) if now == folder && was_removed(Path::new(&folder), &origin) => {
                crate::worktree_removals::finish(host, &id, profile_id).map(|()| true)
            }
            Ok(_) => Ok(false),
            Err(e) => Err(e),
        };
        let error = result.as_ref().err().map(|e| e.to_string());
        host.removals.end(&RemovalEnd { workspace_id: id.clone(), error });
        match result {
            Ok(true) => {
                log::info!("[worktree] {folder} was removed outside Abundio; dropped its Workspace");
                dropped.push(id);
            }
            Ok(false) => {}
            Err(e) => log::warn!("[worktree] dropping the Workspace of {folder} failed: {e}"),
        }
    }
    Ok(dropped)
}

// ── `abundio worktree remove` ──

/// The branch checked out in the worktree recorded as `name`, if that
/// branch exists: what stays after the removal.
pub fn kept_branch(common: &Path, name: &str) -> Option<String> {
    let head = std::fs::read_to_string(common.join("worktrees").join(name).join("HEAD")).ok()?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?;
    let repo = git2::Repository::open(common).ok()?;
    repo.find_branch(branch, git2::BranchType::Local).ok()?;
    Some(branch.to_string())
}

/// Whether git's record `name` is locked (`git worktree lock`).
pub fn is_locked(common: &Path, name: &str) -> bool {
    !is_gone(&common.join("worktrees").join(name).join("locked"))
}

/// Other worktrees of the same repository inside `folder`, usually in a
/// folder git ignores, so that the worktree's own status says nothing of them.
pub fn nested_worktrees(common: &Path, name: &str, folder: &Path) -> Result<Vec<String>, AbundioError> {
    Ok(list_strict(common)?
        .into_iter()
        .filter(|r| {
            r.name != name && !is_gone(&r.path) && crate::workspace_folders::is_within(&r.path, folder)
        })
        .map(|r| r.git_path)
        .collect())
}

/// Whether the worktree `name` has submodules checked out. Their git folders
/// live in its record and go with it, with any commit made in them.
pub fn has_submodules(common: &Path, name: &str) -> bool {
    match std::fs::read_dir(common.join("worktrees").join(name).join("modules")) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// What would be lost with the worktree at `folder`, as a refusal's code and
/// message; `None` when nothing would.
pub fn loss_refusal(folder: &Path) -> Option<(&'static str, String)> {
    let unknown = |e: git2::Error| {
        Some(("state_unknown", format!("cannot read that worktree's git state ({})", e.message())))
    };
    let repo = match git2::Repository::open(folder) {
        Ok(r) => r,
        Err(e) => return unknown(e),
    };
    if repo.state() != git2::RepositoryState::Clean {
        return Some((
            "state_unknown",
            "that worktree is in the middle of a git operation (a rebase, a merge or similar)".into(),
        ));
    }
    match crate::git_libgit2::worktree_dirty_strict(&repo) {
        Ok(false) => {}
        Ok(true) => return Some(("uncommitted", "that worktree has uncommitted changes".into())),
        Err(e) => return unknown(e),
    }
    match unreachable_head(&repo) {
        Ok(false) => None,
        Ok(true) => Some((
            "commits_lost",
            "that worktree is on no branch, and it has commits no branch or tag holds".into(),
        )),
        Err(e) => unknown(e),
    }
}

/// Whether HEAD is detached on a commit that no branch, remote branch or tag
/// reaches.
fn unreachable_head(repo: &git2::Repository) -> Result<bool, git2::Error> {
    if !repo.head_detached()? {
        return Ok(false);
    }
    let Some(head) = repo.head()?.target() else { return Ok(false) };
    let mut walk = repo.revwalk()?;
    walk.push(head)?;
    for refs in ["refs/heads/*", "refs/remotes/*", "refs/tags/*"] {
        walk.hide_glob(refs)?;
    }
    walk.next().transpose().map(|left| left.is_some())
}
