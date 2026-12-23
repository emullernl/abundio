//! The **Host login session** (GLOSSARY.md, ADR-0102): the groups, login
//! shell, login limits and login environment an Abundio server was started
//! with, which every terminal and Agent it starts inherits. The server saves
//! its own at each start (`save_snapshot`); Host Check, itself a fresh SSH
//! login, prints that beside its own (`abundio-server session`), and
//! `differences` names what changed since.
//!
//! Only what a refreshed login can bring in line is compared, or a warning
//! could never clear:
//! - not `PATH`: distributions add to it in systemd's user environment only
//!   (snapd on Ubuntu) and every terminal's shell builds its own;
//! - not a variable that something later in the fresh login changed again
//!   (`/etc/default/locale`, a startup file), nor one systemd's user manager
//!   reads differently (`$` in the value, `environment.d`): `Facts::unsure`;
//! - on a Mac no limits and no `/etc/environment`: launchd reads neither.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The server's own facts, in its data folder.
const SNAPSHOT_FILE: &str = "login-session.json";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Group {
    pub id: u32,
    /// `None`: the group database has no name for it.
    pub name: Option<String>,
}

/// A soft and a hard limit; `None` is unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    pub soft: Option<u64>,
    pub hard: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub nofile: Limit,
    pub nproc: Limit,
}

/// What a login gave a process.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    pub shell: String,
    /// Empty when they could not all be read; not compared then.
    pub groups: Vec<Group>,
    /// `None` on a Mac.
    pub limits: Option<Limits>,
    /// The variables `/etc/environment` names, as this process has them.
    #[serde(default)]
    pub login_env: BTreeMap<String, String>,
    /// Those of them whose value is not the one the file gives, so something
    /// else in the login decides it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsure: Vec<String>,
}

/// A running server's facts, with the process they are of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub pid: u32,
    #[serde(flatten)]
    pub facts: Facts,
}

/// What `abundio-server session` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub fresh: Facts,
    pub snapshot: Option<Snapshot>,
}

/// The variables an `/etc/environment` sets: simple `NAME=value` lines.
fn parse_environment(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        if line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else { continue };
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) || !name.chars().all(plain) || name == "PATH" {
            continue;
        }
        let value = value.trim();
        let value = ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q).and_then(|v| v.strip_suffix(*q)))
            .unwrap_or(value);
        out.insert(name.to_string(), value.to_string());
    }
    out
}

/// The named variables as `get` has them, and which of them are not what the
/// file says.
fn login_env(file: &str, get: impl Fn(&str) -> Option<String>) -> (BTreeMap<String, String>, Vec<String>) {
    let (mut env, mut unsure) = (BTreeMap::new(), Vec::new());
    for (name, wanted) in parse_environment(file) {
        let value = get(&name);
        // systemd expands these; a login takes them as they are.
        if value.as_deref() != Some(wanted.as_str()) || wanted.contains(['$', '\\']) {
            unsure.push(name.clone());
        }
        if let Some(value) = value {
            env.insert(name, value);
        }
    }
    (env, unsure)
}

/// The variables systemd's user manager takes from `environment.d`, whatever
/// `/etc/environment` says (which it reads through a link there).
#[cfg(unix)]
fn environment_d() -> Vec<String> {
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/environment.d"));
    let shared = ["/etc", "/run", "/usr/local/lib", "/usr/lib"].map(|d| Path::new(d).join("environment.d"));
    let own = std::fs::canonicalize("/etc/environment").ok();
    home.into_iter()
        .chain(shared)
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|entries| entries.flatten().map(|e| e.path()))
        .filter(|f| f.extension().is_some_and(|e| e == "conf") && std::fs::canonicalize(f).ok() != own)
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .flat_map(|text| parse_environment(&text).into_keys())
        .collect()
}

/// Settle the variables only one side recorded, since each looked only at
/// those `/etc/environment` named then: `now` is what this fresh login has,
/// `then` what the server was started with.
fn fill_in(
    fresh: &mut Facts,
    server: &mut Facts,
    now: impl Fn(&str) -> Option<String>,
    then: impl Fn(&str) -> Option<String>,
) {
    for name in fresh.login_env.keys() {
        if !server.login_env.contains_key(name) {
            if let Some(value) = then(name) {
                server.login_env.insert(name.clone(), value);
            }
        }
    }
    for name in server.login_env.keys() {
        // No longer in the file, yet this login has it: from somewhere else.
        if !fresh.login_env.contains_key(name) && now(name).is_some() {
            fresh.unsure.push(name.clone());
        }
    }
}

