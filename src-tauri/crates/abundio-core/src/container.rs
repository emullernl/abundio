//! **Container workspaces** (ADR-0071 … ADR-0074,
//! docs/plans/container-workspaces.md): a Workspace whose panes run inside a
//! Docker container on its Profile's **Host**, while its folder, layouts,
//! explorer and git stay on that Host.
//!
//! [`Containers`] keeps each Workspace's container through its life: made
//! and started when the Workspace opens ([`Containers::prepare`], in the
//! background, its build log streamed to the Window), stopped when it closes
//! and at quit, removed with the Workspace or by **Reset container**. A pane
//! of a ready container spawns through [`Containers::exec_target`]: the PTY's
//! child is `docker exec -it … <container> <shell>`. Until the container is
//! ready that spawn is refused, and nothing ever falls back to the Host.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use dashmap::DashMap;
use serde::{Deserialize, Serialize};

use crate::container_store::{ContainerRow, Source};
use crate::docker::{s, Docker, DockerCli, DockerContext};
use crate::error::AbundioError;
use crate::event_sink::{Events, EventsExt};

mod profile;
pub use profile::{OffMode, PlanWorkspace, ProfileContainerState, ProfilePlan, PROFILE_CONTAINER_CHANGED, PROFILE_CONTAINER_MOVED};
use crate::workspace_store::WorkspaceStore;

/// Where Abundio's helpers sit inside every container (read-only).
/// The Host setting that keeps the **Automatic context** once picked.
const AUTOMATIC_CONTEXT_KEY: &str = "docker_context_automatic";
pub const HELPERS: &str = "/opt/abundio";
pub const INTEGRATION_DIR: &str = "/opt/abundio/shell-integration";
pub const HOOKS_DIR: &str = "/opt/abundio/hooks";
pub const RELAY_SH: &str = "/opt/abundio/hooks/abundio-hook.sh";
pub const SERVER_BIN: &str = "/opt/abundio/bin/abundio-server";
/// The name helpers inside use for the Host (`ABUNDIO_HOOK_HOST`).
pub const HOOK_HOST: &str = "host.docker.internal";
/// How many ports, from `fence_resolver::RESOLVER_PORT` on, the installs
/// sharing an engine pick their resolvers' from.
const RESOLVER_PORTS: u16 = 100;

/// This install's resolver: `abundio-dns-` and a hash of its rules folder.
fn resolver_name(dns_dir: &str) -> String {
    format!("abundio-dns-{:012x}", fnv64(dns_dir) & 0xffff_ffff_ffff)
}

/// The resolvers `docker ps` listed (`name<TAB>folder<TAB>port` lines):
/// this install's port, the ports others use, and this install's resolvers
/// under another name (to remove).
fn resolvers_on_engine(listed: &str, name: &str, dir: &str) -> (Option<u16>, Vec<u16>, Vec<String>) {
    let (mut mine, mut taken, mut stale) = (None, Vec::new(), Vec::new());
    for line in listed.lines() {
        let mut f = line.split('\t');
        let (Some(n), Some(d)) = (f.next(), f.next()) else { continue };
        // A resolver from before ports were per install listens on the first.
        let port = f.next().and_then(|p| p.trim().parse::<u16>().ok()).unwrap_or(crate::fence_resolver::RESOLVER_PORT);
        if n == name {
            mine = Some(port);
        } else if d == dir {
            stale.push(n.to_string());
        } else {
            taken.push(port);
        }
    }
    (mine, taken, stale)
}

/// The port for this install's resolver: the one it has, else the first
/// free one from a place its folder picks.
fn choose_resolver_port(mine: Option<u16>, taken: &[u16], dir: &str) -> Option<u16> {
    use crate::fence_resolver::RESOLVER_PORT;
    let from = fnv64(dir);
    mine.into_iter()
        .chain((0..u64::from(RESOLVER_PORTS)).map(|i| RESOLVER_PORT + ((from.wrapping_add(i)) % u64::from(RESOLVER_PORTS)) as u16))
        .find(|p| !taken.contains(p))
}

/// Whether Docker network `net` exists with IPv6 on.
fn network_has_ipv6(docker: &dyn Docker, net: &str) -> bool {
    docker.run(&s(&["network", "inspect", "--format", "{{.EnableIPv6}}", net]), &[], None).stdout.trim() == "true"
}

/// FNV-1a: a stable hash, the same in every build.
fn fnv64(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
/// Log lines kept per Workspace.
const LOG_LINES: usize = 2000;

/// A Container workspace's state, as the Window shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Not a Container workspace.
    Off,
    /// A Container workspace whose container is not running.
    Stopped,
    /// Being built or started.
    Preparing,
    Ready,
    /// The build or start failed: the log says why.
    Failed,
    /// Docker is stopped, or its context cannot be used.
    DockerUnavailable,
    /// No `docker` command on this Host at all.
    DockerMissing,
}

/// Whether this Host can run containers right now, for the note beside the
/// Run in container switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerCheck {
    /// A `docker` command was found.
    pub installed: bool,
    /// Its engine answers.
    pub running: bool,
    /// Why not, when it cannot.
    pub message: Option<String>,
}

/// What a Host without Docker is told.
pub const DOCKER_MISSING: &str =
    "Docker isn't installed on this computer. Install Docker Desktop, Colima or OrbStack, start it, then try again.";

/// One Port forward.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Forward {
    pub container_port: u16,
    /// The port on the user's computer; 0 until the computer that shows the
    /// Workspace has bound it (a remote Host's forwards).
    pub local_port: u16,
}

/// What the Window knows of a Workspace's container (`container-changed`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerInfo {
    pub workspace_id: String,
    pub enabled: bool,
    pub phase: Phase,
    pub container: Option<String>,
    pub source: Option<Source>,
    pub image: Option<String>,
    pub newer_image: bool,
    pub message: Option<String>,
    /// The user's own skills are copied in each time it starts.
    pub copy_skills: bool,
    /// The Host's MCP servers are copied in each time it starts (ADR-0075).
    #[serde(default)]
    pub copy_mcp: bool,
    /// What the last copy of MCP servers did.
    #[serde(default)]
    pub mcp: Option<crate::shared_mcp::McpReport>,
    pub forwards: Vec<Forward>,
    /// **Update Agents** is running in the container.
    #[serde(default)]
    pub agents_updating: bool,
    /// Why the last Update Agents failed.
    #[serde(default)]
    pub agents_message: Option<String>,
    /// The **Container firewall** in force (ADR-0077).
    #[serde(default)]
    pub firewall: crate::container_firewall::Firewall,
    /// Whether that firewall is the Workspace's own (else the Host's default).
    #[serde(default)]
    pub firewall_own: bool,
    /// The Host's Agents switched on, whose own sites an Allow list always
    /// lets in.
    #[serde(default)]
    pub firewall_agents: Vec<String>,
    /// What happens to a port not seen before.
    #[serde(default)]
    pub port_policy: crate::container_store::PortPolicy,
    /// Every port a program in the container listens on, with its switch.
    #[serde(default)]
    pub ports: Vec<PortState>,
    /// The **Container owner** of the container this Workspace runs in
    /// (itself when it owns it).
    #[serde(default)]
    pub owner_id: String,
    /// Every Workspace in that container, the owner first; one for a
    /// container of its own (ADR-0084).
    #[serde(default)]
    pub members: Vec<String>,
    /// What the container's Docker names come from: the same for every
    /// member and across a hand-over (the sidebar's group colour).
    #[serde(default)]
    pub group_key: String,
    /// The container runs, but without this Workspace's folder: it must be
    /// made again (a **Restart container**) before this Workspace's panes start.
    #[serde(default)]
    pub needs_restart: bool,
    /// This member has a dev container setup of its own, not used while it
    /// shares the owner's container.
    #[serde(default)]
    pub own_setup_unused: bool,
    /// The **Container's context** (ADR-0085); `None`: none recorded yet.
    #[serde(default)]
    pub docker_context: Option<String>,
    /// The context a new container is made on, when known.
    #[serde(default)]
    pub context_in_use: Option<String>,
    /// The container is its Profile's **Profile container** (ADR-0086).
    #[serde(default)]
    pub profile_container: bool,
}

/// Which containers are on which Docker context (`Containers::context_usage`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    /// The context a new container is made on, when known.
    pub in_use: Option<String>,
    pub containers: Vec<ContextUse>,
}

/// One container's context, by its owner Workspace's name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ContextUse {
    pub workspace: String,
    pub context: String,
}

/// One port a program in a container listens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortState {
    pub port: u16,
    /// `None`: the user is still to be asked (Port policy Ask).
    pub forwarded: Option<bool>,
}

/// One Agent's version inside a container (`container_agent_versions`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentVersion {
    /// The built-in Agent's id, which is also its command.
    pub agent: String,
    /// The first line its `--version` printed; `None` when it is not
    /// installed or printed nothing.
    pub version: Option<String>,
}


/// The Agent layer's stamp: the week (`2026-W49`), so its Agents are
/// installed afresh at the first build of each week; or, when the user asked
/// for the newest Agents this week, that moment.
pub fn agents_stamp_at(now: chrono::DateTime<chrono::Utc>, asked: Option<chrono::DateTime<chrono::Utc>>) -> String {
    use chrono::Datelike;
    let week = now.iso_week();
    let monday = now.date_naive() - chrono::Duration::days(i64::from(now.weekday().num_days_from_monday()));
    let week_start = monday.and_hms_opt(0, 0, 0).expect("midnight").and_utc();
    match asked {
        Some(a) if a >= week_start && a <= now => a.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        _ => format!("{}-W{:02}", week.year(), week.week()),
    }
}

/// The shell that prints each Agent's version, one `<agent>\t<version>` line
/// each. Agent ids come from the built-in list, so they are plain words.
fn versions_script(agents: &[String]) -> String {
    let list: Vec<&str> = agents
        .iter()
        .map(String::as_str)
        .filter(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .collect();
    format!(
        "if command -v timeout >/dev/null 2>&1; then T='timeout 20'; else T=''; fi; \
for a in {}; do v=''; if command -v \"$a\" >/dev/null 2>&1; then v=$($T \"$a\" --version </dev/null 2>/dev/null | head -n 1); fi; printf '%s\\t%s\\n' \"$a\" \"$v\"; done",
        list.join(" ")
    )
}

/// Reads `versions_script`'s output, in `agents`' order.
fn parse_versions(agents: &[String], out: &str) -> Vec<AgentVersion> {
    agents
        .iter()
        .map(|agent| {
            let version = out
                .lines()
                .find_map(|l| l.split_once('\t').filter(|(a, _)| a == agent).map(|(_, v)| v.trim().to_string()))
                .filter(|v| !v.is_empty());
            AgentVersion { agent: agent.clone(), version }
        })
        .collect()
}

/// A Dockerfile a Workspace's container was built from, as the Container
/// panel shows it (`container_dockerfiles`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsedDockerfile {
    /// What it builds: "Abundio's Default image", "Agent layer", ….
    pub title: String,
    /// Where it came from, when it is the project's own file.
    pub origin: Option<String>,
    /// The image it built (or, with no Dockerfile, the image pulled).
    pub image: String,
    /// Its text; empty for an image pulled as it is.
    pub text: String,
}

/// The file in a Workspace's build folder that lists its `UsedDockerfile`s.
const USED_DOCKERFILES: &str = "dockerfiles.json";

/// Remove a Workspace's build folder, if it has one.
fn remove_build_dir(workspace_id: &str) {
    let dir = build_dir_of(workspace_id);
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!("[container] cannot remove {}: {e}", dir.display());
        }
    }
}

/// A Workspace's build folder: the Dockerfiles it was built from, and the
/// staging of its home. Removed with its container.
fn build_dir_of(workspace_id: &str) -> PathBuf {
    crate::app_paths::versioned_root().join("containers").join(short_id(workspace_id))
}

/// How a pane of a ready container is started.
#[derive(Debug, Clone)]
pub struct ExecTarget {
    /// `docker --context <ctx>`.
    pub docker_argv: Vec<String>,
    /// The `docker` process's own environment (PATH).
    pub docker_env: Vec<(String, String)>,
    pub container: String,
    pub user: String,
    /// The shell inside, by path.
    pub shell: String,
    pub path_map: crate::container_paths::PathMap,
    /// Every folder mounted from the Host (a **Shared container** mounts
    /// each member's): a pane's folder is mapped through the one holding it.
    pub mounts: Vec<crate::container_paths::PathMap>,
    pub hook_host: String,
    pub hook_port: u16,
    pub hook_token: String,
}

impl ExecTarget {
    /// The PTY child's argv: `docker exec -it -u <user> -w <cwd> -e NAME… <container> <argv…>`.
    /// Only the names of `env` go on argv; their values travel in the
    /// `docker` process's environment.
    pub fn exec_argv(&self, cwd_inside: &str, env_names: &[String], argv: &[String]) -> Vec<String> {
        let mut v = self.docker_argv.clone();
        v.extend(s(&["exec", "-it", "-u", &self.user, "-w", cwd_inside]));
        for name in env_names {
            v.push("-e".into());
            v.push(name.clone());
        }
        v.push(self.container.clone());
        v.extend(argv.iter().cloned());
        v
    }
}

// ── Hook tokens (ADR-0072) ──

fn hook_tokens() -> &'static DashMap<String, String> {
    static T: OnceLock<DashMap<String, String>> = OnceLock::new();
    T.get_or_init(DashMap::new)
}

/// The Workspace a container's own hook token was issued to (the
/// **Container owner**); `None` for any other token (the shared one included).
pub fn workspace_of_hook_token(token: &str) -> Option<String> {
    hook_tokens().get(token).map(|w| w.clone())
}

/// Member → **Container owner**, for every Workspace that runs in a
/// **Shared container** it does not own (ADR-0084).
fn shared_owners() -> &'static DashMap<String, String> {
    static T: OnceLock<DashMap<String, String>> = OnceLock::new();
    T.get_or_init(DashMap::new)
}

/// Whether a container token issued to `owner` may act for `target`'s PTYs:
/// `target` runs in that container (ADR-0072, ADR-0084).
pub fn container_reaches(owner: &str, target: &str) -> bool {
    target == owner || shared_owners().get(target).is_some_and(|o| *o == owner)
}

fn issue_hook_token(workspace_id: &str) -> String {
    hook_tokens().retain(|_, w| w != workspace_id);
    let token = uuid::Uuid::new_v4().to_string();
    hook_tokens().insert(token.clone(), workspace_id.to_string());
    token
}

// ── Names ──

/// The first 12 characters of a Workspace id, without dashes: every Docker
/// name of that Workspace carries it.
pub fn short_id(workspace_id: &str) -> String {
    workspace_id.chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect::<String>().to_lowercase()
}
/// The name containers made before ABIO-16's names: still found under it.
pub fn container_name(workspace_id: &str) -> String {
    format!("abundio-{}", short_id(workspace_id))
}

/// The names a Workspace's container may take, in order: `abundio-` and its
/// name as a hostname (`abundio-project1`), then `abundio-project1-2`, … for
/// a name another container already has.
pub fn container_names_for(workspace_name: &str) -> impl Iterator<Item = String> {
    let base = format!("abundio-{}", hostname_for(workspace_name));
    std::iter::once(base.clone()).chain((2..100).map(move |n| format!("{base}-{n}")))
}
/// A network's gateway address, from `network inspect --format`.
const GATEWAY_FORMAT: &str = "{{(index .IPAM.Config 0).Gateway}}";

/// The BuildKit image of every **Fenced builder**: the one buildx itself
/// uses for a builder container.
const BUILDKIT_IMAGE: &str = "moby/buildkit:buildx-stable-1";

/// The name the Agent layer's `FROM` gives the project's own image when
/// both are built together in BuildKit (a bake's named context); with the
/// Workspace's short id, so the layer's tag never stands for two bases.
const BAKE_BASE: &str = "abundio-project-base";

fn bake_base(workspace_id: &str) -> String {
    format!("{BAKE_BASE}-{}", short_id(workspace_id))
}

/// A Workspace's **Fenced builder**: its BuildKit container and the buildx
/// builder of the same name.
pub fn builder_name(workspace_id: &str) -> String {
    format!("abundio-build-{}", short_id(workspace_id))
}

/// Where a project's image is built (ADR-0078).
#[derive(Debug, Clone, PartialEq, Eq)]
enum FencedBuilder {
    /// A BuildKit builder container on the Workspace network.
    Kit(String),
    /// Docker's classic builder, `--network` the Workspace network.
    Classic,
}

/// A project Dockerfile to build.
#[derive(Debug, Clone)]
struct ProjectBuild {
    tag: String,
    dockerfile: PathBuf,
    context: PathBuf,
    /// The Workspace folder, real path: all the build may read.
    root: PathBuf,
    args: std::collections::BTreeMap<String, String>,
}

/// The bake file that builds the project's image and the Agent layer on it.
fn bake_file(p: &ProjectBuild, base: &str, layer: &str, build_dir: &Path) -> serde_json::Value {
    serde_json::json!({
        "target": {
            "project": {
                "context": p.context.to_string_lossy(),
                "dockerfile": p.dockerfile.to_string_lossy(),
                "tags": [p.tag],
                "args": p.args,
            },
            "layer": {
                "context": build_dir.to_string_lossy(),
                "dockerfile": "Dockerfile.layer",
                "tags": [layer],
                "contexts": { base: "target:project" },
            },
        }
    })
}

/// Why a container cannot start when its Docker does not answer: which
/// context it is on, and that Reset container makes it again on the one in
/// use when that is another.
pub fn not_running_message(context: Option<&str>, in_use: Option<&str>, stderr: &str) -> String {
    let detail = first_line(stderr);
    match (context, in_use) {
        (Some(ctx), Some(other)) if ctx != other => format!(
            "This container is on the Docker context \u{201c}{ctx}\u{201d}, which isn't running. \
             Start it and try again, or Reset container to make it again on \u{201c}{other}\u{201d}. ({detail})"
        ),
        (Some(ctx), _) => format!(
            "Docker isn't running (context \u{201c}{ctx}\u{201d}). Start Docker Desktop, Colima or OrbStack, then try again. ({detail})"
        ),
        _ => format!("Docker isn't running. Start Docker Desktop, Colima or OrbStack, then try again. ({detail})"),
    }
}

pub fn network_name(workspace_id: &str) -> String {
    format!("abundio-net-{}", short_id(workspace_id))
}
pub fn home_volume(workspace_id: &str) -> String {
    format!("abundio-home-{}", short_id(workspace_id))
}
/// A hostname from a Workspace name: lower-case letters, digits and dashes.
pub fn hostname_for(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    out = out.trim_matches('-').chars().take(40).collect();
    if out.is_empty() { "workspace".into() } else { out }
}

/// The main repository's `.git` folder of a linked worktree (its `.git` is a
/// file `gitdir: <main>/.git/worktrees/<name>`), which must be mounted too or
/// git breaks inside.
pub fn main_git_dir(gitfile_text: &str) -> Option<String> {
    let path = gitfile_text.trim().strip_prefix("gitdir:")?.trim();
    let p = Path::new(path);
    // <main>/.git/worktrees/<name> → <main>/.git
    let worktrees = p.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    Some(worktrees.parent()?.to_string_lossy().into_owned())
}

/// The main `.git` folder of a linked worktree at `root`, checked against
/// the disk: the `.git` file's text is the project's (and a container's) to
/// write, so it is trusted only when it names a real repository whose
/// `worktrees/<name>/gitdir` points back at `root`. `Ok(None)`: not a linked
/// worktree. `Err`: the file names something else, which is never mounted.
pub fn checked_main_git_dir(root: &Path) -> Result<Option<PathBuf>, String> {
    let Ok(text) = std::fs::read_to_string(root.join(".git")) else { return Ok(None) };
    let Some(claimed) = main_git_dir(&text) else {
        return Err("its `.git` file does not name a linked worktree".into());
    };
    let refused = || format!("its `.git` file names {claimed}, which is not this worktree's repository");
    let main = std::fs::canonicalize(&claimed).map_err(|_| refused())?;
    if !["HEAD", "objects", "refs"].iter().all(|n| main.join(n).exists()) {
        return Err(refused());
    }
    let name = text.trim().trim_start_matches("gitdir:").trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").to_string();
    let back = std::fs::read_to_string(main.join("worktrees").join(&name).join("gitdir")).map_err(|_| refused())?;
    let back = std::fs::canonicalize(back.trim()).map_err(|_| refused())?;
    let own = std::fs::canonicalize(root.join(".git")).map_err(|_| refused())?;
    if back != own {
        return Err(refused());
    }
    Ok(Some(main))
}

/// Folders a container has had mounted writable: their `.git` (config,
/// hooks) may hold anything that container wrote, so the Host never runs the
/// `git` command line there (ADR-0072). Remembered for as long as the
/// Workspace has a container record, switched on or off.
fn container_writable() -> &'static Mutex<Vec<PathBuf>> {
    static SET: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(Vec::new()))
}

