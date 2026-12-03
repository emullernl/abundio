//! Host path ↔ container path for a **Container workspace** (ADR-0071).
//!
//! On macOS and Linux the Workspace folder is mounted at the same absolute
//! path inside the container, so a path means the same thing on both sides.
//! On Windows it cannot be (a Linux container has no `C:`), so the folder is
//! mounted at `/workspace/<name>` and every path that crosses has to be
//! translated. A linked worktree also needs its main repository's `.git`
//! folder, mounted the same way (`git_dir_mount`).
//!
//! Pure: no file system access. Whether the Host is Windows is a parameter,
//! never `cfg!`, so both platforms are tested on every OS.
//!
//! See docs/plans/container-workspaces.md.

/// Where Windows Workspace folders are mounted in a container.
const WINDOWS_WORKSPACE_ROOT: &str = "/workspace";
/// Where a Windows linked worktree's main `.git` folder is mounted.
const WINDOWS_GIT_ROOT: &str = "/workspace-git";

/// Translates paths between a Host folder and where it is mounted in the
/// container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMap {
    /// The folder on the Host, as given (on Windows, turned into the
    /// `C:\x\y` form).
    pub host_root: String,
    /// Where that folder is mounted in the container.
    pub container_root: String,
    /// Whether the Host is Windows.
    pub windows: bool,
}

impl PathMap {
    /// The map for a Workspace folder: the same path on macOS and Linux,
    /// `/workspace/<sanitised name>` on Windows.
    pub fn for_host(host_root: &str, workspace_name: &str, windows: bool) -> Self {
        if windows {
            PathMap {
                host_root: windows_display(host_root),
                container_root: format!("{WINDOWS_WORKSPACE_ROOT}/{}", sanitise(workspace_name)),
                windows,
            }
        } else {
            let root = unix_trim(host_root);
            PathMap { host_root: root.clone(), container_root: root, windows }
        }
    }

    /// The map for a linked worktree's main repository `.git` folder: the
    /// same path on macOS and Linux, `git_dir_mount`'s path on Windows.
    pub fn for_git_dir(main_repo_git_dir: &str, windows: bool) -> Self {
        let container_root = git_dir_mount(main_repo_git_dir, windows);
        if windows {
            PathMap { host_root: windows_display(main_repo_git_dir), container_root, windows }
        } else {
            PathMap { host_root: unix_trim(main_repo_git_dir), container_root, windows }
        }
    }

    /// Where the Host folder is mounted in the container.
    pub fn container_root(&self) -> &str {
        &self.container_root
    }

    /// The container path for a Host path, or `None` when the path is not
    /// inside the Host root (or climbs out of it with `..`). On Windows it
    /// accepts `C:\x\y`, `C:/x/y` and Git Bash's `/c/x/y`, matching the
    /// drive and folder names without regard to case, as Windows does.
    pub fn to_container(&self, host_path: &str) -> Option<String> {
        let rest = if self.windows {
            let root = windows_parts(&self.host_root)?;
            let path = windows_parts(host_path)?;
            strip_prefix_parts(&root, &path, true)?
        } else {
            let root = unix_parts(&self.host_root)?;
            let path = unix_parts(host_path)?;
            strip_prefix_parts(&root, &path, false)?
        };
        Some(join_unix(&self.container_root, &rest))
    }

    /// The Host path for a container path, or `None` when the path is not
    /// inside the mount (or climbs out of it with `..`). On Windows the
    /// answer uses backslashes.
    pub fn to_host(&self, container_path: &str) -> Option<String> {
        let root = unix_parts(&self.container_root)?;
        let path = unix_parts(container_path)?;
        let rest = strip_prefix_parts(&root, &path, false)?;
        if self.windows {
            let mut out = self.host_root.trim_end_matches('\\').to_string();
            if out.len() == 2 && out.ends_with(':') && rest.is_empty() {
                out.push('\\');
            }
            for part in rest {
                out.push('\\');
                out.push_str(&part);
            }
            Some(out)
        } else {
            Some(join_unix(&self.host_root, &rest))
        }
    }
}

/// Where a linked worktree's main `.git` folder is mounted: the same path on
/// macOS and Linux; on Windows `/workspace-git/<the whole path, sanitised>`,
/// so two repositories never share a mount.
pub fn git_dir_mount(main_repo_git_dir: &str, windows: bool) -> String {
    if !windows {
        return unix_trim(main_repo_git_dir);
    }
    let name = match windows_parts(main_repo_git_dir) {
        Some(parts) => parts.join("_"),
        None => main_repo_git_dir.to_string(),
    };
    format!("{WINDOWS_GIT_ROOT}/{}", sanitise(&name))
}