/// The user's login shell in the account database, if it is there.
#[cfg(unix)]
pub fn account_shell() -> Option<String> {
    let user = nix::unistd::User::from_uid(nix::unistd::getuid()).ok()??;
    let shell = user.shell.to_str()?;
    (shell.starts_with('/') && Path::new(shell).exists()).then(|| shell.to_string())
}

/// This process's group ids, as the kernel has them: never what the group
/// database says now, which is what a stale session differs from.
#[cfg(all(unix, not(target_vendor = "apple")))]
fn group_ids() -> Option<Vec<u32>> {
    Some(nix::unistd::getgroups().ok()?.into_iter().map(|g| g.as_raw()).collect())
}

/// nix leaves `getgroups` out on a Mac. The system gives at most 16 there, and
/// which ones may differ from login to login: a full list is no list.
#[cfg(target_vendor = "apple")]
fn group_ids() -> Option<Vec<u32>> {
    use nix::libc;
    // SAFETY: a count of 0 writes nothing; the second call writes at most
    // the count it is given, into a buffer of that size.
    unsafe {
        let n = libc::getgroups(0, std::ptr::null_mut());
        let len = usize::try_from(n).ok()?;
        let mut ids: Vec<libc::gid_t> = vec![0; len];
        let got = libc::getgroups(n, ids.as_mut_ptr());
        ids.truncate(usize::try_from(got).ok()?);
        (ids.len() < 16).then_some(ids)
    }
}

#[cfg(target_os = "linux")]
fn limits() -> Option<Limits> {
    use nix::sys::resource::{getrlimit, Resource, RLIM_INFINITY};
    let read = |r| {
        let (soft, hard) = getrlimit(r).ok()?;
        let finite = |v| (v != RLIM_INFINITY).then_some(v);
        Some(Limit { soft: finite(soft), hard: finite(hard) })
    };
    Some(Limits { nofile: read(Resource::RLIMIT_NOFILE)?, nproc: read(Resource::RLIMIT_NPROC)? })
}

#[cfg(all(unix, not(target_os = "linux")))]
fn limits() -> Option<Limits> {
    None
}

/// This process's own facts.
#[cfg(unix)]
pub fn current() -> Facts {
    use nix::unistd::{getgid, Gid, Group as Entry};
    // The primary group is not always among them.
    let mut ids = group_ids().map_or_else(Vec::new, |ids| [ids, vec![getgid().as_raw()]].concat());
    ids.sort_unstable();
    ids.dedup();
    let groups = ids
        .into_iter()
        .map(|id| Group { id, name: Entry::from_gid(Gid::from_raw(id)).ok().flatten().map(|g| g.name) })
        .collect();
    let file = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/etc/environment").unwrap_or_default()
    } else {
        String::new()
    };
    let (login_env, mut unsure) = login_env(&file, |name| std::env::var(name).ok());
    if !login_env.is_empty() {
        unsure.extend(environment_d().into_iter().filter(|n| login_env.contains_key(n)));
    }
    let shell = account_shell().or_else(|| std::env::var("SHELL").ok()).unwrap_or_default();
    Facts { shell, groups, limits: limits(), login_env, unsure }
}

fn snapshot_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SNAPSHOT_FILE)
}

/// Save this server's facts in its data folder, for its user only: they hold
/// environment values. Call it before anything here changes a limit or the
/// environment.
#[cfg(unix)]
pub fn save_snapshot(data_dir: &Path) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let snapshot = Snapshot { pid: std::process::id(), facts: current() };
    let tmp = data_dir.join(format!("{SNAPSHOT_FILE}.new"));
    // A leftover would keep its own mode.
    let _ = std::fs::remove_file(&tmp);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.write_all(&serde_json::to_vec(&snapshot)?)?;
    drop(file);
    std::fs::rename(&tmp, snapshot_path(data_dir))
}