/// `path` with its deepest existing folder resolved (symlinks, `/var` →
/// `/private/var`), the rest kept as written.
fn real_path(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if let Ok(real) = std::fs::canonicalize(&cur) {
            return rest.iter().rev().fold(real, |acc: PathBuf, part| acc.join(part));
        }
        match (cur.file_name().map(|n| n.to_os_string()), cur.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                cur = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

pub(crate) fn mark_container_writable(path: &Path) {
    let p = real_path(path);
    let mut set = container_writable().lock().unwrap();
    if !set.contains(&p) {
        set.push(p);
    }
}

/// Whether `path` (a repository's common `.git` folder, or any folder) lies
/// inside a folder a container could write.
pub fn is_container_writable(path: &Path) -> bool {
    let p = real_path(path);
    container_writable().lock().unwrap().iter().any(|root| p.starts_with(root))
}

/// Whether `path` goes through a link inside a folder a container can write.
/// Such a link may have been put there to lead out of the container, so the
/// Host must not delete what it points at. A link on the way to the mounted
/// folder is the user's own: nothing inside the container can change it.
pub fn leaves_container_by_link(path: &Path) -> bool {
    let mut walked = PathBuf::new();
    let mut inside = false;
    for part in path.components() {
        walked.push(part);
        if inside
            && (part == std::path::Component::ParentDir
                || std::fs::symlink_metadata(&walked).is_ok_and(|m| m.file_type().is_symlink()))
        {
            return true;
        }
        inside = inside || is_container_writable(&walked);
    }
    false
}

/// `path` as the first folder on its way that a container can write, and the
/// names below it. `None` when there is none, or nothing below it: the
/// mounted folder itself cannot be swapped from inside.
pub fn below_container_writable(path: &Path) -> Option<(PathBuf, Vec<std::ffi::OsString>)> {
    let mut walked = PathBuf::new();
    let mut parts = path.components();
    for part in parts.by_ref() {
        walked.push(part);
        if is_container_writable(&walked) {
            let below: Vec<_> = parts.map(|p| p.as_os_str().to_os_string()).collect();
            return (!below.is_empty()).then_some((walked, below));
        }
    }
    None
}

/// Whether a Docker engine runs straight on this Linux Host (no VM between):
/// then `host.docker.internal` is the bridge, not the Host's loopback, and
/// Abundio listens there too.
pub fn engine_is_native(host_is_linux: bool, operating_system: &str, endpoint: &str) -> bool {
    host_is_linux
        && !operating_system.contains("Docker Desktop")
        && !["colima", "orbstack", "lima", ".rd/"].iter().any(|v| endpoint.contains(v))
}

/// The shell inside: the same kind as the Host's when the image has it,
/// else bash, else sh. `found` is `command -v zsh; command -v bash`'s output.
pub fn shell_inside(host_shell: &str, found: &str) -> String {
    let has = |name: &str| found.lines().map(str::trim).find(|l| l.ends_with(&format!("/{name}")));
    let host_kind = Path::new(host_shell).file_name().and_then(|n| n.to_str()).unwrap_or("");
    if host_kind.starts_with("zsh") {
        if let Some(p) = has("zsh") {
            return p.to_string();
        }
    }
    has("bash").map(str::to_string).unwrap_or_else(|| "/bin/sh".into())
}

/// How long one Docker context may take to say whether a container from
/// before contexts were recorded is there (ADR-0085).
const LOOKUP_LIMIT: std::time::Duration = std::time::Duration::from_secs(4);

/// One Docker context's answer to "is this container here?".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lookup {
    Has,
    HasNot,
    /// Its engine is stopped, stuck or unreachable.
    NoAnswer,
}

// ── The manager ──

/// What the app around it gives [`Containers`].
pub struct ContainersConfig {
    /// The computer showing this Host's Windows is this one: Port forwards
    /// bind here. `false` on a remote Host, whose Client binds them.
    pub local_forwards: bool,
    /// The static Linux `abundio-server` for a CPU (`amd64` / `arm64`), to
    /// mount into containers; `None`: no Port forwards.
    pub server_binary: Box<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>,
    /// Open a second hook listener on this address (native Linux engines);
    /// answers its port.
    pub bridge_listener: Box<dyn Fn(std::net::IpAddr) -> Result<u16, String> + Send + Sync>,
    /// Tests: this Docker instead of the `docker` command.
    pub docker: Option<Arc<dyn Docker>>,
    /// Tests, with `docker`: the contexts it lists, so a container's
    /// recorded context is still checked (ADR-0085).
    pub contexts: Option<Vec<DockerContext>>,
    /// Tests: this file instead of `<data>/v3/containers/agents-updated`.
    pub agents_asked_file: Option<PathBuf>,
    /// Tests: this folder instead of `<data>/v3/containers/dns`, the fence
    /// resolver's rules and lists.
    pub dns_dir: Option<PathBuf>,
}

impl Default for ContainersConfig {
    fn default() -> Self {
        ContainersConfig {
            local_forwards: true,
            server_binary: Box::new(|_| None),
            bridge_listener: Box::new(|_| Err("no bridge listener".into())),
            docker: None,
            contexts: None,
            agents_asked_file: None,
            dns_dir: None,
        }
    }
}

#[derive(Default)]
struct WsState {
    phase: Option<Phase>,
    message: Option<String>,
    log: VecDeque<String>,
    target: Option<ExecTarget>,
    newer_image: bool,
    /// The generation a prepare in flight began under.
    busy: Option<u64>,
    /// A prepare asked while a cancelled one was still finishing: run it
    /// when that one ends.
    prepare_again: bool,
    agents_updating: bool,
    agents_message: Option<String>,
    forwards: Vec<Forward>,
    port_watch: Option<crate::port_forward::PortWatch>,
    /// The container user's home while it runs.
    home: Option<String>,
    /// What the last copy of MCP servers did (ADR-0075).
    mcp: Option<crate::shared_mcp::McpReport>,
    /// The ports programs in the container listen on now.
    ports_seen: Vec<u16>,
    /// How to reach them, for the forwards made from `ports_seen`.
    port_opener: Option<Arc<dyn crate::port_forward::StreamOpener>>,
    /// What the fence needs to be set again while it runs.
    fence_ctx: Option<FenceCtx>,
    /// The fence's generation, 1 to 255 (`FenceSpec::generation`).
    fence_gen: u8,
    /// Bumped by every change the fence must follow (firewall, Agents).
    fence_wanted: u64,
    /// The `fence_wanted` the last fence set had read.
    fence_done: u64,
    /// Bumped by every stop, Reset and removal: a prepare that began under
    /// an older one is cancelled and publishes nothing.
    generation: u64,
}

/// Whether `value` can stand in a `--mount` field: Docker splits that
/// argument at commas (as CSV, so quotes count too), and a later key wins.
pub fn mount_value_ok(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(|c| c == ',' || c == '"' || c.is_control())
}

/// A container record as read before its Workspace is deleted, with the
/// settings that go with the row (`Containers::rows_of`).
#[derive(Debug, Clone)]
pub struct ContainerRecord {
    pub row: ContainerRow,
    pub firewall: Option<crate::container_firewall::Firewall>,
    pub ports: crate::container_store::PortSettings,
    /// The **Container's context** and whether it is still to be looked for
    /// (ADR-0085).
    pub context: (Option<String>, bool),
}

/// The map for `host_root` through whichever mount holds it; `None` when
/// none does.
pub fn map_within(mounts: &[crate::container_paths::PathMap], host_root: &str) -> Option<crate::container_paths::PathMap> {
    mounts.iter().find_map(|m| {
        let inside = m.to_container(host_root)?;
        let mut map = crate::container_paths::PathMap::for_host(host_root, "", m.windows);
        map.container_root = inside;
        Some(map)
    })
}

/// The label listing every folder a container mounts and where (ADR-0084).
const MOUNTS_LABEL: &str = "dev.abundio.mounts";
const MOUNTS_LABEL_FORMAT: &str = "{{index .Config.Labels \"dev.abundio.mounts\"}}";

/// `MOUNTS_LABEL`'s value: `[[host, inside], …]`.
fn mounts_label(mounts: &[crate::container_paths::PathMap]) -> String {
    let pairs: Vec<[&str; 2]> = mounts.iter().map(|m| [m.host_root.as_str(), m.container_root()]).collect();
    serde_json::to_string(&pairs).expect("serialisable")
}

/// The mounts a container was made with; `None` for one made before the
/// label (it mounts only its owner's folder).
fn parse_mounts_label(text: &str) -> Option<Vec<crate::container_paths::PathMap>> {
    let pairs: Vec<[String; 2]> = serde_json::from_str(text.trim()).ok()?;
    Some(
        pairs
            .into_iter()
            .map(|[host, inside]| crate::container_paths::PathMap { host_root: host, container_root: inside, windows: cfg!(windows) })
            .collect(),
    )
}

/// Whether two mount lists mount the same Host folders.
fn same_folders(a: &[crate::container_paths::PathMap], b: &[crate::container_paths::PathMap]) -> bool {
    let set = |l: &[crate::container_paths::PathMap]| l.iter().map(|m| m.host_root.clone()).collect::<std::collections::BTreeSet<_>>();
    set(a) == set(b)
}

fn folder_list(mounts: &[crate::container_paths::PathMap]) -> String {
    mounts.iter().map(|m| m.host_root.as_str()).collect::<Vec<_>>().join(", ")
}

/// The label naming the Workspace folder a container mounts.
const FOLDER_LABEL: &str = "dev.abundio.folder";
const FOLDER_LABEL_FORMAT: &str = "{{index .Config.Labels \"dev.abundio.folder\"}}";

/// Whether a container labelled with `label` mounts another folder than
/// `root`. A container with no label (made before it) is kept.
pub fn folder_moved(label: &str, root: &str) -> bool {
    !label.is_empty() && label != "<no value>" && label != root
}

/// What runs beside a ready container, taken out of its state so it is
/// dropped (its thread joined) without the state lock held.
type Runners = Option<crate::port_forward::PortWatch>;

/// What a running container's fence was set with.
#[derive(Debug, Clone)]
struct FenceCtx {
    native: bool,
    hook_port: u16,
    arch: String,
}

fn take_runners(st: &mut WsState) -> Runners {
    st.generation += 1;
    st.target = None;
    st.forwards.clear();
    st.ports_seen.clear();
    st.port_opener = None;
    st.fence_ctx = None;
    st.port_watch.take()
}

struct Inner {
    db: WorkspaceStore,
    events: Events,
    cfg: ContainersConfig,
    states: Mutex<HashMap<String, WsState>>,
    hook_port: Mutex<Option<u16>>,
    bridge_port: Mutex<Option<u16>>,
    forwards: crate::port_forward::PortForwards,
    /// Held while Abundio edits files in a container home (Shared MCP
    /// servers), so two edits never overwrite each other's change.
    home_files: DashMap<String, Arc<Mutex<()>>>,
    /// Held while any fence is set (prepare's, or a running container's
    /// again), so they run one at a time and the last reads the newest rules.
    refence: Mutex<()>,
    /// Per **Container owner**, the Workspaces of its container open now
    /// (ADR-0084): it stops when the last one closes.
    open: Mutex<HashMap<String, std::collections::HashSet<String>>>,
    /// After a crash of the server (ADR-0101): the owners whose container,
    /// left running by it, was stopped since. `None`: it stopped neatly.
    left_running: Mutex<Option<std::collections::HashSet<String>>>,
    // Which Clients have each Workspace open is the Host's one list
    // (`workspace_holders.rs`, ADR-0097), shared with its terminals.
}

/// Every Container workspace of this Host. Cheap to clone.
#[derive(Clone)]
pub struct Containers {
    inner: Arc<Inner>,
}

/// A Workspace's facts the container needs.
struct WsFacts {
    name: String,
    root: String,
    profile_id: String,
}

impl Containers {
    /// `db` is a connection of its own: a build writes from its thread.
    pub fn new(db: WorkspaceStore, events: Events, cfg: ContainersConfig) -> Self {
        let forwards = crate::port_forward::PortForwards::new();
        let c = Containers {
            inner: Arc::new(Inner {
                db,
                events,
                cfg,
                states: Mutex::new(HashMap::new()),
                hook_port: Mutex::new(None),
                bridge_port: Mutex::new(None),
                forwards,
                home_files: DashMap::new(),
                refence: Mutex::new(()),
                open: Mutex::new(HashMap::new()),
                left_running: Mutex::new(None),
            }),
        };
        let weak = Arc::downgrade(&c.inner);
        c.inner.forwards.on_change(Box::new(move |ws: &str, list: Vec<crate::port_forward::Forward>| {
            if let Some(inner) = weak.upgrade() {
                let c = Containers { inner };
                c.set_forwards(
                    ws,
                    list.into_iter().map(|f| Forward { container_port: f.container_port, local_port: f.local_port }).collect(),
                );
            }
        }));
        // Folders a container had mounted before this start: as recorded
        // when they were mounted, never worked out again from files the
        // container can write (its worktree's `.git` file).
        for path in c.db().container_writable_dirs().unwrap_or_default() {
            mark_container_writable(Path::new(&path));
        }
        for row in c.db().container_rows().unwrap_or_default() {
            if let (true, Some(owner)) = (row.enabled, row.shares_with.as_ref()) {
                shared_owners().insert(row.workspace_id.clone(), owner.clone());
            }
        }
        // Containers made before that record was kept.
        for row in c.db().container_rows().unwrap_or_default() {
            if row.enabled || row.container.is_some() {
                if let Ok(f) = c.facts(&row.workspace_id) {
                    c.remember_writable(&row.workspace_id, &f.root);
                }
            }
        }
        c
    }

    /// Mark `path` writable by `ws`'s container, here and in the database.
    fn mark_writable(&self, ws: &str, path: &Path) {
        mark_container_writable(path);
        let real = real_path(path).to_string_lossy().into_owned();
        if let Err(e) = self.db().record_container_writable(ws, &real) {
            log::warn!("[container] cannot record {real} as container-writable: {e}");
        }
    }

    fn remember_writable(&self, ws: &str, root: &str) {
        let root = Path::new(root);
        self.mark_writable(ws, root);
        if let Ok(Some(main)) = checked_main_git_dir(root) {
            self.mark_writable(ws, &main);
        }
    }

    /// Every folder an existing container has bind-mounted writable, as
    /// Docker reports it: covers a mount made before it was recorded.
    fn remember_mounts(&self, ws: &str, docker: &dyn Docker, name: &str) {
        let out = docker.run(&s(&["container", "inspect", "--format", "{{json .Mounts}}", name]), &[], None);
        if !out.ok {
            return;
        }
        let Ok(serde_json::Value::Array(mounts)) = serde_json::from_str::<serde_json::Value>(out.stdout.trim()) else {
            return;
        };
        for m in mounts {
            let bind = m.get("Type").and_then(|v| v.as_str()) == Some("bind");
            let rw = m.get("RW").and_then(|v| v.as_bool()).unwrap_or(true);
            if let (true, true, Some(src)) = (bind, rw, m.get("Source").and_then(|v| v.as_str())) {
                self.mark_writable(ws, Path::new(src));
            }
        }
    }

    /// Whether the Workspace still exists: `None` when the database cannot
    /// tell (so nothing is removed on a read error).
    fn workspace_exists(&self, workspace_id: &str) -> Option<bool> {
        let conn = self.db().conn.lock().unwrap();
        match conn.query_row("SELECT 1 FROM workspaces WHERE id = ?1", [workspace_id], |_| Ok(())) {
            Ok(()) => Some(true),
            Err(rusqlite::Error::QueryReturnedNoRows) => Some(false),
            Err(_) => None,
        }
    }

    /// A container pane's path as the Host knows it (the same path except on
    /// Windows); `None` when the container is not ready or the path is
    /// outside the Workspace folder.
    pub fn host_path(&self, workspace_id: &str, container_path: &str) -> Option<String> {
        self.exec_target(workspace_id).ok().flatten()?.path_map.to_host(container_path)
    }

    /// The hook server's loopback port, once it listens.
    pub fn set_hook_port(&self, port: u16) {
        *self.inner.hook_port.lock().unwrap() = Some(port);
    }

    pub(crate) fn db(&self) -> &WorkspaceStore {
        &self.inner.db
    }

    /// The **Container owner** of `ws`'s container (ADR-0084): whose record,
    /// state and Docker things it uses. `ws` itself unless it is a member.
    pub fn owner(&self, ws: &str) -> String {
        self.db().container_owner(ws).unwrap_or_else(|_| ws.to_string())
    }

    /// Every Workspace of `ws`'s container, the owner first.
    pub fn group(&self, ws: &str) -> Vec<String> {
        self.db().container_group(ws).unwrap_or_else(|_| vec![ws.to_string()])
    }

    /// The folders `owner`'s container mounts: every member's that exists,
    /// and (shared) their default worktree folders, made here if missing.
    fn plan(&self, owner: &str) -> Vec<crate::container_paths::PathMap> {
        use crate::container_paths as cp;
        let folders: Vec<cp::MemberFolder> = self
            .group(owner)
            .iter()
            .filter_map(|m| self.facts(m).ok())
            .filter(|f| {
                let ok = Path::new(&f.root).is_dir() && mount_value_ok(&f.root);
                if !ok {
                    log::warn!("[container] {} is left out of {owner}'s container: its folder is missing or cannot be mounted", f.name);
                }
                ok
            })
            .map(|f| cp::MemberFolder { git: Path::new(&f.root).join(".git").exists(), root: f.root, name: f.name })
            .collect();
        let mounts = cp::plan_mounts(&folders, cfg!(windows));
        for dir in cp::worktree_folders(&mounts, &folders) {
            if let Err(e) = std::fs::create_dir_all(&dir) {
                log::warn!("[container] cannot make the worktree folder {dir}: {e}");
            }
        }
        mounts.into_iter().filter(|m| Path::new(&m.host_root).is_dir()).collect()
    }

    /// What the Docker names of `owner`'s container come from.
    fn key_of(&self, owner: &str) -> String {
        self.row(owner).key().to_string()
    }

    fn facts(&self, workspace_id: &str) -> Result<WsFacts, AbundioError> {
        let conn = self.db().conn.lock().unwrap();
        conn.query_row(
            "SELECT name, root_folder, profile_id FROM workspaces WHERE id = ?1",
            [workspace_id],
            |r| Ok(WsFacts { name: r.get(0)?, root: r.get(1)?, profile_id: r.get(2)? }),
        )
        .map_err(|_| AbundioError::NotFound(format!("Workspace {workspace_id}")))
    }

    fn row(&self, workspace_id: &str) -> ContainerRow {
        self.db()
            .container_row(workspace_id)
            .ok()
            .flatten()
            .unwrap_or(ContainerRow { workspace_id: workspace_id.to_string(), ..Default::default() })
    }

    /// The Docker a new container is made on: the Host's Docker context
    /// setting, else the **Automatic context**.
    fn docker_in_use(&self) -> Result<Arc<dyn Docker>, String> {
        if let Some(d) = &self.inner.cfg.docker {
            return Ok(d.clone());
        }
        let bin = crate::docker::find_docker()
            .ok_or_else(|| "Docker is not installed on this computer (no `docker` command found).".to_string())?;
        let contexts = crate::docker::list_contexts(&bin)?;
        let ctx = self.context_in_use(&contexts)?;
        Ok(Arc::new(DockerCli { bin, context: ctx.name }))
    }

    /// The context a new container is made on (see `docker_in_use`).
    fn context_in_use(&self, contexts: &[DockerContext]) -> Result<DockerContext, String> {
        let setting = crate::host_settings::get(self.db()).ok().flatten().and_then(|s| s.docker_context);
        match setting {
            Some(name) => crate::docker::pick_context(contexts, Some(&name), None),
            None => self.automatic_context(contexts),
        }
    }

    /// The name of the context a new container is made on, without asking
    /// Docker: the setting, else the Automatic context picked before.
    fn context_in_use_name(&self) -> Option<String> {
        crate::host_settings::get(self.db())
            .ok()
            .flatten()
            .and_then(|s| s.docker_context)
            .or_else(|| self.db().get_setting(AUTOMATIC_CONTEXT_KEY).ok().flatten())
    }

    /// The Docker of the container `owner` owns: on the **Container's
    /// context** (ADR-0085), recorded here the first time one is needed.
    /// Refused when that context is gone or not on this Host: the container
    /// never moves by itself.
    fn docker_for(&self, workspace_id: &str) -> Result<Arc<dyn Docker>, String> {
        let owner = self.owner(workspace_id);
        let (ctx, unknown) = self.db().container_context(&owner).unwrap_or((None, false));
        self.docker_on(&owner, ctx, unknown, true)
    }

    /// `docker_for` from a context read earlier (a record already deleted);
    /// `record`: write what was found back to `owner`'s record.
    fn docker_on(&self, owner: &str, ctx: Option<String>, unknown: bool, record: bool) -> Result<Arc<dyn Docker>, String> {
        if let Some(d) = &self.inner.cfg.docker {
            if let Some(list) = &self.inner.cfg.contexts {
                self.context_for(owner, list, ctx, unknown, record, &|_| Lookup::HasNot)?;
            }
            return Ok(d.clone());
        }
        let bin = crate::docker::find_docker()
            .ok_or_else(|| "Docker is not installed on this computer (no `docker` command found).".to_string())?;
        let contexts = crate::docker::list_contexts(&bin)?;
        let key = self.key_of(owner);
        let container = self.row(owner).container;
        let has_it = |c: &DockerContext| {
            let docker = DockerCli { bin: bin.clone(), context: c.name.clone() };
            let ask = |args: &[&str]| match docker.run_within(&s(args), LOOKUP_LIMIT) {
                Some(out) if out.ok => Lookup::Has,
                // Docker answered: no such volume or container there.
                Some(out) if out.stderr.to_ascii_lowercase().contains("no such") => Lookup::HasNot,
                // Its engine is stopped, stuck or unreachable.
                _ => Lookup::NoAnswer,
            };
            let home = ask(&["volume", "inspect", &home_volume(&key)]);
            match (home, container.as_deref()) {
                (Lookup::Has, _) | (_, None) => home,
                (_, Some(n)) => match ask(&["container", "inspect", n]) {
                    Lookup::HasNot => home,
                    other => other,
                },
            }
        };
        let name = self.context_for(owner, &contexts, ctx, unknown, record, &has_it)?;
        Ok(Arc::new(DockerCli { bin, context: name }))
    }

    /// Which context `owner`'s container is on (`docker_on`), from the
    /// listed `contexts`; `has_it` asks one context whether the container (or
    /// its home folder) is there, for one from before contexts were recorded.
    fn context_for(
        &self,
        owner: &str,
        contexts: &[DockerContext],
        ctx: Option<String>,
        unknown: bool,
        record: bool,
        has_it: &dyn Fn(&DockerContext) -> Lookup,
    ) -> Result<String, String> {
        if let Some(name) = ctx {
            let reset_to = self.context_in_use(contexts).map(|c| format!(" on \u{201c}{}\u{201d}", c.name)).unwrap_or_default();
            return match contexts.iter().find(|c| c.name == name) {
                None => Err(format!(
                    "This container is on the Docker context \u{201c}{name}\u{201d}, which no longer exists. \
                     Reset container to make it again{reset_to}."
                )),
                Some(c) if !c.local => Err(format!(
                    "This container is on the Docker context \u{201c}{name}\u{201d}, which now runs on another machine ({}). \
                     Reset container to make it again{reset_to}.",
                    c.endpoint
                )),
                Some(_) => Ok(name),
            };
        }
        let in_use = self.context_in_use(contexts)?;
        let mut sure = true;
        let name = if unknown {
            // The one in use first, then the other local ones.
            let mut order: Vec<&DockerContext> = contexts.iter().filter(|c| c.local && c.name == in_use.name).collect();
            order.extend(contexts.iter().filter(|c| c.local && c.name != in_use.name));
            let mut found = None;
            for c in order {
                match has_it(c) {
                    Lookup::Has => {
                        found = Some(c.name.clone());
                        break;
                    }
                    Lookup::HasNot => {}
                    Lookup::NoAnswer => {
                        log::info!("[container] Docker context {} did not answer while looking for {owner}'s container", c.name);
                        sure = false;
                    }
                }
            }
            match found {
                Some(name) => {
                    sure = true;
                    name
                }
                None => in_use.name,
            }
        } else {
            in_use.name
        };
        // Not found, but a context gave no answer: the container may be
        // there, so nothing is recorded and it is looked for again next time.
        if record && sure {
            if let Err(e) = self.db().set_container_context(owner, Some(&name)) {
                log::warn!("[container] cannot record {owner}'s Docker context: {e}");
            }
        }
        Ok(name)
    }

    /// The **Automatic context**, remembered on this Host once picked
    /// (`docker::automatic_context`).
    fn automatic_context(&self, contexts: &[DockerContext]) -> Result<DockerContext, String> {
        let remembered = self.db().get_setting(AUTOMATIC_CONTEXT_KEY).ok().flatten();
        let ctx = crate::docker::automatic_context(contexts, remembered.as_deref())?;
        if remembered.as_deref() != Some(ctx.name.as_str()) {
            if let Err(e) = self.db().set_setting(AUTOMATIC_CONTEXT_KEY, &ctx.name) {
                log::warn!("[container] cannot remember the Docker context: {e}");
            }
        }
        Ok(ctx)
    }

    fn docker_installed(&self) -> bool {
        self.inner.cfg.docker.is_some() || crate::docker::find_docker().is_some()
    }

    /// Whether this Host can run containers right now.
    pub fn docker_check(&self) -> DockerCheck {
        if !self.docker_installed() {
            return DockerCheck { installed: false, running: false, message: Some(DOCKER_MISSING.into()) };
        }
        let docker = match self.docker_in_use() {
            Ok(d) => d,
            Err(m) => return DockerCheck { installed: true, running: false, message: Some(m) },
        };
        let out = docker.run(&s(&["info", "--format", "{{.ServerVersion}}"]), &[], None);
        if out.ok {
            DockerCheck { installed: true, running: true, message: None }
        } else {
            DockerCheck {
                installed: true,
                running: false,
                message: Some(format!(
                    "Docker isn't running. Start Docker Desktop, Colima or OrbStack before opening this workspace. ({})",
                    first_line(&out.stderr)
                )),
            }
        }
    }

    /// Every Docker context, for Settings ▸ Containers.
    /// `automatic` marks the **Automatic context**, which is then remembered:
    /// what the picker shows is what is used.
    pub fn docker_contexts(&self) -> Result<Vec<DockerContext>, AbundioError> {
        let bin = crate::docker::find_docker()
            .ok_or_else(|| AbundioError::NotFound("Docker is not installed on this computer".into()))?;
        let mut contexts = crate::docker::list_contexts(&bin).map_err(AbundioError::InvalidOperation)?;
        if let Ok(auto) = self.automatic_context(&contexts) {
            for c in contexts.iter_mut() {
                c.automatic = c.name == auto.name;
            }
        }
        Ok(contexts)
    }

    /// Which containers are on which context, for Settings ▸ Containers'
    /// note (ADR-0085).
    pub fn context_usage(&self) -> Result<ContextUsage, AbundioError> {
        Ok(ContextUsage {
            in_use: self.context_in_use_name(),
            containers: self
                .db()
                .container_contexts()?
                .into_iter()
                .map(|(workspace, context)| ContextUse { workspace, context })
                .collect(),
        })
    }

    /// The Dockerfiles the Workspace's container was built from, in build
    /// order; empty for a container made before they were recorded.
    pub fn dockerfiles(&self, workspace_id: &str) -> Vec<UsedDockerfile> {
        let workspace_id = &self.owner(workspace_id);
        std::fs::read_to_string(build_dir_of(&self.key_of(workspace_id)).join(USED_DOCKERFILES))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    // ── State ──

    pub fn info(&self, member: &str) -> ContainerInfo {
        let own_row = self.row(member);
        let members = if own_row.enabled { self.group(member) } else { vec![member.to_string()] };
        let owner = members[0].clone();
        let workspace_id = owner.as_str();
        let row = if owner == member { own_row.clone() } else { self.row(workspace_id) };
        // A Profile container is always built from the Default image.
        let profile_container = own_row.enabled && self.profile_of_key(row.key()).is_some();
        let own_setup_unused = (owner != member || profile_container)
            && self.folder_of(member).is_some_and(|root| crate::devcontainer::find(Path::new(&root)).is_some());
        let needs_restart = owner != member && !self.mounted_in_target(&owner, member);
        let own = self.db().container_firewall(workspace_id).ok().flatten();
        let ports = self.db().container_ports(workspace_id).unwrap_or_default();
        let states = self.inner.states.lock().unwrap();
        let st = states.get(workspace_id);
        let phase = if !own_row.enabled {
            Phase::Off
        } else {
            st.and_then(|s| s.phase).unwrap_or(Phase::Stopped)
        };
        ContainerInfo {
            workspace_id: member.to_string(),
            enabled: own_row.enabled,
            phase,
            container: row.container.clone(),
            source: row.source,
            image: row.image.clone(),
            newer_image: st.is_some_and(|s| s.newer_image),
            message: st.and_then(|s| s.message.clone()),
            copy_skills: row.copy_skills,
            copy_mcp: row.copy_mcp,
            mcp: if row.copy_mcp { st.and_then(|s| s.mcp.clone()) } else { None },
            forwards: st.map(|s| s.forwards.clone()).unwrap_or_default(),
            agents_updating: st.is_some_and(|s| s.agents_updating),
            agents_message: st.and_then(|s| s.agents_message.clone()),
            firewall: own.clone().unwrap_or_else(|| self.db().default_firewall().unwrap_or_default()),
            firewall_own: own.is_some(),
            firewall_agents: self.agents_in_order(),
            port_policy: ports.policy,
            ports: st
                .map(|s| s.ports_seen.iter().map(|p| PortState { port: *p, forwarded: ports.forwarded(*p) }).collect())
                .unwrap_or_default(),
            owner_id: owner.clone(),
            group_key: row.key().to_string(),
            members,
            needs_restart,
            own_setup_unused,
            docker_context: if own_row.enabled {
                self.db().container_context(workspace_id).ok().and_then(|c| c.0)
            } else {
                None
            },
            context_in_use: self.context_in_use_name(),
            profile_container,
        }
    }

    /// Whether `member`'s folder is mounted in `owner`'s running container
    /// (true when it is not running: it is made with it when it starts).
    fn mounted_in_target(&self, owner: &str, member: &str) -> bool {
        let target = self.inner.states.lock().unwrap().get(owner).and_then(|s| s.target.clone());
        let Some(target) = target else { return true };
        self.folder_of(member).is_some_and(|root| map_within(&target.mounts, &root).is_some())
    }

    /// Tell every Window of every Workspace in `ws`'s container.
    fn changed(&self, ws: &str) {
        for m in self.group(ws) {
            self.inner.events.broadcast("container-changed", self.info(&m));
        }
    }

    fn set_phase(&self, workspace_id: &str, phase: Phase, message: Option<String>) {
        {
            let mut states = self.inner.states.lock().unwrap();
            let st = states.entry(workspace_id.to_string()).or_default();
            st.phase = Some(phase);
            st.message = message;
            if phase != Phase::Ready {
                st.target = None;
            }
        }
        self.changed(workspace_id);
    }

    fn log(&self, workspace_id: &str, line: &str) {
        {
            let mut states = self.inner.states.lock().unwrap();
            let st = states.entry(workspace_id.to_string()).or_default();
            st.log.push_back(line.to_string());
            while st.log.len() > LOG_LINES {
                st.log.pop_front();
            }
        }
        for m in self.group(workspace_id) {
            self.inner.events.broadcast("container-log", serde_json::json!({ "workspaceId": m, "line": line }));
        }
    }

    pub fn log_lines(&self, workspace_id: &str) -> Vec<String> {
        let workspace_id = &self.owner(workspace_id);
        self.inner.states.lock().unwrap().get(workspace_id).map(|s| s.log.iter().cloned().collect()).unwrap_or_default()
    }

    fn set_forwards(&self, workspace_id: &str, forwards: Vec<Forward>) {
        {
            let mut states = self.inner.states.lock().unwrap();
            states.entry(workspace_id.to_string()).or_default().forwards = forwards;
        }
        self.changed(workspace_id);
    }

    /// The ports programs in `ws`'s container listen on now.
    fn ports_seen(&self, ws: &str, mut ports: Vec<u16>, opener: Arc<dyn crate::port_forward::StreamOpener>) {
        ports.sort_unstable();
        ports.dedup();
        let asked: Vec<u16> = {
            let settings = self.db().container_ports(ws).unwrap_or_default();
            let mut states = self.inner.states.lock().unwrap();
            let st = states.entry(ws.to_string()).or_default();
            let new: Vec<u16> = ports.iter().copied().filter(|p| !st.ports_seen.contains(p)).collect();
            st.ports_seen = ports;
            st.port_opener = Some(opener);
            new.into_iter().filter(|p| settings.forwarded(*p).is_none()).collect()
        };
        for port in asked {
            for m in self.group(ws) {
                self.inner.events.broadcast("container-port-ask", serde_json::json!({ "workspaceId": m, "port": port }));
            }
        }
        self.apply_ports(ws);
    }

    /// Forward the ports seen that are switched on; close the others, with
    /// their open connections.
    fn apply_ports(&self, ws: &str) {
        let settings = self.db().container_ports(ws).unwrap_or_default();
        let (on, opener) = {
            let states = self.inner.states.lock().unwrap();
            let Some(st) = states.get(ws) else { return };
            let on: Vec<u16> = st.ports_seen.iter().copied().filter(|p| settings.forwarded(*p) == Some(true)).collect();
            (on, st.port_opener.clone())
        };
        if self.inner.cfg.local_forwards {
            match opener {
                Some(opener) => self.inner.forwards.set_ports(ws, on, opener),
                None => self.inner.forwards.stop(ws),
            }
            // A switch alone changes no listener: say so anyway.
            self.changed(ws);
        } else {
            self.set_forwards(ws, on.into_iter().map(|p| Forward { container_port: p, local_port: 0 }).collect());
        }
    }

    /// Switch one Port forward on or off (the user's choice, remembered).
    pub fn set_port(&self, member: &str, port: u16, forwarded: bool) -> Result<ContainerInfo, AbundioError> {
        let ws = &self.owner(member);
        if port == 0 {
            return Err(AbundioError::InvalidOperation("port 0 is not a port".into()));
        }
        let mut settings = self.db().container_ports(ws)?;
        settings.choices.insert(port, forwarded);
        self.db().set_container_ports(ws, &settings)?;
        self.port_answered(ws, port);
        self.apply_ports(ws);
        Ok(self.info(member))
    }

    /// Forget a port's switch: the Port policy decides again (Not now).
    pub fn forget_port(&self, member: &str, port: u16) -> Result<ContainerInfo, AbundioError> {
        let ws = &self.owner(member);
        let mut settings = self.db().container_ports(ws)?;
        settings.choices.remove(&port);
        self.db().set_container_ports(ws, &settings)?;
        self.port_answered(ws, port);
        self.apply_ports(ws);
        Ok(self.info(member))
    }

    /// A port's ask is answered, for every Workspace of the container.
    fn port_answered(&self, ws: &str, port: u16) {
        for m in self.group(ws) {
            self.inner.events.broadcast("container-port-answered", serde_json::json!({ "workspaceId": m, "port": port }));
        }
    }

    /// What `ws` does with a port it has not seen before.
    pub fn set_port_policy(&self, member: &str, policy: crate::container_store::PortPolicy) -> Result<ContainerInfo, AbundioError> {
        let ws = &self.owner(member);
        let mut settings = self.db().container_ports(ws)?;
        settings.policy = policy;
        self.db().set_container_ports(ws, &settings)?;
        self.apply_ports(ws);
        Ok(self.info(member))
    }

    /// Give `ws` its own **Container firewall**, or (`None`) the Host's
    /// default again. A running container gets it at once.
    pub fn set_firewall(
        &self,
        member: &str,
        firewall: Option<crate::container_firewall::Firewall>,
    ) -> Result<ContainerInfo, AbundioError> {
        let ws = &self.owner(member);
        let firewall = firewall.map(|f| f.normalized()).transpose().map_err(AbundioError::InvalidOperation)?;
        self.db().set_container_firewall(ws, firewall.as_ref())?;
        self.refence_soon(ws);
        let info = self.info(member);
        self.changed(ws);
        Ok(info)
    }

    /// The Host's default Container firewall.
    pub fn default_firewall(&self) -> Result<crate::container_firewall::Firewall, AbundioError> {
        self.db().default_firewall()
    }

    /// Change the Host's default; every running container that uses it
    /// gets it at once.
    pub fn set_default_firewall(
        &self,
        firewall: crate::container_firewall::Firewall,
    ) -> Result<crate::container_firewall::Firewall, AbundioError> {
        let firewall = firewall.normalized().map_err(AbundioError::InvalidOperation)?;
        self.db().set_default_firewall(&firewall)?;
        for row in self.db().container_rows().unwrap_or_default() {
            if row.enabled && row.shares_with.is_none() && self.db().container_firewall(&row.workspace_id).ok().flatten().is_none() {
                self.refence_soon(&row.workspace_id);
                self.changed(&row.workspace_id);
            }
        }
        self.inner.events.broadcast("container-default-firewall-changed", &firewall);
        Ok(firewall)
    }

    /// The Host's Agent switches changed: an Allow list lets in the sites of
    /// the Agents switched on, so every running container behind one gets
    /// its fence again.
    pub fn agents_changed(&self) {
        for row in self.db().container_rows().unwrap_or_default() {
            if row.enabled && row.shares_with.is_none() && self.firewall_of(&row.workspace_id).mode == crate::container_firewall::FirewallMode::Allow {
                self.refence_soon(&row.workspace_id);
                self.changed(&row.workspace_id);
            }
        }
    }

    /// Set a running container's fence again, off the caller's thread. If
    /// it cannot be set, the fence is left closed (its script fails before
    /// opening) and the container is stopped.
    ///
    /// A container still being prepared is only told: it sets its fence
    /// again once Ready if this came after its fence read the rules.
    fn refence_soon(&self, ws: &str) {
        let (ctx, generation) = {
            let mut states = self.inner.states.lock().unwrap();
            let Some(st) = states.get_mut(ws) else { return };
            st.fence_wanted += 1;
            match st.phase {
                Some(Phase::Ready) => (st.fence_ctx.clone(), st.generation),
                _ => return,
            }
        };
        let Some(ctx) = ctx else { return };
        let me = self.clone();
        let ws = ws.to_string();
        let _ = std::thread::Builder::new().name("container-refence".into()).spawn(move || {
            let Ok(docker) = me.docker_for(&ws) else { return };
            let _guard = me.inner.refence.lock().unwrap();
            // Stopped since, or a fence set meanwhile already read this change.
            if me.inner.states.lock().unwrap().get(&ws).is_none_or(|st| st.generation != generation || st.fence_done >= st.fence_wanted) {
                return;
            }
            match me.fence(&*docker, &ws, ctx) {
                Ok(()) => me.changed(&ws),
                Err(e) => {
                    me.log(&ws, &format!("abundio: the firewall could not be changed, so the container was stopped: {e}"));
                    me.stop_now(&ws);
                    me.set_phase(&ws, Phase::Failed, Some(format!("The firewall could not be changed: {e}")));
                }
            }
        });
    }

    // ── Switching ──

    /// Switch a Workspace to run in a container, or back. Switching off
    /// stops its container (kept, for switching back).
    pub fn set_enabled(&self, workspace_id: &str, enabled: bool) -> Result<ContainerInfo, AbundioError> {
        let facts = self.facts(workspace_id)?;
        if self.is_orchestrator(workspace_id) {
            return Err(AbundioError::InvalidOperation("the Orchestrator workspace never runs in a container".into()));
        }
        let _ = facts;
        let mut row = self.row(workspace_id);
        if row.enabled == enabled {
            return Ok(self.info(workspace_id));
        }
        // Switched off, it leaves its Shared container first (ADR-0084): a
        // member just goes, an owner hands the container on.
        if !enabled && (row.shares_with.is_some() || !self.group(workspace_id)[1..].is_empty()) {
            self.leave(workspace_id)?;
            row = self.row(workspace_id);
        } else if !enabled && self.lone_profile_owner(workspace_id) {
            // The Profile container stays, parked, for the next Workspace
            // (ADR-0086).
            self.park(workspace_id, false)?;
            row = self.row(workspace_id);
        }
        row.enabled = enabled;
        self.db().put_container_row(&row)?;
        // Untrusted code gets no port on this computer's localhost unasked:
        // a Workspace switched to a container starts on Ask me.
        if enabled && !self.db().container_ports_stored(workspace_id)? {
            let ports = crate::container_store::PortSettings { policy: crate::container_store::PortPolicy::Ask, ..Default::default() };
            self.db().set_container_ports(workspace_id, &ports)?;
        }
        if !enabled {
            self.inner.open.lock().unwrap().remove(workspace_id);
            self.stop_now(workspace_id);
        } else {
            self.set_phase(workspace_id, Phase::Stopped, None);
        }
        self.changed(workspace_id);
        Ok(self.info(workspace_id))
    }

    /// A Workspace's folder, as recorded.
    pub fn folder_of(&self, workspace_id: &str) -> Option<String> {
        self.facts(workspace_id).ok().map(|f| f.root)
    }

    /// The Workspace's folder changed. Its container mounts the old one, so
    /// a running one is stopped and prepared again, which makes it anew for
    /// the new folder (one that is not running is made anew when it next
    /// starts). For a **Shared container**, every member's panes restart.
    pub fn folder_changed(&self, workspace_id: &str) {
        if !self.db().container_enabled(workspace_id).unwrap_or(false) {
            return;
        }
        let owner = self.owner(workspace_id);
        let live = {
            let states = self.inner.states.lock().unwrap();
            states.get(&owner).is_some_and(|s| matches!(s.phase, Some(Phase::Ready) | Some(Phase::Preparing)))
        };
        if live {
            self.stop_now(&owner);
            let _ = self.prepare_owner(&owner);
        }
    }

    fn is_orchestrator(&self, workspace_id: &str) -> bool {
        let conn = self.db().conn.lock().unwrap();
        conn.query_row("SELECT kind FROM workspaces WHERE id = ?1", [workspace_id], |r| r.get::<_, String>(0))
            .map(|k| k == "orchestrator")
            .unwrap_or(false)
    }

    /// A new worktree Workspace of a Container workspace is one too, with a
    /// container of its own (`made_by`: the Workspace whose Agent made it,
    /// ADR-0072), or, when that Workspace's container is a **Shared
    /// container**, in that container (ADR-0084).
    ///
    /// Made by a Container workspace's Agent, it is always one, whatever the
    /// primary is: else that Agent would start on the Host, outside any
    /// container (ABIO-16 security review). One the user switched off is
    /// refused, never started.
    ///
    /// It takes the **Container firewall** and port choices of the Workspace
    /// whose Agent made it (else of `from_workspace_id`): an Agent fenced by
    /// an Allow list must not get an Open container by making a worktree.
    /// An existing Workspace with another firewall is refused to that Agent.
    ///
    /// An Agent's worktree joins a Shared container only where the running
    /// container already sees its folder: one elsewhere would restart the
    /// container under that Agent, so it is refused.
    pub fn inherit(&self, new_workspace_id: &str, from_workspace_id: &str, made_by: Option<&str>) -> Result<bool, AbundioError> {
        let maker_boxed = match made_by {
            Some(m) => self.db().container_enabled(m)?,
            None => false,
        };
        if !maker_boxed && !self.db().container_enabled(from_workspace_id)? {
            return Ok(false);
        }
        // A Workspace that already has a record (an existing worktree added
        // again) keeps it: its container, and the user's own switch.
        if let Some(row) = self.db().container_row(new_workspace_id)? {
            if maker_boxed && !row.enabled {
                return Err(AbundioError::InvalidOperation(
                    "that worktree's Workspace does not run in a container, so an Agent in a container cannot start there".into(),
                ));
            }
            if let (true, Some(maker)) = (maker_boxed, made_by) {
                let fw = |ws: &str| self.db().container_firewall(&self.owner(ws));
                if fw(new_workspace_id)? != fw(maker)? {
                    return Err(AbundioError::InvalidOperation(
                        "that worktree's Workspace has another firewall, so an Agent in a container cannot start there".into(),
                    ));
                }
            }
            return Ok(row.enabled);
        }
        let source = match made_by {
            Some(m) if maker_boxed => m,
            _ => from_workspace_id,
        };
        // Its maker's (or primary's) container is shared: the worktree joins it.
        let owner = self.owner(source);
        let shared = self.group(&owner).len() > 1 || self.profile_of_key(self.row(&owner).key()).is_some();
        if self.db().container_enabled(&owner)? && shared {
            if made_by.is_some() && !self.mounted_in_target(&owner, new_workspace_id) {
                return Err(AbundioError::InvalidOperation(
                    "the worktree's folder is outside the folders its shared container sees, and adding it would restart that container: make the worktree in the default worktree folder, or ask the user".into(),
                ));
            }
            self.db().put_container_row(&ContainerRow {
                workspace_id: new_workspace_id.to_string(),
                enabled: true,
                made_by: made_by.map(str::to_string),
                shares_with: Some(owner.clone()),
                ..Default::default()
            })?;
            shared_owners().insert(new_workspace_id.to_string(), owner.clone());
            self.changed(&owner);
            return Ok(true);
        }
        let firewall = self.db().container_firewall(&owner)?;
        let ports = self.db().container_ports(&owner)?;
        self.db().put_container_row(&ContainerRow {
            workspace_id: new_workspace_id.to_string(),
            enabled: true,
            made_by: made_by.map(str::to_string),
            ..Default::default()
        })?;
        self.db().set_container_firewall(new_workspace_id, firewall.as_ref())?;
        self.db().set_container_ports(new_workspace_id, &ports)?;
        self.changed(new_workspace_id);
        Ok(true)
    }

    // ── Pane spawn ──

    /// How a pane of this Workspace starts: `Ok(None)` for an ordinary
    /// Workspace, the container's target when it is ready, and a refusal
    /// otherwise (ADR-0071: never on the Host instead).
    pub fn exec_target(&self, workspace_id: &str) -> Result<Option<ExecTarget>, AbundioError> {
        if !self.db().container_enabled(workspace_id)? {
            return Ok(None);
        }
        let owner = self.owner(workspace_id);
        let states = self.inner.states.lock().unwrap();
        let st = states.get(&owner);
        match st.and_then(|s| s.target.clone()) {
            Some(mut t) => {
                drop(states);
                // Every pane starts in, and maps through, its own Workspace's
                // folder: a member's, and an owner's after a hand-over (the
                // target was made for the old owner).
                let root = self.folder_of(workspace_id).unwrap_or_default();
                match map_within(&t.mounts, &root) {
                    Some(m) => t.path_map = m,
                    None if owner != workspace_id || t.mounts.len() > 1 => {
                        return Err(AbundioError::ContainerUnavailable(
                            "its shared container was made before this Workspace joined: restart the container to add its folder".into(),
                        ));
                    }
                    None => {}
                }
                self.check_alive_soon(&owner);
                Ok(Some(t))
            }
            None => {
                let why = match st.and_then(|s| s.phase) {
                    Some(Phase::Preparing) => "it is still being prepared".to_string(),
                    Some(Phase::Failed) => st.and_then(|s| s.message.clone()).unwrap_or_else(|| "its build failed".into()),
                    Some(Phase::DockerUnavailable) => {
                        st.and_then(|s| s.message.clone()).unwrap_or_else(|| "Docker isn't running".into())
                    }
                    Some(Phase::DockerMissing) => DOCKER_MISSING.to_string(),
                    _ => "it is not running".to_string(),
                };
                Err(AbundioError::ContainerUnavailable(why))
            }
        }
    }

    /// Ask the `abundio-server` inside a Container workspace for a Turn's
    /// tokens (`turn_tokens.rs`), as the panes' user. `None` for an ordinary
    /// Workspace. Runs `docker exec`: never on a command's thread.
    pub fn turn_tokens(&self, workspace_id: &str, ask: &str) -> Result<Option<String>, String> {
        let Some(target) = self.exec_target(workspace_id).map_err(|e| e.to_string())? else { return Ok(None) };
        let docker = self.docker_for(workspace_id)?;
        let args = s(&["exec", "-i", "-u", &target.user, &target.container, SERVER_BIN, "turn-tokens"]);
        let out = docker.run(&args, &[], Some(ask.as_bytes()));
        if out.ok { Ok(Some(out.stdout)) } else { Err(first_line(&out.stderr)) }
    }

    /// Save a handed-off image in the container's **Pasted image cache**
    /// (`<home>/.abundio/pasted-images/`), as the container user, and answer
    /// with the path inside. `Ok(None)` for an ordinary Workspace. A
    /// container that is not ready refuses with
    /// `E_PASTED_IMAGE_CONTAINER_NOT_READY` and writes nothing. Runs
    /// `docker exec`: never on a command's thread.
    pub fn save_pasted_image(&self, workspace_id: &str, png: &[u8]) -> Result<Option<String>, AbundioError> {
        use crate::pasted_images::{coded, container_dir, container_home, file_name, CONTAINER_SCRIPT, E_CONTAINER_NOT_READY, E_SAVE_FAILED};
        let target = match self.exec_target(workspace_id) {
            Ok(None) => return Ok(None),
            Ok(Some(t)) => t,
            Err(AbundioError::ContainerUnavailable(why)) => return Err(coded(E_CONTAINER_NOT_READY, why)),
            Err(e) => return Err(coded(E_SAVE_FAILED, e)),
        };
        let docker = self.docker_for(workspace_id).map_err(|e| coded(E_CONTAINER_NOT_READY, e))?;
        let probe = docker.run(&s(&["exec", "-u", &target.user, &target.container, "sh", "-c", "printf %s \"$HOME\""]), &[], None);
        if !probe.ok {
            return Err(coded(E_CONTAINER_NOT_READY, first_line(&probe.stderr)));
        }
        let home = container_home(&probe.stdout)?;
        let path = format!("{}/{}", container_dir(&home), file_name(png));
        let out = docker.run(
            &s(&["exec", "-i", "-u", &target.user, &target.container, "sh", "-c", CONTAINER_SCRIPT, "sh", &path]),
            &[],
            Some(png),
        );
        if !out.ok {
            return Err(coded(E_SAVE_FAILED, first_line(&out.stderr)));
        }
        Ok(Some(path))
    }

    // ── Prepare ──

    /// Make and start a Workspace's container, in the background. Answers at
    /// once; `container-changed` tells how it went.
    ///
    /// For a **Shared container** (ADR-0084), `workspace_id` counts as open
    /// until [`Containers::stop`]: the container runs while any member is.
    pub fn prepare(&self, workspace_id: &str) -> Result<ContainerInfo, AbundioError> {
        if !self.db().container_enabled(workspace_id)? {
            return Ok(self.info(workspace_id));
        }
        let owner = self.owner(workspace_id);
        self.inner.open.lock().unwrap().entry(owner.clone()).or_default().insert(workspace_id.to_string());
        self.prepare_owner(&owner)?;
        Ok(self.info(workspace_id))
    }

    /// Make and start `workspace_id`'s own container (an owner's).
    fn prepare_owner(&self, workspace_id: &str) -> Result<ContainerInfo, AbundioError> {
        if !self.db().container_enabled(workspace_id)? {
            return Ok(self.info(workspace_id));
        }
        let generation = {
            let mut states = self.inner.states.lock().unwrap();
            let st = states.entry(workspace_id.to_string()).or_default();
            match st.busy {
                // A stop, Reset or removal cancelled the one in flight: it
                // starts this one when it ends.
                Some(g) if g != st.generation => {
                    st.prepare_again = true;
                    drop(states);
                    self.set_phase(workspace_id, Phase::Preparing, None);
                    return Ok(self.info(workspace_id));
                }
                Some(_) => {
                    drop(states);
                    return Ok(self.info(workspace_id));
                }
                None if st.phase == Some(Phase::Ready) => {
                    drop(states);
                    self.check_alive_soon(workspace_id);
                    return Ok(self.info(workspace_id));
                }
                None => {}
            }
            st.busy = Some(st.generation);
            st.prepare_again = false;
            st.log.clear();
            st.generation
        };
        self.set_phase(workspace_id, Phase::Preparing, None);
        let me = self.clone();
        let ws = workspace_id.to_string();
        std::thread::Builder::new()
            .name(format!("container-{}", short_id(&ws)))
            .spawn(move || {
                let result = me.prepare_now(&ws, generation);
                me.prepare_ended(&ws, generation, result);
            })
            .map_err(|e| {
                if let Some(st) = self.inner.states.lock().unwrap().get_mut(workspace_id) {
                    st.busy = None;
                }
                AbundioError::Io(e)
            })?;
        Ok(self.info(workspace_id))
    }

    /// A prepare that began under `generation` ended with `result`.
    fn prepare_ended(&self, ws: &str, generation: u64, result: Result<(), Fail>) {
        let (cancelled, again) = match self.inner.states.lock().unwrap().get_mut(ws) {
            Some(st) => {
                st.busy = None;
                (st.generation != generation, std::mem::take(&mut st.prepare_again))
            }
            None => (true, false),
        };
        if cancelled {
            // Whatever it ended with, a stop came since: say nothing,
            // and start the prepare asked meanwhile.
            if again {
                let _ = self.prepare_owner(ws);
            }
            return;
        }
        match result {
            Ok(()) | Err(Fail::Cancelled) => {}
            Err(Fail::Docker(m)) => {
                self.log(ws, &m);
                self.set_phase(ws, Phase::DockerUnavailable, Some(m));
            }
            Err(Fail::DockerMissing) => {
                self.log(ws, DOCKER_MISSING);
                self.set_phase(ws, Phase::DockerMissing, Some(DOCKER_MISSING.into()));
            }
            Err(Fail::Build(m)) => {
                self.log(ws, &format!("abundio: {m}"));
                self.set_phase(ws, Phase::Failed, Some(m));
            }
        }
    }

    fn generation(&self, ws: &str) -> u64 {
        self.inner.states.lock().unwrap().get(ws).map(|s| s.generation).unwrap_or(0)
    }

    /// A stop, Reset or removal came in since `generation`.
    fn cancelled(&self, ws: &str, generation: u64) -> bool {
        self.generation(ws) != generation
    }

    /// The server did not stop neatly last time (ADR-0101): a container it
    /// left running is stopped before it is used again, since an old Agent
    /// may still work in it. Before anything is prepared.
    pub fn after_crash(&self) {
        *self.inner.left_running.lock().unwrap() = Some(Default::default());
    }

    /// Stop `ws`'s container if the crashed server left it running: once,
    /// and only one this install made.
    fn stop_left_running(&self, docker: &dyn Docker, ws: &str) -> Result<(), Fail> {
        if !self.inner.left_running.lock().unwrap().as_ref().is_some_and(|done| !done.contains(ws)) {
            return Ok(());
        }
        if let Some(name) = self.row(ws).container {
            let format = "{{.State.Running}} {{index .Config.Labels \"dev.abundio.install\"}}";
            let out = docker.run(&s(&["container", "inspect", "--format", format, &name]), &[], None);
            if out.ok && out.stdout.trim() == format!("true {}", install_id()) {
                self.log(ws, "Stopping what still ran in the container from before the server restarted…");
                let stopped = docker.run(&s(&["stop", "-t", "3", &name]), &[], None);
                if !stopped.ok {
                    return Err(Fail::Build(format!("cannot stop {name}: {}", first_line(&stopped.stderr))));
                }
            }
        }
        if let Some(done) = self.inner.left_running.lock().unwrap().as_mut() {
            done.insert(ws.to_string());
        }
        Ok(())
    }

    fn prepare_now(&self, ws: &str, generation: u64) -> Result<(), Fail> {
        if !self.docker_installed() {
            return Err(Fail::DockerMissing);
        }
        let docker = self.docker_for(ws).map_err(Fail::Docker)?;
        let info = docker.run(&s(&["info", "--format", "{{json .}}"]), &[], None);
        if !info.ok {
            return Err(Fail::Docker(not_running_message(
                docker.context_name().as_deref(),
                self.context_in_use_name().as_deref(),
                &info.stderr,
            )));
        }
        self.stop_left_running(&*docker, ws)?;
        let engine: serde_json::Value = serde_json::from_str(info.stdout.trim()).unwrap_or_default();
        let arch = engine.get("Architecture").and_then(|v| v.as_str()).unwrap_or("x86_64").to_string();
        let os = engine.get("OperatingSystem").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let endpoint = docker.argv(&[]).join(" ");
        let native = engine_is_native(cfg!(target_os = "linux"), &os, &endpoint);

        let facts = self.facts(ws).map_err(|e| Fail::Build(e.to_string()))?;
        if !Path::new(&facts.root).is_dir() {
            return Err(Fail::Build(format!("the Workspace folder {} does not exist", facts.root)));
        }
        if facts.root.contains(',') {
            return Err(Fail::Build("a Workspace folder whose path has a comma cannot be mounted into a container".into()));
        }
        let mounts = self.plan(ws);
        for m in &mounts {
            self.remember_writable(ws, &m.host_root);
        }
        // This version's wrapper scripts, for a container made by an older one.
        container_integration_dir().map_err(Fail::Build)?;
        let mut row = self.row(ws);

        // Made once; started below, only once its fence holds (ADR-0074).
        let made = row.container.clone().filter(|name| {
            docker.run(&s(&["container", "inspect", "--format", "{{json .}}", name]), &[], None).ok
        });
        // One made for the folder the Workspace had before mounts that one:
        // make it again (its home folder stays).
        let made = match made {
            Some(name) => {
                let folder = docker
                    .run(&s(&["container", "inspect", "--format", FOLDER_LABEL_FORMAT, &name]), &[], None)
                    .stdout
                    .trim()
                    .to_string();
                let had = docker
                    .run(&s(&["container", "inspect", "--format", MOUNTS_LABEL_FORMAT, &name]), &[], None)
                    .stdout;
                let other_set = match parse_mounts_label(&had) {
                    Some(had) => !same_folders(&had, &mounts),
                    None => mounts.len() > 1,
                };
                if folder_moved(&folder, &facts.root) || other_set {
                    self.log(ws, &format!("The folders changed: making {name} again for {}…", folder_list(&mounts)));
                    let _ = docker.run(&s(&["rm", "-f", &name]), &[], None);
                    row.container = None;
                    self.db().put_container_row(&row).map_err(|e| Fail::Build(e.to_string()))?;
                    None
                } else {
                    self.remember_mounts(ws, &*docker, &name);
                    Some(name)
                }
            }
            None => None,
        };
        let post_create = if made.is_some() { None } else { self.create(&*docker, ws, &facts, &mounts, &arch, native, &mut row)? };
        let name = row.container.clone().unwrap_or_else(|| container_name(&self.key_of(ws)));
        if self.cancelled(ws, generation) {
            return Err(Fail::Cancelled);
        }
        let (hook_port, _) = self.hook_endpoint(&*docker, native)?;
        let fenced = {
            let _one_at_a_time = self.inner.refence.lock().unwrap();
            self.fence(&*docker, ws, FenceCtx { native, hook_port, arch: arch.clone() })
        };
        if let Err(m) = fenced {
            let _ = docker.run(&s(&["stop", "-t", "1", &name]), &[], None);
            return Err(Fail::Build(format!("the network fence could not be set, so the container was not started: {m}")));
        }
        self.log(ws, &format!("Starting container {name}…"));
        let started = docker.run(&s(&["start", &name]), &[], None);
        if !started.ok {
            return Err(Fail::Build(format!("cannot start {name}: {}", first_line(&started.stderr))));
        }
        let mount_root = docker
            .run(&s(&["container", "inspect", "--format", "{{index .Config.Labels \"dev.abundio.root\"}}", &name]), &[], None)
            .stdout
            .trim()
            .to_string();
        let made_mounts = parse_mounts_label(
            &docker.run(&s(&["container", "inspect", "--format", MOUNTS_LABEL_FORMAT, &name]), &[], None).stdout,
        );
        let mut path_map = crate::container_paths::PathMap::for_host(&facts.root, &facts.name, cfg!(windows));
        if mount_root.starts_with('/') {
            // Where it was mounted when made: a rename since does not move it.
            path_map.container_root = mount_root;
        }
        // Where each folder was mounted when made (one made before this
        // label mounts only the owner's).
        let mounts_made = made_mounts.unwrap_or_else(|| vec![path_map.clone()]);
        // The project's own first-run command, fenced like everything else.
        if let Some(cmd) = post_create {
            self.log(ws, "Running the project's postCreateCommand…");
            let user = self.user_of(&*docker, &name);
            let mut args = s(&["exec", "-u", &user, "-w", path_map.container_root(), &name]);
            args.extend(cmd);
            if let Err(Fail::Build(m)) = self.stream(&*docker, ws, &args) {
                self.log(ws, &format!("abundio: postCreateCommand failed: {m}"));
            }
        }
        // A newer Default image than the one this container was made from.
        let base = docker
            .run(&s(&["container", "inspect", "--format", "{{index .Config.Labels \"dev.abundio.base\"}}", &name]), &[], None)
            .stdout
            .trim()
            .to_string();
        let newer = row.source == Some(Source::Default)
            && !base.is_empty()
            && base != crate::container_image::default_image_tag(env!("CARGO_PKG_VERSION"));

        let user = self.user_of(&*docker, &name);
        let found = docker.run(&s(&["exec", &name, "sh", "-c", "command -v zsh; command -v bash"]), &[], None).stdout;
        let host_shell = crate::host_settings::get(self.db())
            .ok()
            .flatten()
            .and_then(|s| s.shell_path)
            .unwrap_or_else(crate::shell_env::default_shell);
        let shell = shell_inside(&host_shell, &found);
        let home = docker
            .run(&s(&["exec", "-u", &user, &name, "sh", "-c", "printf %s \"$HOME\""]), &[], None)
            .stdout
            .trim()
            .to_string();
        let home = if home.is_empty() { "/home/abundio".to_string() } else { home };

        let agents = self.enabled_agents();
        let files = ExecFiles { docker: docker.clone(), container: name.clone(), user: user.clone() };
        if let Err(e) = self.provision(ws, &files, &home, &agents) {
            self.log(ws, &format!("abundio: could not write Agent hooks inside: {e}"));
        }

        let target = ExecTarget {
            docker_argv: docker.argv(&[]),
            docker_env: docker.base_env(),
            container: name.clone(),
            user,
            shell,
            path_map,
            mounts: mounts_made,
            hook_host: HOOK_HOST.to_string(),
            hook_port,
            hook_token: issue_hook_token(ws),
        };
        let behind = {
            let mut states = self.inner.states.lock().unwrap();
            let st = states.entry(ws.to_string()).or_default();
            if st.generation != generation {
                // Stopped (closed, switched off, Reset) while it was made.
                drop(states);
                let _ = docker.run(&s(&["stop", "-t", "1", &name]), &[], None);
                return Err(Fail::Cancelled);
            }
            st.target = Some(target);
            st.newer_image = newer;
            st.home = Some(home.clone());
            // Ready in the same step as the generation check: a stop that
            // comes after sees Ready and undoes it; none can come between.
            st.phase = Some(Phase::Ready);
            st.message = None;
            // The firewall or the Agents changed after the fence read them.
            st.fence_done != st.fence_wanted
        };
        if behind {
            self.refence_soon(ws);
        }
        self.start_port_watch(ws, &*docker, &name, generation);
        self.log(ws, "Container ready.");
        self.changed(ws);
        // The Host's skills as they are now, so an update there reaches it.
        if row.copy_skills {
            if let Err(e) = self.copy_skills(ws) {
                self.log(ws, &format!("abundio: cannot copy your skills: {e}"));
            }
        }
        // Copied while switched on, removed once switched off.
        self.share_mcp(ws);
        Ok(())
    }

    /// Build the image and make the container (first open, after Reset).
    fn create(
        &self,
        docker: &dyn Docker,
        ws: &str,
        facts: &WsFacts,
        mounts: &[crate::container_paths::PathMap],
        arch: &str,
        native: bool,
        row: &mut ContainerRow,
    ) -> Result<Option<Vec<String>>, Fail> {
        use crate::container_image as img;
        let key = row.key().to_string();
        let short = short_id(&key);
        let version = env!("CARGO_PKG_VERSION");
        let build_dir = build_dir_of(&key);
        let make_build_dir =
            || std::fs::create_dir_all(&build_dir).map_err(|e| Fail::Build(format!("cannot make {}: {e}", build_dir.display())));
        // What it is built from, written as each step starts, so the
        // Container panel shows it even when that step fails.
        let mut used: Vec<UsedDockerfile> = Vec::new();
        let save_used = |used: &[UsedDockerfile]| -> Result<(), Fail> {
            make_build_dir()?;
            let text = serde_json::to_string_pretty(used).map_err(|e| Fail::Build(e.to_string()))?;
            std::fs::write(build_dir.join(USED_DOCKERFILES), text).map_err(|e| Fail::Build(e.to_string()))
        };
        let _ = std::fs::remove_file(build_dir.join(USED_DOCKERFILES));

        // The base: the project's dev container setup, else the Default
        // image; a **Profile container** always uses the Default image
        // (ADR-0086), whichever member owns it.
        let dc_path = if self.profile_of_key(&key).is_some() {
            None
        } else {
            crate::devcontainer::find(Path::new(&facts.root))
        };
        let parsed = dc_path.as_ref().map(|p| {
            std::fs::read_to_string(p)
                .map_err(|e| e.to_string())
                .and_then(|t| crate::devcontainer::parse(&t))
        });
        let dc = parsed.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        let choice = crate::devcontainer::choose(parsed.clone());
        for note in choice.notes() {
            self.log(ws, &format!("abundio: {note}"));
        }
        let default_tag = img::default_image_tag(version);

        // What the base is; a project's own is built below, with the Agent
        // layer.
        let mut project_build: Option<ProjectBuild> = None;
        let (base, source) = match &choice {
            crate::devcontainer::ImageSource::Project { .. } => {
                let dc = dc.clone().expect("a project source has a parsed file");
                if let Some(build) = &dc.build {
                    let (dockerfile, context) = crate::devcontainer::build_paths(dc_path.as_ref().unwrap(), build);
                    // The build context is sent to the builder whole: never a
                    // folder outside the Workspace (ADR-0072).
                    let root = std::fs::canonicalize(&facts.root).map_err(|e| Fail::Build(e.to_string()))?;
                    for (what, p) in [("build context", &context), ("Dockerfile", &dockerfile)] {
                        let real = std::fs::canonicalize(p)
                            .map_err(|_| Fail::Build(format!("the dev container's {what} {} does not exist", p.display())))?;
                        if !real.starts_with(&root) {
                            return Err(Fail::Build(format!(
                                "the dev container's {what} {} is outside the Workspace folder, so it is not built",
                                p.display()
                            )));
                        }
                    }
                    let tag = format!("abundio-proj-{short}:latest");
                    used.push(UsedDockerfile {
                        title: "The project's dev container".into(),
                        origin: Some(dockerfile.to_string_lossy().into_owned()),
                        image: tag.clone(),
                        text: std::fs::read_to_string(&dockerfile).unwrap_or_default(),
                    });
                    save_used(&used)?;
                    project_build = Some(ProjectBuild { tag: tag.clone(), dockerfile, context, root, args: build.args.clone() });
                    (tag, Source::Project)
                } else {
                    let image = dc.image.clone().unwrap_or_default();
                    used.push(UsedDockerfile {
                        title: "The project's image".into(),
                        origin: dc_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                        image: image.clone(),
                        text: String::new(),
                    });
                    save_used(&used)?;
                    (image, Source::Project)
                }
            }
            crate::devcontainer::ImageSource::Default { .. } => {
                used.push(UsedDockerfile {
                    title: "Abundio's Default image".into(),
                    origin: None,
                    image: default_tag.clone(),
                    text: img::DEFAULT_DOCKERFILE.to_string(),
                });
                save_used(&used)?;
                if !docker.run(&s(&["image", "inspect", &default_tag]), &[], None).ok {
                    self.log(ws, "Building Abundio's Default image (the first time takes a few minutes)…");
                    make_build_dir()?;
                    let file = build_dir.join("Dockerfile.default");
                    std::fs::write(&file, img::DEFAULT_DOCKERFILE).map_err(|e| Fail::Build(e.to_string()))?;
                    let mut args = s(&["build", "-t", &default_tag, "-f"]);
                    args.push(file.to_string_lossy().into_owned());
                    args.push(build_dir.to_string_lossy().into_owned());
                    self.stream(docker, ws, &args)?;
                }
                (default_tag.clone(), Source::Default)
            }
        };

        // Its network first: a project's own image is built on it, behind
        // the fence (ADR-0078).
        let net = network_name(&key);
        // IPv4 only: the fence is iptables, so an IPv6 route would pass it.
        // An engine may turn IPv6 on for every new network (Docker's
        // `default-network-opts`, Docker Desktop's setting), so it is turned
        // off here, and a network made with it is made again.
        if network_has_ipv6(docker, &net) {
            self.log(ws, &format!("The network {net} has IPv6, which the network fence does not cover: making it again without…"));
            let _ = docker.run(&s(&["network", "rm", &net]), &[], None);
        }
        if !docker.run(&s(&["network", "inspect", &net]), &[], None).ok {
            let made = docker.run(
                &s(&["network", "create", "--ipv6=false", "--label", &format!("dev.abundio.workspace={key}"), &net]),
                &[],
                None,
            );
            if !made.ok {
                return Err(Fail::Build(format!("cannot make network {net}: {}", first_line(&made.stderr))));
            }
        }
        let gateway = docker
            .run(&s(&["network", "inspect", "--format", GATEWAY_FORMAT, &net]), &[], None)
            .stdout
            .trim()
            .to_string();

        // Anything built from the project's image runs its code: fenced.
        let builder = match &choice {
            crate::devcontainer::ImageSource::Project { .. } => {
                let (hook_port, _) = self.hook_endpoint(docker, native)?;
                let fenced = {
                    let _one_at_a_time = self.inner.refence.lock().unwrap();
                    self.fence(docker, ws, FenceCtx { native, hook_port, arch: arch.to_string() })
                };
                if let Err(m) = fenced {
                    return Err(Fail::Build(format!("the network fence could not be set, so the project's image was not built: {m}")));
                }
                Some(self.fenced_builder(docker, ws, &net, &gateway))
            }
            crate::devcontainer::ImageSource::Default { .. } => None,
        };

        // The Agent layer on top: the user, sudo, and the Agents turned on.
        // In BuildKit it is built with the project's own image, which it
        // names by a stand-in: a builder of its own has no engine images.
        let (uid, gid) = host_ids();
        let layer_from = match (&builder, &project_build) {
            (Some(FencedBuilder::Kit(_)), Some(_)) => bake_base(&key),
            _ => base.clone(),
        };
        let plan = img::agent_layer_dockerfile(&img::LayerSpec {
            base_image: layer_from,
            uid,
            gid,
            user: dc.as_ref().and_then(|d| d.remote_user.clone()),
            agents: self.agents_in_order(),
            arch: img::Arch::from_docker(arch),
            agents_stamp: agents_stamp_at(chrono::Utc::now(), self.agents_asked()),
        });
        for (agent, why) in &plan.skipped {
            self.log(ws, &format!("abundio: {agent} is skipped: {why}"));
        }
        let layer_home = plan.home.clone();
        // On the Default image every Workspace with the same Agents shares one;
        // on a project's own image it is named after its Workspace.
        let layer = match source {
            Source::Default => img::shared_layer_tag(&plan.dockerfile),
            Source::Project => img::layer_tag(&hostname_for(&facts.name), &plan.dockerfile),
        };
        used.push(UsedDockerfile {
            title: "Agent layer".into(),
            origin: None,
            image: layer.clone(),
            text: plan.dockerfile.clone(),
        });
        save_used(&used)?;
        let file = build_dir.join("Dockerfile.layer");
        std::fs::write(&file, &plan.dockerfile).map_err(|e| Fail::Build(e.to_string()))?;
        match &builder {
            None => {
                self.log(ws, "Adding the Agent layer…");
                let mut args = s(&["build", "-t", &layer, "-f"]);
                args.push(file.to_string_lossy().into_owned());
                args.push(build_dir.to_string_lossy().into_owned());
                self.stream(docker, ws, &args)?;
            }
            Some(b) => {
                let built = self.build_fenced(docker, ws, b, &net, project_build.as_ref(), &base, &layer, &build_dir);
                if let FencedBuilder::Kit(name) = b {
                    let _ = docker.run(&s(&["stop", "-t", "1", name]), &[], None);
                }
                if built.is_err() && self.firewall_of(ws).mode != crate::container_firewall::FirewallMode::Open {
                    self.log(ws, "abundio: the build runs behind this Workspace's firewall. Sites it refused are under Recently blocked in Workspace settings ▸ Container.");
                }
                built?;
            }
        }

        // Its DNS goes to the network's gateway (`gateway`, above), where the
        // firewall's resolver answers (ADR-0077). Docker's own DNS would
        // otherwise ask the engine's nameservers from the engine's network,
        // past the fence.
        let path_map = crate::container_paths::PathMap::for_host(&facts.root, &facts.name, cfg!(windows));
        // The name is set per try below (index 3).
        let mut args = s(&["create", "--init", "--name", "", "--hostname", &hostname_for(&facts.name)]);
        for label in [
            format!("dev.abundio.workspace={key}"),
            format!("dev.abundio.install={}", install_id()),
            format!("dev.abundio.root={}", path_map.container_root()),
            format!("{FOLDER_LABEL}={}", facts.root),
            format!("{MOUNTS_LABEL}={}", mounts_label(mounts)),
            format!("dev.abundio.profile={}", facts.profile_id),
            format!("dev.abundio.version={version}"),
            format!("dev.abundio.base={base}"),
        ] {
            args.push("--label".into());
            args.push(label);
        }
        args.extend(s(&["--network", &net]));
        if gateway.parse::<std::net::Ipv4Addr>().is_ok() {
            args.extend(s(&["--dns", &gateway]));
        }
        // No raw sockets: a packet with a forged source (such as a DNS
        // reply passed off as the nameserver's) is the fence's blind spot.
        // `ping` still works through the engine's ICMP datagram sockets.
        args.extend(s(&["--cap-drop", "NET_RAW"]));
        if native {
            args.extend(s(&["--add-host", "host.docker.internal:host-gateway"]));
        }
        // `--mount` is comma-separated `key=value` fields, a later key winning:
        // a comma, quote or line break in a value would add fields of its own.
        let mut mount = |src: &str, dst: &str, ro: bool| {
            assert!(mount_value_ok(src) && mount_value_ok(dst), "checked before");
            args.push("--mount".into());
            args.push(format!(
                "type=bind,source={src},target={dst}{}",
                if ro { ",readonly" } else { "" }
            ));
        };
        let mut git_dirs: Vec<String> = Vec::new();
        for m in mounts {
            for (what, value) in [("Workspace folder", m.host_root.as_str()), ("Workspace path inside", m.container_root())] {
                if !mount_value_ok(value) {
                    return Err(Fail::Build(format!("the {what} {value:?} has a comma, quote or line break, so it cannot be mounted")));
                }
            }
            mount(&m.host_root, m.container_root(), false);
            match checked_main_git_dir(Path::new(&m.host_root)) {
                Ok(Some(main)) => {
                    let main = main.to_string_lossy().into_owned();
                    if git_dirs.contains(&main) || mounts.iter().any(|o| o.to_container(&main).is_some()) {
                        continue;
                    }
                    let dst = crate::container_paths::git_dir_mount(&main, cfg!(windows));
                    if !mount_value_ok(&main) || !mount_value_ok(&dst) {
                        return Err(Fail::Build("the repository's .git folder has a comma in its path, so it cannot be mounted".into()));
                    }
                    mount(&main, &dst, false);
                    git_dirs.push(main);
                }
                Ok(None) => {}
                Err(why) => {
                    return Err(Fail::Build(format!("the folder {} is not mounted as a git worktree: {why}", m.host_root)));
                }
            }
        }
        let integration = container_integration_dir().map_err(Fail::Build)?;
        let integration = integration.to_string_lossy().into_owned();
        let hooks = crate::app_paths::hooks_dir().to_string_lossy().into_owned();
        let cpu = if img::Arch::from_docker(arch) == img::Arch::Arm64 { "arm64" } else { "amd64" };
        let server = (self.inner.cfg.server_binary)(cpu).map(|b| b.to_string_lossy().into_owned());
        for value in [Some(&integration), Some(&hooks), server.as_ref()].into_iter().flatten() {
            if !mount_value_ok(value) {
                return Err(Fail::Build(format!("Abundio's folder {value:?} has a comma, quote or line break, so it cannot be mounted")));
            }
        }
        mount(&integration, INTEGRATION_DIR, true);
        let _ = crate::agent_hooks::refresh_relay_scripts();
        mount(&hooks, HOOKS_DIR, true);
        match &server {
            Some(bin) => mount(bin, SERVER_BIN, true),
            None => self.log(ws, "abundio: no abundio-server for this CPU in this build, so Port forwards are off."),
        }
        // The layer's own home (ADR-0071): never asked of the image, whose
        // `$HOME` the project controls (ABIO-16 security review).
        let home = layer_home.clone();
        if !mount_value_ok(&home) {
            return Err(Fail::Build(format!("the home folder {home:?} cannot be mounted")));
        }
        args.push("--mount".into());
        args.push(format!("type=volume,source={},target={home}", home_volume(&key)));
        if let Some(dc) = &dc {
            for (k, v) in &dc.container_env {
                args.push("-e".into());
                args.push(format!("{k}={v}"));
            }
        }
        args.extend(s(&["--entrypoint", "sleep", &layer, "infinity"]));
        // The Workspace's own name, or the next free one after it.
        let mut made = None;
        for name in container_names_for(&facts.name) {
            if docker.run(&s(&["container", "inspect", "--format", "{{.Id}}", &name]), &[], None).ok {
                continue;
            }
            args[3] = name.clone();
            self.log(ws, &format!("Making container {name}…"));
            let run = docker.run(&args, &[], None);
            // Taken meanwhile by another Workspace's container: the next one.
            if !run.ok && run.stderr.contains("is already in use") {
                continue;
            }
            made = Some((name, run));
            break;
        }
        let Some((name, run)) = made else {
            return Err(Fail::Build(format!("cannot make the container: every name for {} is taken", facts.name)));
        };
        if !run.ok {
            let msg = first_line(&run.stderr);
            let hint = if msg.contains("mounts denied") || msg.contains("not shared") || msg.contains("no such file") {
                " Docker cannot see this folder: add it to the file sharing settings of Docker Desktop or Colima (Colima shares only your home folder by default)."
            } else {
                ""
            };
            return Err(Fail::Build(format!("cannot make the container: {msg}.{hint}")));
        }
        row.container = Some(name.clone());
        row.image = Some(layer);
        row.source = Some(source);
        let _ = self.db().put_container_row(row);
        Ok(dc.and_then(|d| d.post_create_command))
    }

    /// The **Fenced builder** for a Workspace's project image (ADR-0078):
    /// its own BuildKit container on the Workspace network, made once and
    /// kept for its cache, else Docker's classic builder on that network.
    fn fenced_builder(&self, docker: &dyn Docker, ws: &str, net: &str, gateway: &str) -> FencedBuilder {
        let classic = |why: &str| {
            self.log(ws, &format!("abundio: {why}, so the project's image is built with Docker's classic builder, on the fenced network."));
            FencedBuilder::Classic
        };
        if !docker.run(&s(&["buildx", "version"]), &[], None).ok {
            return classic("Docker's buildx is not installed");
        }
        let name = builder_name(&self.key_of(ws));
        let net_id = docker.run(&s(&["network", "inspect", "--format", "{{.Id}}", net]), &[], None).stdout.trim().to_string();
        let found = docker.run(
            &s(&["container", "inspect", "--format", "{{.State.Running}} {{range .NetworkSettings.Networks}}{{.NetworkID}} {{end}}", &name]),
            &[],
            None,
        );
        let mut words = found.stdout.split_whitespace();
        let running = words.next() == Some("true");
        let networks: Vec<&str> = words.collect();
        // Only ever on this Workspace's network as it is now.
        let usable = found.ok && !net_id.is_empty() && networks == [net_id.as_str()];
        if found.ok && !usable {
            let _ = docker.run(&s(&["rm", "-f", &name]), &[], None);
        }
        if !usable {
            self.log(ws, &format!("Making the fenced builder {name}…"));
            let mut args = s(&["run", "-d", "--name", &name]);
            for label in [format!("dev.abundio.workspace={}", self.key_of(ws)), format!("dev.abundio.install={}", install_id()), "dev.abundio.role=builder".into()] {
                args.push("--label".into());
                args.push(label);
            }
            // BuildKit needs it for its own sandbox; the build's steps run
            // unprivileged inside, in its network namespace.
            args.extend(s(&["--privileged", "--network", net]));
            if gateway.parse::<std::net::Ipv4Addr>().is_ok() {
                args.extend(s(&["--dns", gateway]));
            }
            args.push(BUILDKIT_IMAGE.into());
            let made = docker.run(&args, &[], None);
            if !made.ok {
                let _ = docker.run(&s(&["rm", "-f", &name]), &[], None);
                return classic(&format!("the fenced builder could not be made ({})", first_line(&made.stderr)));
            }
        } else if !running {
            let started = docker.run(&s(&["start", &name]), &[], None);
            if !started.ok {
                return classic(&format!("the fenced builder could not start ({})", first_line(&started.stderr)));
            }
        }
        if !docker.run(&s(&["buildx", "inspect", &name]), &[], None).ok {
            let made = docker.run(
                &s(&["buildx", "create", "--name", &name, "--driver", "remote", &format!("docker-container://{name}")]),
                &[],
                None,
            );
            if !made.ok {
                let _ = docker.run(&s(&["stop", "-t", "1", &name]), &[], None);
                return classic(&format!("the fenced builder could not be registered ({})", first_line(&made.stderr)));
            }
        }
        FencedBuilder::Kit(name)
    }

    /// Builds the project's image (when it has a Dockerfile) and the Agent
    /// layer on it, in the fenced builder.
    #[allow(clippy::too_many_arguments)]
    fn build_fenced(
        &self,
        docker: &dyn Docker,
        ws: &str,
        builder: &FencedBuilder,
        net: &str,
        project: Option<&ProjectBuild>,
        base: &str,
        layer: &str,
        build_dir: &Path,
    ) -> Result<(), Fail> {
        let dir = build_dir.to_string_lossy().into_owned();
        match builder {
            FencedBuilder::Kit(name) => {
                let mut args = s(&["buildx"]);
                match project {
                    Some(p) => {
                        self.log(ws, &format!("Building the project's image from {}, with the Agent layer, in the fenced builder…", p.dockerfile.display()));
                        let bake = bake_file(p, &bake_base(&self.key_of(ws)), layer, build_dir);
                        let file = build_dir.join("bake.json");
                        std::fs::write(&file, bake.to_string()).map_err(|e| Fail::Build(e.to_string()))?;
                        args.extend(s(&["bake", "--builder", name, "--progress", "plain", "--load"]));
                        for read in [p.root.to_string_lossy().into_owned(), dir.clone()] {
                            args.push("--allow".into());
                            args.push(format!("fs.read={read}"));
                        }
                        args.push("-f".into());
                        args.push(file.to_string_lossy().into_owned());
                        args.extend(s(&["project", "layer"]));
                    }
                    None => {
                        self.log(ws, &format!("Adding the Agent layer to {base}, in the fenced builder…"));
                        args.extend(s(&["build", "--builder", name, "--progress", "plain", "--load", "-t", layer, "-f"]));
                        args.push(build_dir.join("Dockerfile.layer").to_string_lossy().into_owned());
                        args.push(dir);
                    }
                }
                self.stream(docker, ws, &args)
            }
            FencedBuilder::Classic => {
                let env = [("DOCKER_BUILDKIT".to_string(), "0".to_string())];
                if let Some(p) = project {
                    self.log(ws, &format!("Building the project's image from {}, on the fenced network…", p.dockerfile.display()));
                    let mut args = s(&["build", "--network", net, "-t", &p.tag, "-f"]);
                    args.push(p.dockerfile.to_string_lossy().into_owned());
                    for (k, v) in &p.args {
                        args.push("--build-arg".into());
                        args.push(format!("{k}={v}"));
                    }
                    args.push(p.context.to_string_lossy().into_owned());
                    self.stream_env(docker, ws, &args, &env)?;
                } else {
                    self.log(ws, &format!("Adding the Agent layer to {base}, on the fenced network…"));
                }
                let mut args = s(&["build", "--network", net, "-t", layer, "-f"]);
                args.push(build_dir.join("Dockerfile.layer").to_string_lossy().into_owned());
                args.push(dir);
                self.stream_env(docker, ws, &args, &env)
            }
        }
    }

    fn stream(&self, docker: &dyn Docker, ws: &str, args: &[String]) -> Result<(), Fail> {
        self.stream_env(docker, ws, args, &[])
    }

    fn stream_env(&self, docker: &dyn Docker, ws: &str, args: &[String], env: &[(String, String)]) -> Result<(), Fail> {
        let out = docker.stream(args, env, &mut |line| self.log(ws, line));
        if out.ok {
            Ok(())
        } else {
            Err(Fail::Build(format!("`docker {}` failed", args.first().map(String::as_str).unwrap_or(""))))
        }
    }

    /// The user panes run as: the image's own `USER` (the Agent layer sets
    /// it).
    fn user_of(&self, docker: &dyn Docker, container: &str) -> String {
        let out = docker.run(&s(&["container", "inspect", "--format", "{{.Config.User}}", container]), &[], None);
        let user = out.stdout.trim();
        if user.is_empty() { "abundio".into() } else { user.to_string() }
    }

    /// The hook port the container reaches, and the Host's address there.
    fn hook_endpoint(&self, docker: &dyn Docker, native: bool) -> Result<(u16, Option<String>), Fail> {
        let loopback = self.inner.hook_port.lock().unwrap().ok_or_else(|| Fail::Build("Abundio's hook server is not running".into()))?;
        if !native {
            return Ok((loopback, None));
        }
        if let Some(port) = *self.inner.bridge_port.lock().unwrap() {
            return Ok((port, None));
        }
        let gw = docker
            .run(&s(&["network", "inspect", "bridge", "--format", "{{(index .IPAM.Config 0).Gateway}}"]), &[], None)
            .stdout
            .trim()
            .to_string();
        let ip: std::net::IpAddr =
            gw.parse().map_err(|_| Fail::Build(format!("cannot read Docker's bridge address ({gw:?})")))?;
        let port = (self.inner.cfg.bridge_listener)(ip).map_err(|e| Fail::Build(format!("cannot listen on {ip}: {e}")))?;
        *self.inner.bridge_port.lock().unwrap() = Some(port);
        Ok((port, Some(gw)))
    }

    /// Build the fence helper image if this version's is missing.
    fn ensure_helper(&self, docker: &dyn Docker, ws: &str) -> Result<String, String> {
        let helper = crate::container_image::helper_image_tag(env!("CARGO_PKG_VERSION"));
        if !docker.run(&s(&["image", "inspect", &helper]), &[], None).ok {
            self.log(ws, "Building the network fence helper…");
            let dir = crate::app_paths::versioned_root().join("containers").join("helper");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let file = dir.join("Dockerfile");
            std::fs::write(&file, crate::container_image::HELPER_DOCKERFILE).map_err(|e| e.to_string())?;
            let mut args = s(&["build", "-t", &helper, "-f"]);
            args.push(file.to_string_lossy().into_owned());
            args.push(dir.to_string_lossy().into_owned());
            self.stream(docker, ws, &args).map_err(|e| e.message())?;
        }
        Ok(helper)
    }

    /// The fence resolver's folder (rules in, blocked lists out).
    fn dns_dir(&self) -> PathBuf {
        self.inner
            .cfg
            .dns_dir
            .clone()
            .unwrap_or_else(|| crate::app_paths::versioned_root().join("containers").join("dns"))
    }

    /// The **Container firewall** in force for `ws`: its own, else the
    /// Host's default.
    pub fn firewall_of(&self, ws: &str) -> crate::container_firewall::Firewall {
        match self.db().container_firewall(ws) {
            Ok(Some(fw)) => fw,
            _ => self.db().default_firewall().unwrap_or_default(),
        }
    }

    /// Start this install's fence resolver beside the engine (ADR-0077), or
    /// keep the one running for this version of Abundio. Answers the port
    /// it listens on.
    ///
    /// Each install (its rules folder) has a resolver of its own, named and
    /// labelled for that folder, on a port no other install's resolver on
    /// the engine uses: two copies of Abundio sharing an engine (a release
    /// and a dev build) never replace each other's.
    fn ensure_resolver(&self, docker: &dyn Docker, ws: &str, helper: &str, arch: &str) -> Result<u16, String> {
        let version = env!("CARGO_PKG_VERSION");
        let dir = self.dns_dir();
        // Made here, never by the resolver: running as root, it would make
        // them root's, and on a Linux Host the rules could not be written.
        for sub in ["rules", "blocked", "applied"] {
            std::fs::create_dir_all(dir.join(sub)).map_err(|e| e.to_string())?;
        }
        let dir_text = dir.to_string_lossy().into_owned();
        let name = resolver_name(&dir_text);
        // Every resolver on the engine: its name, folder and port.
        let listed = docker
            .run(
                &s(&[
                    "ps",
                    "-a",
                    "--filter",
                    "label=dev.abundio.dns-dir",
                    "--format",
                    "{{.Names}}\t{{.Label \"dev.abundio.dns-dir\"}}\t{{.Label \"dev.abundio.dns-port\"}}",
                ]),
                &[],
                None,
            )
            .stdout;
        let (mine, taken, stale) = resolvers_on_engine(&listed, &name, &dir_text);
        for n in stale {
            let _ = docker.run(&s(&["rm", "-f", &n]), &[], None);
        }
        if let Some(port) = mine.filter(|p| !taken.contains(p)) {
            let state = docker
                .run(
                    &s(&["container", "inspect", "--format", "{{.State.Running}} {{index .Config.Labels \"dev.abundio.version\"}}", &name]),
                    &[],
                    None,
                )
                .stdout;
            if state.trim() == format!("true {version}") {
                return Ok(port);
            }
        }
        let port = choose_resolver_port(mine, &taken, &dir_text).ok_or("every port for the firewall's resolver is taken by other copies of Abundio on this Docker engine")?;
        let cpu = if crate::container_image::Arch::from_docker(arch) == crate::container_image::Arch::Arm64 { "arm64" } else { "amd64" };
        let bin = (self.inner.cfg.server_binary)(cpu)
            .ok_or("this build has no abundio-server for the Docker engine's CPU, which the firewall's resolver needs")?;
        let bin = bin.to_string_lossy().into_owned();
        let dir = dir_text;
        if !mount_value_ok(&bin) || !mount_value_ok(&dir) {
            return Err("Abundio's folder has a comma, quote or line break, so it cannot be mounted".into());
        }
        self.log(ws, "Starting the firewall's resolver…");
        let _ = docker.run(&s(&["rm", "-f", &name]), &[], None);
        let port_text = port.to_string();
        let mut args = s(&["run", "-d", "--name", &name, "--restart", "unless-stopped", "--privileged", "--network", "host"]);
        args.extend(s(&["--label", &format!("dev.abundio.version={version}")]));
        args.extend(s(&["--label", &format!("dev.abundio.dns-dir={dir}")]));
        args.extend(s(&["--label", &format!("dev.abundio.dns-port={port}")]));
        args.extend(s(&["--mount", &format!("type=bind,source={bin},target={SERVER_BIN},readonly")]));
        args.extend(s(&["--mount", &format!("type=bind,source={dir},target=/var/lib/abundio-dns")]));
        args.extend(s(&[helper, SERVER_BIN, "dns", "--dir", "/var/lib/abundio-dns", "--port", &port_text]));
        let out = docker.run(&args, &[], None);
        if !out.ok {
            return Err(format!("the firewall's resolver did not start: {}", first_line(&out.stderr)));
        }
        // Listening, or why not.
        for _ in 0..50 {
            let logs = docker.run(&s(&["logs", &name]), &[], None);
            let text = format!("{}{}", logs.stdout, logs.stderr);
            if text.contains("listening on") {
                return Ok(port);
            }
            let running = docker.run(&s(&["container", "inspect", "--format", "{{.State.Running}}", &name]), &[], None);
            if running.stdout.trim() == "false" {
                return Err(format!("the firewall's resolver stopped: {}", first_line(text.trim())));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err("the firewall's resolver did not start in time".into())
    }

    /// Give the fence resolver `ws`'s rules and wait until it applied them
    /// (it has closed what they no longer allow).
    fn send_resolver_rules(&self, ws: &str, subnet: &str, firewall: crate::container_firewall::Effective) -> Result<(), String> {
        use crate::fence_resolver as r;
        let dir = self.dns_dir();
        let chain = crate::container_fence::chain_name(&self.key_of(ws));
        let version = chrono::Utc::now().timestamp_millis() as u64;
        let rules = r::ResolverRules { chain: chain.clone(), subnet: subnet.to_string(), version, firewall };
        std::fs::create_dir_all(dir.join("rules")).map_err(|e| e.to_string())?;
        let path = r::rules_path(&dir, &chain);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(&rules).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        for _ in 0..50 {
            let applied = std::fs::read_to_string(r::applied_path(&dir, &chain))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v.get("version").and_then(|v| v.as_u64()));
            if applied.is_some_and(|v| v >= version) {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err("the firewall's resolver did not take the new rules".into())
    }

    /// Take `ws`'s rules from the fence resolver (Open mode, or removed).
    fn drop_resolver_rules(&self, ws: &str) {
        let _ = std::fs::remove_file(crate::fence_resolver::rules_path(&self.dns_dir(), &crate::container_fence::chain_name(&self.key_of(ws))));
    }

    /// The sites `ws`'s container asked for and the firewall refused, newest
    /// first (**Blocked sites**).
    pub fn blocked_sites(&self, ws: &str) -> Vec<crate::fence_resolver::BlockedSite> {
        let key = self.key_of(&self.owner(ws));
        let path = crate::fence_resolver::blocked_path(&self.dns_dir(), &crate::container_fence::chain_name(&key));
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Set the **Network fence** for a container's network (ADR-0074), with
    /// its **Container firewall** (ADR-0077).
    fn fence(&self, docker: &dyn Docker, ws: &str, ctx: FenceCtx) -> Result<(), String> {
        use crate::container_fence as f;
        // Read before the rules: a change after this sets the fence again.
        let wanted = self.inner.states.lock().unwrap().get(ws).map(|st| st.fence_wanted).unwrap_or(0);
        let helper = self.ensure_helper(docker, ws)?;
        let (native, hook_port) = (ctx.native, ctx.hook_port);
        let key = self.key_of(ws);
        let net = network_name(&key);
        let subnet = docker
            .run(&s(&["network", "inspect", &net, "--format", "{{(index .IPAM.Config 0).Subnet}}"]), &[], None)
            .stdout
            .trim()
            .to_string();
        // Resolved by Abundio's own helper on the container's network, before
        // the container runs: nothing in the project's image is asked.
        let mut q = s(&["run", "--rm", "--network", &net]);
        if native {
            q.extend(s(&["--add-host", "host.docker.internal:host-gateway"]));
        }
        q.extend(s(&[&helper, "getent", "ahostsv4", HOOK_HOST]));
        let resolved = docker.run(&q, &[], None).stdout;
        let mut host_ips: Vec<String> =
            resolved.lines().filter_map(|l| l.split_whitespace().next()).map(str::to_string).collect();
        host_ips.sort();
        host_ips.dedup();
        if host_ips.is_empty() {
            return Err(format!("{HOOK_HOST} does not resolve inside the container"));
        }
        if network_has_ipv6(docker, &net) {
            return Err("the container's network has IPv6, which the network fence does not cover; Reset container to make it again without".into());
        }
        let firewall = self.firewall_of(ws).effective(&self.agents_in_order());
        let gw = docker
            .run(&s(&["network", "inspect", "--format", GATEWAY_FORMAT, &net]), &[], None)
            .stdout
            .trim()
            .to_string();
        // Whether the container asks its gateway for names (made with
        // `--dns`, as every container is since the firewall came).
        // None made yet (a fenced build comes first): what is made now does.
        let asks_gateway = match self.row(ws).container {
            None => true,
            Some(name) => {
                let dns = docker.run(&s(&["container", "inspect", "--format", "{{json .HostConfig.Dns}}", &name]), &[], None);
                !dns.ok || dns.stdout.contains(&format!("\"{gw}\""))
            }
        };
        let gateway = if asks_gateway {
            // Every mode: Open forwards each question, the others filter.
            let port = self.ensure_resolver(docker, ws, &helper, &ctx.arch)?;
            self.send_resolver_rules(ws, &subnet, firewall.clone())?;
            Some((gw.clone(), port))
        } else if firewall.needs_resolver() {
            return Err("this container was made before its firewall could filter sites; Reset container to use the firewall".into());
        } else {
            self.drop_resolver_rules(ws);
            None
        };
        let generation = {
            let mut states = self.inner.states.lock().unwrap();
            let st = states.entry(ws.to_string()).or_default();
            st.fence_gen = st.fence_gen.checked_add(1).unwrap_or(1);
            st.fence_gen
        };
        let mode = firewall.mode;
        let spec = f::FenceSpec {
            chain: f::chain_name(&key),
            subnet,
            host_ips,
            allowed_ports: vec![hook_port],
            firewall,
            gateway: gateway.as_ref().map(|(gw, _)| gw.clone()),
            resolver_port: gateway.map(|(_, port)| port).unwrap_or(0),
            bridge_gateway: gw,
            generation,
        };
        let script = f::apply_script(&spec)?;
        let out = docker.run(&s(&["run", "--rm", "--privileged", "--network", "host", &helper, "sh", "-c", &script]), &[], None);
        if out.ok && out.stdout.contains("fenced") {
            let what = match mode {
                crate::container_firewall::FirewallMode::Open => "",
                crate::container_firewall::FirewallMode::Block => " (firewall: block list)",
                crate::container_firewall::FirewallMode::Allow => " (firewall: allow list)",
            };
            self.log(ws, &format!("Network fence set{what}."));
            if let Some(st) = self.inner.states.lock().unwrap().get_mut(ws) {
                st.fence_ctx = Some(ctx);
                st.fence_done = st.fence_done.max(wanted);
            }
            Ok(())
        } else {
            Err(first_line(if out.stderr.trim().is_empty() { &out.stdout } else { &out.stderr }))
        }
    }

    /// The file whose time says when the user last asked for the newest
    /// Agents (Update Agents), shared by every Workspace of the Host.
    fn agents_asked_file(&self) -> PathBuf {
        self.inner.cfg.agents_asked_file.clone().unwrap_or_else(|| {
            crate::app_paths::versioned_root().join("containers").join("agents-updated")
        })
    }

    /// When the user last asked for the newest Agents, if ever.
    fn agents_asked(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        let text = std::fs::read_to_string(self.agents_asked_file()).ok()?;
        chrono::DateTime::from_timestamp(text.trim().parse().ok()?, 0)
    }

    /// The Agents turned on, in one order, so the same Agents name the
    /// same image.
    fn agents_in_order(&self) -> Vec<String> {
        let mut a = self.enabled_agents();
        a.sort();
        a.dedup();
        a
    }

    /// Each Agent turned on, with its version in the running container.
    pub fn agent_versions(&self, workspace_id: &str) -> Result<Vec<AgentVersion>, AbundioError> {
        let workspace_id = &self.owner(workspace_id);
        let target = self
            .exec_target(workspace_id)?
            .ok_or_else(|| AbundioError::InvalidOperation("not a Container workspace".into()))?;
        let agents = self.agents_in_order();
        if agents.is_empty() {
            return Ok(Vec::new());
        }
        let docker = self.docker_for(&self.owner(workspace_id)).map_err(AbundioError::ContainerUnavailable)?;
        let out = docker.run(
            &s(&["exec", "-u", &target.user, &target.container, "sh", "-c", &versions_script(&agents)]),
            &[],
            None,
        );
        if !out.ok {
            return Err(AbundioError::ContainerUnavailable(format!("cannot read the Agents' versions: {}", first_line(&out.stderr))));
        }
        Ok(parse_versions(&agents, &out.stdout))
    }

    /// **Update Agents**: install each Agent's newest release in the running
    /// container, now (its home folder included, which no image reaches),
    /// and have the next build of the Agent layer skip Docker's cache. Runs
    /// in the background; `container-changed` says when it is done.
    pub fn update_agents(&self, member: &str) -> Result<ContainerInfo, AbundioError> {
        let workspace_id = &self.owner(member);
        let target = self
            .exec_target(workspace_id)?
            .ok_or_else(|| AbundioError::InvalidOperation("not a Container workspace".into()))?;
        {
            let mut states = self.inner.states.lock().unwrap();
            let st = states.entry(workspace_id.to_string()).or_default();
            if st.agents_updating {
                drop(states);
                return Ok(self.info(member));
            }
            st.agents_updating = true;
            st.agents_message = None;
        }
        let path = self.agents_asked_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, chrono::Utc::now().timestamp().to_string());
        self.changed(workspace_id);
        let me = self.clone();
        let ws = workspace_id.to_string();
        let finish = |me: &Containers, ws: &str, result: Result<(), String>| {
            {
                let mut states = me.inner.states.lock().unwrap();
                let st = states.entry(ws.to_string()).or_default();
                st.agents_updating = false;
                st.agents_message = result.err();
            }
            me.changed(ws);
        };
        // Read before the update can end: it answers that it started.
        let started = self.info(member);
        let spawned = std::thread::Builder::new().name(format!("agents-{}", short_id(&ws))).spawn(move || {
            let result = me.update_agents_now(&ws, &target);
            finish(&me, &ws, result);
        });
        if let Err(e) = spawned {
            finish(self, workspace_id, Err(e.to_string()));
            return Err(AbundioError::Io(e));
        }
        Ok(started)
    }

    fn update_agents_now(&self, ws: &str, target: &ExecTarget) -> Result<(), String> {
        use crate::container_image as img;
        let docker = self.docker_for(ws)?;
        let ask = |user: &str, script: &str| {
            docker.run(&s(&["exec", "-u", user, &target.container, "sh", "-c", script]), &[], None)
        };
        let arch = ask("root", "uname -m");
        let home = ask(&target.user, "printf %s \"$HOME\"");
        let home = home.stdout.trim();
        if !home.starts_with('/') || home.contains(|c: char| c.is_whitespace() || c == ';' || c == '\'' || c == '"') {
            return Err("cannot find the container user's home folder".into());
        }
        let agents = self.agents_in_order();
        let install = img::agent_install(&agents, img::Arch::from_docker(&arch.stdout), home);
        for (agent, why) in &install.skipped {
            self.log(ws, &format!("abundio: {agent} is skipped: {why}"));
        }
        if install.is_empty() {
            self.log(ws, "abundio: no Agents are turned on in Settings.");
            return Ok(());
        }
        self.log(ws, "Updating the Agents…");
        let updated = self.run_installs(ws, &*docker, target, &install, home);
        // Also after an update that stopped: OpenCode may have gone from 1.x
        // to 2.x before it did, and each needs its own plugin (ADR-0045).
        let files = ExecFiles { docker: docker.clone(), container: target.container.clone(), user: target.user.clone() };
        let hooks = self.provision(ws, &files, home, &agents);
        if let Err(e) = &hooks {
            self.log(ws, &format!("abundio: could not write Agent hooks inside: {e}"));
        }
        updated?;
        // Shown after "Update Agents failed: ".
        self.log(ws, "Agents updated.");
        hooks.map_err(|e| format!("the new versions are installed, but the Agents' status hooks could not be written: {e}"))
    }

    /// Run Update Agents' install scripts in the container, one after another.
    fn run_installs(
        &self,
        ws: &str,
        docker: &dyn Docker,
        target: &ExecTarget,
        install: &crate::container_image::AgentInstall,
        home: &str,
    ) -> Result<(), String> {
        for (user, script) in [
            ("root", install.npm_script()),
            (target.user.as_str(), install.user_script(home)),
            ("root", install.link_script()),
        ] {
            let Some(script) = script else { continue };
            let args = s(&["exec", "-u", user, &target.container, "sh", "-c", &script]);
            let out = docker.stream(&args, &[], &mut |line| self.log(ws, line));
            if !out.ok {
                return Err(format!("the update stopped: {}", first_line(&out.stderr)));
            }
        }
        Ok(())
    }

    fn enabled_agents(&self) -> Vec<String> {
        crate::host_settings::get(self.db()).ok().flatten().map(|s| s.enabled_builtins()).unwrap_or_default()
    }

    /// What `--version` prints for these Agents in the container, by Agent
    /// id; one that does not say is left out.
    fn versions_inside(&self, files: &ExecFiles, agents: &[String]) -> HashMap<String, String> {
        let out = files.docker.run(
            &s(&["exec", "-u", &files.user, &files.container, "sh", "-c", &versions_script(agents)]),
            &[],
            None,
        );
        parse_versions(agents, &out.stdout).into_iter().filter_map(|v| Some((v.agent, v.version?))).collect()
    }

    /// Agent hooks and the Abundio skill, inside the container's home: when
    /// it starts and after Update Agents.
    fn provision(&self, ws: &str, files: &ExecFiles, home: &str, agents: &[String]) -> Result<(), String> {
        let hooks_on = crate::host_settings::get(self.db()).ok().flatten().map(|s| s.agent_hooks_enabled).unwrap_or(true);
        // The Agents whose hooks depend on their version. Asked before the
        // lock: OpenCode's first answer can take seconds.
        let ask: Vec<String> = agents.iter().filter(|a| *a == "opencode" || *a == "vibe").cloned().collect();
        let versions = if hooks_on && !ask.is_empty() { self.versions_inside(files, &ask) } else { HashMap::new() };
        let opencode = versions.get("opencode").and_then(|v| crate::agent_hooks::parse_opencode_major(v));
        if hooks_on && opencode.is_none() && ask.iter().any(|a| a == "opencode") {
            self.log(ws, "abundio: cannot read OpenCode's version in the container; keeping the status plugin it has.");
        }
        let vibe = versions.get("vibe").map(|v| crate::agent_hooks::VibeHooks::for_version(v));
        if hooks_on && vibe.is_none() && ask.iter().any(|a| a == "vibe") {
            self.log(ws, "abundio: cannot read Vibe's version in the container; keeping the status hooks it has.");
        }
        // Copying MCP servers rewrites some of the same files.
        let lock = self.home_lock(ws);
        let _files = lock.lock().unwrap();
        // After Update Agents, Agents run beside this and save their own
        // settings: start over when one did meanwhile.
        for _ in 0..3 {
            if self.provision_once(ws, files, home, agents, hooks_on, opencode, vibe)? {
                return Ok(());
            }
        }
        Err("an Agent keeps changing its settings file".into())
    }

    /// One try at `provision`; `false` when an Agent changed a file between
    /// the read and the write, which then was not written.
    #[allow(clippy::too_many_arguments)]
    fn provision_once(
        &self,
        ws: &str,
        files: &ExecFiles,
        home: &str,
        agents: &[String],
        hooks_on: bool,
        opencode: Option<crate::agent_hooks::OpenCodeMajor>,
        vibe: Option<crate::agent_hooks::VibeHooks>,
    ) -> Result<bool, String> {
        use crate::agent_hooks as hooks;
        // Config files can hold keys: never left behind on the Host.
        struct Staging(PathBuf);
        impl Drop for Staging {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let staging = Staging(build_dir_of(&self.key_of(ws)).join("home"));
        let staging = &staging.0;
        let _ = std::fs::remove_dir_all(staging);
        std::fs::create_dir_all(staging).map_err(|e| e.to_string())?;
        let inside = |rel: &Path| format!("{home}/{}", rel.to_string_lossy().replace('\\', "/"));

        let only_opencode: Vec<String> = agents.iter().filter(|a| *a == "opencode").cloned().collect();
        let rels = hooks::container_config_files(if hooks_on { agents } else { &only_opencode });
        let mut before: HashMap<PathBuf, Option<Vec<u8>>> = HashMap::new();
        for rel in &rels {
            let bytes = files.read_bytes(&inside(rel)).ok().flatten();
            if let Some(bytes) = &bytes {
                let local = staging.join(rel);
                if let Some(p) = local.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                let _ = std::fs::write(&local, bytes);
            }
            before.insert(rel.clone(), bytes);
        }
        // One Agent's broken config does not keep the others from theirs.
        let written = if hooks_on {
            // Unreadable: the plugin already there, else 2.x (1.x ignores
            // the 2.x plugin, 2.x rejects the 1.x one).
            let opencode = opencode.unwrap_or_else(|| hooks::opencode_major_on_disk(staging));
            let vibe = vibe.unwrap_or_else(|| hooks::VibeHooks::on_disk(&staging.join(".vibe")));
            hooks::provision_container_home(staging, Path::new(RELAY_SH), agents, hooks::ContainerVersions { opencode, vibe })
        } else {
            hooks::strip_container_opencode(staging)
        };
        for rel in &rels {
            let old = &before[rel];
            let new = std::fs::read(staging.join(rel)).ok();
            if new == *old {
                continue;
            }
            let path = inside(rel);
            if files.read_bytes(&path).ok().flatten() != *old {
                return Ok(false);
            }
            match new {
                Some(bytes) => files.write_bytes(&path, &bytes, false)?,
                // Abundio's plugin for the other OpenCode.
                None => files.remove_plugin(&path)?,
            }
        }
        // The Abundio skill, always (ADR-0071), as plain copies.
        // Lumo reads only its own folder, which nobody else has.
        let lumo = agents.iter().any(|a| a == "lumo").then_some(".lumo/skills/abundio");
        for dir in [".agents/skills/abundio", ".claude/skills/abundio"].into_iter().chain(lumo) {
            crate::agent_skills::write_skill_copy(&staging.join(dir)).map_err(|e| e.to_string())?;
            for name in ["SKILL.md", crate::agent_skills::MARKER] {
                let rel = Path::new(dir).join(name);
                if let Ok(bytes) = std::fs::read(staging.join(&rel)) {
                    files.write_bytes(&inside(&rel), &bytes, false)?;
                }
            }
        }
        written.map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Held while Abundio changes the Agents' config files in a container.
    /// One per container, so a slow one never holds up another.
    fn home_lock(&self, ws: &str) -> Arc<Mutex<()>> {
        self.inner.home_files.entry(self.key_of(ws)).or_default().clone()
    }

    // ── Port forwards ──

    fn start_port_watch(&self, ws: &str, docker: &dyn Docker, container: &str, generation: u64) {
        let has_bin = docker.run(&s(&["exec", container, "test", "-x", SERVER_BIN]), &[], None).ok;
        if !has_bin {
            return;
        }
        let argv = docker.argv(&s(&["exec", container, SERVER_BIN, "ports"]));
        let me = self.clone();
        let ws_id = ws.to_string();
        let opener_argv = docker.argv(&s(&["exec", "-i", container, SERVER_BIN, "forward"]));
        let env = docker.base_env();
        let watch = crate::port_forward::watch_ports(argv, env.clone(), move |ports: Vec<u16>| {
            let opener: Arc<dyn crate::port_forward::StreamOpener> =
                Arc::new(crate::port_forward::DockerExecOpener::new(opener_argv.clone(), env.clone()));
            me.ports_seen(&ws_id, ports, opener);
        });
        let mut states = self.inner.states.lock().unwrap();
        match states.get_mut(ws) {
            // Stopped meanwhile: the watch is dropped (outside the lock).
            Some(st) if st.generation == generation => st.port_watch = Some(watch),
            _ => {
                drop(states);
                drop(watch);
            }
        }
    }

    /// A container that is Ready here but no longer runs (Docker restarted,
    /// the container was stopped or removed outside Abundio): forget what
    /// ran beside it and prepare it again. Checked when the Workspace opens
    /// and when a pane starts, off the caller's thread.
    fn check_alive_soon(&self, ws: &str) {
        let me = self.clone();
        let ws = ws.to_string();
        let _ = std::thread::Builder::new().name("container-alive".into()).spawn(move || {
            me.revive_if_gone(&ws);
        });
    }

    /// See [`Containers::check_alive_soon`]. Whether it was found gone.
    fn revive_if_gone(&self, ws: &str) -> bool {
        let (name, generation) = {
            let states = self.inner.states.lock().unwrap();
            let Some(st) = states.get(ws) else { return false };
            match (&st.target, st.phase) {
                (Some(t), Some(Phase::Ready)) => (t.container.clone(), st.generation),
                _ => return false,
            }
        };
        let Ok(docker) = self.docker_for(ws) else { return false };
        let out = docker.run(&s(&["container", "inspect", "--format", "{{.State.Running}}", &name]), &[], None);
        // Only a clear answer counts: stopped, or no such container. Docker
        // not answering at all is shown by the pane that fails.
        let gone = (out.ok && out.stdout.trim() == "false") || (!out.ok && out.stderr.contains("No such"));
        if !gone {
            return false;
        }
        let runners = {
            let mut states = self.inner.states.lock().unwrap();
            let Some(st) = states.get_mut(ws) else { return false };
            if st.generation != generation || st.phase != Some(Phase::Ready) {
                return false;
            }
            st.phase = Some(Phase::Stopped);
            take_runners(st)
        };
        drop(runners);
        self.inner.forwards.stop(ws);
        self.log(ws, "The container had stopped outside Abundio; starting it again.");
        self.changed(ws);
        if let Err(e) = self.prepare_owner(ws) {
            self.log(ws, &format!("abundio: cannot start the container again: {e}"));
        }
        true
    }

    /// A stream to a container's port (a remote Host's Client asked, over
    /// its link).
    pub fn open_port_stream(
        &self,
        workspace_id: &str,
        port: u16,
    ) -> Result<Box<dyn crate::port_forward::Duplex>, String> {
        let owner = self.owner(workspace_id);
        let target = {
            let states = self.inner.states.lock().unwrap();
            states.get(&owner).and_then(|s| s.target.clone())
        }
        .ok_or_else(|| "the container is not running".to_string())?;
        let mut argv = target.docker_argv.clone();
        argv.extend(s(&["exec", "-i", &target.container, SERVER_BIN, "forward"]));
        use crate::port_forward::StreamOpener;
        crate::port_forward::DockerExecOpener::new(argv, target.docker_env.clone()).open(workspace_id, port)
    }

    // ── Stop, Reset, remove ──

    /// Stop a Workspace's container (closed, switched off). Its PTYs die
    /// with their `docker exec`.
    ///
    /// A **Shared container** (ADR-0084) only stops once no member is open.
    pub fn stop(&self, workspace_id: &str) {
        let owner = self.owner(workspace_id);
        {
            let mut open = self.inner.open.lock().unwrap();
            if let Some(set) = open.get_mut(&owner) {
                set.remove(workspace_id);
                if !set.is_empty() {
                    return;
                }
            }
            open.remove(&owner);
        }
        self.stop_now(&owner);
    }

    /// Stop these Workspaces' containers (the Workspaces only a closed
    /// desktop Window had open), off the caller's thread since stopping
    /// waits on Docker.
    pub fn stop_in_background(&self, workspace_ids: Vec<String>) {
        if workspace_ids.is_empty() {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            for ws in workspace_ids {
                me.stop(&ws);
            }
        });
    }

    /// Stop `workspace_id`'s own container (an owner's) now, whoever has it open.
    fn stop_now(&self, workspace_id: &str) {
        let (had, runners) = {
            let mut states = self.inner.states.lock().unwrap();
            let st = states.entry(workspace_id.to_string()).or_default();
            let had = st.phase.is_some_and(|p| p != Phase::Off);
            (had, take_runners(st))
        };
        drop(runners);
        self.inner.forwards.stop(workspace_id);
        hook_tokens().retain(|_, w| w != workspace_id);
        let row = self.row(workspace_id);
        if let (Some(name), true) = (row.container.as_deref(), had || row.enabled) {
            if let Ok(docker) = self.docker_for(workspace_id) {
                let _ = docker.run(&s(&["stop", "-t", "3", name]), &[], None);
            }
        }
        if row.enabled {
            self.set_phase(workspace_id, Phase::Stopped, None);
        } else {
            self.set_phase(workspace_id, Phase::Off, None);
        }
    }

    /// Stop every running container (quit), in parallel; waits at most
    /// about five seconds.
    pub fn stop_all(&self) {
        let running: Vec<String> = {
            let states = self.inner.states.lock().unwrap();
            states
                .iter()
                .filter(|(_, s)| matches!(s.phase, Some(Phase::Ready) | Some(Phase::Preparing)))
                .map(|(k, _)| k.clone())
                .collect()
        };
        self.inner.open.lock().unwrap().clear();
        let (tx, rx) = std::sync::mpsc::channel();
        for ws in &running {
            let me = self.clone();
            let ws = ws.clone();
            let tx = tx.clone();
            std::thread::spawn(move || {
                me.stop_now(&ws);
                let _ = tx.send(());
            });
        }
        drop(tx);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        for _ in &running {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if rx.recv_timeout(left).is_err() {
                break;
            }
        }
    }

    /// Remove the container, its home volume, network and fence. The
    /// Workspace folder is never touched.
    fn remove_docker_things(&self, docker: &dyn Docker, row: &ContainerRow) {
        let workspace_id = row.workspace_id.as_str();
        self.inner.forwards.stop(workspace_id);
        let runners = {
            let mut states = self.inner.states.lock().unwrap();
            take_runners(states.entry(workspace_id.to_string()).or_default())
        };
        drop(runners);
        let key = row.key();
        // Unless someone holds it: two locks for one container would be none.
        self.inner.home_files.remove_if(key, |_, lock| Arc::strong_count(lock) == 1);
        // Found by its label, whatever it is called; then by its recorded
        // name and the name of containers made before (`abundio-<id>`).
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
        let mut names: Vec<String> = labelled.stdout.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
        names.extend(row.container.clone());
        names.push(container_name(key));
        // Its Fenced builder, cache and all; buildx's record of it first.
        names.push(builder_name(key));
        let _ = docker.run(&s(&["buildx", "rm", &builder_name(key)]), &[], None);
        names.sort();
        names.dedup();
        for name in &names {
            let _ = docker.run(&s(&["rm", "-f", name]), &[], None);
        }
        let _ = docker.run(&s(&["volume", "rm", "-f", &home_volume(key)]), &[], None);
        let chain = crate::container_fence::chain_name(key);
        let helper = crate::container_image::helper_image_tag(env!("CARGO_PKG_VERSION"));
        let subnet = docker
            .run(&s(&["network", "inspect", &network_name(key), "--format", "{{(index .IPAM.Config 0).Subnet}}"]), &[], None)
            .stdout
            .trim()
            .to_string();
        let dns = self.dns_dir();
        for path in [
            crate::fence_resolver::rules_path(&dns, &chain),
            crate::fence_resolver::blocked_path(&dns, &chain),
            crate::fence_resolver::applied_path(&dns, &chain),
        ] {
            let _ = std::fs::remove_file(path);
        }
        if docker.run(&s(&["image", "inspect", &helper]), &[], None).ok {
            let script = crate::container_fence::remove_script(&chain, Some(&subnet).filter(|s| !s.is_empty()).map(|s| s.as_str()));
            let _ = docker.run(&s(&["run", "--rm", "--privileged", "--network", "host", &helper, "sh", "-c", &script]), &[], None);
        }
        let _ = docker.run(&s(&["network", "rm", &network_name(key)]), &[], None);
        // The Agent layer may be another Workspace's too (`abundio-agents`):
        // a plain `image rm` leaves an image while any container uses it.
        let legacy = crate::container_image::legacy_layer_tag(&short_id(key));
        for tag in row.image.iter().filter(|t| **t != legacy).chain([&legacy]) {
            let _ = docker.run(&s(&["image", "rm", tag]), &[], None);
        }
        remove_build_dir(key);
    }

    /// **Reset container**: remove the container and its home folder, then
    /// make them afresh. For a **Shared container**, for every member.
    pub fn reset(&self, member: &str) -> Result<ContainerInfo, AbundioError> {
        if !self.docker_installed() {
            return Err(AbundioError::ContainerUnavailable(DOCKER_MISSING.into()));
        }
        let workspace_id = &self.owner(member);
        self.set_phase(workspace_id, Phase::Preparing, None);
        self.log(workspace_id, "Removing the container and its home folder…");
        let mut row = self.row(workspace_id);
        // Reset is also the way off a context that is gone or stopped
        // (ADR-0085): what cannot be removed there is left, and the
        // container is made again on the context in use.
        match self.docker_for(workspace_id) {
            Ok(docker) => self.remove_docker_things(&*docker, &row),
            Err(m) => self.log(workspace_id, &format!("Could not remove the old container: {m}")),
        }
        hook_tokens().retain(|_, w| w != workspace_id);
        row.container = None;
        row.image = None;
        row.source = None;
        self.db().put_container_row(&row)?;
        self.db().set_container_context(workspace_id, None)?;
        if let Some(st) = self.inner.states.lock().unwrap().get_mut(workspace_id.as_str()) {
            st.newer_image = false;
        }
        self.log(workspace_id, "Removed. The container is made again when the Workspace opens.");
        // The Window prepares it again when the Workspace is open.
        self.set_phase(workspace_id, Phase::Stopped, None);
        Ok(self.info(member))
    }

    /// **Restart container**: make a running container again now, with
    /// every member's folder (a Workspace that joined while it ran). Every
    /// member's panes die with it; the Windows start them again.
    pub fn restart(&self, member: &str) -> Result<ContainerInfo, AbundioError> {
        let owner = self.owner(member);
        self.inner.open.lock().unwrap().entry(owner.clone()).or_default().insert(member.to_string());
        self.stop_now(&owner);
        self.prepare_owner(&owner)?;
        Ok(self.info(member))
    }

    /// The Workspace is being deleted: remove all it had in Docker.
    pub fn remove(&self, workspace_id: &str) {
        if let Some(rec) = self.rows_of([&workspace_id.to_string()]).pop() {
            self.remove_row(rec);
        }
    }

    /// The records of these Workspaces, read before a delete that may be
    /// refused, for `remove_row` once it is done.
    pub fn rows_of<'a>(&self, workspace_ids: impl IntoIterator<Item = &'a String>) -> Vec<ContainerRecord> {
        workspace_ids
            .into_iter()
            .filter_map(|id| {
                let row = self.db().container_row(id).ok().flatten()?;
                Some(ContainerRecord {
                    context: self.db().container_context(id).unwrap_or((None, false)),
                    firewall: self.db().container_firewall(id).ok().flatten(),
                    ports: self.db().container_ports(id).unwrap_or_default(),
                    row,
                })
            })
            .collect()
    }

    /// Remove all a Workspace had in Docker, from its record read before
    /// the Workspace was deleted (the record goes with it). A member of a
    /// **Shared container** only leaves it; an owner hands the container on
    /// to the oldest member left (ADR-0084), and only a container nobody
    /// else runs in is removed.
    pub fn remove_row(&self, rec: ContainerRecord) {
        let row = rec.row.clone();
        let workspace_id = row.workspace_id.as_str();
        shared_owners().remove(workspace_id);
        if let Some(owner) = &row.shares_with {
            let last = {
                let mut open = self.inner.open.lock().unwrap();
                let last = open.get_mut(owner).is_some_and(|s| s.remove(workspace_id) && s.is_empty());
                if last {
                    open.remove(owner);
                }
                last
            };
            if last {
                self.stop_now(owner);
            }
            self.changed(owner);
            return;
        }
        if row.enabled && self.hand_over(&rec).is_some() {
            return;
        }
        // A Profile container stays, parked, with no member (ADR-0086).
        if row.enabled && self.park_from(&rec) {
            return;
        }
        let had = row.container.is_some();
        hook_tokens().retain(|_, w| w != workspace_id);
        self.inner.open.lock().unwrap().remove(workspace_id);
        let gone = {
            let mut states = self.inner.states.lock().unwrap();
            let runners = states.get_mut(workspace_id).map(take_runners);
            (runners, states.remove(workspace_id))
        };
        drop(gone);
        remove_build_dir(row.key());
        if had {
            // The record is gone: its context was read before.
            if let Ok(docker) = self.docker_on(workspace_id, rec.context.0.clone(), rec.context.1, false) {
                self.remove_docker_things(&*docker, &row);
            }
        }
    }

    // ── Shared containers (ADR-0084) ──

    /// Hand `old`'s container, with its name, home, network and settings,
    /// to the oldest member left. Answers the new owner; `None` when there
    /// is no member. `old`'s own record is left for the caller.
    fn hand_over(&self, old: &ContainerRecord) -> Option<String> {
        let old_id = old.row.workspace_id.clone();
        let members = self.db().container_members(&old_id).ok()?;
        let new = members.first()?.clone();
        let mut row = old.row.clone();
        row.workspace_id = new.clone();
        row.shares_with = None;
        row.enabled = true;
        row.docker_key = Some(old.row.key().to_string());
        row.made_by = self.row(&new).made_by;
        if let Err(e) = (|| -> Result<(), AbundioError> {
            self.db().put_container_row(&row)?;
            // The container stays where it is (ADR-0085).
            self.db().put_container_context(&new, old.context.0.as_deref(), old.context.1)?;
            self.db().set_container_firewall(&new, old.firewall.as_ref())?;
            self.db().set_container_ports(&new, &old.ports)?;
            for m in &members[1..] {
                let mut r = self.row(m);
                r.shares_with = Some(new.clone());
                self.db().put_container_row(&r)?;
            }
            Ok(())
        })() {
            log::warn!("[container] cannot hand {old_id}'s container to {new}: {e}");
            return None;
        }
        shared_owners().remove(&new);
        for m in &members[1..] {
            shared_owners().insert(m.clone(), new.clone());
        }
        // What runs beside it, its token and who has it open move along; the
        // container itself never stops.
        for mut entry in hook_tokens().iter_mut() {
            if *entry.value() == old_id {
                *entry.value_mut() = new.clone();
            }
        }
        {
            let mut open = self.inner.open.lock().unwrap();
            if let Some(mut set) = open.remove(&old_id) {
                set.remove(&old_id);
                if !set.is_empty() {
                    open.insert(new.clone(), set);
                }
            }
        }
        let mut restart_prepare = false;
        let (moved, runners) = {
            let mut states = self.inner.states.lock().unwrap();
            match states.remove(&old_id) {
                Some(mut st) => {
                    // A prepare in flight runs under the old id: cancel it
                    // (its generation no longer matches either id's) and
                    // let the new owner prepare afresh.
                    if let Some(g) = st.busy.take() {
                        let r = take_runners(&mut st);
                        st.prepare_again = false;
                        st.phase = Some(Phase::Stopped);
                        st.message = None;
                        restart_prepare = true;
                        states.insert(
                            old_id.clone(),
                            WsState { busy: Some(g), generation: st.generation, ..Default::default() },
                        );
                        drop(r);
                    }
                    let ready = st.phase == Some(Phase::Ready);
                    let name = st.target.as_ref().map(|t| t.container.clone());
                    let runners = st.port_watch.take();
                    st.port_opener = None;
                    st.ports_seen.clear();
                    st.forwards.clear();
                    let generation = st.generation;
                    states.insert(new.clone(), st);
                    (ready.then_some(name).flatten().map(|n| (n, generation)), runners)
                }
                None => (None, None),
            }
        };
        drop(runners);
        self.inner.forwards.stop(&old_id);
        if let Some((name, generation)) = moved {
            if let Ok(docker) = self.docker_for(&new) {
                self.start_port_watch(&new, &*docker, &name, generation);
            }
        }
        self.log(&new, &format!("This container now belongs to {}.", self.facts(&new).map(|f| f.name).unwrap_or(new.clone())));
        self.changed(&new);
        let open = self.inner.open.lock().unwrap().get(&new).is_some_and(|s| !s.is_empty());
        if restart_prepare && open {
            if let Err(e) = self.prepare_owner(&new) {
                log::warn!("[container] cannot prepare {new}'s container again: {e}");
            }
        }
        Some(new)
    }

    /// `workspace_id` leaves its **Shared container** and gets a fresh
    /// record of its own, with the container's firewall and port choices.
    /// The container keeps running (with its folder until it is next made);
    /// only the leaver's panes, which the Window restarts, are affected.
    fn leave(&self, workspace_id: &str) -> Result<(), AbundioError> {
        let row = self.row(workspace_id);
        let owner = self.owner(workspace_id);
        let firewall = self.db().container_firewall(&owner)?;
        let ports = self.db().container_ports(&owner)?;
        let was_open = self.inner.open.lock().unwrap().get(&owner).is_some_and(|s| s.contains(workspace_id));
        let remaining = if row.shares_with.is_none() {
            // The owner: the container, its state and its open set pass on.
            let rec = ContainerRecord {
                row: row.clone(),
                firewall: firewall.clone(),
                ports: ports.clone(),
                context: self.db().container_context(workspace_id)?,
            };
            match self.hand_over(&rec) {
                Some(new) => new,
                None => return Ok(()),
            }
        } else {
            if let Some(set) = self.inner.open.lock().unwrap().get_mut(&owner) {
                set.remove(workspace_id);
            }
            owner
        };
        shared_owners().remove(workspace_id);
        // A fresh key: its old one names the container it leaves.
        let fresh = ContainerRow {
            workspace_id: workspace_id.to_string(),
            enabled: true,
            copy_skills: row.copy_skills,
            copy_mcp: row.copy_mcp,
            made_by: row.made_by.clone(),
            docker_key: Some(uuid::Uuid::new_v4().to_string()),
            ..Default::default()
        };
        self.db().put_container_row(&fresh)?;
        // Its new container is made on the context in use (ADR-0085).
        self.db().set_container_context(workspace_id, None)?;
        self.db().set_container_firewall(workspace_id, firewall.as_ref())?;
        self.db().set_container_ports(workspace_id, &ports)?;
        let nobody = {
            let mut open = self.inner.open.lock().unwrap();
            if was_open {
                open.entry(workspace_id.to_string()).or_default().insert(workspace_id.to_string());
            }
            let nobody = open.get(&remaining).is_none_or(|s| s.is_empty());
            if nobody {
                open.remove(&remaining);
            }
            nobody
        };
        if nobody {
            self.stop_now(&remaining);
        }
        self.set_phase(workspace_id, Phase::Stopped, None);
        self.changed(&remaining);
        Ok(())
    }

    /// **Run in**: put `workspace_id` into the container of `target` (or of
    /// its owner), or (`None`) give it a container of its own again.
    ///
    /// Joining deletes the joiner's own container and home, and makes the
    /// shared container again with the joiner's folder if it runs: the
    /// Window asked first, and restarts every open member's panes.
    pub fn set_shared_with(&self, workspace_id: &str, target: Option<&str>) -> Result<ContainerInfo, AbundioError> {
        self.share_with(workspace_id, target, true)
    }

    /// `set_shared_with`; `restart: false` joins a running container
    /// without making it again: the joiner waits for **Restart the shared
    /// container** (a new Workspace joining its **Profile container**).
    fn share_with(&self, workspace_id: &str, target: Option<&str>, restart: bool) -> Result<ContainerInfo, AbundioError> {
        let Some(target) = target else {
            if self.group(workspace_id).len() > 1 {
                self.leave(workspace_id)?;
            } else if self.lone_profile_owner(workspace_id) {
                // Out of the Profile container, into one of its own: the
                // Profile container waits, parked (ADR-0086).
                self.park(workspace_id, true)?;
                self.changed(workspace_id);
            }
            return Ok(self.info(workspace_id));
        };
        let me = self.facts(workspace_id)?;
        let them = self.facts(target)?;
        if self.is_orchestrator(workspace_id) || self.is_orchestrator(target) {
            return Err(AbundioError::InvalidOperation("the Orchestrator workspace never runs in a container".into()));
        }
        if me.profile_id != them.profile_id {
            return Err(AbundioError::InvalidOperation("only Workspaces of the same Profile can share a container".into()));
        }
        let owner = self.owner(target);
        if owner == workspace_id || self.owner(workspace_id) == owner {
            return Ok(self.info(workspace_id));
        }
        if !self.db().container_enabled(&owner)? {
            return Err(AbundioError::InvalidOperation("that Workspace does not run in a container".into()));
        }
        if !Path::new(&me.root).is_dir() || !mount_value_ok(&me.root) {
            return Err(AbundioError::InvalidOperation(
                "this Workspace's folder is missing or its path cannot be mounted in a container".into(),
            ));
        }
        if self.group(workspace_id).len() > 1 {
            if self.row(workspace_id).shares_with.is_none() {
                return Err(AbundioError::InvalidOperation(
                    "other Workspaces run in this Workspace's container: they must leave it first".into(),
                ));
            }
        }
        // The Profile container it owns alone waits, parked, rather than go.
        if self.lone_profile_owner(workspace_id) {
            self.park(workspace_id, true)?;
        }
        // Its own container, home, network and builder go (as Reset does).
        let mut row = self.row(workspace_id);
        // The Shared container it moves out of, if any.
        let old_owner = row.shares_with.clone();
        // Its own Docker, asked before anything changes: a container it
        // cannot reach (its context gone, or Docker stopped) would be lost
        // once its key is cleared below, so the join is refused and Reset
        // container deals with it first (ADR-0085).
        let own_docker = (row.shares_with.is_none() && (row.enabled || row.container.is_some()))
            .then(|| self.docker_for(workspace_id));
        if let (Some(Err(m)), Some(_)) = (&own_docker, &row.container) {
            return Err(AbundioError::ContainerUnavailable(format!(
                "This workspace's own container cannot be removed: {m} Reset container first, then join."
            )));
        }
        let was_open = {
            let mut open = self.inner.open.lock().unwrap();
            let mut was = open.remove(workspace_id).is_some_and(|s| s.contains(workspace_id));
            if let Some(old) = &row.shares_with {
                was |= open.get_mut(old).is_some_and(|s| s.remove(workspace_id));
            }
            was
        };
        if row.shares_with.is_none() {
            self.stop_now(workspace_id);
            // Also when no container was recorded: a failed build may have
            // left its network, home and builder.
            match own_docker {
                Some(Ok(docker)) => {
                    self.log(workspace_id, "Removing this Workspace's own container and its home folder…");
                    self.remove_docker_things(&*docker, &row);
                }
                Some(Err(m)) => self.log(workspace_id, &format!("Could not remove what a build left: {m}")),
                None => {}
            }
            hook_tokens().retain(|_, w| w != workspace_id);
            let gone = self.inner.states.lock().unwrap().remove(workspace_id);
            drop(gone);
        }
        row.enabled = true;
        row.shares_with = Some(owner.clone());
        row.docker_key = None;
        row.container = None;
        row.image = None;
        row.source = None;
        self.db().put_container_row(&row)?;
        // It runs on the shared container's context; its own is gone.
        self.db().set_container_context(workspace_id, None)?;
        shared_owners().insert(workspace_id.to_string(), owner.clone());
        if was_open {
            self.inner.open.lock().unwrap().entry(owner.clone()).or_default().insert(workspace_id.to_string());
        }
        let live = {
            let states = self.inner.states.lock().unwrap();
            states.get(&owner).is_some_and(|s| matches!(s.phase, Some(Phase::Ready) | Some(Phase::Preparing)))
        };
        if let Some(old) = old_owner.filter(|o| *o != owner) {
            let nobody = {
                let mut open = self.inner.open.lock().unwrap();
                let nobody = open.get(&old).is_none_or(|s| s.is_empty());
                if nobody {
                    open.remove(&old);
                }
                nobody
            };
            if nobody {
                self.stop_now(&old);
            }
            self.changed(&old);
        }
        if live && restart {
            self.log(&owner, &format!("{} joined: making the container again with its folder…", me.name));
            self.stop_now(&owner);
            self.prepare_owner(&owner)?;
        } else {
            self.changed(&owner);
        }
        Ok(self.info(workspace_id))
    }

    /// Containers whose Workspace no longer exists (deleted while this Host
    /// was not running): remove them. Runs in the background at start.
    pub fn remove_orphans(&self) {
        let me = self.clone();
        std::thread::spawn(move || {
            // On the context in use; a container on another is some record's.
            let Ok(docker) = me.docker_in_use() else { return };
            let out = docker.run(
                &s(&[
                    "ps",
                    "-a",
                    "--filter",
                    &format!("label=dev.abundio.install={}", install_id()),
                    "--format",
                    "{{.Label \"dev.abundio.workspace\"}}",
                ]),
                &[],
                None,
            );
            if !out.ok {
                return;
            }
            for ws in out.stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
                // Labelled with its Docker key: a container handed on (or a
                // leaver's fresh one) is still some record's.
                if me.workspace_exists(ws) == Some(false) && me.db().container_key_in_use(ws).ok() == Some(false) {
                    log::info!("[container] removing the container of deleted Workspace {ws}");
                    me.remove_docker_things(&*docker, &me.row(ws));
                }
            }
        });
    }

    // ── Skills ──

    /// Switch copying the user's skills in on each start (Workspace
    /// settings ▸ Container). Switched on while it runs, they are copied now.
    pub fn set_copy_skills(&self, member: &str, copy: bool) -> Result<ContainerInfo, AbundioError> {
        let workspace_id = &self.owner(member);
        let mut row = self.row(workspace_id);
        if row.copy_skills != copy {
            row.copy_skills = copy;
            self.db().put_container_row(&row)?;
            if copy && self.exec_target(workspace_id).ok().flatten().is_some() {
                self.copy_skills(workspace_id)?;
            }
            self.changed(workspace_id);
        }
        Ok(self.info(member))
    }

    /// **Copy now** (Workspace settings ▸ Container): the user's skills, and
    /// the Host's MCP servers while that switch is on.
    pub fn copy_now(&self, workspace_id: &str) -> Result<(), AbundioError> {
        let workspace_id = &self.owner(workspace_id);
        self.copy_skills(workspace_id)?;
        let me = self.clone();
        let ws = workspace_id.to_string();
        std::thread::spawn(move || me.share_mcp(&ws));
        Ok(())
    }

    // ── Shared MCP servers (ADR-0075) ──

    /// Switch copying the Host's MCP servers in. Switched on while it runs,
    /// they are copied now; switched off, what Abundio copied is removed.
    pub fn set_copy_mcp(&self, member: &str, copy: bool) -> Result<ContainerInfo, AbundioError> {
        let workspace_id = &self.owner(member);
        let mut row = self.row(workspace_id);
        if row.copy_mcp != copy {
            row.copy_mcp = copy;
            self.db().put_container_row(&row)?;
            let me = self.clone();
            let ws = workspace_id.to_string();
            std::thread::spawn(move || me.share_mcp(&ws));
            self.changed(workspace_id);
        }
        Ok(self.info(member))
    }

    /// The running container's files, probe, home and folder map.
    fn mcp_sides(&self, ws: &str) -> Option<(ExecFiles, ExecProbe, String, crate::container_paths::PathMap)> {
        let (target, home) = {
            let states = self.inner.states.lock().unwrap();
            let st = states.get(ws)?;
            (st.target.clone()?, st.home.clone()?)
        };
        let docker = self.docker_for(&self.owner(ws)).ok()?;
        let files = ExecFiles { docker: docker.clone(), container: target.container.clone(), user: target.user.clone() };
        let probe = ExecProbe { docker, container: target.container, user: target.user, shell: target.shell };
        Some((files, probe, home, target.path_map))
    }

    /// Copy the Host's MCP servers in (switch on) or remove the ones Abundio
    /// copied (switch off). Runs docker exec: never on a command's thread.
    fn share_mcp(&self, ws: &str) {
        let Some((files, probe, home, map)) = self.mcp_sides(ws) else { return };
        let lock = self.home_lock(ws);
        let _files = lock.lock().unwrap();
        if self.row(ws).copy_mcp {
            let host = crate::container_files::HostHome::for_user();
            let report = crate::shared_mcp::copy_servers(&self.enabled_agents(), &host, &files, &probe, &home, &map);
            if !report.copied.is_empty() {
                let n = report.copied.len();
                self.log(ws, &format!("Copied {n} MCP server{} into the container.", if n == 1 { "" } else { "s" }));
            }
            for s in &report.skipped {
                let agent = crate::shared_mcp::agent_label(&s.agent);
                self.log(ws, &format!("abundio: MCP server {} ({agent}) not copied: {}", s.name, s.reason));
            }
            for e in &report.errors {
                self.log(ws, &format!("abundio: copying MCP servers for {e}"));
            }
            if let Some(st) = self.inner.states.lock().unwrap().get_mut(ws) {
                st.mcp = Some(report);
            }
        } else {
            match crate::shared_mcp::remove_copied(&files, &home, &map) {
                Ok(0) => {}
                Ok(n) => self.log(ws, &format!("Removed the {n} MCP server{} Abundio had copied.", if n == 1 { "" } else { "s" })),
                Err(e) => self.log(ws, &format!("abundio: cannot remove the copied MCP servers: {e}")),
            }
            if let Some(st) = self.inner.states.lock().unwrap().get_mut(ws) {
                st.mcp = None;
            }
        }
        self.changed(ws);
    }

    /// Copy the user's Agent skills into the container: `~/.agents/skills`
    /// and Claude Code's and Lumo Code's own skills folders (links followed).
    pub fn copy_skills(&self, workspace_id: &str) -> Result<(), AbundioError> {
        let workspace_id = &self.owner(workspace_id);
        let target = self.exec_target(workspace_id)?.ok_or_else(|| {
            AbundioError::InvalidOperation("not a Container workspace".into())
        })?;
        let home = dirs::home_dir().ok_or_else(|| AbundioError::NotFound("home folder".into()))?;
        let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude"));
        let lumo = home.join(crate::agent_hooks::lumo_home_rel());
        let me = self.clone();
        let ws = workspace_id.to_string();
        std::thread::spawn(move || {
            for (parent, dest) in [(home.join(".agents"), ".agents"), (claude, ".claude"), (lumo, ".lumo")] {
                if !parent.join("skills").is_dir() {
                    continue;
                }
                let tar = crate::shell_env::no_window(&mut std::process::Command::new("tar"))
                    .args(["-h", "-c", "-f", "-", "--exclude", "skills/abundio", "skills"])
                    .current_dir(&parent)
                    .output();
                let Ok(tar) = tar else { continue };
                if !tar.status.success() {
                    me.log(&ws, &format!("abundio: cannot pack {}: {}", parent.display(), first_line(&String::from_utf8_lossy(&tar.stderr))));
                    continue;
                }
                let mut args = target.docker_argv[1..].to_vec();
                args.extend(s(&["exec", "-i", "-u", &target.user, &target.container, "sh", "-c"]));
                args.push(format!("mkdir -p \"$HOME/{dest}\" && tar -x -f - -C \"$HOME/{dest}\""));
                let docker = DockerCli { bin: PathBuf::from(&target.docker_argv[0]), context: String::new() };
                let out = run_raw(&docker.bin, &args, &target.docker_env, Some(&tar.stdout));
                if out.ok {
                    me.log(&ws, &format!("Copied skills from {} into the container.", parent.join("skills").display()));
                } else {
                    me.log(&ws, &format!("abundio: copying skills failed: {}", first_line(&out.stderr)));
                }
            }
        });
        Ok(())
    }
}

/// A remote Host's Client asks for a stream to a container's port over its
/// link (Port forwards land on the Client's computer).
impl crate::port_forward::StreamOpener for Containers {
    fn open(&self, workspace_id: &str, container_port: u16) -> Result<Box<dyn crate::port_forward::Duplex>, String> {
        self.open_port_stream(workspace_id, container_port)
    }
}

/// Run `bin args` as is (the argv already carries `--context`).
fn run_raw(bin: &Path, args: &[String], env: &[(String, String)], stdin: Option<&[u8]>) -> crate::docker::Output {
    use std::io::Write;
    let mut cmd = std::process::Command::new(bin);
    crate::shell_env::no_window(&mut cmd);
    cmd.args(args).envs(env.iter().cloned());
    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    cmd.stdin(if stdin.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() });
    let Ok(mut child) = cmd.spawn() else {
        return crate::docker::Output { ok: false, stdout: String::new(), stderr: "cannot run docker".into() };
    };
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&input);
        });
    }
    match child.wait_with_output() {
        Ok(o) => crate::docker::Output {
            ok: o.status.success(),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        },
        Err(e) => crate::docker::Output { ok: false, stdout: String::new(), stderr: e.to_string() },
    }
}