/// A name made of `[A-Za-z0-9._-]` only, never empty, never `.` or `..`.
pub fn sanitise(name: &str) -> String {
    let out: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    if out.chars().all(|c| c == '.') {
        "workspace".to_string()
    } else {
        out
    }
}

/// A Unix path without its trailing slashes (`/` stays `/`).
fn unix_trim(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() && path.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The components of an absolute Unix path, with `.` and empty parts
/// dropped. `None` for a relative path or one with `..`.
fn unix_parts(path: &str) -> Option<Vec<String>> {
    if !path.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p.to_string()),
        }
    }
    Some(parts)
}

/// The components of an absolute Windows path, the first being the drive
/// letter in lower case (`c`). Accepts `C:\x`, `C:/x` and Git Bash `/c/x`.
/// `None` for anything else (relative, UNC) or a path with `..`.
fn windows_parts(path: &str) -> Option<Vec<String>> {
    let path = path.replace('\\', "/");
    let bytes = path.as_bytes();
    let (drive, rest) = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = &path[2..];
        if !(rest.is_empty() || rest.starts_with('/')) {
            return None; // `C:x` is relative to the drive's current folder.
        }
        (bytes[0].to_ascii_lowercase() as char, rest)
    } else if bytes.len() >= 2
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && (bytes.len() == 2 || bytes[2] == b'/')
    {
        (bytes[1].to_ascii_lowercase() as char, &path[2..])
    } else {
        return None;
    };
    let mut parts = vec![drive.to_string()];
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p.to_string()),
        }
    }
    Some(parts)
}

/// A Windows path in `C:\x\y` form (upper-case drive). Anything it cannot
/// read is kept as given, and then matches nothing.
fn windows_display(path: &str) -> String {
    match windows_parts(path) {
        Some(parts) => {
            let mut out = format!("{}:", parts[0].to_ascii_uppercase());
            if parts.len() == 1 {
                out.push('\\');
            }
            for part in &parts[1..] {
                out.push('\\');
                out.push_str(part);
            }
            out
        }
        None => path.to_string(),
    }
}

/// What follows `root` in `path`, or `None` when `path` is not inside it.
/// The rest keeps `path`'s own spelling.
fn strip_prefix_parts(root: &[String], path: &[String], ignore_case: bool) -> Option<Vec<String>> {
    if path.len() < root.len() {
        return None;
    }
    let same = root.iter().zip(path).all(|(a, b)| if ignore_case { a.eq_ignore_ascii_case(b) } else { a == b });
    same.then(|| path[root.len()..].to_vec())
}