/// This fresh process's facts beside the server's saved ones.
#[cfg(unix)]
pub fn report(data_dir: &Path) -> Report {
    let mut snapshot: Option<Snapshot> =
        std::fs::read(snapshot_path(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let mut fresh = current();
    if let Some(s) = &mut snapshot {
        // What the server was started with, as the kernel still has it. A Mac
        // has no /proc, and records no login environment to settle.
        let started = std::fs::read(format!("/proc/{}/environ", s.pid)).unwrap_or_default();
        let then = |name: &str| {
            started.split(|b| *b == 0).find_map(|line| {
                let value = std::str::from_utf8(line).ok()?.strip_prefix(name)?.strip_prefix('=')?;
                Some(value.to_string())
            })
        };
        fill_in(&mut fresh, &mut s.facts, |name| std::env::var(name).ok(), then);
    }
    Report { fresh, snapshot }
}

/// What differs between a server's login session and a fresh login.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Differences {
    /// Each in plain words, in a fixed order.
    pub lines: Vec<String>,
    /// Nothing but the login shell, which a restarted server reads anew.
    pub only_shell: bool,
}

pub fn differences(server: &Facts, fresh: &Facts) -> Differences {
    let mut lines = Vec::new();
    let has = |f: &Facts, id: u32| f.groups.iter().any(|g| g.id == id);
    let name = |g: &Group| g.name.clone().unwrap_or_else(|| g.id.to_string());
    let only_in = |a: &Facts, b: &Facts| {
        let mut out: Vec<Group> = a.groups.iter().filter(|g| !has(b, g.id)).cloned().collect();
        out.sort();
        out
    };
    if !server.groups.is_empty() && !fresh.groups.is_empty() {
        lines.extend(only_in(fresh, server).iter().map(|g| format!("Missing group: {}", name(g))));
        lines.extend(only_in(server, fresh).iter().map(|g| format!("Group no longer in: {}", name(g))));
    }
    let shell = !server.shell.is_empty() && !fresh.shell.is_empty() && server.shell != fresh.shell;
    if shell {
        lines.push(format!("Login shell changed: {} → {}", server.shell, fresh.shell));
    }
    if let (Some(old), Some(new)) = (&server.limits, &fresh.limits) {
        let show = |l: Limit| {
            let one = |v: Option<u64>| v.map_or_else(|| "unlimited".to_string(), |v| v.to_string());
            format!("{}/{}", one(l.soft), one(l.hard))
        };
        for (what, old, new) in [("Open-file limit", old.nofile, new.nofile), ("Process limit", old.nproc, new.nproc)] {
            if old != new {
                lines.push(format!("{what} changed: {} → {}", show(old), show(new)));
            }
        }
    }
    let names: std::collections::BTreeSet<&String> = server.login_env.keys().chain(fresh.login_env.keys()).collect();
    for name in names {
        let (old, new) = (server.login_env.get(name), fresh.login_env.get(name));
        if old != new && !fresh.unsure.contains(name) {
            lines.push(format!("Login environment changed: {name}: {} → {}", shown(old), shown(new)));
        }
    }
    let only_shell = shell && lines.len() == 1;
    Differences { lines, only_shell }
}

/// A variable's value for one line of text.
fn shown(value: Option<&String>) -> String {
    const LONGEST: usize = 80;
    match value.map(String::as_str) {
        None => "not set".into(),
        Some("") => "empty".into(),
        Some(v) if v.chars().count() > LONGEST => format!("{}…", v.chars().take(LONGEST).collect::<String>()),
        Some(v) => v.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: u32, name: &str) -> Group {
        Group { id, name: Some(name.into()) }
    }

    fn facts() -> Facts {
        Facts {
            shell: "/bin/bash".into(),
            groups: vec![group(1000, "dev")],
            limits: Some(Limits {
                nofile: Limit { soft: Some(1024), hard: Some(4096) },
                nproc: Limit { soft: None, hard: None },
            }),
            login_env: BTreeMap::from([("LANG".to_string(), "C".to_string())]),
            unsure: vec![],
        }
    }

    #[test]
    fn the_same_login_has_no_differences() {
        assert_eq!(differences(&facts(), &facts()), Differences::default());
    }

    #[test]
    fn every_difference_is_named_in_a_fixed_order() {
        let server = Facts { groups: vec![group(1000, "dev"), group(4, "adm")], ..facts() };
        let mut fresh = facts();
        fresh.groups.push(Group { id: 5000, name: None });
        fresh.groups.push(group(983, "docker"));
        fresh.shell = "/bin/zsh".into();
        fresh.limits = Some(Limits {
            nofile: Limit { soft: Some(2048), hard: Some(4096) },
            nproc: Limit { soft: Some(50), hard: None },
        });
        fresh.login_env = BTreeMap::from([("LANG".into(), "nl_NL".into()), ("FOO".into(), "1".into())]);
        let d = differences(&server, &fresh);
        assert_eq!(
            d.lines,
            [
                "Missing group: docker",
                "Missing group: 5000",
                "Group no longer in: adm",
                "Login shell changed: /bin/bash → /bin/zsh",
                "Open-file limit changed: 1024/4096 → 2048/4096",
                "Process limit changed: unlimited/unlimited → 50/unlimited",
                "Login environment changed: FOO: not set → 1",
                "Login environment changed: LANG: C → nl_NL",
            ]
        );
        assert!(!d.only_shell);
    }

    #[test]
    fn a_shell_alone_is_told_apart() {
        let fresh = Facts { shell: "/bin/zsh".into(), ..facts() };
        assert!(differences(&facts(), &fresh).only_shell);
    }

    /// A group renamed is the same group; a Mac has no limits to compare.
    #[test]
    fn a_new_name_or_no_limits_is_no_difference() {
        let server = Facts { groups: vec![group(1000, "old-name")], ..facts() };
        assert!(differences(&server, &facts()).lines.is_empty());
        assert!(differences(&facts(), &Facts { limits: None, ..facts() }).lines.is_empty());
        assert!(differences(&facts(), &Facts { groups: vec![], ..facts() }).lines.is_empty());
    }

    #[test]
    fn a_variable_the_login_changes_again_never_warns() {
        let file = "# c\nLANG=\"en_US.UTF-8\"\nexport FOO=bar\nPATH=/x\n1X=no\nA-B=no\nnothing\n GONE='1'\n";
        let (env, unsure) = login_env(file, |n| match n {
            "LANG" => Some("nl_NL.UTF-8".into()),
            "FOO" => Some("bar".into()),
            "PATH" => Some("/x:/snap/bin".into()),
            _ => None,
        });
        assert_eq!(env.keys().collect::<Vec<_>>(), ["FOO", "LANG"]);
        assert_eq!(unsure, ["GONE", "LANG"]);
        let fresh = Facts { login_env: env, unsure, ..facts() };
        let server = Facts { login_env: BTreeMap::from([("LANG".into(), "en_US.UTF-8".into()), ("FOO".into(), "old".into())]), ..facts() };
        assert_eq!(differences(&server, &fresh).lines, ["Login environment changed: FOO: old → bar"]);
    }

    #[test]
    fn a_value_systemd_expands_never_warns() {
        let (_, unsure) = login_env("A=$HOME/x\nB=plain\n", |n| Some(if n == "A" { "$HOME/x" } else { "plain" }.into()));
        assert_eq!(unsure, ["A"]);
    }

    /// Each side recorded only what the file named then.
    #[test]
    fn a_variable_only_one_side_looked_at_is_looked_up() {
        let env = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut server = Facts { login_env: env(&[("MOVED", "1"), ("GONE", "1")]), ..facts() };
        let mut fresh = Facts { login_env: env(&[("LANG", "C"), ("NEW", "2")]), ..facts() };
        // LANG was the server's too, from another file; MOVED is still set.
        let now = |n: &str| (n == "MOVED").then(|| "1".to_string());
        let then = |n: &str| (n == "LANG").then(|| "C".to_string());
        fill_in(&mut fresh, &mut server, now, then);
        assert_eq!(
            differences(&server, &fresh).lines,
            ["Login environment changed: GONE: 1 → not set", "Login environment changed: NEW: not set → 2"]
        );
    }

    #[test]
    fn a_long_value_is_shortened() {
        let long = "x".repeat(200);
        assert_eq!(shown(Some(&long)).chars().count(), 81);
    }

    #[cfg(unix)]
    #[test]
    fn a_server_saves_its_facts_for_its_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(report(dir.path()).snapshot, None);
        save_snapshot(dir.path()).unwrap();
        save_snapshot(dir.path()).unwrap();
        let mode = std::fs::metadata(snapshot_path(dir.path())).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let r = report(dir.path());
        let saved = r.snapshot.unwrap();
        assert_eq!(saved.pid, std::process::id());
        assert!(!r.fresh.groups.is_empty() && !r.fresh.shell.is_empty());
        assert!(differences(&saved.facts, &r.fresh).lines.is_empty());
        std::fs::write(snapshot_path(dir.path()), "{broken").unwrap();
        assert_eq!(report(dir.path()).snapshot, None);
    }
}