enum Fail {
    /// Docker itself cannot be used.
    Docker(String),
    /// The build or start failed.
    Build(String),
    /// Stopped, Reset or removed while it was being prepared.
    Cancelled,
    /// No `docker` command on this Host.
    DockerMissing,
}

impl Fail {
    fn message(self) -> String {
        match self {
            Fail::Docker(m) | Fail::Build(m) => m,
            Fail::Cancelled => "stopped while it was being prepared".into(),
            Fail::DockerMissing => DOCKER_MISSING.into(),
        }
    }
}

/// The shell integration scripts containers see: copies of the files only.
/// The Host's own folder is also its panes' `ZDOTDIR`, where zsh may keep
/// their history, which a container must never read.
fn container_integration_dir() -> Result<PathBuf, String> {
    let from = crate::pty_manager::prepare_shell_integration();
    let to = crate::app_paths::versioned_root().join("containers").join("shell-integration");
    std::fs::create_dir_all(&to).map_err(|e| format!("cannot make {}: {e}", to.display()))?;
    for name in [".zshenv", ".zshrc", ".bashrc", "abundio", "abundio-env"] {
        let src = from.join(name);
        if src.is_file() {
            std::fs::copy(&src, to.join(name)).map_err(|e| format!("cannot copy {name}: {e}"))?;
        }
    }
    std::fs::write(to.join("starship.toml"), crate::container_image::STARSHIP_TOML)
        .map_err(|e| format!("cannot write starship.toml: {e}"))?;
    Ok(to)
}

