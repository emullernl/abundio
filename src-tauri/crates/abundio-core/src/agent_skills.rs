//! **Skill provisioning** (ADR-0054): put the Abundio skill where Watched
//! Agents look for skills, the way `agent_hooks` puts in their status hooks.
//!
//! Every built-in Agent reads skills in the shared `SKILL.md` format. Most
//! read the shared folder `~/.agents/skills/`, so the one real copy lives at
//! `~/.agents/skills/abundio/`. Claude Code and Lumo Code read only the
//! `skills/` folder in their own (`$CLAUDE_CONFIG_DIR`, else `~/.claude`;
//! `$LUMO_HOME`, else `~/.lumo`), which gets a link to that copy, or a copy
//! of its own where a link cannot be made or there is no shared copy. See
//! `docs/plans/agent-control.md` step 1.
//!
//! A folder is Abundio's only when it carries the marker file (or, for the
//! entry of an Agent's own folder, is a link to the shared copy). One that
//! does not is the user's, and is left alone and reported as a conflict.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use crate::error::AbundioError;

pub const SKILL_NAME: &str = "abundio";
const SKILL_MD: &str = include_str!("../../../skill/SKILL.md");
pub const MARKER: &str = ".abundio-managed";
const MARKER_TEXT: &str = "This skill folder is written by Abundio and rewritten on every start.\n\
Turn it off in Settings > Agents instead of editing it.\n";

/// Agents that read the shared `~/.agents/skills/` folder.
const SHARED_READERS: &[&str] = &[
    "codex", "copilot", "gemini", "opencode", "qwen", "kimi", "grok", "vibe", "agy",
];

/// Once per process, like hook provisioning's startup guard.
#[derive(Default)]
pub struct SkillStartupGuard(AtomicBool);

impl SkillStartupGuard {
    pub fn claim(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }
}

/// Where the skill goes for one user.
#[derive(Clone, Debug)]
pub struct SkillPaths {
    /// `~/.agents/skills/abundio`
    pub shared: PathBuf,
    /// Claude Code's config folder (`$CLAUDE_CONFIG_DIR` or `~/.claude`).
    pub claude_home: PathBuf,
    /// Lumo Code's folder (`$LUMO_HOME` or `~/.lumo`).
    pub lumo_home: PathBuf,
}

/// An Agent that reads skills only in its own folder; its id is also its
/// `SkillEntryStatus::location`.
const OWN_FOLDER_AGENTS: [&str; 2] = ["claude", "lumo"];

impl SkillPaths {
    pub fn for_user() -> Result<Self, AbundioError> {
        let home = dirs::home_dir()
            .ok_or_else(|| AbundioError::Io(io::Error::other("no home directory")))?;
        let claude_home = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude"));
        Ok(Self {
            shared: home.join(".agents").join("skills").join(SKILL_NAME),
            claude_home,
            lumo_home: home.join(crate::agent_hooks::lumo_home_rel()),
        })
    }

    /// The own folder of one of the `OWN_FOLDER_AGENTS`.
    fn own_home(&self, agent: &str) -> &Path {
        match agent {
            "lumo" => &self.lumo_home,
            _ => &self.claude_home,
        }
    }

    /// Where that Agent's entry goes.
    fn own(&self, agent: &str) -> PathBuf {
        self.own_home(agent).join("skills").join(SKILL_NAME)
    }
}