fn join_unix(root: &str, rest: &[String]) -> String {
    if rest.is_empty() {
        return root.to_string();
    }
    let mut out = root.trim_end_matches('/').to_string();
    for part in rest {
        out.push('/');
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_maps_to_the_same_path() {
        let map = PathMap::for_host("/Users/me/proj/", "proj", false);
        assert_eq!(map.container_root, "/Users/me/proj");
        assert_eq!(map.to_container("/Users/me/proj").as_deref(), Some("/Users/me/proj"));
        assert_eq!(map.to_container("/Users/me/proj/src/a.rs").as_deref(), Some("/Users/me/proj/src/a.rs"));
        assert_eq!(map.to_host("/Users/me/proj/src/a.rs").as_deref(), Some("/Users/me/proj/src/a.rs"));
    }

    #[test]
    fn unix_refuses_paths_outside_the_root() {
        let map = PathMap::for_host("/Users/me/proj", "proj", false);
        assert_eq!(map.to_container("/Users/me/project2/a"), None);
        assert_eq!(map.to_container("/Users/me"), None);
        assert_eq!(map.to_container("/Users/me/proj/../other"), None);
        assert_eq!(map.to_container("relative/path"), None);
        assert_eq!(map.to_host("/etc/passwd"), None);
        assert_eq!(map.to_host("/Users/me/proj/../../etc"), None);
    }

    #[test]
    fn unix_is_case_sensitive() {
        let map = PathMap::for_host("/home/me/Proj", "Proj", false);
        assert_eq!(map.to_container("/home/me/proj/a"), None);
    }

    #[test]
    fn unix_tidies_doubled_slashes_and_dots() {
        let map = PathMap::for_host("/srv/app", "app", false);
        assert_eq!(map.to_container("/srv//app/./x/").as_deref(), Some("/srv/app/x"));
    }

    #[test]
    fn windows_mounts_under_workspace() {
        let map = PathMap::for_host(r"C:\Users\Me\My Project", "My Project", true);
        assert_eq!(map.container_root, "/workspace/My_Project");
        assert_eq!(map.host_root, r"C:\Users\Me\My Project");
    }

    #[test]
    fn windows_accepts_every_spelling_of_a_path() {
        let map = PathMap::for_host(r"C:\Users\Me\proj", "proj", true);
        for p in [r"C:\Users\Me\proj\src\a.rs", "C:/Users/Me/proj/src/a.rs", "/c/Users/Me/proj/src/a.rs", r"c:\users\me\PROJ\src\a.rs"] {
            assert_eq!(map.to_container(p).as_deref(), Some("/workspace/proj/src/a.rs"), "{p}");
        }
        assert_eq!(map.to_container(r"C:\Users\Me\proj").as_deref(), Some("/workspace/proj"));
    }

    #[test]
    fn windows_root_in_git_bash_form_is_accepted_too() {
        let map = PathMap::for_host("/d/code/proj", "proj", true);
        assert_eq!(map.host_root, r"D:\code\proj");
        assert_eq!(map.to_container(r"D:\code\proj\x").as_deref(), Some("/workspace/proj/x"));
    }

    #[test]
    fn windows_refuses_paths_outside_the_root() {
        let map = PathMap::for_host(r"C:\Users\Me\proj", "proj", true);
        assert_eq!(map.to_container(r"D:\Users\Me\proj\a"), None);
        assert_eq!(map.to_container(r"C:\Users\Me\proj2"), None);
        assert_eq!(map.to_container(r"C:\Users\Me\proj\..\x"), None);
        assert_eq!(map.to_container(r"proj\a"), None);
        assert_eq!(map.to_container(r"C:proj"), None);
        assert_eq!(map.to_container(r"\\server\share\proj"), None);
        assert_eq!(map.to_host("/workspace/other/a"), None);
        assert_eq!(map.to_host("/workspace/proj/../other"), None);
    }

    #[test]
    fn windows_to_host_uses_backslashes() {
        let map = PathMap::for_host("C:/Users/Me/proj", "proj", true);
        assert_eq!(map.to_host("/workspace/proj/src/a.rs").as_deref(), Some(r"C:\Users\Me\proj\src\a.rs"));
        assert_eq!(map.to_host("/workspace/proj").as_deref(), Some(r"C:\Users\Me\proj"));
    }

    #[test]
    fn windows_round_trips() {
        let map = PathMap::for_host(r"E:\w\proj", "proj", true);
        let c = map.to_container(r"E:\w\proj\a\b.txt").unwrap();
        assert_eq!(map.to_host(&c).as_deref(), Some(r"E:\w\proj\a\b.txt"));
    }

    #[test]
    fn windows_drive_root_works() {
        let map = PathMap::for_host(r"D:\", "d", true);
        assert_eq!(map.to_container(r"D:\x").as_deref(), Some("/workspace/d/x"));
        assert_eq!(map.to_host("/workspace/d").as_deref(), Some(r"D:\"));
        assert_eq!(map.to_host("/workspace/d/x").as_deref(), Some(r"D:\x"));
    }

    #[test]
    fn sanitise_keeps_safe_chars_and_is_never_empty() {
        assert_eq!(sanitise("my-app_1.2"), "my-app_1.2");
        assert_eq!(sanitise("a b/c\\d:é"), "a_b_c_d__");
        assert_eq!(sanitise(""), "workspace");
        assert_eq!(sanitise("."), "workspace");
        assert_eq!(sanitise(".."), "workspace");
        assert_eq!(sanitise("$(rm -rf)"), "__rm_-rf_");
    }

    #[test]
    fn git_dir_mount_per_platform() {
        assert_eq!(git_dir_mount("/Users/me/repo/.git/", false), "/Users/me/repo/.git");
        assert_eq!(git_dir_mount(r"C:\src\repo\.git", true), "/workspace-git/c_src_repo_.git");
        assert_eq!(git_dir_mount("/c/src/repo/.git", true), "/workspace-git/c_src_repo_.git");
    }

    #[test]
    fn git_dir_map_translates_both_ways() {
        let unix = PathMap::for_git_dir("/Users/me/repo/.git", false);
        assert_eq!(unix.to_container("/Users/me/repo/.git/worktrees/wt").as_deref(), Some("/Users/me/repo/.git/worktrees/wt"));

        let win = PathMap::for_git_dir(r"C:\src\repo\.git", true);
        assert_eq!(win.to_container("C:/src/repo/.git/worktrees/wt").as_deref(), Some("/workspace-git/c_src_repo_.git/worktrees/wt"));
        assert_eq!(win.to_host("/workspace-git/c_src_repo_.git/HEAD").as_deref(), Some(r"C:\src\repo\.git\HEAD"));
        assert_eq!(win.to_container(r"C:\src\other\.git"), None);
    }
}