/// Which install made a container: its data folder. Two installs sharing
/// one Docker (the app and an `abundio-server` on one machine) never touch
/// each other's containers.
fn install_id() -> String {
    crate::app_paths::versioned_root().to_string_lossy().replace(['=', ','], "_")
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(400).collect()
}

/// The Host user's UID and GID (files the container makes in the project
/// stay theirs). 1000 where there is none (Windows).
fn host_ids() -> (u32, u32) {
    #[cfg(unix)]
    {
        let read = |flag: &str| {
            crate::shell_env::no_window(&mut std::process::Command::new("id"))
                .arg(flag)
                .output()
                .ok()
                .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().ok())
        };
        (read("-u").unwrap_or(1000), read("-g").unwrap_or(1000))
    }
    #[cfg(not(unix))]
    {
        (1000, 1000)
    }
}

/// Files in a container, read and written as its user through `docker exec`
/// (provisioning, Shared MCP servers).
#[derive(Clone)]
pub struct ExecFiles {
    docker: Arc<dyn Docker>,
    container: String,
    user: String,
}

impl ExecFiles {
    fn read_bytes(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        let out = self.docker.run(
            &s(&["exec", "-u", &self.user, &self.container, "sh", "-c", "[ -f \"$1\" ] || exit 3; cat \"$1\"", "sh", path]),
            &[],
            None,
        );
        if out.ok {
            Ok(Some(out.stdout.into_bytes()))
        } else if out.stderr.trim().is_empty() {
            Ok(None)
        } else {
            Err(first_line(&out.stderr))
        }
    }