/// What is at one skill location.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryState {
    /// Nothing there.
    Absent,
    /// Abundio's copy, current.
    Installed,
    /// Abundio's copy, but older than this build's skill text.
    Outdated,
    /// A link to the shared copy (an Agent's own folder only).
    Linked,
    /// Something Abundio did not write: left alone.
    Conflict,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillEntryStatus {
    /// `shared`, or the Agent whose own folder it is: `claude`, `lumo`.
    pub location: &'static str,
    pub path: String,
    pub state: EntryState,
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn exists_at_all(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn links_to(path: &Path, target: &Path) -> bool {
    is_link(path)
        && fs::read_link(path)
            .map(|t| t == target)
            .unwrap_or(false)
}

fn owned_copy(dir: &Path) -> bool {
    !is_link(dir) && dir.join(MARKER).is_file()
}

fn copy_state(dir: &Path) -> EntryState {
    if !exists_at_all(dir) {
        return EntryState::Absent;
    }
    if !owned_copy(dir) {
        return EntryState::Conflict;
    }
    match fs::read_to_string(dir.join("SKILL.md")) {
        Ok(text) if text == SKILL_MD => EntryState::Installed,
        _ => EntryState::Outdated,
    }
}

fn entry_state(paths: &SkillPaths, location: &str) -> EntryState {
    if location == "shared" {
        return copy_state(&paths.shared);
    }
    let own = paths.own(location);
    if links_to(&own, &paths.shared) {
        return EntryState::Linked;
    }
    if is_link(&own) {
        return EntryState::Conflict;
    }
    copy_state(&own)
}

/// Write Abundio's copy into `dir`, only touching files whose text differs.
/// Write the Abundio skill as a plain copy (with its marker) into `dir`: a
/// **Container workspace**'s staging home, copied into the container, where
/// a link to a Host path would point nowhere.
pub fn write_skill_copy(dir: &Path) -> io::Result<()> {
    write_copy(dir)
}

fn write_copy(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for (name, text) in [("SKILL.md", SKILL_MD), (MARKER, MARKER_TEXT)] {
        let path = dir.join(name);
        if fs::read_to_string(&path).ok().as_deref() != Some(text) {
            let tmp = dir.join(format!(".{name}.tmp"));
            fs::write(&tmp, text)?;
            fs::rename(&tmp, &path)?;
        }
    }
    Ok(())
}

/// Remove an entry Abundio owns: a link, or a marked copy.
fn remove_owned(path: &Path) -> io::Result<()> {
    if is_link(path) {
        // A directory symlink on Windows is removed as a directory.
        return fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    }
    fs::remove_dir_all(path)
}

#[cfg(unix)]
fn make_dir_link(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_dir_link(target: &Path, link: &Path) -> io::Result<()> {
    // Needs Developer Mode or elevation; the caller falls back to a copy.
    std::os::windows::fs::symlink_dir(target, link)
}

/// Bring every location in line with the settings. `enabled` is the skill
/// setting; `watched` are the Agents switched on. Per-location failures are
/// collected, not fatal, so a read-only Claude folder cannot stop the others.
pub fn provision_at(
    paths: &SkillPaths,
    enabled: bool,
    watched: &[String],
) -> Result<(), AbundioError> {
    let is_watched = |id: &str| watched.iter().any(|w| w == id);
    let want_shared = enabled && SHARED_READERS.iter().any(|a| is_watched(a));
    let mut errors: Vec<String> = Vec::new();

    // The shared copy first: the links point at it.
    match copy_state(&paths.shared) {
        EntryState::Conflict => {
            if want_shared {
                errors.push(format!(
                    "{} exists and was not written by Abundio; left alone",
                    paths.shared.display()
                ));
            }
        }
        _ if want_shared => {
            if let Err(e) = write_copy(&paths.shared) {
                errors.push(format!("{}: {e}", paths.shared.display()));
            }
        }
        EntryState::Absent => {}
        _ => {
            if let Err(e) = remove_owned(&paths.shared) {
                errors.push(format!("{}: {e}", paths.shared.display()));
            }
        }
    }
    let shared_ours = copy_state(&paths.shared) == EntryState::Installed;

    // No litter: an Agent's own folder is used only if it exists already.
    let mut own = OWN_FOLDER_AGENTS
        .map(|agent| (agent, enabled && is_watched(agent) && paths.own_home(agent).is_dir()));
    // The unwanted first: two of these folders can be one (a link between
    // them), and clearing it must not take what the other just got.
    own.sort_by_key(|(_, want)| *want);
    for (agent, want) in own {
        if let Err(e) = provision_own(paths, agent, want, shared_ours) {
            errors.push(e);
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(AbundioError::Io(io::Error::other(errors.join("; "))))
    }
}

/// Whether two paths name one existing folder, through any links.
fn same_folder(a: Option<&Path>, b: Option<&Path>) -> bool {
    let real = |p: Option<&Path>| p.and_then(|p| fs::canonicalize(p).ok());
    real(a).is_some_and(|a| Some(a) == real(b))
}

/// The entry in one Agent's own folder: a link to the shared copy, else a
/// copy, or nothing (`want` false).
fn provision_own(paths: &SkillPaths, agent: &str, want: bool, shared_ours: bool) -> Result<(), String> {
    let own = paths.own(agent);
    // The user linked this Agent's skills folder to the shared one: the
    // shared copy is already its entry, and clearing it would delete that.
    if shared_ours && same_folder(own.parent(), paths.shared.parent()) {
        return Ok(());
    }
    let failed = |e: io::Error| format!("{}: {e}", own.display());
    let state = entry_state(paths, agent);
    if state == EntryState::Conflict {
        return if want {
            Err(format!("{} exists and was not written by Abundio; left alone", own.display()))
        } else {
            Ok(())
        };
    }
    if !want {
        return if state == EntryState::Absent { Ok(()) } else { remove_owned(&own).map_err(failed) };
    }
    if shared_ours {
        if state == EntryState::Linked {
            return Ok(());
        }
        if state != EntryState::Absent {
            remove_owned(&own).map_err(failed)?;
        }
        fs::create_dir_all(own.parent().expect("has a parent")).map_err(failed)?;
        if make_dir_link(&paths.shared, &own).is_ok() {
            return Ok(());
        }
    } else if state == EntryState::Linked {
        // Its target is gone: become a copy of its own.
        remove_owned(&own).map_err(failed)?;
    }
    write_copy(&own).map_err(failed)
}

pub fn status_at(paths: &SkillPaths) -> Vec<SkillEntryStatus> {
    std::iter::once("shared")
        .chain(OWN_FOLDER_AGENTS)
        .map(|location| SkillEntryStatus {
            location,
            path: if location == "shared" {
                paths.shared.display().to_string()
            } else {
                paths.own(location).display().to_string()
            },
            state: entry_state(paths, location),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, SkillPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = SkillPaths {
            shared: dir.path().join(".agents/skills/abundio"),
            claude_home: dir.path().join(".claude"),
            lumo_home: dir.path().join(".lumo"),
        };
        (dir, paths)
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn writes_the_shared_copy_with_its_marker() {
        let (_d, p) = setup();
        provision_at(&p, true, &ids(&["codex"])).unwrap();
        assert_eq!(fs::read_to_string(p.shared.join("SKILL.md")).unwrap(), SKILL_MD);
        assert!(p.shared.join(MARKER).is_file());
        assert_eq!(status_at(&p)[0].state, EntryState::Installed);
    }

    #[test]
    fn skill_text_has_its_frontmatter_and_token_check() {
        assert!(SKILL_MD.starts_with("---\nname: abundio\n"));
        assert!(SKILL_MD.contains("ABUNDIO_AGENT_TOKEN"));
    }

    /// Agents choose a skill by its description alone, and several cut it
    /// off past 1024 characters without warning. It is a plain YAML scalar,
    /// so `: ` or ` #` inside it would break the frontmatter.
    #[test]
    fn skill_description_fits_and_parses() {
        // `lines()` also strips a CR, so a CRLF checkout parses the same.
        let line = SKILL_MD
            .lines()
            .skip(1)
            .take_while(|l| *l != "---")
            .find_map(|l| l.strip_prefix("description: "))
            .expect("frontmatter has a description");
        let first = line.chars().next().expect("description is not empty");
        assert!(line.chars().count() <= 1024, "{} chars", line.chars().count());
        assert!(!line.contains(": "), "`: ` in the description");
        assert!(!line.contains(" #"), "` #` in the description");
        assert!(
            !"\"'[]{}>|*&!%@`#,-?:".contains(first),
            "description starts with YAML indicator {first:?}"
        );
        assert!(!line.ends_with(':'), "description ends with `:`");
    }

    #[test]
    fn rewrites_a_changed_copy_and_leaves_an_equal_one_alone() {
        let (_d, p) = setup();
        provision_at(&p, true, &ids(&["codex"])).unwrap();
        let skill = p.shared.join("SKILL.md");
        fs::write(&skill, "old text").unwrap();
        assert_eq!(status_at(&p)[0].state, EntryState::Outdated);
        provision_at(&p, true, &ids(&["codex"])).unwrap();
        assert_eq!(fs::read_to_string(&skill).unwrap(), SKILL_MD);

        let before = fs::metadata(&skill).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        provision_at(&p, true, &ids(&["codex"])).unwrap();
        assert_eq!(fs::metadata(&skill).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn removes_the_shared_copy_when_off_or_nobody_reads_it() {
        let (_d, p) = setup();
        provision_at(&p, true, &ids(&["gemini"])).unwrap();
        provision_at(&p, false, &ids(&["gemini"])).unwrap();
        assert!(!p.shared.exists());

        provision_at(&p, true, &ids(&["gemini"])).unwrap();
        provision_at(&p, true, &ids(&[])).unwrap();
        assert!(!p.shared.exists());
    }

    #[test]
    fn never_touches_a_folder_abundio_did_not_write() {
        let (_d, p) = setup();
        fs::create_dir_all(&p.shared).unwrap();
        fs::write(p.shared.join("SKILL.md"), "the user's own").unwrap();
        assert!(provision_at(&p, true, &ids(&["codex"])).is_err());
        assert!(provision_at(&p, false, &ids(&[])).is_ok());
        assert_eq!(
            fs::read_to_string(p.shared.join("SKILL.md")).unwrap(),
            "the user's own"
        );
        assert_eq!(status_at(&p)[0].state, EntryState::Conflict);
    }

    #[test]
    fn creates_nothing_for_claude_without_its_config_folder() {
        let (_d, p) = setup();
        provision_at(&p, true, &ids(&["claude"])).unwrap();
        assert!(!p.claude_home.exists());
        assert!(!p.shared.exists(), "no shared reader is Watched");
    }

    #[cfg(unix)]
    #[test]
    fn links_claude_to_the_shared_copy() {
        let (_d, p) = setup();
        fs::create_dir_all(&p.claude_home).unwrap();
        provision_at(&p, true, &ids(&["claude", "codex"])).unwrap();
        assert!(links_to(&p.own("claude"), &p.shared));
        assert_eq!(status_at(&p)[1].state, EntryState::Linked);
        // Reading through the link gives the skill.
        assert_eq!(fs::read_to_string(p.own("claude").join("SKILL.md")).unwrap(), SKILL_MD);

        // Claude un-Watched: only its link goes.
        provision_at(&p, true, &ids(&["codex"])).unwrap();
        assert!(!exists_at_all(&p.own("claude")));
        assert!(p.shared.exists());
    }

    #[cfg(unix)]
    #[test]
    fn claude_alone_gets_a_copy_and_a_dangling_link_becomes_one() {
        let (_d, p) = setup();
        fs::create_dir_all(&p.claude_home).unwrap();
        provision_at(&p, true, &ids(&["claude"])).unwrap();
        assert_eq!(status_at(&p)[1].state, EntryState::Installed);
        assert!(!p.shared.exists());

        // Linked while Codex was Watched, then Codex goes: the shared copy is
        // removed and Claude's entry turns into a copy of its own.
        provision_at(&p, true, &ids(&["claude", "codex"])).unwrap();
        assert_eq!(status_at(&p)[1].state, EntryState::Linked);
        provision_at(&p, true, &ids(&["claude"])).unwrap();
        assert!(!p.shared.exists());
        assert_eq!(status_at(&p)[1].state, EntryState::Installed);

        provision_at(&p, false, &ids(&["claude"])).unwrap();
        assert!(!exists_at_all(&p.own("claude")));
        assert!(p.claude_home.is_dir(), "Claude's own folder stays");
    }

    #[cfg(unix)]
    #[test]
    fn leaves_a_foreign_claude_entry_alone() {
        let (d, p) = setup();
        fs::create_dir_all(p.claude_home.join("skills")).unwrap();
        let elsewhere = d.path().join("mine");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, p.own("claude")).unwrap();
        assert!(provision_at(&p, true, &ids(&["claude"])).is_err());
        assert!(provision_at(&p, false, &ids(&[])).is_ok());
        assert!(links_to(&p.own("claude"), &elsewhere));
    }

    #[cfg(unix)]
    #[test]
    fn lumo_has_an_entry_of_its_own_beside_claudes() {
        let (_d, p) = setup();
        // Watched, but never installed: nothing is made for it.
        provision_at(&p, true, &ids(&["lumo", "codex"])).unwrap();
        assert!(!p.lumo_home.exists());

        fs::create_dir_all(&p.lumo_home).unwrap();
        fs::create_dir_all(&p.claude_home).unwrap();
        provision_at(&p, true, &ids(&["lumo", "codex"])).unwrap();
        let states = |p: &SkillPaths| status_at(p).iter().map(|s| (s.location, s.state)).collect::<Vec<_>>();
        assert_eq!(
            states(&p),
            [("shared", EntryState::Installed), ("claude", EntryState::Absent), ("lumo", EntryState::Linked)]
        );
        // It does not read the shared folder: alone, it gets a copy.
        provision_at(&p, true, &ids(&["lumo"])).unwrap();
        assert!(!p.shared.exists());
        assert_eq!(states(&p)[2].1, EntryState::Installed);
        provision_at(&p, true, &ids(&["claude"])).unwrap();
        assert!(!exists_at_all(&p.own("lumo")));
        assert_eq!(states(&p)[1].1, EntryState::Installed);
    }

    #[cfg(unix)]
    #[test]
    fn skills_folders_the_user_linked_together_keep_the_skill() {
        use std::os::unix::fs::symlink;
        // Lumo's folder is the shared one.
        let (_d, p) = setup();
        fs::create_dir_all(p.shared.parent().unwrap()).unwrap();
        fs::create_dir_all(&p.lumo_home).unwrap();
        symlink(p.shared.parent().unwrap(), p.lumo_home.join("skills")).unwrap();
        for watched in [&["codex", "lumo"][..], &["codex"]] {
            for _ in 0..2 {
                provision_at(&p, true, &ids(watched)).unwrap();
                assert!(owned_copy(&p.shared) && !is_link(&p.shared), "{watched:?}");
            }
        }
        // Lumo alone: a copy, which every later start keeps.
        for _ in 0..2 {
            provision_at(&p, true, &ids(&["lumo"])).unwrap();
            assert!(owned_copy(&p.own("lumo")));
        }

        // Lumo's folder is Claude's, and only Claude is on.
        let (_d, p) = setup();
        fs::create_dir_all(p.claude_home.join("skills")).unwrap();
        fs::create_dir_all(&p.lumo_home).unwrap();
        symlink(p.claude_home.join("skills"), p.lumo_home.join("skills")).unwrap();
        for _ in 0..2 {
            provision_at(&p, true, &ids(&["claude", "codex"])).unwrap();
            assert!(links_to(&p.own("claude"), &p.shared));
        }
    }

    #[test]
    fn a_foreign_lumo_entry_does_not_stop_claudes() {
        let (_d, p) = setup();
        fs::create_dir_all(&p.claude_home).unwrap();
        fs::create_dir_all(p.own("lumo")).unwrap();
        fs::write(p.own("lumo").join("SKILL.md"), "mine").unwrap();
        assert!(provision_at(&p, true, &ids(&["claude", "lumo"])).is_err());
        assert_eq!(fs::read_to_string(p.own("lumo").join("SKILL.md")).unwrap(), "mine");
        assert_eq!(status_at(&p)[1].state, EntryState::Installed);
    }
}