    fn write_bytes(&self, path: &str, bytes: &[u8], secret: bool) -> Result<(), String> {
        let mode = if secret { "umask 077; " } else { "" };
        let script = format!("{mode}mkdir -p \"$(dirname \"$1\")\" && cat > \"$1.abundio-tmp\" && mv -f \"$1.abundio-tmp\" \"$1\"");
        let out = self.docker.run(&s(&["exec", "-i", "-u", &self.user, &self.container, "sh", "-c", &script, "sh", path]), &[], Some(bytes));
        if out.ok { Ok(()) } else { Err(first_line(&out.stderr)) }
    }

    /// Delete one of Abundio's OpenCode plugins. The 2.x one has a folder of
    /// its own (`plugins/abundio`), which goes too once empty; the 1.x one
    /// sits in the user's `plugin` folder, which stays.
    fn remove_plugin(&self, path: &str) -> Result<(), String> {
        let script = "rm -f \"$1\" || exit 1; d=$(dirname \"$1\"); case \"$d\" in */plugins/abundio) rmdir \"$d\" 2>/dev/null ;; esac; true";
        let out = self.docker.run(&s(&["exec", "-u", &self.user, &self.container, "sh", "-c", script, "sh", path]), &[], None);
        if out.ok { Ok(()) } else { Err(first_line(&out.stderr)) }
    }
}

/// Asks a running container what exists, in its user's login shell (the
/// PATH a pane gets).
pub struct ExecProbe {
    docker: Arc<dyn Docker>,
    container: String,
    user: String,
    shell: String,
}

impl crate::shared_mcp::Probe for ExecProbe {
    fn found(&self, asks: &[String]) -> Result<std::collections::HashSet<String>, String> {
        // Every ask starts with `c:` or `p:`, so none is read as an option.
        let mut args = s(&["exec", "-u", &self.user, &self.container, &self.shell, "-lc", crate::shared_mcp::PROBE_SCRIPT, "abundio-probe"]);
        args.extend(asks.iter().cloned());
        let out = self.docker.run(&args, &[], None);
        if !out.ok {
            return Err(first_line(&out.stderr));
        }
        Ok(out.stdout.lines().map(str::to_string).collect())
    }
}

impl crate::container_files::ContainerFiles for ExecFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        self.read_bytes(path)
    }
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        self.write_bytes(path, bytes, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docker::FakeDocker;

    #[test]
    fn names_carry_the_short_workspace_id() {
        let id = "3f2a9c1e-77aa-4b2b-9d1e-123456789abc";
        assert_eq!(short_id(id), "3f2a9c1e77aa");
        assert_eq!(container_name(id), "abundio-3f2a9c1e77aa");
        assert_eq!(home_volume(id), "abundio-home-3f2a9c1e77aa");
        assert_eq!(network_name(id), "abundio-net-3f2a9c1e77aa");
    }

    #[test]
    fn hostnames_are_tame() {
        assert_eq!(hostname_for("My App (v2)"), "my-app--v2");
        assert_eq!(hostname_for("!!!"), "workspace");
    }

    #[test]
    fn a_linked_worktree_names_its_main_git_folder() {
        assert_eq!(main_git_dir("gitdir: /src/app/.git/worktrees/feature\n").as_deref(), Some("/src/app/.git"));
        assert_eq!(main_git_dir("gitdir: /src/app/.git/modules/sub"), None);
        assert_eq!(main_git_dir("not a gitfile"), None);
    }

    #[test]
    fn only_a_docker_straight_on_linux_is_native() {
        assert!(engine_is_native(true, "Ubuntu 24.04", "docker --context default"));
        assert!(!engine_is_native(true, "Docker Desktop", "docker --context desktop-linux"));
        assert!(!engine_is_native(true, "Ubuntu", "docker --context colima"));
        assert!(!engine_is_native(false, "Ubuntu", "docker --context colima"));
    }

    #[test]
    fn the_shell_inside_follows_the_hosts_kind() {
        let both = "/usr/bin/zsh\n/bin/bash\n";
        assert_eq!(shell_inside("/bin/zsh", both), "/usr/bin/zsh");
        assert_eq!(shell_inside("/bin/bash", both), "/bin/bash");
        assert_eq!(shell_inside("/bin/zsh", "/bin/bash\n"), "/bin/bash");
        assert_eq!(shell_inside("/bin/zsh", ""), "/bin/sh");
        assert_eq!(shell_inside("/opt/homebrew/bin/fish", both), "/bin/bash");
    }

    #[test]
    fn a_pane_execs_with_env_names_only() {
        let t = ExecTarget {
            docker_argv: s(&["/usr/bin/docker", "--context", "colima"]),
            docker_env: vec![],
            container: "abundio-x".into(),
            user: "abundio".into(),
            shell: "/usr/bin/zsh".into(),
            path_map: crate::container_paths::PathMap::for_host("/src/app", "app", false),
            mounts: vec![crate::container_paths::PathMap::for_host("/p", "w", false)],
            hook_host: HOOK_HOST.into(),
            hook_port: 4000,
            hook_token: "t".into(),
        };
        let argv = t.exec_argv("/src/app", &s(&["SECRET"]), &s(&["/usr/bin/zsh", "-l", "-i"]));
        assert_eq!(
            argv,
            s(&["/usr/bin/docker", "--context", "colima", "exec", "-it", "-u", "abundio", "-w", "/src/app", "-e", "SECRET", "abundio-x", "/usr/bin/zsh", "-l", "-i"])
        );
    }

    #[test]
    fn container_hook_tokens_name_their_workspace_only() {
        let t = issue_hook_token("ws-a");
        assert_eq!(workspace_of_hook_token(&t).as_deref(), Some("ws-a"));
        assert_eq!(workspace_of_hook_token("other"), None);
        let t2 = issue_hook_token("ws-a");
        assert_eq!(workspace_of_hook_token(&t), None, "a new token replaces the old");
        assert_eq!(workspace_of_hook_token(&t2).as_deref(), Some("ws-a"));
    }

    fn manager(docker: Arc<FakeDocker>) -> (Containers, String) {
        manager_with(docker)
    }

    fn manager_with(docker: Arc<dyn Docker>) -> (Containers, String) {
        manager_cfg(docker, |_| {})
    }

    /// One that has an `abundio-server` for the firewall's resolver.
    fn fenced_manager(docker: Arc<FakeDocker>) -> (Containers, String) {
        let dir = std::env::temp_dir().join(format!("abundio-ct-dns-{}", uuid::Uuid::new_v4()));
        let dns = dir.clone();
        let (c, ws) = manager_cfg(docker, |cfg| {
            cfg.dns_dir = Some(dns.clone());
            cfg.server_binary = Box::new(move |_| Some(dns.join("abundio-server")));
        });
        // The resolver has taken any rules it is sent.
        let applied = crate::fence_resolver::applied_path(&dir, &crate::container_fence::chain_name(&ws));
        std::fs::create_dir_all(applied.parent().unwrap()).unwrap();
        std::fs::write(applied, format!("{{\"version\":{}}}", u64::MAX)).unwrap();
        (c, ws)
    }

    fn manager_cfg(docker: Arc<dyn Docker>, tweak: impl FnOnce(&mut ContainersConfig)) -> (Containers, String) {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let db = WorkspaceStore::new(conn);
        let dir = std::env::temp_dir().join(format!("abundio-ct-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ws = db.create("w", &dir.to_string_lossy(), "00000000-0000-0000-0000-000000000001").unwrap().workspace.id;
        let sink: Events = Arc::new(crate::event_sink::RecordingSink::default());
        let mut cfg = ContainersConfig { docker: Some(docker), agents_asked_file: Some(dir.join("agents-updated")), ..Default::default() };
        tweak(&mut cfg);
        let c = Containers::new(db, sink, cfg);
        c.set_hook_port(4000);
        (c, ws)
    }

    /// ADR-0101: after a crash a container the server left running is stopped
    /// before it is used again, once, and never another install's.
    #[test]
    fn a_container_left_running_by_a_crash_is_stopped_once() {
        let ours = format!("true {}", install_id());
        for (crashed, state, stops) in
            [(true, ours.as_str(), 1), (false, ours.as_str(), 0), (true, "true another-install", 0), (true, "true ", 0), (true, &ours[5..], 0)]
        {
            let d = Arc::new(FakeDocker::default());
            d.answer(&["container", "inspect"], true, state);
            let (c, ws) = manager(d.clone());
            c.set_enabled(&ws, true).unwrap();
            c.db().put_container_row(&ContainerRow { container: Some("abundio-w".into()), ..c.row(&ws) }).unwrap();
            if crashed {
                c.after_crash();
            }
            for _ in 0..2 {
                assert!(c.stop_left_running(&*d, &ws).is_ok());
            }
            let stopped = d.calls().iter().filter(|c| c[0] == "stop").count();
            assert_eq!(stopped, stops, "{crashed} {state}");
        }
    }

    fn ctxs(current: &str) -> Vec<DockerContext> {
        ["colima", "desktop-linux", "cloud"]
            .iter()
            .map(|n| DockerContext {
                name: n.to_string(),
                endpoint: if *n == "cloud" { "ssh://box".into() } else { format!("unix:///{n}.sock") },
                local: *n != "cloud",
                current: *n == current,
                automatic: false,
            })
            .collect()
    }

    /// The context `ws`'s container is on, as Docker calls would pick it.
    fn context_of(c: &Containers, ws: &str, contexts: &[DockerContext], has: &[&str]) -> Result<String, String> {
        let (ctx, unknown) = c.db().container_context(ws).unwrap();
        c.context_for(ws, contexts, ctx, unknown, true, &|x: &DockerContext| {
            if has.contains(&x.name.as_str()) {
                Lookup::Has
            } else {
                Lookup::HasNot
            }
        })
    }

    fn set_context_setting(c: &Containers, name: Option<&str>) {
        let mut hs = crate::host_settings::get(c.db()).unwrap().unwrap_or_else(|| crate::host_settings::HostSettings::from_installed(|_| false));
        hs.docker_context = name.map(str::to_string);
        crate::host_settings::set(c.db(), &hs).unwrap();
    }

    #[test]
    fn a_container_stays_on_the_context_it_was_made_on() {
        let (c, ws) = manager_cfg(Arc::new(FakeDocker::default()), |_| {});
        c.set_enabled(&ws, true).unwrap();
        set_context_setting(&c, Some("colima"));
        assert_eq!(context_of(&c, &ws, &ctxs("colima"), &[]).unwrap(), "colima");
        // The setting changes: the container stays; a new one would not.
        set_context_setting(&c, Some("desktop-linux"));
        assert_eq!(context_of(&c, &ws, &ctxs("colima"), &[]).unwrap(), "colima");
        assert_eq!(c.info(&ws).docker_context.as_deref(), Some("colima"));
        assert_eq!(c.info(&ws).context_in_use.as_deref(), Some("desktop-linux"));
    }

    #[test]
    fn a_container_whose_context_is_gone_is_refused_not_moved() {
        let (c, ws) = manager_cfg(Arc::new(FakeDocker::default()), |_| {});
        c.set_enabled(&ws, true).unwrap();
        c.db().set_container_context(&ws, Some("gone")).unwrap();
        let err = context_of(&c, &ws, &ctxs("colima"), &[]).unwrap_err();
        assert!(err.contains("\u{201c}gone\u{201d}") && err.contains("Reset container"), "{err}");
        assert_eq!(c.db().container_context(&ws).unwrap().0.as_deref(), Some("gone"));
        // Nor onto a context that now points at another machine.
        c.db().set_container_context(&ws, Some("cloud")).unwrap();
        assert!(context_of(&c, &ws, &ctxs("colima"), &[]).unwrap_err().contains("another machine"));
    }

    #[test]
    fn a_container_from_before_is_found_where_it_is() {
        let (c, ws) = manager_cfg(Arc::new(FakeDocker::default()), |_| {});
        c.set_enabled(&ws, true).unwrap();
        c.db().put_container_context(&ws, None, true).unwrap();
        set_context_setting(&c, Some("colima"));
        // Only desktop-linux has it: that is where it stays.
        assert_eq!(context_of(&c, &ws, &ctxs("colima"), &["desktop-linux"]).unwrap(), "desktop-linux");
        assert_eq!(c.db().container_context(&ws).unwrap(), (Some("desktop-linux".into()), false));
    }

    #[test]
    fn a_container_from_before_is_looked_for_again_while_a_context_gives_no_answer() {
        let d = Arc::new(FakeDocker::default());
        let (c, ws) = manager(d);
        c.set_enabled(&ws, true).unwrap();
        c.db().put_container_context(&ws, None, true).unwrap();
        let all = ctxs("desktop-linux");
        let stopped = |x: &DockerContext| if x.name == "colima" { Lookup::NoAnswer } else { Lookup::HasNot };
        // Colima is stopped: it runs on the one in use for now, pinned nowhere.
        assert_eq!(c.context_for(&ws, &all, None, true, true, &stopped).unwrap(), "desktop-linux");
        assert_eq!(c.db().container_context(&ws).unwrap(), (None, true));
        // Colima answers later and has it: found and pinned there.
        let found = |x: &DockerContext| if x.name == "colima" { Lookup::Has } else { Lookup::HasNot };
        assert_eq!(c.context_for(&ws, &all, None, true, true, &found).unwrap(), "colima");
        assert_eq!(c.db().container_context(&ws).unwrap().0.as_deref(), Some("colima"));
    }

    #[test]
    fn a_container_from_before_found_nowhere_takes_the_context_in_use() {
        let (c, ws) = manager_cfg(Arc::new(FakeDocker::default()), |_| {});
        c.set_enabled(&ws, true).unwrap();
        c.db().put_container_context(&ws, None, true).unwrap();
        set_context_setting(&c, Some("colima"));
        // On both: the one in use wins.
        assert_eq!(context_of(&c, &ws, &ctxs("colima"), &["colima", "desktop-linux"]).unwrap(), "colima");
    }

    #[test]
    fn reset_forgets_the_context_and_the_next_container_uses_the_one_in_use() {
        let (c, ws) = manager_cfg(Arc::new(FakeDocker::default()), |_| {});
        c.set_enabled(&ws, true).unwrap();
        c.db().set_container_context(&ws, Some("colima")).unwrap();
        c.reset(&ws).unwrap();
        assert_eq!(c.db().container_context(&ws).unwrap(), (None, false));
        set_context_setting(&c, Some("desktop-linux"));
        assert_eq!(context_of(&c, &ws, &ctxs("colima"), &[]).unwrap(), "desktop-linux");
    }

    #[test]
    fn the_automatic_context_is_remembered_and_kept_when_docker_switches() {
        let (c, _) = manager_cfg(Arc::new(FakeDocker::default()), |_| {});
        let ctx = |current: &str| {
            ["colima", "desktop-linux", "cloud"]
                .iter()
                .map(|n| DockerContext {
                    name: n.to_string(),
                    endpoint: if *n == "cloud" { "ssh://box".into() } else { format!("unix:///{n}.sock") },
                    local: *n != "cloud",
                    current: *n == current,
                    automatic: false,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(c.automatic_context(&ctx("colima")).unwrap().name, "colima");
        // `docker context use` elsewhere: Abundio stays where it was.
        assert_eq!(c.automatic_context(&ctx("desktop-linux")).unwrap().name, "colima");
        assert_eq!(c.automatic_context(&ctx("cloud")).unwrap().name, "colima");
    }

    /// The container counts as running, as `abundio-w`, user `abundio`.
    fn ready(c: &Containers, ws: &str) {
        let mut states = c.inner.states.lock().unwrap();
        let st = states.entry(ws.to_string()).or_default();
        st.phase = Some(Phase::Ready);
        st.target = Some(ExecTarget {
            docker_argv: vec!["docker".into()],
            docker_env: Vec::new(),
            container: "abundio-w".into(),
            user: "abundio".into(),
            shell: "/bin/zsh".into(),
            path_map: crate::container_paths::PathMap::for_host("/p", "w", false),
            mounts: vec![crate::container_paths::PathMap::for_host("/p", "w", false)],
            hook_host: HOOK_HOST.into(),
            hook_port: 4000,
            hook_token: "t".into(),
        });
    }

    #[test]
    fn a_container_that_stopped_outside_abundio_is_prepared_again() {
        let docker = Arc::new(FakeDocker::default());
        let (c, ws) = manager(docker.clone());
        c.db().put_container_row(&ContainerRow { workspace_id: ws.clone(), enabled: true, ..Default::default() }).unwrap();
        ready(&c, &ws);
        docker.answer(&["container", "inspect", "--format", "{{.State.Running}}"], true, "true\n");
        assert!(!c.revive_if_gone(&ws), "a running one is left alone");
        assert_eq!(c.info(&ws).phase, Phase::Ready);

        let docker = Arc::new(FakeDocker::default());
        let (c, ws) = manager(docker.clone());
        c.db().put_container_row(&ContainerRow { workspace_id: ws.clone(), enabled: true, ..Default::default() }).unwrap();
        ready(&c, &ws);
        docker.answer(&["container", "inspect", "--format", "{{.State.Running}}"], true, "false\n");
        assert!(c.revive_if_gone(&ws));
        assert!(c.inner.states.lock().unwrap()[&ws].target.is_none(), "panes no longer start in it");
        assert_ne!(c.info(&ws).phase, Phase::Ready);
    }

    fn turn_on_agents(c: &Containers, agents: &[&str]) {
        let mut settings: crate::host_settings::HostSettings = serde_json::from_str("{}").unwrap();
        for a in agents {
            settings.agent_switches.insert(a.to_string(), true);
        }
        crate::host_settings::set(c.db(), &settings).unwrap();
    }

    #[test]
    fn the_agents_stamp_is_the_week_unless_asked_this_week() {
        let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);
        // Friday 4 December 2026 is in ISO week 49; its Monday is 30 November.
        let now = at("2026-12-04T10:00:00Z");
        assert_eq!(agents_stamp_at(now, None), "2026-W49");
        assert_eq!(agents_stamp_at(now, Some(at("2026-11-29T23:59:59Z"))), "2026-W49");
        assert_eq!(agents_stamp_at(now, Some(at("2026-11-30T00:00:00Z"))), "2026-11-30T00:00:00Z");
        assert_eq!(agents_stamp_at(now, Some(at("2026-12-04T09:15:00Z"))), "2026-12-04T09:15:00Z");
        // A clock set back never yields a stamp from the future.
        assert_eq!(agents_stamp_at(now, Some(at("2026-12-05T00:00:00Z"))), "2026-W49");
        // The first days of January can belong to the year before's last week.
        assert_eq!(agents_stamp_at(at("2027-01-01T12:00:00Z"), None), "2026-W53");
    }

    #[test]
    fn the_versions_script_reads_each_agent_in_a_real_shell() {
        let dir = std::env::temp_dir().join(format!("abundio-vers-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let claude = dir.join("claude");
        std::fs::write(&claude, "#!/bin/sh\necho '2.1.0 (Claude Code)'\necho second line\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let agents = vec!["claude".to_string(), "codex".to_string()];
        let out = std::process::Command::new("sh")
            .args(["-c", &versions_script(&agents)])
            .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let versions = parse_versions(&agents, &String::from_utf8_lossy(&out.stdout));
        assert_eq!(
            versions,
            vec![
                AgentVersion { agent: "claude".into(), version: Some("2.1.0 (Claude Code)".into()) },
                AgentVersion { agent: "codex".into(), version: None },
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pasted_image_is_saved_in_the_container_home_as_its_user() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", "printf %s \"$HOME\""], true, "/home/dev");
        let (c, ws) = manager(d.clone());
        // An ordinary Workspace: not the container's business.
        assert_eq!(c.save_pasted_image(&ws, b"png").unwrap(), None);
        c.set_enabled(&ws, true).unwrap();
        // Not ready: refused, and nothing is written.
        let e = c.save_pasted_image(&ws, b"png").unwrap_err().to_string();
        assert!(e.contains(crate::pasted_images::E_CONTAINER_NOT_READY), "{e}");
        assert!(!d.called(&["exec", "-i"]));
        ready(&c, &ws);
        let name = crate::pasted_images::file_name(b"png");
        let path = c.save_pasted_image(&ws, b"png").unwrap().unwrap();
        assert_eq!(path, format!("/home/dev/.abundio/pasted-images/{name}"));
        let write = d.calls().into_iter().find(|a| a.first().is_some_and(|x| x == "exec") && a.get(1).is_some_and(|x| x == "-i")).unwrap();
        assert_eq!(
            write,
            s(&["exec", "-i", "-u", "abundio", "abundio-w", "sh", "-c", crate::pasted_images::CONTAINER_SCRIPT, "sh", &path])
        );
    }

    #[test]
    fn a_failed_container_write_is_a_save_failure() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["exec", "-i"], false, "disk full");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        ready(&c, &ws);
        let e = c.save_pasted_image(&ws, b"png").unwrap_err().to_string();
        assert!(e.contains(crate::pasted_images::E_SAVE_FAILED), "{e}");
        // An empty home falls back to the image's default.
        let d = Arc::new(FakeDocker::default());
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        ready(&c, &ws);
        assert!(c.save_pasted_image(&ws, b"png").unwrap().unwrap().starts_with("/home/abundio/.abundio/pasted-images/"));
        // A relative home writes nothing.
        let d = Arc::new(FakeDocker::default());
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", "printf %s \"$HOME\""], true, "home");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        ready(&c, &ws);
        assert!(c.save_pasted_image(&ws, b"png").unwrap_err().to_string().contains(crate::pasted_images::E_SAVE_FAILED));
        assert!(!d.called(&["exec", "-i"]));
    }

    #[test]
    fn agent_versions_ask_the_running_container() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c"], true, "claude\t2.1.0 (Claude Code)\ncodex\tcodex-cli 0.9.1\n");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        turn_on_agents(&c, &["codex", "claude"]);
        assert!(c.agent_versions(&ws).is_err(), "not running yet");
        ready(&c, &ws);
        let versions = c.agent_versions(&ws).unwrap();
        assert_eq!(versions[0], AgentVersion { agent: "claude".into(), version: Some("2.1.0 (Claude Code)".into()) });
        assert_eq!(versions[1], AgentVersion { agent: "codex".into(), version: Some("codex-cli 0.9.1".into()) });
    }

    #[test]
    fn update_agents_installs_them_again_in_the_running_container() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["exec", "-u", "root", "abundio-w", "sh", "-c", "uname -m"], true, "x86_64\n");
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", "printf %s \"$HOME\""], true, "/home/abundio");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        turn_on_agents(&c, &["codex", "claude"]);
        assert!(c.update_agents(&ws).is_err(), "not running yet");
        ready(&c, &ws);
        assert!(c.update_agents(&ws).unwrap().agents_updating);
        // Generous: the whole suite runs in parallel.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while c.info(&ws).agents_updating {
            assert!(std::time::Instant::now() < deadline, "the update never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(c.info(&ws).agents_message, None);
        let scripts: Vec<(String, String)> = d
            .calls()
            .into_iter()
            .filter(|a| a.len() == 7 && a[0] == "exec" && a[5] == "-c")
            .map(|a| (a[2].clone(), a[6].clone()))
            .collect();
        assert!(scripts.iter().any(|(u, s)| u == "root" && s.contains("npm install -g --no-fund --no-audit @openai/codex")), "{scripts:?}");
        assert!(scripts.iter().any(|(u, s)| u == "abundio" && s.contains("export HOME=/home/abundio;") && s.contains("claude.ai/install.sh")), "{scripts:?}");
        assert!(scripts.iter().any(|(u, s)| u == "root" && s.contains("ln -sf /home/abundio/.local/bin/claude /usr/local/bin/claude")), "{scripts:?}");
        // The next Agent layer build skips the cache: its stamp is now.
        let asked = c.agents_asked().expect("recorded");
        assert!(agents_stamp_at(chrono::Utc::now(), Some(asked)).ends_with('Z'));
        assert!(c.log_lines(&ws).iter().any(|l| l == "Agents updated."));
    }

    /// A ready container with OpenCode on, whose `opencode --version` says
    /// `version` and whose home holds `files` (path, text).
    fn with_opencode(version: &str, files: &[(&str, &str)]) -> (Arc<FakeDocker>, Containers, String) {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", "printf %s \"$HOME\""], true, "/home/abundio");
        d.answer(&["exec", "-u", "root", "abundio-w", "sh", "-c", "uname -m"], true, "x86_64\n");
        let ask = versions_script(&s(&["opencode"]));
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", &ask], true, &format!("opencode\t{version}\n"));
        let cat = "[ -f \"$1\" ] || exit 3; cat \"$1\"";
        for (path, text) in files {
            d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", cat, "sh", path], true, text);
        }
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", cat], false, "");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        turn_on_agents(&c, &["opencode"]);
        ready(&c, &ws);
        (d, c, ws)
    }

    fn wait_updated(c: &Containers, ws: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while c.info(ws).agents_updating {
            assert!(std::time::Instant::now() < deadline, "the update never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The paths written in, and the paths deleted, inside the container.
    fn files_touched(d: &FakeDocker) -> (Vec<String>, Vec<String>) {
        let calls = d.calls();
        let last = |has: &str| -> Vec<String> {
            calls.iter().filter(|a| a.iter().any(|x| x.contains(has))).filter_map(|a| a.last().cloned()).collect()
        };
        (last(".abundio-tmp"), last("rm -f \"$1\""))
    }

    const OC1: &str = "/home/abundio/.config/opencode/plugin/abundio.ts";
    const OC2: &str = "/home/abundio/.config/opencode/plugins/abundio/tui.ts";

    /// Abundio's own 1.x plugin, as a container on OpenCode 1 holds it.
    fn opencode_1_plugin() -> String {
        let home = tempfile::tempdir().unwrap();
        let on = s(&["opencode"]);
        let inside = crate::agent_hooks::ContainerVersions {
            opencode: crate::agent_hooks::OpenCodeMajor::V1,
            vibe: crate::agent_hooks::VibeHooks::TurnEnd,
        };
        crate::agent_hooks::provision_container_home(home.path(), Path::new(RELAY_SH), &on, inside).unwrap();
        std::fs::read_to_string(home.path().join(".config/opencode/plugin/abundio.ts")).unwrap()
    }

    #[test]
    fn update_agents_writes_the_hooks_of_the_opencode_now_inside() {
        let (d, c, ws) = with_opencode("opencode v2.5.1", &[(OC1, &opencode_1_plugin())]);
        c.update_agents(&ws).unwrap();
        wait_updated(&c, &ws);
        assert_eq!(c.info(&ws).agents_message, None);
        let (written, removed) = files_touched(&d);
        assert!(written.iter().any(|p| p == OC2), "{written:?}");
        assert!(!written.iter().any(|p| p == OC1), "{written:?}");
        assert_eq!(removed, [OC1]);
        // After the install, not before it.
        let calls = d.calls();
        let at = |has: &str| calls.iter().position(|a| a.iter().any(|x| x.contains(has))).unwrap();
        assert!(at("opencode.ai/v2/install") < at(".abundio-tmp"));
    }

    #[test]
    fn a_containers_own_vibe_is_asked_for_its_version() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", &versions_script(&s(&["opencode", "vibe"]))], true, "opencode\t\nvibe\tvibe 3.0.4\n");
        let (c, _) = manager(d.clone());
        let files = ExecFiles { docker: d, container: "abundio-w".into(), user: "abundio".into() };
        let versions = c.versions_inside(&files, &s(&["opencode", "vibe"]));
        assert_eq!(versions.get("vibe").map(String::as_str), Some("vibe 3.0.4"));
        assert_eq!(versions.len(), 1, "one that does not say is left out");
    }

    #[cfg(unix)]
    #[test]
    fn only_abundios_own_plugin_folder_is_removed() {
        // The script FakeDocker was asked to run, run on real folders.
        let d = Arc::new(FakeDocker::default());
        let files = ExecFiles { docker: d.clone(), container: "c".into(), user: "u".into() };
        let home = tempfile::tempdir().unwrap();
        for (rel, folder_stays) in [("plugin/abundio.ts", true), ("plugins/abundio/tui.ts", false)] {
            let file = home.path().join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "x").unwrap();
            files.remove_plugin(&file.to_string_lossy()).unwrap();
            let call = d.calls().pop().unwrap();
            assert!(std::process::Command::new("sh").args(&call[5..]).status().unwrap().success());
            assert!(!file.exists());
            assert_eq!(file.parent().unwrap().exists(), folder_stays, "{rel}");
        }
    }

    #[test]
    fn a_removed_containers_lock_goes_with_it_unless_held() {
        let (d, c, ws) = with_opencode("opencode v2.5.1", &[]);
        let held = c.home_lock(&ws);
        let row = c.row(&ws);
        c.remove_docker_things(&*d, &row);
        assert_eq!(c.inner.home_files.len(), 1, "held");
        drop(held);
        c.remove_docker_things(&*d, &row);
        assert!(c.inner.home_files.is_empty());
    }

    #[test]
    fn a_container_on_opencode_1_keeps_its_plugin() {
        let (d, c, ws) = with_opencode("1.19.6", &[]);
        let files = ExecFiles { docker: d.clone(), container: "abundio-w".into(), user: "abundio".into() };
        c.provision(&ws, &files, "/home/abundio", &s(&["opencode"])).unwrap();
        let (written, removed) = files_touched(&d);
        assert!(written.iter().any(|p| p == OC1) && !written.iter().any(|p| p == OC2), "{written:?}");
        assert!(removed.is_empty(), "{removed:?}");
    }

    #[test]
    fn an_unreadable_opencode_gets_the_2x_plugin_and_a_users_own_file_stays() {
        let (d, c, ws) = with_opencode("", &[(OC1, "// my own plugin\n")]);
        let files = ExecFiles { docker: d.clone(), container: "abundio-w".into(), user: "abundio".into() };
        c.provision(&ws, &files, "/home/abundio", &s(&["opencode"])).unwrap();
        let (written, removed) = files_touched(&d);
        assert!(written.iter().any(|p| p == OC2) && !written.iter().any(|p| p == OC1), "{written:?}");
        assert!(removed.is_empty(), "{removed:?}");
    }

    #[test]
    fn an_unreadable_opencode_1_keeps_its_plugin() {
        let (d, c, ws) = with_opencode("", &[(OC1, &opencode_1_plugin())]);
        let files = ExecFiles { docker: d.clone(), container: "abundio-w".into(), user: "abundio".into() };
        c.provision(&ws, &files, "/home/abundio", &s(&["opencode"])).unwrap();
        let (written, removed) = files_touched(&d);
        assert!(!written.iter().any(|p| p == OC1 || p == OC2), "{written:?}");
        assert!(removed.is_empty(), "{removed:?}");
    }

    #[test]
    fn with_hooks_off_an_update_still_clears_the_1x_plugin() {
        let (d, c, ws) = with_opencode("opencode v2.5.1", &[(OC1, &opencode_1_plugin())]);
        let mut settings = crate::host_settings::get(c.db()).unwrap().unwrap();
        settings.agent_hooks_enabled = false;
        crate::host_settings::set(c.db(), &settings).unwrap();
        c.update_agents(&ws).unwrap();
        wait_updated(&c, &ws);
        let (written, removed) = files_touched(&d);
        assert_eq!(removed, [OC1]);
        assert!(!written.iter().any(|p| p == OC2), "{written:?}");
    }

    #[test]
    fn one_agents_broken_config_does_not_stop_the_others() {
        let (d, c, ws) = with_opencode(
            "opencode v2.5.1",
            &[(OC1, &opencode_1_plugin()), ("/home/abundio/.claude/settings.json", "{ not json")],
        );
        let files = ExecFiles { docker: d.clone(), container: "abundio-w".into(), user: "abundio".into() };
        let err = c.provision(&ws, &files, "/home/abundio", &s(&["claude", "opencode"])).unwrap_err();
        assert!(err.contains("claude"), "{err}");
        let (written, removed) = files_touched(&d);
        assert!(written.iter().any(|p| p == OC2), "{written:?}");
        assert!(written.iter().any(|p| p.ends_with("SKILL.md")), "{written:?}");
        assert!(!written.iter().any(|p| p.ends_with("settings.json")), "the user's file is left as it is");
        assert_eq!(removed, [OC1]);
        assert!(!build_dir_of(&c.key_of(&ws)).join("home").exists(), "no copy stays on the Host");
    }

    #[test]
    fn hooks_that_cannot_be_written_after_an_update_are_shown() {
        let (d, c, ws) = with_opencode("opencode v2.5.1", &[]);
        d.answer(&["exec", "-i", "-u", "abundio", "abundio-w"], false, "read-only file system");
        c.update_agents(&ws).unwrap();
        wait_updated(&c, &ws);
        assert_eq!(
            c.info(&ws).agents_message.as_deref(),
            Some("the new versions are installed, but the Agents' status hooks could not be written: read-only file system")
        );
    }

    #[test]
    fn a_failed_update_says_why() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["exec", "-u", "abundio", "abundio-w", "sh", "-c", "printf %s \"$HOME\""], true, "/home/abundio");
        d.answer(&["exec", "-u", "root", "abundio-w", "sh", "-c", "uname -m"], true, "x86_64\n");
        // Every other root script (the npm installs) fails.
        d.answer(&["exec", "-u", "root", "abundio-w", "sh", "-c"], false, "npm: network unreachable");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        turn_on_agents(&c, &["codex"]);
        ready(&c, &ws);
        c.update_agents(&ws).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while c.info(&ws).agents_updating {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(c.info(&ws).agents_message.as_deref(), Some("the update stopped: npm: network unreachable"));
        // What did get installed still has its hooks written.
        assert!(files_touched(&d).0.iter().any(|p| p.ends_with("/.codex/hooks.json")), "{:?}", files_touched(&d));
    }

    #[test]
    fn an_ordinary_workspace_spawns_on_the_host() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        assert!(c.exec_target(&ws).unwrap().is_none());
        assert_eq!(c.info(&ws).phase, Phase::Off);
    }

    #[test]
    fn a_turns_tokens_are_read_inside_the_container_and_never_on_the_host_instead() {
        let d = Arc::new(FakeDocker::default());
        let ask = ["exec", "-i", "-u", "abundio", "abundio-w", SERVER_BIN, "turn-tokens"];
        d.answer(&ask, true, r#"{"models":[]}"#);
        let (c, ws) = manager(d.clone());
        assert_eq!(c.turn_tokens(&ws, "{}"), Ok(None), "an ordinary Workspace");
        c.set_enabled(&ws, true).unwrap();
        assert!(c.turn_tokens(&ws, "{}").is_err(), "not started");
        assert!(!d.called(&ask));
        ready(&c, &ws);
        assert_eq!(c.turn_tokens(&ws, "{}"), Ok(Some(r#"{"models":[]}"#.into())));
        d.answers.lock().unwrap().clear();
        d.answer(&ask, false, "No such container: abundio-w\nmore");
        assert_eq!(c.turn_tokens(&ws, "{}"), Err("No such container: abundio-w".into()));
    }

    #[test]
    fn a_container_workspace_refuses_a_spawn_until_ready() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        c.set_enabled(&ws, true).unwrap();
        let err = c.exec_target(&ws).unwrap_err().to_string();
        assert!(err.starts_with("Container not ready: "), "{err}");
    }

    #[test]
    fn docker_not_running_is_its_own_state_and_never_ready() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], false, "Cannot connect to the Docker daemon");
        let (c, ws) = manager(d);
        c.set_enabled(&ws, true).unwrap();
        assert!(matches!(c.prepare_now(&ws, 0), Err(Fail::Docker(_))));
        assert!(c.exec_target(&ws).is_err());
    }

    /// The Workspace's container exists already (the fake answers every
    /// inspect of it).
    fn already_made(c: &Containers, ws: &str) {
        let mut row = c.row(ws);
        row.container = Some("project1".into());
        c.db().put_container_row(&row).unwrap();
    }

    #[test]
    fn container_names_follow_the_workspace_name() {
        let names: Vec<String> = container_names_for("My Project").take(3).collect();
        assert_eq!(names, ["abundio-my-project", "abundio-my-project-2", "abundio-my-project-3"]);
        assert_eq!(container_names_for("!!!").next().unwrap(), "abundio-workspace");
    }

    #[test]
    fn a_new_container_takes_the_next_free_name() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        // The Workspace is "w": `abundio-w` and `abundio-w-2` are other
        // containers' names (the fake answers ok by default); `-3` is free.
        d.answer(&["container", "inspect", "--format", "{{.Id}}", "abundio-w-3"], false, "");
        d.answer(&["container", "inspect", "--format", "{{json .}}"], false, "");
        d.answer(&["run", "--rm", "--privileged"], false, "stop here");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        let _ = c.prepare_now(&ws, 0);
        assert!(d.called(&["create", "--init", "--name", "abundio-w-3"]), "{:?}", d.calls());
        assert_eq!(c.row(&ws).container.as_deref(), Some("abundio-w-3"));
        c.remove(&ws);
    }

    #[test]
    fn the_dockerfiles_used_are_recorded_and_the_layer_is_named_after_its_own() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        d.answer(&["container", "inspect", "--format", "{{.Id}}"], false, "");
        d.answer(&["container", "inspect", "--format", "{{json .}}"], false, "");
        d.answer(&["run", "--rm", "--privileged"], false, "stop here");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        assert!(c.dockerfiles(&ws).is_empty());
        let _ = c.prepare_now(&ws, 0);
        let used = c.dockerfiles(&ws);
        let titles: Vec<&str> = used.iter().map(|u| u.title.as_str()).collect();
        assert_eq!(titles, ["Abundio's Default image", "Agent layer"]);
        assert_eq!(used[0].text, crate::container_image::DEFAULT_DOCKERFILE);
        let layer = &used[1];
        assert_eq!(layer.image, crate::container_image::shared_layer_tag(&layer.text));
        assert!(layer.text.starts_with(&format!("FROM {}\n", used[0].image)), "{}", layer.text);
        assert_eq!(c.row(&ws).image.as_deref(), Some(layer.image.as_str()));
        assert!(d.called(&["build", "-t", &layer.image]));
        c.remove(&ws);
        assert!(!build_dir_of(&ws).exists());
        assert!(c.dockerfiles(&ws).is_empty());
    }

    #[test]
    fn docker_check_tells_running_from_stopped() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, "27.3.1");
        let (c, _) = manager(d);
        assert_eq!(c.docker_check(), DockerCheck { installed: true, running: true, message: None });
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], false, "Cannot connect to the Docker daemon");
        let (c, _) = manager(d);
        let check = c.docker_check();
        assert!(check.installed && !check.running);
        assert!(check.message.unwrap().starts_with("Docker isn't running."));
    }

    #[test]
    fn a_failed_fence_stops_the_container() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        d.answer(&["container", "inspect", "--format", "{{json .}}"], true, "{}");
        // The helper image exists, the fence script fails.
        d.answer(&["run", "--rm", "--network"], true, "192.168.5.2 STREAM host.docker.internal\n");
        d.answer(&["run", "--rm", "--privileged"], false, "iptables: Permission denied");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        already_made(&c, &ws);
        let err = match c.prepare_now(&ws, 0) {
            Err(Fail::Build(m)) => m,
            _ => panic!("expected a build failure"),
        };
        assert!(err.contains("network fence"), "{err}");
        assert!(!d.called(&["start"]), "never started without its fence");
        assert!(c.exec_target(&ws).is_err());
    }

    #[test]
    fn the_fence_holds_before_the_container_starts() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        d.answer(&["container", "inspect", "--format", "{{json .}}"], true, "{}");
        d.answer(&["run", "--rm", "--network"], true, "192.168.5.2 STREAM host.docker.internal\n");
        d.answer(&["run", "--rm", "--privileged"], true, "fenced\n");
        d.answer(&["image", "inspect"], true, "[]");
        d.answer(&["network", "inspect", "--format", GATEWAY_FORMAT], true, "172.30.0.1");
        d.answer(&["network", "inspect"], true, "172.30.0.0/16");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        already_made(&c, &ws);
        let _ = c.prepare_now(&ws, 0);
        let calls = d.calls();
        let fence = calls.iter().position(|a| a.starts_with(&s(&["run", "--rm", "--privileged"]))).expect("fenced");
        let start = calls.iter().position(|a| a.first().map(String::as_str) == Some("start")).expect("started");
        assert!(fence < start, "{calls:?}");
    }

    #[test]
    fn a_stop_while_preparing_cancels_it() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        d.answer(&["container", "inspect", "--format", "{{json .}}"], true, "{}");
        d.answer(&["run", "--rm", "--network"], true, "192.168.5.2 STREAM host.docker.internal\n");
        d.answer(&["run", "--rm", "--privileged"], true, "fenced\n");
        let (c, ws) = manager(d);
        c.set_enabled(&ws, true).unwrap();
        already_made(&c, &ws);
        let generation = c.generation(&ws);
        c.stop(&ws);
        assert!(matches!(c.prepare_now(&ws, generation), Err(Fail::Cancelled)));
        assert!(c.exec_target(&ws).is_err());
    }

    /// Closed and opened again while its build was still running: the
    /// cancelled build starts the new one when it ends.
    #[test]
    fn opening_again_during_a_cancelled_prepare_prepares_once_it_ends() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], false, "");
        let (c, ws) = manager(d);
        c.set_enabled(&ws, true).unwrap();
        // A prepare in flight, then a close.
        c.inner.states.lock().unwrap().get_mut(&ws).unwrap().busy = Some(c.generation(&ws));
        let old = c.generation(&ws);
        c.stop(&ws);
        assert_eq!(c.prepare(&ws).unwrap().phase, Phase::Preparing);
        assert!(c.inner.states.lock().unwrap()[&ws].prepare_again);
        // The old one ends, cancelled: a new one starts under the new generation.
        c.prepare_ended(&ws, old, Err(Fail::Cancelled));
        let busy = c.inner.states.lock().unwrap()[&ws].busy;
        assert!(busy.is_none() || busy == Some(c.generation(&ws)), "{busy:?}");
        assert_ne!(busy, Some(old));
        // It ends (Docker does not answer here) with a real state, not Stopped.
        for _ in 0..200 {
            if c.info(&ws).phase != Phase::Preparing {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(c.info(&ws).phase, Phase::DockerUnavailable);
        c.remove(&ws);
    }

    /// A build that fails after a close says nothing: the container is
    /// Stopped, not Failed.
    #[test]
    fn a_failure_after_a_stop_leaves_it_stopped() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        c.set_enabled(&ws, true).unwrap();
        let old = c.generation(&ws);
        c.inner.states.lock().unwrap().get_mut(&ws).unwrap().busy = Some(old);
        c.stop(&ws);
        c.prepare_ended(&ws, old, Err(Fail::Build("cannot build".into())));
        assert_eq!(c.info(&ws).phase, Phase::Stopped);
        assert!(c.inner.states.lock().unwrap()[&ws].busy.is_none());
    }

    #[test]
    fn copying_skills_is_on_by_default_and_switched_per_workspace() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        c.set_enabled(&ws, true).unwrap();
        assert!(c.info(&ws).copy_skills);
        assert!(!c.set_copy_skills(&ws, false).unwrap().copy_skills);
        assert!(!c.row(&ws).copy_skills);
        // Switched back on while it is not running: nothing to copy into yet.
        assert!(c.set_copy_skills(&ws, true).unwrap().copy_skills);
        // Shared MCP servers (ADR-0075): on by default, switched per Workspace.
        assert!(c.info(&ws).copy_mcp);
        assert!(!c.set_copy_mcp(&ws, false).unwrap().copy_mcp);
        assert!(!c.row(&ws).copy_mcp);
        assert!(c.info(&ws).mcp.is_none());
        assert!(c.set_copy_mcp(&ws, true).unwrap().copy_mcp);
    }

    struct NoOpen;
    impl crate::port_forward::StreamOpener for NoOpen {
        fn open(&self, _: &str, _: u16) -> Result<Box<dyn crate::port_forward::Duplex>, String> {
            Err("no container here".into())
        }
    }

    fn port_states(c: &Containers, ws: &str) -> Vec<(u16, Option<bool>)> {
        c.info(ws).ports.iter().map(|p| (p.port, p.forwarded)).collect()
    }

    #[test]
    fn ports_follow_the_policy_until_switched_and_off_closes_them() {
        use crate::container_store::PortPolicy;
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        c.set_enabled(&ws, true).unwrap();
        // A Workspace switched to a container starts on Ask me.
        assert_eq!(c.info(&ws).port_policy, PortPolicy::Ask);
        // Forward automatically.
        c.set_port_policy(&ws, PortPolicy::Forward).unwrap();
        c.ports_seen(&ws, vec![5173, 3000, 5173], Arc::new(NoOpen));
        assert_eq!(port_states(&c, &ws), vec![(3000, Some(true)), (5173, Some(true))]);
        let forwarded = |c: &Containers| {
            let mut p: Vec<u16> = c.info(&ws).forwards.iter().map(|f| f.container_port).collect();
            p.sort_unstable();
            p
        };
        assert_eq!(forwarded(&c), vec![3000, 5173]);
        // Switched off: no longer forwarded, and remembered.
        c.set_port(&ws, 5173, false).unwrap();
        assert_eq!(forwarded(&c), vec![3000]);
        assert_eq!(port_states(&c, &ws), vec![(3000, Some(true)), (5173, Some(false))]);
        // Ask me: a new port waits for an answer; switched ones keep theirs.
        c.set_port_policy(&ws, PortPolicy::Ask).unwrap();
        c.ports_seen(&ws, vec![3000, 5173, 8080], Arc::new(NoOpen));
        assert!(port_states(&c, &ws).contains(&(8080, None)));
        assert!(!forwarded(&c).contains(&8080));
        c.set_port(&ws, 8080, true).unwrap();
        assert!(forwarded(&c).contains(&8080));
        // Not now forgets the choice: the policy decides again.
        c.forget_port(&ws, 5173).unwrap();
        assert!(port_states(&c, &ws).contains(&(5173, None)));
        // Never: closed until switched on.
        c.set_port_policy(&ws, PortPolicy::Never).unwrap();
        assert!(port_states(&c, &ws).contains(&(5173, Some(false))));
        assert!(c.set_port(&ws, 0, true).is_err());
        c.inner.forwards.stop_all();
    }

    #[test]
    fn a_workspace_follows_the_default_firewall_until_it_has_its_own() {
        use crate::container_firewall::{Firewall, FirewallMode};
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        c.set_enabled(&ws, true).unwrap();
        let info = c.info(&ws);
        assert_eq!((info.firewall.mode, info.firewall_own), (FirewallMode::Open, false));
        c.set_default_firewall(Firewall { mode: FirewallMode::Block, block: vec!["x.com".into()], ..Default::default() })
            .unwrap();
        assert_eq!(c.info(&ws).firewall.mode, FirewallMode::Block, "the default is followed");
        let own = c
            .set_firewall(
                &ws,
                Some(Firewall {
                    mode: FirewallMode::Allow,
                    allow: vec!["https://GitHub.com/x".into()],
                    ..Default::default()
                }),
            )
            .unwrap();
        assert!(own.firewall_own);
        assert_eq!(own.firewall.allow, vec!["github.com".to_string()], "stored in its canonical form");
        let bad = Firewall { mode: FirewallMode::Allow, allow: vec!["not a site".into()], ..Default::default() };
        assert!(c.set_firewall(&ws, Some(bad)).is_err());
        assert_eq!(c.info(&ws).firewall.mode, FirewallMode::Allow, "a refused change keeps the rules");
        let back = c.set_firewall(&ws, None).unwrap();
        assert_eq!((back.firewall.mode, back.firewall_own), (FirewallMode::Block, false));
    }

    #[test]
    fn switching_on_what_is_on_leaves_a_running_container_alone() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        c.set_enabled(&ws, true).unwrap();
        ready(&c, &ws);
        c.set_enabled(&ws, true).unwrap();
        assert_eq!(c.info(&ws).phase, Phase::Ready);
        assert!(c.exec_target(&ws).unwrap().is_some());
    }

    /// The image's `$HOME` is the project's to set: a comma in it would add
    /// `--mount` fields (a bind of the Host's files). The home volume goes to
    /// the layer's own home, and no mount value may carry a comma.
    #[test]
    fn the_home_volume_never_takes_the_images_home() {
        assert!(mount_value_ok("/home/abundio"));
        for bad in ["/h,type=bind,source=/Users,target=/host", "/h\"x", "/h\nx", ""] {
            assert!(!mount_value_ok(bad), "{bad:?}");
        }
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        d.answer(&["run", "--rm", "--entrypoint", "sh"], true, "/h,type=bind,source=/Users,target=/host");
        d.answer(&["container", "inspect", "--format", "{{json .}}"], false, "");
        d.answer(&["container", "inspect", "--format", "{{.Id}}"], false, "");
        d.answer(&["run", "--rm", "--privileged"], false, "stop here");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        let _ = c.prepare_now(&ws, 0);
        let create = d.calls().into_iter().find(|a| a.first().map(String::as_str) == Some("create")).expect("made");
        let home = create.iter().find(|a| a.starts_with("type=volume")).expect("home mount");
        assert!(home.ends_with(",target=/home/abundio") && home.matches(',').count() == 2, "{home}");
        assert!(!create.iter().any(|a| a.contains("/Users,")), "{create:?}");
        c.remove(&ws);
    }

    #[test]
    fn a_container_made_for_another_folder_is_made_again() {
        assert!(folder_moved("/old", "/new"));
        assert!(!folder_moved("/new", "/new"));
        // Made before the label: kept.
        assert!(!folder_moved("", "/new"));
        assert!(!folder_moved("<no value>", "/new"));

        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        d.answer(&["container", "inspect", "--format", FOLDER_LABEL_FORMAT], true, "/somewhere/else\n");
        d.answer(&["container", "inspect", "--format", "{{.Id}}"], false, "");
        d.answer(&["run", "--rm", "--privileged"], false, "stop here");
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        already_made(&c, &ws);
        let _ = c.prepare_now(&ws, 0);
        assert!(d.called(&["rm", "-f", "project1"]), "{:?}", d.calls());
        assert!(d.called(&["create", "--init"]), "{:?}", d.calls());
        let root = c.folder_of(&ws).unwrap();
        assert!(d.calls().iter().any(|a| a.contains(&format!("{FOLDER_LABEL}={root}"))), "{:?}", d.calls());
        // Its home folder stays.
        assert!(!d.called(&["volume", "rm"]));
        c.remove(&ws);
    }

    #[test]
    fn a_deleted_workspaces_container_is_removed_from_its_record_read_before() {
        let d = Arc::new(FakeDocker::default());
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        already_made(&c, &ws);
        let rows = c.rows_of([&ws]);
        c.db().delete(&ws).unwrap();
        // The record went with the Workspace.
        assert!(c.db().container_row(&ws).unwrap().is_none());
        for row in rows {
            c.remove_row(row);
        }
        assert!(d.called(&["rm", "-f", "project1"]), "{:?}", d.calls());
        assert!(d.called(&["volume", "rm", "-f", &home_volume(&ws)]));
    }

    #[test]
    fn adding_an_existing_worktree_again_keeps_its_record() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        let other = c.db().create("wt", "/tmp/abundio-wt-keep", "00000000-0000-0000-0000-000000000001").unwrap().workspace.id;
        c.set_enabled(&ws, true).unwrap();
        c.db()
            .put_container_row(&ContainerRow {
                workspace_id: other.clone(),
                enabled: false,
                container: Some("abundio-kept".into()),
                copy_skills: false,
                ..Default::default()
            })
            .unwrap();
        assert!(!c.inherit(&other, &ws, None).unwrap(), "the user's switch stays off");
        let row = c.row(&other);
        assert_eq!(row.container.as_deref(), Some("abundio-kept"));
        assert!(!row.copy_skills);
    }

    #[test]
    fn a_dot_git_file_naming_another_folder_is_refused() {
        let dir = std::env::temp_dir().join(format!("abundio-gitfile-{}", uuid::Uuid::new_v4()));
        let other = dir.join("elsewhere");
        let wt = dir.join("wt");
        std::fs::create_dir_all(other.join("worktrees").join("x")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        // Not a repository at all.
        std::fs::write(wt.join(".git"), format!("gitdir: {}/worktrees/x\n", other.display())).unwrap();
        assert!(checked_main_git_dir(&wt).is_err());
        // A repository, but its worktree record points somewhere else.
        for n in ["HEAD", "objects", "refs"] {
            std::fs::create_dir_all(other.join(n)).unwrap();
        }
        std::fs::write(other.join("worktrees/x/gitdir"), format!("{}/nope/.git\n", dir.display())).unwrap();
        assert!(checked_main_git_dir(&wt).is_err());
        // Its own.
        std::fs::write(other.join("worktrees/x/gitdir"), format!("{}/.git\n", wt.display())).unwrap();
        assert_eq!(checked_main_git_dir(&wt).unwrap(), Some(std::fs::canonicalize(&other).unwrap()));
        // Not a linked worktree.
        assert_eq!(checked_main_git_dir(&other).unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_container_workspaces_folder_is_marked_container_writable() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        let root = c.facts(&ws).unwrap().root;
        let inside = Path::new(&root).join(".git");
        assert!(!is_container_writable(&inside));
        c.remember_writable(&ws, &root);
        assert!(is_container_writable(&inside));
    }

    /// A container can rewrite its worktree's `.git` file: the main `.git`
    /// it had mounted stays marked, from the record, after a restart.
    #[test]
    fn a_main_git_folder_stays_marked_after_its_worktrees_git_file_is_rewritten() {
        let dir = std::env::temp_dir().join(format!("abundio-taint-{}", uuid::Uuid::new_v4()));
        let main = dir.join("repo/.git");
        let wt = dir.join("wt");
        for n in ["HEAD", "objects", "refs", "worktrees/wt"] {
            std::fs::create_dir_all(main.join(n)).unwrap();
        }
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}/worktrees/wt\n", main.display())).unwrap();
        std::fs::write(main.join("worktrees/wt/gitdir"), format!("{}/.git\n", wt.display())).unwrap();
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        c.remember_writable(&ws, &wt.to_string_lossy());
        // Tampered with from inside.
        std::fs::write(wt.join(".git"), "gitdir: /nonexistent\n").unwrap();
        let real_main = std::fs::canonicalize(&main).unwrap().to_string_lossy().into_owned();
        assert!(c.db().container_writable_dirs().unwrap().contains(&real_main));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_existing_containers_writable_mounts_are_recorded() {
        let d = Arc::new(FakeDocker::default());
        let (c, ws) = manager(d.clone());
        d.answer(
            &["container", "inspect", "--format", "{{json .Mounts}}"],
            true,
            r#"[{"Type":"bind","Source":"/srv/repo/.git","RW":true},{"Type":"bind","Source":"/opt/x","RW":false},{"Type":"volume","Source":"/var/v","RW":true}]"#,
        );
        c.remember_mounts(&ws, &*d, "abundio-w");
        let dirs = c.db().container_writable_dirs().unwrap();
        assert!(dirs.iter().any(|p| p.ends_with("/srv/repo/.git")));
        assert!(!dirs.iter().any(|p| p.ends_with("/opt/x") || p.ends_with("/var/v")));
    }

    #[test]
    fn a_build_context_outside_the_workspace_is_refused() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        d.answer(&["container", "inspect", "--format", "{{json .}}"], false, "");
        let (c, ws) = manager(d.clone());
        let root = c.facts(&ws).unwrap().root;
        std::fs::create_dir_all(Path::new(&root).join(".devcontainer")).unwrap();
        std::fs::write(Path::new(&root).join(".devcontainer/Dockerfile"), "FROM debian\n").unwrap();
        std::fs::write(
            Path::new(&root).join(".devcontainer/devcontainer.json"),
            r#"{ "build": { "dockerfile": "Dockerfile", "context": "../.." } }"#,
        )
        .unwrap();
        c.set_enabled(&ws, true).unwrap();
        let err = match c.prepare_now(&ws, 0) {
            Err(Fail::Build(m)) => m,
            _ => panic!("expected a refusal"),
        };
        assert!(err.contains("outside the Workspace folder"), "{err}");
        assert!(!d.called(&["build"]));
    }

    #[test]
    fn switching_off_stops_and_spawns_on_the_host_again() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        c.set_enabled(&ws, true).unwrap();
        c.set_enabled(&ws, false).unwrap();
        assert!(c.exec_target(&ws).unwrap().is_none());
        assert_eq!(c.info(&ws).phase, Phase::Off);
    }

    #[test]
    fn a_worktree_of_a_container_workspace_is_one_too() {
        let (c, ws) = manager(Arc::new(FakeDocker::default()));
        let other = c
            .db()
            .create("wt", "/tmp/abundio-wt-test", "00000000-0000-0000-0000-000000000001")
            .unwrap()
            .workspace
            .id;
        assert!(!c.inherit(&other, &ws, None).unwrap());
        c.set_enabled(&ws, true).unwrap();
        assert!(c.inherit(&other, &ws, Some(&ws)).unwrap());
        assert!(c.info(&other).enabled);
        assert_eq!(c.db().containers_made_by(&ws).unwrap(), vec![other]);
    }

    /// A Container workspace's Agent never makes a worktree that runs on the
    /// Host, even when the repository's main worktree is not a container.
    #[test]
    fn a_container_agents_worktree_is_a_container_whatever_its_primary() {
        let (c, boxed) = manager(Arc::new(FakeDocker::default()));
        let pid = "00000000-0000-0000-0000-000000000001";
        let main = c.db().create("main", "/tmp/abundio-inh-main", pid).unwrap().workspace.id;
        let fresh = c.db().create("new", "/tmp/abundio-inh-new", pid).unwrap().workspace.id;
        let off = c.db().create("off", "/tmp/abundio-inh-off", pid).unwrap().workspace.id;
        c.set_enabled(&boxed, true).unwrap();
        // The main worktree is ordinary: the new one is a container anyway.
        assert!(c.inherit(&fresh, &main, Some(&boxed)).unwrap());
        assert!(c.db().container_enabled(&fresh).unwrap());
        assert!(c.db().containers_made_by(&boxed).unwrap().contains(&fresh));
        // One the user switched off is refused.
        c.set_enabled(&off, true).unwrap();
        c.set_enabled(&off, false).unwrap();
        assert!(c.inherit(&off, &main, Some(&boxed)).is_err());
        // An ordinary Agent's worktree of an ordinary primary stays ordinary.
        assert!(!c.inherit(&off, &main, Some(&main)).unwrap());
    }

    /// The fence is IPv4 only: a network with IPv6 is never fenced, and
    /// making the container makes its network again without it.
    #[test]
    fn a_network_with_ipv6_is_made_again_and_never_fenced() {
        let d = Arc::new(FakeDocker::default());
        let (c, ws) = manager(d.clone());
        let net = network_name(&ws);
        d.answer(&["network", "inspect", "--format", "{{.EnableIPv6}}"], true, "true\n");
        d.answer(&["network", "inspect", &net], false, "no such network");
        d.answer(&["run", "--rm", "--network"], true, "192.168.5.2 STREAM host.docker.internal\n");
        d.answer(&["network", "inspect", "--format", GATEWAY_FORMAT], true, "172.30.0.1");
        d.answer(&["network", "inspect"], true, "172.30.0.0/16");
        c.set_enabled(&ws, true).unwrap();
        already_made(&c, &ws);
        let err = c.fence(&*d, &ws, FenceCtx { native: false, hook_port: 4000, arch: "x86_64".into() }).unwrap_err();
        assert!(err.contains("IPv6"), "{err}");
        assert!(!d.called(&["run", "--rm", "--privileged"]), "no fence script ran");
        let facts = c.facts(&ws).unwrap();
        let mut row = c.row(&ws);
        let _ = c.create(&*d, &ws, &facts, &c.plan(&ws), "x86_64", false, &mut row);
        assert!(d.called(&["network", "rm", &net]));
        assert!(d.calls().iter().any(|a| a.starts_with(&s(&["network", "create", "--ipv6=false"]))));
    }

    /// A Docker engine as a fenced build sees it.
    fn fenced_build_docker() -> Arc<FakeDocker> {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["run", "--rm", "--network"], true, "192.168.5.2 STREAM host.docker.internal\n");
        d.answer(&["run", "--rm", "--privileged"], true, "fenced\n");
        d.answer(&["network", "inspect", "--format", GATEWAY_FORMAT], true, "172.30.0.1");
        d.answer(&["network", "inspect", "--format", "{{.Id}}"], true, "net123\n");
        d.answer(&["network", "inspect"], true, "172.30.0.0/16");
        d.answer(&["image", "inspect"], true, "[]");
        d.answer(&["container", "inspect", "--format", "{{.State.Running}}"], true, "true\n");
        d.answer(&["logs"], true, "abundio dns: listening on 53853\n");
        d
    }

    fn with_devcontainer(c: &Containers, ws: &str, json: &str) {
        let root = c.facts(ws).unwrap().root;
        std::fs::create_dir_all(Path::new(&root).join(".devcontainer")).unwrap();
        std::fs::write(Path::new(&root).join(".devcontainer/Dockerfile"), "FROM debian\nRUN make\n").unwrap();
        std::fs::write(Path::new(&root).join(".devcontainer/devcontainer.json"), json).unwrap();
    }

    fn position(calls: &[Vec<String>], prefix: &[&str]) -> usize {
        calls.iter().position(|a| a.starts_with(&s(prefix))).unwrap_or_else(|| panic!("no {prefix:?} in {calls:?}"))
    }

    /// ADR-0078: a project's Dockerfile and the Agent layer on it are built
    /// in the Workspace's BuildKit container, on its network, after the
    /// fence holds; then the builder stops.
    #[test]
    fn a_project_dockerfile_is_built_in_the_fenced_builder() {
        let d = fenced_build_docker();
        let (c, ws) = fenced_manager(d.clone());
        with_devcontainer(&c, &ws, r#"{ "build": { "dockerfile": "Dockerfile", "args": { "V": "1" } } }"#);
        c.set_enabled(&ws, true).unwrap();
        let facts = c.facts(&ws).unwrap();
        let mut row = c.row(&ws);
        // The builds come first; the fake has no free container name after.
        let _ = c.create(&*d, &ws, &facts, &c.plan(&ws), "x86_64", false, &mut row);
        let calls = d.calls();
        let net = network_name(&ws);
        let name = builder_name(&ws);
        let fence = position(&calls, &["run", "--rm", "--privileged"]);
        let made = position(&calls, &["run", "-d", "--name", &name]);
        let bake = position(&calls, &["buildx", "bake", "--builder", &name]);
        let stopped = position(&calls, &["stop", "-t", "1", &name]);
        assert!(fence < made && made < bake && bake < stopped, "{calls:?}");
        let run = &calls[made];
        assert!(run.windows(2).any(|w| w == ["--network", net.as_str()]), "{run:?}");
        assert!(run.windows(2).any(|w| w == ["--dns", "172.30.0.1"]), "{run:?}");
        assert!(run.contains(&BUILDKIT_IMAGE.to_string()));
        let root = std::fs::canonicalize(&facts.root).unwrap();
        assert!(calls[bake].contains(&format!("fs.read={}", root.display())), "{:?}", calls[bake]);
        assert!(!d.called(&["build"]), "nothing is built outside the fence");
        let bake_file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(build_dir_of(&ws).join("bake.json")).unwrap()).unwrap();
        assert_eq!(bake_file["target"]["layer"]["contexts"][bake_base(&ws)], "target:project");
        assert_eq!(bake_file["target"]["project"]["args"]["V"], "1");
        let layer = std::fs::read_to_string(build_dir_of(&ws).join("Dockerfile.layer")).unwrap();
        assert!(layer.starts_with(&format!("FROM {}\n", bake_base(&ws))), "{layer}");
        remove_build_dir(&ws);
    }

    #[test]
    fn a_project_image_gets_its_agent_layer_in_the_fenced_builder() {
        let d = fenced_build_docker();
        let (c, ws) = fenced_manager(d.clone());
        with_devcontainer(&c, &ws, r#"{ "image": "mcr.microsoft.com/devcontainers/base:debian" }"#);
        c.set_enabled(&ws, true).unwrap();
        let facts = c.facts(&ws).unwrap();
        let mut row = c.row(&ws);
        // The builds come first; the fake has no free container name after.
        let _ = c.create(&*d, &ws, &facts, &c.plan(&ws), "x86_64", false, &mut row);
        let calls = d.calls();
        let name = builder_name(&ws);
        assert!(position(&calls, &["run", "--rm", "--privileged"]) < position(&calls, &["buildx", "build", "--builder", &name]));
        assert!(!d.called(&["pull"]) && !d.called(&["build"]), "{calls:?}");
        let layer = std::fs::read_to_string(build_dir_of(&ws).join("Dockerfile.layer")).unwrap();
        assert!(layer.starts_with("FROM mcr.microsoft.com/devcontainers/base:debian\n"), "{layer}");
        remove_build_dir(&ws);
    }

    #[test]
    fn without_buildx_the_classic_builder_builds_on_the_fenced_network() {
        let d = fenced_build_docker();
        d.answers.lock().unwrap().insert(0, (s(&["buildx"]), crate::docker::Output { ok: false, stdout: String::new(), stderr: "unknown command".into() }));
        let (c, ws) = fenced_manager(d.clone());
        with_devcontainer(&c, &ws, r#"{ "build": { "dockerfile": "Dockerfile" } }"#);
        c.set_enabled(&ws, true).unwrap();
        let facts = c.facts(&ws).unwrap();
        let mut row = c.row(&ws);
        // The builds come first; the fake has no free container name after.
        let _ = c.create(&*d, &ws, &facts, &c.plan(&ws), "x86_64", false, &mut row);
        let net = network_name(&ws);
        let builds: Vec<_> = d.streamed.lock().unwrap().iter().filter(|(a, _)| a[0] == "build").cloned().collect();
        assert_eq!(builds.len(), 2, "the project's image, then the Agent layer: {builds:?}");
        for (args, env) in &builds {
            assert!(args.windows(2).any(|w| w == ["--network", net.as_str()]), "{args:?}");
            assert!(env.contains(&("DOCKER_BUILDKIT".into(), "0".into())), "{env:?}");
        }
        assert!(!d.called(&["run", "-d", "--name", &builder_name(&ws)]), "no builder container");
        let calls = d.calls();
        assert!(position(&calls, &["run", "--rm", "--privileged"]) < position(&calls, &["build"]));
        remove_build_dir(&ws);
    }

    /// Abundio's own Default image and its Agent layer build as before.
    #[test]
    fn the_default_image_builds_without_the_fenced_builder() {
        let d = fenced_build_docker();
        let (c, ws) = fenced_manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        let facts = c.facts(&ws).unwrap();
        let mut row = c.row(&ws);
        // The builds come first; the fake has no free container name after.
        let _ = c.create(&*d, &ws, &facts, &c.plan(&ws), "x86_64", false, &mut row);
        assert!(!d.called(&["buildx"]) && !d.called(&["run", "--rm", "--privileged"]), "{:?}", d.calls());
        assert!(d.called(&["build", "-t"]));
        remove_build_dir(&ws);
    }

    /// A builder left on an older network is made again on this one.
    #[test]
    fn a_builder_on_another_network_is_made_again() {
        let d = fenced_build_docker();
        let (c, ws) = manager(d.clone());
        let name = builder_name(&ws);
        d.answers.lock().unwrap().insert(0, (s(&["container", "inspect", "--format"]), crate::docker::Output { ok: true, stdout: "false oldnet\n".into(), stderr: String::new() }));
        assert_eq!(c.fenced_builder(&*d, &ws, &network_name(&ws), "172.30.0.1"), FencedBuilder::Kit(name.clone()));
        let calls = d.calls();
        assert!(position(&calls, &["rm", "-f", &name]) < position(&calls, &["run", "-d", "--name", &name]));
        let d = fenced_build_docker();
        d.answers.lock().unwrap().insert(0, (s(&["container", "inspect", "--format"]), crate::docker::Output { ok: true, stdout: "false net123\n".into(), stderr: String::new() }));
        assert_eq!(c.fenced_builder(&*d, &ws, &network_name(&ws), "172.30.0.1"), FencedBuilder::Kit(name.clone()));
        assert!(d.called(&["start", &name]) && !d.called(&["run", "-d"]), "kept, with its cache");
    }

    #[test]
    fn each_install_has_its_own_resolver_and_port() {
        let base = crate::fence_resolver::RESOLVER_PORT;
        let (a, b) = ("/home/me/.local/share/abundio/v2/containers/dns", "/home/me/.local/share/abundio/v3/containers/dns");
        assert_ne!(resolver_name(a), resolver_name(b));
        assert_eq!(resolver_name(a), resolver_name(a));
        let listed = format!(
            "{}\t{b}\t{base}\nabundio-dns\t{a}\t\n{}\t{a}\t53900\nabundio-dns-other\t/x\t\n",
            resolver_name(b),
            resolver_name(a)
        );
        let (mine, taken, stale) = resolvers_on_engine(&listed, &resolver_name(a), a);
        assert_eq!(mine, Some(53900));
        assert_eq!(taken, vec![base, base], "another install's, and one from before per-install ports");
        assert_eq!(stale, vec!["abundio-dns".to_string()], "this install's under its old name");
        assert_eq!(choose_resolver_port(mine, &taken, a), Some(53900), "kept");
        let p = choose_resolver_port(Some(base), &taken, a).unwrap();
        assert!(p != base && (base..base + RESOLVER_PORTS).contains(&p), "moved off a taken one: {p}");
        let all: Vec<u16> = (base..base + RESOLVER_PORTS).collect();
        assert_eq!(choose_resolver_port(None, &all, a), None);
    }

    /// A Docker that runs `hook` before the first fence script.
    struct Hooked {
        inner: Arc<FakeDocker>,
        hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }
    impl Docker for Hooked {
        fn run(&self, args: &[String], env: &[(String, String)], stdin: Option<&[u8]>) -> crate::docker::Output {
            if args.starts_with(&s(&["run", "--rm", "--privileged"])) {
                let hook = self.hook.lock().unwrap().take();
                if let Some(h) = hook {
                    h();
                }
            }
            self.inner.run(args, env, stdin)
        }
        fn stream(&self, args: &[String], env: &[(String, String)], line: &mut dyn FnMut(&str)) -> crate::docker::Output {
            self.inner.stream(args, env, line)
        }
        fn argv(&self, args: &[String]) -> Vec<String> {
            self.inner.argv(args)
        }
        fn base_env(&self) -> Vec<(String, String)> {
            Vec::new()
        }
    }

    /// A firewall change made while the container is prepared, after its
    /// fence read the rules, reaches it once it is Ready.
    #[test]
    fn a_firewall_change_while_preparing_is_applied_once_ready() {
        use crate::container_firewall::{Firewall, HostException};
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        d.answer(&["container", "inspect", "--format", "{{json .}}"], true, "{}");
        d.answer(&["run", "--rm", "--network"], true, "192.168.5.2 STREAM host.docker.internal\n");
        d.answer(&["run", "--rm", "--privileged"], true, "fenced\n");
        d.answer(&["image", "inspect"], true, "[]");
        d.answer(&["network", "inspect", "--format", GATEWAY_FORMAT], true, "172.30.0.1");
        d.answer(&["network", "inspect"], true, "172.30.0.0/16");
        let hooked = Arc::new(Hooked { inner: d.clone(), hook: Mutex::new(None) });
        let (c, ws) = manager_with(hooked.clone());
        c.set_enabled(&ws, true).unwrap();
        already_made(&c, &ws);
        let generation = c.generation(&ws);
        c.inner.states.lock().unwrap().entry(ws.clone()).or_default().phase = Some(Phase::Preparing);
        let (c2, ws2) = (c.clone(), ws.clone());
        *hooked.hook.lock().unwrap() = Some(Box::new(move || {
            let fw = Firewall { exceptions: vec![HostException { address: "host".into(), port: 5432 }], ..Default::default() };
            c2.set_firewall(&ws2, Some(fw)).unwrap();
        }));
        assert!(c.prepare_now(&ws, generation).is_ok());
        let fences = || d.calls().iter().filter(|a| a.starts_with(&s(&["run", "--rm", "--privileged"]))).count();
        for _ in 0..100 {
            if fences() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(fences(), 2, "set again for the change");
        let last = d.calls().into_iter().rev().find(|a| a.starts_with(&s(&["run", "--rm", "--privileged"]))).unwrap();
        assert!(last.last().unwrap().contains("--dport 5432"), "with the change");
    }

    /// An Agent behind an Allow list gets no Open container by making a
    /// worktree: the new one takes its maker's firewall and port choices.
    #[test]
    fn a_worktree_takes_its_makers_firewall_and_ports() {
        use crate::container_firewall::{Firewall, FirewallMode};
        use crate::container_store::PortPolicy;
        let (c, boxed) = manager(Arc::new(FakeDocker::default()));
        let pid = "00000000-0000-0000-0000-000000000001";
        let main = c.db().create("main", "/tmp/abundio-fw-main", pid).unwrap().workspace.id;
        let fresh = c.db().create("new", "/tmp/abundio-fw-new", pid).unwrap().workspace.id;
        let other = c.db().create("other", "/tmp/abundio-fw-other", pid).unwrap().workspace.id;
        c.set_enabled(&boxed, true).unwrap();
        let fw = Firewall { mode: FirewallMode::Allow, allow: vec!["github.com".into()], ..Default::default() };
        c.set_firewall(&boxed, Some(fw.clone())).unwrap();
        c.set_port_policy(&boxed, PortPolicy::Never).unwrap();
        assert!(c.inherit(&fresh, &main, Some(&boxed)).unwrap());
        assert_eq!(c.db().container_firewall(&fresh).unwrap(), Some(fw.normalized().unwrap()));
        assert_eq!(c.db().container_ports(&fresh).unwrap().policy, PortPolicy::Never);
        // An existing Workspace with another firewall is refused to it.
        c.set_enabled(&other, true).unwrap();
        assert!(c.inherit(&other, &main, Some(&boxed)).is_err());
    }

    #[test]
    fn removing_a_workspace_removes_its_docker_things() {
        let d = Arc::new(FakeDocker::default());
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        let mut row = c.row(&ws);
        row.container = Some(container_name(&ws));
        c.db().put_container_row(&row).unwrap();
        row.image = Some("abundio-workspace-w:0123456789ab".into());
        c.db().put_container_row(&row).unwrap();
        std::fs::create_dir_all(build_dir_of(&ws)).unwrap();
        std::fs::write(build_dir_of(&ws).join("Dockerfile.layer"), "FROM x\n").unwrap();
        c.remove(&ws);
        assert!(d.called(&["rm", "-f", &container_name(&ws)]));
        assert!(d.called(&["volume", "rm", "-f", &home_volume(&ws)]));
        assert!(d.called(&["network", "rm", &network_name(&ws)]));
        assert!(d.called(&["buildx", "rm", &builder_name(&ws)]) && d.called(&["rm", "-f", &builder_name(&ws)]), "its Fenced builder too");
        // Not forced: another Workspace's container may use the same layer.
        assert!(d.called(&["image", "rm", "abundio-workspace-w:0123456789ab"]));
        assert!(d.called(&["image", "rm", &crate::container_image::legacy_layer_tag(&short_id(&ws))]));
        assert!(!d.calls().iter().any(|c| c.starts_with(&s(&["image", "rm", "-f"]))));
        assert!(!build_dir_of(&ws).exists());
    }

    #[test]
    fn reset_removes_the_build_folder() {
        let d = Arc::new(FakeDocker::default());
        let (c, ws) = manager(d.clone());
        c.set_enabled(&ws, true).unwrap();
        std::fs::create_dir_all(build_dir_of(&ws)).unwrap();
        c.reset(&ws).unwrap();
        assert!(!build_dir_of(&ws).exists());
        assert!(c.row(&ws).image.is_none());
    }

    /// The **Container firewall** on a real Docker (opt-in):
    /// `ABUNDIO_DOCKER_TEST=<context> ABUNDIO_SERVER_LINUX=<abundio-server
    /// for the engine's CPU> cargo test -p abundio-core real_docker_firewall
    /// -- --ignored --nocapture`. Allow list mode lets a listed site resolve
    /// and connect, refuses another and lists it as blocked, and Open applied
    /// to the running container lets it through.
    #[test]
    #[ignore]
    fn real_docker_firewall() {
        use crate::container_firewall::{Firewall, FirewallMode};
        let Ok(context) = std::env::var("ABUNDIO_DOCKER_TEST") else { return };
        let server = PathBuf::from(std::env::var("ABUNDIO_SERVER_LINUX").expect("ABUNDIO_SERVER_LINUX"));
        let bin = crate::docker::find_docker().expect("docker");
        let docker: Arc<dyn Docker> = Arc::new(DockerCli { bin, context });
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let db = WorkspaceStore::new(conn);
        let dir = dirs::home_dir().unwrap().join(format!(".abundio-fw-{}", short_id(&uuid::Uuid::new_v4().to_string())));
        std::fs::create_dir_all(dir.join(".devcontainer")).unwrap();
        // Its build reaches out too: fenced and filtered like the container.
        std::fs::write(
            dir.join(".devcontainer/Dockerfile"),
            "FROM debian:bookworm-slim\n\
             RUN (timeout 5 bash -c 'exec 3<>/dev/tcp/1.1.1.1/443' && echo open || echo closed) > /build-net; \
             (getent hosts github.com || echo refused) > /build-dns\n",
        )
        .unwrap();
        std::fs::write(dir.join(".devcontainer/devcontainer.json"), r#"{ "build": { "dockerfile": "Dockerfile" } }"#).unwrap();
        let ws = db.create("fw", &dir.to_string_lossy(), "00000000-0000-0000-0000-000000000001").unwrap().workspace.id;
        let sink: Events = Arc::new(crate::event_sink::RecordingSink::default());
        let c = Containers::new(
            db,
            sink,
            ContainersConfig {
                docker: Some(docker.clone()),
                agents_asked_file: Some(dir.join("agents-updated")),
                dns_dir: Some(dir.join("dns")),
                server_binary: Box::new(move |_| Some(server.clone())),
                ..Default::default()
            },
        );
        let hooks = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        c.set_hook_port(hooks.local_addr().unwrap().port());
        c.set_enabled(&ws, true).unwrap();
        turn_on_agents(&c, &[]);
        c.set_firewall(
            &ws,
            Some(Firewall {
                mode: FirewallMode::Allow,
                allow: vec!["example.com".into()],
                // The build's own base image and packages.
                presets: vec!["docker".into(), "apt".into()],
                ..Default::default()
            }),
        )
        .unwrap();

        let result = c.prepare_now(&ws, 0);
        for line in c.log_lines(&ws) {
            eprintln!("  | {line}");
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert!(result.is_ok(), "prepare failed: {}", match result { Err(f) => f.message(), _ => String::new() });
            let target = c.exec_target(&ws).unwrap().expect("a ready target");
            let run = |cmd: &str| docker.run(&s(&["exec", "-u", &target.user, &target.container, "sh", "-c", cmd]), &[], None);
            let connect = |host: &str| {
                run(&format!("timeout 6 bash -c 'exec 3<>/dev/tcp/{host}/443'")).ok
            };
            assert_eq!(run("cat /build-net").stdout.trim(), "closed", "the build's steps are fenced");
            assert_eq!(run("cat /build-dns").stdout.trim(), "refused", "and filtered");
            assert!(c.blocked_sites(&ws).iter().any(|b| b.name == "github.com"), "the build's refusal is listed");
            assert!(run("getent hosts example.com").ok, "a listed site resolves");
            assert!(connect("example.com"), "and its address is opened");
            assert!(!run("getent hosts github.com").ok, "an unlisted site does not resolve");
            assert!(!connect("1.1.1.1"), "an address nothing resolved stays closed");
            // Written on the resolver's next tick.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !c.blocked_sites(&ws).iter().any(|b| b.name == "github.com") {
                assert!(std::time::Instant::now() < deadline, "listed as blocked: {:?}", c.blocked_sites(&ws));
                std::thread::sleep(Duration::from_millis(200));
            }

            // Open, applied to the running container.
            c.set_firewall(&ws, Some(Firewall::default())).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while !connect("1.1.1.1") {
                assert!(std::time::Instant::now() < deadline, "Open never reached the running container");
                std::thread::sleep(Duration::from_millis(300));
            }
            assert!(run("getent hosts github.com").ok, "Open resolves everything");
        }));
        if outcome.is_err() && std::env::var("ABUNDIO_KEEP").is_ok() {
            eprintln!("kept {} and {}", dir.display(), ws);
        } else {
            c.remove(&ws);
            let _ = docker.run(&s(&["rm", "-f", &resolver_name(&dir.join("dns").to_string_lossy())]), &[], None);
            let _ = std::fs::remove_dir_all(&dir);
        }
        if let Err(p) = outcome {
            std::panic::resume_unwind(p);
        }
    }

    /// OpenCode and Vibe in a container behind an Allow list, on a real
    /// Docker (opt-in, as `real_docker_firewall`): a new container gets
    /// OpenCode 2 and its plugin; one on OpenCode 1 gets the 1.x plugin
    /// whatever the Host runs; Update Agents brings OpenCode 2, swaps the
    /// plugin and reaches every site Vibe's installer needs.
    #[test]
    #[ignore]
    fn real_docker_opencode_and_vibe() {
        use crate::container_firewall::{Firewall, FirewallMode};
        let Ok(context) = std::env::var("ABUNDIO_DOCKER_TEST") else { return };
        let server = PathBuf::from(std::env::var("ABUNDIO_SERVER_LINUX").expect("ABUNDIO_SERVER_LINUX"));
        let bin = crate::docker::find_docker().expect("docker");
        let docker: Arc<dyn Docker> = Arc::new(DockerCli { bin, context });
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let db = WorkspaceStore::new(conn);
        let dir = dirs::home_dir().unwrap().join(format!(".abundio-oc-{}", short_id(&uuid::Uuid::new_v4().to_string())));
        std::fs::create_dir_all(&dir).unwrap();
        let ws = db.create("oc", &dir.to_string_lossy(), "00000000-0000-0000-0000-000000000001").unwrap().workspace.id;
        let sink: Events = Arc::new(crate::event_sink::RecordingSink::default());
        let c = Containers::new(
            db,
            sink,
            ContainersConfig {
                docker: Some(docker.clone()),
                agents_asked_file: Some(dir.join("agents-updated")),
                dns_dir: Some(dir.join("dns")),
                server_binary: Box::new(move |_| Some(server.clone())),
                ..Default::default()
            },
        );
        let hooks = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let hook_port = hooks.local_addr().unwrap().port();
        c.set_hook_port(hook_port);
        c.set_enabled(&ws, true).unwrap();
        turn_on_agents(&c, &["opencode", "vibe"]);
        c.set_firewall(&ws, Some(Firewall { mode: FirewallMode::Allow, ..Default::default() })).unwrap();

        let result = c.prepare_now(&ws, 0);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert!(result.is_ok(), "prepare failed: {}", match result { Err(f) => f.message(), _ => String::new() });
            let target = c.exec_target(&ws).unwrap().expect("a ready target");
            let run = |cmd: &str| docker.run(&s(&["exec", "-u", &target.user, &target.container, "sh", "-c", cmd]), &[], None);
            let plugins = || {
                let has = |p: &str| run(&format!("test -f \"$HOME/.config/opencode/{p}\"")).ok;
                (has("plugin/abundio.ts"), has("plugins/abundio/tui.ts"))
            };
            assert!(run("opencode --version").stdout.starts_with("opencode v2."), "{:?}", run("opencode --version"));
            assert_eq!(plugins(), (false, true), "OpenCode 2 has the 2.x plugin only");
            assert!(!run("grep -q opencode \"$HOME/.zshrc\"").ok, "its installer leaves the shell files alone");
            let reach = |port: u16| run(&format!("timeout 4 bash -c 'exec 3<>/dev/tcp/host.docker.internal/{port}'")).ok;
            assert!(reach(hook_port), "status hooks reach Abundio behind an Allow list");
            assert!(!reach(other.local_addr().unwrap().port()), "and nothing else on the Host");

            // An older container: OpenCode 1, after its next start. Its
            // binary comes from GitHub, which Vibe has opened.
            let old = run("curl -fsSL https://opencode.ai/install | bash");
            assert!(old.ok, "{}", old.stderr);
            assert!(run("opencode --version").stdout.starts_with("1."), "{:?}", run("opencode --version"));
            let files = ExecFiles { docker: docker.clone(), container: target.container.clone(), user: target.user.clone() };
            let home = run("printf %s \"$HOME\"").stdout;
            c.provision(&ws, &files, &home, &c.enabled_agents()).unwrap();
            assert_eq!(plugins(), (true, false), "OpenCode 1 has the 1.x plugin only");

            // Vibe from nothing, so its installer needs every site again.
            assert!(run("rm -rf \"$HOME/.local/share/uv\" \"$HOME/.cache/uv\" \"$HOME\"/.local/bin/*").ok);
            c.update_agents(&ws).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(600);
            while c.info(&ws).agents_updating {
                assert!(std::time::Instant::now() < deadline, "Update Agents never finished");
                std::thread::sleep(Duration::from_millis(200));
            }
            assert_eq!(c.info(&ws).agents_message, None);
            assert!(run("opencode --version").stdout.starts_with("opencode v2."));
            assert_eq!(plugins(), (false, true), "the plugin moved with OpenCode");
            assert!(run("vibe --version").ok, "Vibe is installed again");
            assert_eq!(c.blocked_sites(&ws).iter().map(|b| b.name.clone()).collect::<Vec<_>>(), Vec::<String>::new());
        }));
        for line in c.log_lines(&ws) {
            eprintln!("  | {line}");
        }
        if std::env::var("ABUNDIO_KEEP").is_ok() {
            eprintln!("kept {} and {ws}, hook port {hook_port}, container {:?}", dir.display(), c.row(&ws).container);
        } else {
            c.remove(&ws);
            let _ = docker.run(&s(&["rm", "-f", &resolver_name(&dir.join("dns").to_string_lossy())]), &[], None);
            let _ = std::fs::remove_dir_all(&dir);
        }
        if let Err(p) = outcome {
            std::panic::resume_unwind(p);
        }
    }

    /// The whole way through on a real Docker (opt-in, like the signed
    /// server test): `ABUNDIO_DOCKER_TEST=<context> ABUNDIO_SERVER_LINUX=<abundio-server
    /// for the engine's CPU> cargo test -p abundio-core real_docker_end --
    /// --ignored --nocapture`. Builds a small project image,
    /// makes the container, sets the fence, then checks the pane target, the
    /// user, the fence and the cleanup.
    #[test]
    #[ignore]
    fn real_docker_end_to_end() {
        let Ok(context) = std::env::var("ABUNDIO_DOCKER_TEST") else { return };
        let bin = crate::docker::find_docker().expect("docker");
        let docker: Arc<dyn Docker> = Arc::new(DockerCli { bin, context });
        // A Host port the fence lets through, and one it must block.
        let allowed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let blocked = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (allowed_port, blocked_port) =
            (allowed.local_addr().unwrap().port(), blocked.local_addr().unwrap().port());
        for l in [allowed, blocked] {
            std::thread::spawn(move || for c in l.incoming().flatten() { drop(c) });
        }

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let db = WorkspaceStore::new(conn);
        let dir = dirs::home_dir().unwrap().join(format!(".abundio-ct-{}", short_id(&uuid::Uuid::new_v4().to_string())));
        std::fs::create_dir_all(dir.join(".devcontainer")).unwrap();
        std::fs::write(dir.join(".devcontainer/devcontainer.json"), r#"{ "image": "debian:bookworm-slim" }"#).unwrap();
        let ws = db.create("e2e", &dir.to_string_lossy(), "00000000-0000-0000-0000-000000000001").unwrap().workspace.id;
        let sink: Events = Arc::new(crate::event_sink::RecordingSink::default());
        let c = Containers::new(
            db,
            sink,
            ContainersConfig {
                docker: Some(docker.clone()),
                agents_asked_file: Some(dir.join("agents-updated")),
                dns_dir: Some(dir.join("dns")),
                // The firewall's resolver answers every container's DNS.
                server_binary: Box::new(|_| std::env::var("ABUNDIO_SERVER_LINUX").ok().map(PathBuf::from)),
                ..Default::default()
            },
        );
        c.set_hook_port(allowed_port);
        c.set_enabled(&ws, true).unwrap();
        // An npm Agent: this image has no npm, so it is skipped, both in the
        // build and in Update Agents, which still runs every step.
        turn_on_agents(&c, &["codex"]);

        let result = c.prepare_now(&ws, 0);
        for line in c.log_lines(&ws) {
            eprintln!("  | {line}");
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert!(result.is_ok(), "prepare failed: {}", match result { Err(f) => f.message(), _ => String::new() });
            let target = c.exec_target(&ws).unwrap().expect("a ready target");
            let run = |cmd: &str| docker.run(&s(&["exec", "-u", &target.user, &target.container, "sh", "-c", cmd]), &[], None);
            let (uid, _) = host_ids();
            assert_eq!(run("id -u").stdout.trim(), uid.to_string(), "panes run as the Host user's UID");
            assert!(run("sudo -n true").ok, "passwordless sudo inside");
            let folder = dir.to_string_lossy();
            assert!(run(&format!("test -d '{folder}'")).ok, "the Workspace folder is at the same path");
            assert!(run("test -x /opt/abundio/hooks/abundio-hook.sh").ok, "the relay is mounted");
            assert!(!run("test -e /opt/abundio/shell-integration/.zsh_history").ok, "no Host history inside");
            assert!(run("command -v starship").ok, "Starship is installed");
            // The bash wrapper, as a container pane runs it: Starship's prompt
            // and our hooks, which must still see a failed command's status.
            let shell = run(
                "printf 'false\\nexit\\n' | ABUNDIO_CONTAINER=1 ABUNDIO_INTEGRATION_DIR=/opt/abundio/shell-integration \
                 bash --rcfile /opt/abundio/shell-integration/.bashrc -i 2>&1",
            );
            assert!(shell.stdout.contains("command_end;1"), "bash hands on the status: {:?}", shell.stdout);
            assert!(shell.stdout.contains('❯') && shell.stdout.contains('✗'), "the Omarchy prompt shows: {:?}", shell.stdout);
            let reach = |port: u16| run(&format!("timeout 4 bash -c 'exec 3<>/dev/tcp/host.docker.internal/{port}'")).ok;
            assert!(reach(allowed_port), "Abundio's port is reachable");
            assert!(!reach(blocked_port), "another Host port is fenced off");
            assert!(run("test -f \"$HOME/.agents/skills/abundio/SKILL.md\"").ok, "the Abundio skill is inside");
            assert_eq!(c.agent_versions(&ws).unwrap(), vec![AgentVersion { agent: "codex".into(), version: None }]);
            c.update_agents(&ws).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(120);
            while c.info(&ws).agents_updating {
                assert!(std::time::Instant::now() < deadline, "Update Agents never finished");
                std::thread::sleep(Duration::from_millis(100));
            }
            assert_eq!(c.info(&ws).agents_message, None, "{:?}", c.log_lines(&ws));
            let log = c.log_lines(&ws);
            assert!(log.iter().any(|l| l == "abundio: codex skipped: npm is not installed"), "{log:?}");
            assert!(log.iter().any(|l| l == "Agents updated."), "{log:?}");
        }));
        let made = c.row(&ws).container.clone().expect("named");
        c.remove(&ws);
        // The test's own resolver, for its own rules folder.
        let _ = docker.run(&s(&["rm", "-f", &resolver_name(&dir.join("dns").to_string_lossy())]), &[], None);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(made, "abundio-e2e", "named after the Workspace");
        assert!(!docker.run(&s(&["container", "inspect", &made]), &[], None).ok, "removed");
        if let Err(p) = outcome {
            std::panic::resume_unwind(p);
        }
    }

    // ── Shared containers (ADR-0084) ──

    /// Another Workspace of the same Profile, with a folder of its own.
    fn another(c: &Containers, name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("abundio-ct-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        c.db().create(name, &dir.to_string_lossy(), "00000000-0000-0000-0000-000000000001").unwrap().workspace.id
    }

    fn wait_idle(c: &Containers, ws: &str) {
        for _ in 0..200 {
            if c.inner.states.lock().unwrap().get(ws).is_none_or(|s| s.busy.is_none()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn joining_removes_the_joiners_own_container_and_links_it() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        let mut row = c.row(&b);
        row.container = Some("abundio-b".into());
        c.db().put_container_row(&row).unwrap();
        let info = c.set_shared_with(&b, Some(&a)).unwrap();
        assert!(d.called(&["rm", "-f", "abundio-b"]), "{:?}", d.calls());
        assert!(d.called(&["volume", "rm", "-f", &home_volume(&b)]));
        assert_eq!(info.owner_id, a);
        assert_eq!(info.members, vec![a.clone(), b.clone()]);
        assert_eq!(info.group_key, a);
        assert_eq!(c.info(&a).members, vec![a.clone(), b.clone()]);
        assert!(container_reaches(&a, &b) && !container_reaches(&b, &a));
        // The owner's own container is untouched.
        assert!(!d.called(&["volume", "rm", "-f", &home_volume(&a)]));
    }

    #[test]
    fn a_member_cannot_bring_its_own_members_and_profiles_stay_apart() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        let x = another(&c, "x");
        for w in [&a, &b, &x] {
            c.set_enabled(w, true).unwrap();
        }
        c.set_shared_with(&b, Some(&a)).unwrap();
        // Joining a member means joining its owner.
        let info = c.set_shared_with(&x, Some(&b)).unwrap();
        assert_eq!(info.owner_id, a);
        let y = another(&c, "y");
        c.set_enabled(&y, true).unwrap();
        assert!(c.set_shared_with(&a, Some(&y)).is_err(), "an owner with members cannot join");
        let elsewhere = {
            let dir = std::env::temp_dir().join(format!("abundio-ct-p-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let pid = "00000000-0000-0000-0000-000000000002";
            c.db().conn.lock().unwrap().execute("INSERT INTO profiles (id, name) VALUES (?1, 'Other')", [pid]).unwrap();
            c.db().create("p", &dir.to_string_lossy(), pid).unwrap().workspace.id
        };
        c.set_enabled(&elsewhere, true).unwrap();
        assert!(c.set_shared_with(&elsewhere, Some(&a)).is_err(), "another Profile");
    }

    #[test]
    fn the_container_is_made_again_with_every_members_folder() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], true, r#"{"Architecture":"x86_64","OperatingSystem":"Docker Desktop"}"#);
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        already_made(&c, &a);
        let root_a = c.folder_of(&a).unwrap();
        let root_b = c.folder_of(&b).unwrap();
        // Made for A alone.
        d.answer(&["container", "inspect", "--format", FOLDER_LABEL_FORMAT], true, &format!("{root_a}\n"));
        d.answer(&["container", "inspect", "--format", MOUNTS_LABEL_FORMAT], true, &format!("[[\"{root_a}\",\"{root_a}\"]]\n"));
        d.answer(&["container", "inspect", "--format", "{{.Id}}"], false, "");
        d.answer(&["run", "--rm", "--privileged"], false, "stop here");
        c.set_shared_with(&b, Some(&a)).unwrap();
        let _ = c.prepare_now(&a, 0);
        assert!(d.called(&["rm", "-f", "project1"]), "{:?}", d.calls());
        let create = d.calls().into_iter().find(|a| a.starts_with(&s(&["create", "--init"]))).expect("made again");
        let mounts: Vec<&String> = create.iter().filter(|a| a.starts_with("type=bind,source=")).collect();
        assert!(mounts.iter().any(|m| m.contains(&format!("source={root_a},"))), "{mounts:?}");
        assert!(mounts.iter().any(|m| m.contains(&format!("source={root_b},"))), "{mounts:?}");
        assert!(create.iter().any(|a| a.starts_with(&format!("{MOUNTS_LABEL}=")) && a.contains(&root_b)));
        // Named for the owner; its home stays.
        assert!(create.iter().any(|a| a == &format!("type=volume,source={},target=/home/abundio", home_volume(&a))) || create.iter().any(|x| x.contains(&home_volume(&a))));
        assert!(!d.called(&["volume", "rm", "-f", &home_volume(&a)]), "the owner's home stays");
    }

    #[test]
    fn a_shared_container_stops_when_its_last_member_closes() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], false, "not running");
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        already_made(&c, &a);
        c.prepare(&a).unwrap();
        wait_idle(&c, &a);
        c.prepare(&b).unwrap();
        wait_idle(&c, &a);
        let stops = |d: &FakeDocker| d.calls().iter().filter(|x| x.starts_with(&s(&["stop", "-t", "3", "project1"]))).count();
        c.stop(&a);
        assert_eq!(stops(&d), 0, "B is still open");
        c.stop(&b);
        assert_eq!(stops(&d), 1);
    }

    #[test]
    fn the_container_passes_on_when_its_owner_is_deleted() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        let x = another(&c, "x");
        for w in [&a, &b, &x] {
            c.set_enabled(w, true).unwrap();
        }
        let fw = crate::container_firewall::Firewall { mode: crate::container_firewall::FirewallMode::Allow, ..Default::default() };
        c.set_firewall(&a, Some(fw.clone())).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        c.set_shared_with(&x, Some(&a)).unwrap();
        already_made(&c, &a);
        let rows = c.rows_of([&a]);
        c.db().delete(&a).unwrap();
        for row in rows {
            c.remove_row(row);
        }
        assert!(!d.called(&["rm", "-f", "project1"]), "{:?}", d.calls());
        assert!(!d.called(&["volume", "rm", "-f", &home_volume(&a)]), "the owner's home stays");
        let row = c.row(&b);
        assert_eq!(row.shares_with, None);
        assert_eq!(row.container.as_deref(), Some("project1"));
        assert_eq!(row.key(), a, "its Docker names stay");
        assert_eq!(c.db().container_firewall(&b).unwrap().map(|f| f.mode), Some(fw.mode));
        assert_eq!(c.info(&x).owner_id, b);
        assert!(container_reaches(&b, &x));
        // Still some record's: not an orphan.
        assert!(c.db().container_key_in_use(&a).unwrap());
    }

    #[test]
    fn a_hand_over_moves_the_token_who_has_it_open_and_the_port_choices() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        let x = another(&c, "x");
        for w in [&a, &b, &x] {
            c.set_enabled(w, true).unwrap();
        }
        c.set_shared_with(&b, Some(&a)).unwrap();
        c.set_shared_with(&x, Some(&a)).unwrap();
        already_made(&c, &a);
        let mut ports = crate::container_store::PortSettings::default();
        ports.choices.insert(3000, true);
        c.db().set_container_ports(&a, &ports).unwrap();
        let token = issue_hook_token(&a);
        c.inner.open.lock().unwrap().entry(a.clone()).or_default().extend([a.clone(), b.clone(), x.clone()]);
        let rows = c.rows_of([&a]);
        c.db().delete(&a).unwrap();
        for row in rows {
            c.remove_row(row);
        }
        // The member that joined first owns it now.
        assert_eq!(c.info(&b).owner_id, b);
        assert_eq!(c.info(&x).owner_id, b);
        // The container's hook token now answers for its new owner, whose
        // reach is the group; the old owner reaches nothing.
        assert_eq!(workspace_of_hook_token(&token).as_deref(), Some(b.as_str()));
        assert!(container_reaches(&b, &x));
        assert!(!container_reaches(&a, &x) && !container_reaches(&a, &b));
        // Still open for the members that remain, under the new owner.
        let open = c.inner.open.lock().unwrap().clone();
        assert_eq!(open.get(&b), Some(&[b.clone(), x.clone()].into_iter().collect()));
        assert!(!open.contains_key(&a));
        assert_eq!(c.db().container_ports(&b).unwrap().choices.get(&3000), Some(&true));
        hook_tokens().remove(&token);
    }

    #[test]
    fn a_member_leaving_keeps_the_owners_token_and_open_set() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        already_made(&c, &a);
        let token = issue_hook_token(&a);
        c.inner.open.lock().unwrap().entry(a.clone()).or_default().extend([a.clone(), b.clone()]);
        c.set_shared_with(&b, None).unwrap();
        assert_eq!(workspace_of_hook_token(&token).as_deref(), Some(a.as_str()));
        assert!(!container_reaches(&a, &b));
        let open = c.inner.open.lock().unwrap().clone();
        assert_eq!(open.get(&a), Some(&[a.clone()].into_iter().collect()));
        // Open still, now in a container of its own.
        assert_eq!(open.get(&b), Some(&[b.clone()].into_iter().collect()));
        hook_tokens().remove(&token);
    }

    #[test]
    fn a_member_leaving_gets_a_fresh_container_of_its_own() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        already_made(&c, &a);
        let info = c.set_shared_with(&b, None).unwrap();
        assert_eq!(info.members, vec![b.clone()]);
        assert!(info.enabled);
        let row = c.row(&b);
        assert_eq!(row.shares_with, None);
        assert_eq!(row.container, None);
        assert_ne!(short_id(row.key()), short_id(&a), "never the names of the container it left");
        assert_eq!(c.info(&a).members, vec![a.clone()]);
        assert!(!container_reaches(&a, &b));
        assert!(!d.called(&["rm", "-f", "project1"]), "the shared container is kept");
    }

    #[test]
    fn switching_the_owner_off_hands_the_container_on() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        already_made(&c, &a);
        // B is open: the container keeps running for it.
        c.inner.open.lock().unwrap().entry(a.clone()).or_default().extend([a.clone(), b.clone()]);
        let info = c.set_enabled(&a, false).unwrap();
        assert!(!info.enabled);
        assert_eq!(c.row(&b).container.as_deref(), Some("project1"));
        assert_eq!(c.info(&b).owner_id, b);
        assert!(!d.called(&["stop", "-t", "3", "project1"]), "{:?}", d.calls());
        assert_ne!(short_id(c.row(&a).key()), short_id(&a));
    }

    #[test]
    fn reset_from_a_member_resets_the_owners_container() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        already_made(&c, &a);
        let info = c.reset(&b).unwrap();
        assert_eq!(info.workspace_id, b);
        assert!(d.called(&["rm", "-f", "project1"]));
        assert!(d.called(&["volume", "rm", "-f", &home_volume(&a)]));
        assert_eq!(c.row(&a).container, None);
        assert_eq!(c.row(&b).shares_with.as_deref(), Some(a.as_str()), "still shared");
    }

    #[test]
    fn moving_to_another_shared_container_stops_and_tells_the_old_one() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        let y = another(&c, "y");
        for w in [&a, &b, &y] {
            c.set_enabled(w, true).unwrap();
        }
        c.set_shared_with(&b, Some(&a)).unwrap();
        already_made(&c, &a);
        // Only B has A's container open.
        c.inner.open.lock().unwrap().entry(a.clone()).or_default().insert(b.clone());
        c.set_shared_with(&b, Some(&y)).unwrap();
        assert!(d.called(&["stop", "-t", "3", "project1"]), "{:?}", d.calls());
        assert_eq!(c.info(&a).members, vec![a.clone()]);
        assert_eq!(c.info(&b).owner_id, y);
    }

    #[test]
    fn a_hand_over_during_a_prepare_starts_the_new_owner_afresh() {
        let d = Arc::new(FakeDocker::default());
        d.answer(&["info"], false, "not running");
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        {
            let mut states = c.inner.states.lock().unwrap();
            let st = states.entry(a.clone()).or_default();
            st.phase = Some(Phase::Preparing);
            st.busy = Some(st.generation);
        }
        c.inner.open.lock().unwrap().entry(a.clone()).or_default().extend([a.clone(), b.clone()]);
        c.set_enabled(&a, false).unwrap();
        wait_idle(&c, &b);
        let states = c.inner.states.lock().unwrap();
        let st = states.get(&b).expect("moved");
        assert!(st.busy.is_none(), "never stuck preparing");
        assert_ne!(st.phase, Some(Phase::Preparing));
    }

    #[test]
    fn after_a_hand_over_the_new_owners_panes_start_in_its_own_folder() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        already_made(&c, &a);
        let (root_a, root_b) = (c.folder_of(&a).unwrap(), c.folder_of(&b).unwrap());
        ready(&c, &a);
        {
            let mut states = c.inner.states.lock().unwrap();
            let t = states.get_mut(&a).unwrap().target.as_mut().unwrap();
            t.path_map = crate::container_paths::PathMap::for_host(&root_a, "a", false);
            t.mounts = vec![t.path_map.clone(), crate::container_paths::PathMap::for_host(&root_b, "b", false)];
        }
        c.inner.open.lock().unwrap().entry(a.clone()).or_default().extend([a.clone(), b.clone()]);
        c.set_enabled(&a, false).unwrap();
        let t = c.exec_target(&b).unwrap().expect("runs");
        assert_eq!(t.path_map.host_root, root_b);
    }

    #[test]
    fn a_shared_container_keeps_its_context_and_a_leaver_takes_the_one_in_use() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.db().set_container_context(&a, Some("colima")).unwrap();
        c.db().set_container_context(&b, Some("desktop-linux")).unwrap();
        set_context_setting(&c, Some("desktop-linux"));
        // b joins a's container, on colima; its own context is gone.
        c.set_shared_with(&b, Some(&a)).unwrap();
        assert_eq!(c.db().container_context(&b).unwrap().0, None);
        assert_eq!(c.info(&b).docker_context.as_deref(), Some("colima"));
        assert_eq!(context_of(&c, &a, &ctxs("colima"), &[]).unwrap(), "colima");
        // b leaves: its new container is made on the context in use.
        c.set_shared_with(&b, None).unwrap();
        assert_eq!(context_of(&c, &b, &ctxs("colima"), &[]).unwrap(), "desktop-linux");
    }

    #[test]
    fn a_join_is_refused_while_the_joiners_own_container_cannot_be_reached() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager_cfg(d.clone(), |cfg| cfg.contexts = Some(ctxs("colima")));
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        let mut row = c.row(&b);
        row.container = Some("abundio-b".into());
        c.db().put_container_row(&row).unwrap();
        c.db().set_container_context(&b, Some("gone")).unwrap();
        let err = c.set_shared_with(&b, Some(&a)).unwrap_err().to_string();
        assert!(err.contains("Reset container first"), "{err}");
        // Nothing changed: still its own container, key and context.
        assert_eq!(c.row(&b).shares_with, None);
        assert_eq!(c.row(&b).container.as_deref(), Some("abundio-b"));
        assert_eq!(c.db().container_context(&b).unwrap().0.as_deref(), Some("gone"));
        // After a Reset it can join.
        c.reset(&b).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        assert_eq!(c.info(&b).owner_id, a);
    }

    #[test]
    fn a_hand_over_keeps_the_containers_context() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        c.db().set_container_context(&a, Some("colima")).unwrap();
        set_context_setting(&c, Some("desktop-linux"));
        c.set_enabled(&a, false).unwrap();
        assert_eq!(c.info(&b).owner_id, b);
        assert_eq!(c.db().container_context(&b).unwrap().0.as_deref(), Some("colima"));
    }

    #[test]
    fn a_folder_that_cannot_be_mounted_cannot_join() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let dir = std::env::temp_dir().join(format!("abundio-ct-a,b-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let b = c.db().create("b", &dir.to_string_lossy(), "00000000-0000-0000-0000-000000000001").unwrap().workspace.id;
        c.set_enabled(&a, true).unwrap();
        assert!(c.set_shared_with(&b, Some(&a)).is_err());
        assert_eq!(c.info(&a).members, vec![a.clone()]);
    }

    #[test]
    fn a_members_worktree_joins_the_shared_container() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        let wt = another(&c, "wt");
        let alone = another(&c, "alone");
        let alone_wt = another(&c, "alone-wt");
        for w in [&a, &b, &alone] {
            c.set_enabled(w, true).unwrap();
        }
        c.set_shared_with(&b, Some(&a)).unwrap();
        assert!(c.inherit(&wt, &b, None).unwrap());
        assert_eq!(c.row(&wt).shares_with.as_deref(), Some(a.as_str()));
        assert_eq!(c.info(&wt).members.len(), 3);
        // Not shared: a container of its own, as before.
        assert!(c.inherit(&alone_wt, &alone, None).unwrap());
        assert_eq!(c.row(&alone_wt).shares_with, None);
    }

    #[test]
    fn an_agents_worktree_outside_the_running_containers_folders_is_refused() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        let wt = another(&c, "wt");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        ready(&c, &a);
        let err = c.inherit(&wt, &b, Some(&b)).unwrap_err().to_string();
        assert!(err.contains("default worktree folder"), "{err}");
        assert_eq!(c.db().container_row(&wt).unwrap(), None);
        // One the user made joins, waiting for a Restart container.
        assert!(c.inherit(&wt, &b, None).unwrap());
        assert!(c.info(&wt).needs_restart);
        assert!(matches!(c.exec_target(&wt), Err(AbundioError::ContainerUnavailable(_))));
    }

    #[test]
    fn a_members_pane_starts_in_its_own_folder() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.set_enabled(&a, true).unwrap();
        c.set_enabled(&b, true).unwrap();
        c.set_shared_with(&b, Some(&a)).unwrap();
        let root_a = c.folder_of(&a).unwrap();
        let root_b = c.folder_of(&b).unwrap();
        ready(&c, &a);
        {
            let mut states = c.inner.states.lock().unwrap();
            let t = states.get_mut(&a).unwrap().target.as_mut().unwrap();
            t.path_map = crate::container_paths::PathMap::for_host(&root_a, "w", false);
            t.mounts = crate::container_paths::plan_mounts(
                &[
                    crate::container_paths::MemberFolder { root: root_a.clone(), name: "w".into(), git: false },
                    crate::container_paths::MemberFolder { root: root_b.clone(), name: "b".into(), git: false },
                ],
                false,
            );
        }
        let t = c.exec_target(&b).unwrap().unwrap();
        assert_eq!(t.container, "abundio-w");
        assert_eq!(t.path_map.container_root(), root_b);
        assert!(!c.info(&b).needs_restart);
        assert_eq!(c.host_path(&b, &format!("{root_b}/src")).as_deref(), Some(format!("{root_b}/src").as_str()));
    }
    // ── Profile containers (ADR-0086) ──

    const PROFILE: &str = "00000000-0000-0000-0000-000000000001";

    fn profile_key(c: &Containers) -> String {
        c.db().profile_container(PROFILE).unwrap().expect("switched on").docker_key
    }

    #[test]
    fn switching_on_moves_only_workspaces_with_no_container() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let own = another(&c, "own");
        let member = another(&c, "member");
        let off = another(&c, "off");
        let missing = c.db().create("missing", "/nowhere/abundio-missing", PROFILE).unwrap().workspace.id;
        let orch = another(&c, "orch");
        c.db().conn.lock().unwrap().execute("UPDATE workspaces SET kind = 'orchestrator' WHERE id = ?1", [&orch]).unwrap();
        c.set_enabled(&own, true).unwrap();
        c.set_enabled(&member, true).unwrap();
        c.set_shared_with(&member, Some(&own)).unwrap();
        // Switched off earlier, its container still there.
        c.set_enabled(&off, true).unwrap();
        already_made(&c, &off);
        c.set_enabled(&off, false).unwrap();

        let plan = c.profile_plan(PROFILE).unwrap();
        let ids = |v: &[PlanWorkspace]| v.iter().map(|w| w.workspace_id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&plan.moves), vec![a.clone(), off.clone()]);
        assert!(plan.moves.iter().find(|w| w.workspace_id == off).unwrap().old_container);
        assert_eq!(ids(&plan.left_out), vec![missing.clone()]);

        let done = c.profile_enable(PROFILE).unwrap();
        assert_eq!(ids(&done.moves), vec![a.clone(), off.clone()]);
        let key = profile_key(&c);
        let info = c.info(&off);
        assert!(info.profile_container && info.enabled);
        assert_eq!(info.members, vec![a.clone(), off.clone()]);
        assert_eq!(info.group_key, key);
        // The old container and its home are gone.
        assert!(d.called(&["rm", "-f", "project1"]), "{:?}", d.calls());
        assert!(d.called(&["volume", "rm", "-f", &home_volume(&off)]));
        // Own and shared ones, the missing folder and the Orchestrator stay.
        assert_eq!(c.info(&own).members, vec![own.clone(), member.clone()]);
        assert!(!c.info(&own).profile_container);
        assert!(!c.db().container_enabled(&missing).unwrap());
        assert!(!c.db().container_enabled(&orch).unwrap());
        assert!(c.join_profile(&orch, false).is_err(), "never the Orchestrator");
    }

    #[test]
    fn an_empty_profile_container_is_parked_and_taken_up_again() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        c.profile_enable(PROFILE).unwrap();
        let key = profile_key(&c);
        c.db().set_container_context(&a, Some("colima")).unwrap();
        c.set_copy_skills(&a, false).unwrap();
        // Its only member leaves: the container goes, its home stays.
        c.set_enabled(&a, false).unwrap();
        let pc = c.db().profile_container(PROFILE).unwrap().unwrap();
        assert!(pc.parked && !pc.copy_skills);
        assert_eq!(pc.docker_context.as_deref(), Some("colima"));
        assert!(d.called(&["rm", "-f", &container_name(&key)]), "{:?}", d.calls());
        assert!(!d.called(&["volume", "rm", "-f", &home_volume(&key)]), "the home stays");
        assert!(c.db().container_key_in_use(&key).unwrap(), "the orphan sweep keeps it");
        assert!(!c.info(&a).enabled);
        assert_ne!(c.row(&a).key(), key);
        // The next Workspace takes it up, with what was kept.
        let b = another(&c, "b");
        let info = c.join_profile(&b, false).unwrap();
        assert!(info.profile_container);
        assert_eq!(c.row(&b).key(), key);
        assert!(!c.row(&b).copy_skills);
        assert_eq!(c.db().container_context(&b).unwrap().0.as_deref(), Some("colima"));
        assert!(!c.db().profile_container(PROFILE).unwrap().unwrap().parked);
    }

    #[test]
    fn the_last_member_deleted_or_moving_out_parks_it() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        c.profile_enable(PROFILE).unwrap();
        let key = profile_key(&c);
        let b = another(&c, "b");
        // Out to a container of its own: a fresh key.
        c.set_shared_with(&a, None).unwrap();
        assert!(c.db().profile_container(PROFILE).unwrap().unwrap().parked);
        assert!(c.info(&a).enabled && !c.info(&a).profile_container);
        assert_ne!(c.row(&a).key(), key);
        // B joins, then is deleted: parked again, the home kept.
        c.join_profile(&b, true).unwrap();
        assert_eq!(c.row(&b).key(), key);
        let rows = c.rows_of([&b]);
        c.db().delete(&b).unwrap();
        for r in rows {
            c.remove_row(r);
        }
        assert!(c.db().profile_container(PROFILE).unwrap().unwrap().parked);
        assert!(!d.called(&["volume", "rm", "-f", &home_volume(&key)]));
    }

    #[test]
    fn a_new_workspace_joins_a_running_profile_container_without_a_restart() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        c.profile_enable(PROFILE).unwrap();
        ready(&c, &a);
        let n = another(&c, "n");
        let info = c.join_profile(&n, false).unwrap();
        assert!(info.needs_restart, "waits for Restart the shared container");
        assert_eq!(info.owner_id, a);
        assert!(!d.calls().iter().any(|x| x.first().map(String::as_str) == Some("stop")), "{:?}", d.calls());
        // A member's worktree joins it too.
        let wt = another(&c, "wt");
        assert!(c.inherit(&wt, &a, None).unwrap());
        assert_eq!(c.row(&wt).shares_with.as_deref(), Some(a.as_str()));
    }

    #[test]
    fn switching_off_keeps_it_as_a_shared_container_or_removes_it_all() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        let b = another(&c, "b");
        c.profile_enable(PROFILE).unwrap();
        let key = profile_key(&c);
        assert!(c.profile_disable(PROFILE, OffMode::Keep).unwrap().is_empty());
        assert_eq!(c.db().profile_container(PROFILE).unwrap(), None);
        let info = c.info(&b);
        assert!(info.enabled && !info.profile_container);
        assert_eq!(info.members, vec![a.clone(), b.clone()]);
        assert_eq!(info.group_key, key);
        assert!(!d.called(&["volume", "rm", "-f", &home_volume(&key)]), "nothing removed");

        // On again (they are in a container: nothing moves), then all out.
        let x = another(&c, "x");
        c.profile_enable(PROFILE).unwrap();
        let key2 = profile_key(&c);
        assert_eq!(c.row(&x).key(), key2);
        let out = c.profile_disable(PROFILE, OffMode::RemoveAll).unwrap();
        assert_eq!(out, vec![x.clone()]);
        assert!(!c.info(&x).enabled);
        assert!(d.called(&["volume", "rm", "-f", &home_volume(&key2)]));
        assert!(!c.db().container_key_in_use(&key2).unwrap());
        // A and B's shared container is no Profile container: untouched.
        assert!(c.info(&a).enabled);
    }

    #[test]
    fn switching_off_an_empty_one_removes_its_home() {
        let d = Arc::new(FakeDocker::default());
        let (c, a) = manager(d.clone());
        c.profile_enable(PROFILE).unwrap();
        let key = profile_key(&c);
        c.set_enabled(&a, false).unwrap();
        c.profile_disable(PROFILE, OffMode::Keep).unwrap();
        assert!(d.called(&["volume", "rm", "-f", &home_volume(&key)]));
        assert_eq!(c.db().profile_container(PROFILE).unwrap(), None);
    }
}
