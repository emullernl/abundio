//! **Shared MCP servers** (ADR-0075): each Agent's MCP servers on the Host,
//! copied into a Container workspace's container home, and their OAuth logins
//! kept the same both ways, newer wins per server.
//!
//! - Only the servers are merged into each Agent's config file in the
//!   container; every other key of that file stays as it is.
//! - The Host wins for the servers it has; servers added inside stay; a
//!   server removed on the Host is removed inside only when Abundio copied it
//!   (the record at [`RECORD`] in the container home).
//! - A server is skipped, with its reason, when its command is not found in
//!   the container, an argument names a path the container cannot see, or
//!   its URL points at the Host's own localhost. Paths inside the Workspace
//!   folder are translated to where it is mounted ([`PathMap`]), so this works
//!   from macOS, Linux and Windows Hosts alike.
//!
//! No Docker, no Tauri: the container and the Host are traits, so every rule
//! is tested with fakes. Errors never carry file contents.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::container_paths::PathMap;
use crate::shared_signin::{ContainerFiles, HostLogins, HostPath, SystemLogins};

/// Where the record of what Abundio copied lives, relative to the container
/// home.
pub const RECORD: &str = ".abundio/mcp-copied.json";

// ── The table ───────────────────────────────────────────────────────────────

/// How a config file holds its servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// A JSON object of servers by name under this top-level key.
    JsonMap(&'static str),
    /// TOML tables `[<key>.<name>]`.
    TomlTables(&'static str),
    /// A TOML array of tables `[[<key>]]`, each with a `name`.
    TomlArray(&'static str),
    /// OpenCode: `mcp.<name>` (1.x) or `mcp.servers.<name>` (2.x).
    OpenCode,
}

/// Where an OAuth login of an Agent's MCP servers is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tokens {
    /// Not shared (storage not verified); the server is copied without it.
    None,
    /// Claude Code: the `mcpOAuth` key of its login (Keychain on macOS,
    /// `.credentials.json` elsewhere), entries carrying `serverName` and
    /// `expiresAt` (ms).
    Claude,
    /// Gemini CLI and Qwen Code: a JSON array of `{serverName, token:
    /// {expiresAt}, updatedAt}` in this file, relative to home.
    TokenFile(&'static str),
}

/// One Agent's MCP config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpFile {
    pub agent: &'static str,
    pub host: HostPath,
    /// Another name the Host file may have (OpenCode's `.jsonc`).
    pub host_alt: Option<HostPath>,
    /// Relative to the container home.
    pub container_path: &'static str,
    pub layout: Layout,
    /// Claude Code also keeps servers per folder (`projects.<path>`).
    pub per_folder: bool,
    pub tokens: Tokens,
}

const fn home(default: &'static str) -> HostPath {
    HostPath { env: None, under_env: "", default }
}

const fn moved(env: &'static str, under_env: &'static str, default: &'static str) -> HostPath {
    HostPath { env: Some(env), under_env, default }
}

/// Every built-in Agent's MCP config (see ADR-0075 for the sources).
pub const MCP_TABLE: &[McpFile] = &[
    McpFile {
        agent: "claude",
        host: moved("CLAUDE_CONFIG_DIR", ".claude.json", ".claude.json"),
        host_alt: None,
        container_path: ".claude.json",
        layout: Layout::JsonMap("mcpServers"),
        per_folder: true,
        tokens: Tokens::Claude,
    },
    McpFile {
        agent: "copilot",
        host: moved("COPILOT_HOME", "mcp-config.json", ".copilot/mcp-config.json"),
        host_alt: None,
        container_path: ".copilot/mcp-config.json",
        layout: Layout::JsonMap("mcpServers"),
        per_folder: false,
        tokens: Tokens::None,
    },
    McpFile {
        agent: "gemini",
        host: home(".gemini/settings.json"),
        host_alt: None,
        container_path: ".gemini/settings.json",
        layout: Layout::JsonMap("mcpServers"),
        per_folder: false,
        tokens: Tokens::TokenFile(".gemini/mcp-oauth-tokens.json"),
    },
    McpFile {
        agent: "codex",
        host: moved("CODEX_HOME", "config.toml", ".codex/config.toml"),
        host_alt: None,
        container_path: ".codex/config.toml",
        layout: Layout::TomlTables("mcp_servers"),
        per_folder: false,
        tokens: Tokens::None,
    },
    McpFile {
        agent: "opencode",
        host: moved("XDG_CONFIG_HOME", "opencode/opencode.json", ".config/opencode/opencode.json"),
        host_alt: Some(moved("XDG_CONFIG_HOME", "opencode/opencode.jsonc", ".config/opencode/opencode.jsonc")),
        container_path: ".config/opencode/opencode.json",
        layout: Layout::OpenCode,
        per_folder: false,
        tokens: Tokens::None,
    },
    McpFile {
        agent: "qwen",
        host: home(".qwen/settings.json"),
        host_alt: None,
        container_path: ".qwen/settings.json",
        layout: Layout::JsonMap("mcpServers"),
        per_folder: false,
        tokens: Tokens::TokenFile(".qwen/mcp-oauth-tokens.json"),
    },
    McpFile {
        agent: "kimi",
        host: moved("KIMI_CODE_HOME", "mcp.json", ".kimi-code/mcp.json"),
        host_alt: None,
        container_path: ".kimi-code/mcp.json",
        layout: Layout::JsonMap("mcpServers"),
        per_folder: false,
        tokens: Tokens::None,
    },
    McpFile {
        agent: "grok",
        host: moved("GROK_HOME", "config.toml", ".grok/config.toml"),
        host_alt: None,
        container_path: ".grok/config.toml",
        layout: Layout::TomlTables("mcp_servers"),
        per_folder: false,
        tokens: Tokens::None,
    },
    McpFile {
        agent: "vibe",
        host: moved("VIBE_HOME", "config.toml", ".vibe/config.toml"),
        host_alt: None,
        container_path: ".vibe/config.toml",
        layout: Layout::TomlArray("mcp_servers"),
        per_folder: false,
        tokens: Tokens::None,
    },
    McpFile {
        agent: "agy",
        host: home(".gemini/config/mcp_config.json"),
        host_alt: None,
        container_path: ".gemini/config/mcp_config.json",
        layout: Layout::JsonMap("mcpServers"),
        per_folder: false,
        tokens: Tokens::None,
    },
];

fn file_for(agent: &str) -> Option<&'static McpFile> {
    MCP_TABLE.iter().find(|f| f.agent == agent)
}

fn is_toml(layout: Layout) -> bool {
    matches!(layout, Layout::TomlTables(_) | Layout::TomlArray(_))
}

// ── The two sides ───────────────────────────────────────────────────────────

/// The Host's Agent config files, read whole. `Ok(None)` when missing.
pub trait HostConfig {
    fn read_config(&self, file: &McpFile) -> Result<Option<Vec<u8>>, String>;
    /// A file under the Host home (token files).
    fn read_home(&self, rel: &str) -> Result<Option<Vec<u8>>, String>;
    fn write_home(&self, rel: &str, bytes: &[u8]) -> Result<(), String>;
}

impl HostConfig for SystemLogins {
    fn read_config(&self, file: &McpFile) -> Result<Option<Vec<u8>>, String> {
        for hp in std::iter::once(file.host).chain(file.host_alt) {
            if let Some(b) = read_file(&self.resolve(&hp))? {
                return Ok(Some(b));
            }
        }
        Ok(None)
    }
    fn read_home(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
        read_file(&self.home.join(rel))
    }
    fn write_home(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        crate::shared_signin::write_private_file(&self.home.join(rel), bytes)
    }
}

fn read_file(path: &PathBuf) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {}", path.display(), e.kind())),
    }
}

/// Asks the container what exists. Each ask is `c:<command>` (found with
/// `command -v` in the user's login shell) or `p:<path>` (exists); the
/// answer is the asks that were found.
pub trait Probe {
    fn found(&self, asks: &[String]) -> Result<HashSet<String>, String>;
}

/// The script a [`Probe`] runs in the container's login shell, with the asks
/// as its arguments (works in sh, bash and zsh).
pub const PROBE_SCRIPT: &str = r#"for a; do case "$a" in c:*) command -v "${a#c:}" >/dev/null 2>&1 && printf '%s\n' "$a";; p:*) [ -e "${a#p:}" ] && printf '%s\n' "$a";; esac; done; true"#;

// ── What a copy did ─────────────────────────────────────────────────────────

/// One server of one Agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerRef {
    pub agent: String,
    pub name: String,
}

/// A server left out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSkip {
    pub agent: String,
    pub name: String,
    pub reason: String,
}

/// The last copy (`ContainerInfo.mcp`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpReport {
    pub copied: Vec<McpServerRef>,
    pub skipped: Vec<McpSkip>,
    /// Per Agent, never with file contents.
    pub errors: Vec<String>,
}

/// What Abundio copied, per Agent (the container's [`RECORD`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copied {
    #[serde(default)]
    pub global: BTreeSet<String>,
    /// Claude Code's servers kept for the Workspace folder.
    #[serde(default)]
    pub folder: BTreeSet<String>,
}

type Record = BTreeMap<String, Copied>;

fn record_path(home: &str) -> String {
    format!("{}/{RECORD}", home.trim_end_matches('/'))
}

fn read_record(container: &dyn ContainerFiles, home: &str) -> Result<Record, String> {
    match container.read(&record_path(home))? {
        None => Ok(Record::new()),
        Some(b) if trim(&b.bytes).is_empty() => Ok(Record::new()),
        Some(b) => serde_json::from_slice(&b.bytes).map_err(|_| "Abundio's record of copied servers is not valid JSON".into()),
    }
}

fn write_record(container: &dyn ContainerFiles, home: &str, record: &Record) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?;
    container.write(&record_path(home), &bytes)
}

// ── Copying the servers ─────────────────────────────────────────────────────

/// A server ready to write, or the reason it is left out once the probe has
/// answered.
struct Planned {
    name: String,
    value: Value,
    asks: Vec<(String, String)>,
    folder: bool,
}

/// Copies the servers of `agents` from the Host into the container, Host
/// wins, and removes those Abundio copied before that the Host no longer has.
pub fn copy_servers(
    agents: &[String],
    host: &dyn HostConfig,
    container: &dyn ContainerFiles,
    probe: &dyn Probe,
    home: &str,
    map: &PathMap,
) -> McpReport {
    let mut report = McpReport::default();
    let mut record = match read_record(container, home) {
        Ok(r) => r,
        Err(e) => {
            report.errors.push(e);
            return report;
        }
    };
    let before = record.clone();
    let mut seen = BTreeSet::new();
    for agent in agents {
        let Some(file) = file_for(agent) else { continue };
        if !seen.insert(agent.as_str()) {
            continue;
        }
        match copy_agent(file, host, container, probe, home, map, &mut report, record.get(file.agent).cloned().unwrap_or_default())
        {
            Ok(copied) if copied == Copied::default() => {
                record.remove(file.agent);
            }
            Ok(copied) => {
                record.insert(file.agent.to_string(), copied);
            }
            Err(e) => report.errors.push(format!("{}: {e}", agent_label(file.agent))),
        }
    }
    if record != before {
        if let Err(e) = write_record(container, home, &record) {
            report.errors.push(format!("cannot write Abundio's record of copied servers: {e}"));
        }
    }
    report
}

#[allow(clippy::too_many_arguments)]
fn copy_agent(
    file: &McpFile,
    host: &dyn HostConfig,
    container: &dyn ContainerFiles,
    probe: &dyn Probe,
    home: &str,
    map: &PathMap,
    report: &mut McpReport,
    was: Copied,
) -> Result<Copied, String> {
    let host_doc = match host.read_config(file).map_err(|e| format!("cannot read this computer's config: {e}"))? {
        Some(b) => Some(Doc::parse(file.layout, &b).map_err(|e| format!("this computer's config {e}"))?),
        None => None,
    };
    let host_servers = host_doc.as_ref().map(|d| d.servers(file.layout)).unwrap_or_default();
    let folder = match (&host_doc, file.per_folder) {
        (Some(Doc::Json(obj)), true) => claude_folder(obj, map),
        _ => None,
    };
    let opencode_v2 = matches!(&host_doc, Some(d) if d.opencode_v2());

    // Adapt each server, gathering what the container must have.
    let mut planned: Vec<Planned> = Vec::new();
    let folder_servers = folder.as_ref().map(|f| f.servers.clone()).unwrap_or_default();
    for (is_folder, list) in [(false, host_servers), (true, folder_servers)] {
        for (name, value) in list {
            match adapt(&value, map) {
                Ok((value, asks)) => planned.push(Planned { name, value, asks, folder: is_folder }),
                Err(reason) => report.skipped.push(McpSkip { agent: file.agent.into(), name, reason }),
            }
        }
    }
    let asks: Vec<String> = planned.iter().flat_map(|p| p.asks.iter().map(|(a, _)| a.clone())).collect::<BTreeSet<_>>().into_iter().collect();
    let found = if asks.is_empty() { HashSet::new() } else { probe.found(&asks).map_err(|e| format!("cannot check the container: {e}"))? };
    let mut keep: Vec<Planned> = Vec::new();
    for p in planned {
        match p.asks.iter().find(|(a, _)| !found.contains(a)) {
            Some((_, reason)) => report.skipped.push(McpSkip { agent: file.agent.into(), name: p.name, reason: reason.clone() }),
            None => keep.push(p),
        }
    }

    let now = Copied {
        global: keep.iter().filter(|p| !p.folder).map(|p| p.name.clone()).collect(),
        folder: keep.iter().filter(|p| p.folder).map(|p| p.name.clone()).collect(),
    };
    let answers = folder.as_ref().map(|f| f.answers.clone()).unwrap_or_default();
    if now == Copied::default() && was == Copied::default() && answers.is_empty() {
        return Ok(now);
    }

    let path = format!("{}/{}", home.trim_end_matches('/'), file.container_path);
    let raw = container.read(&path).map_err(|e| format!("cannot read the container's config: {e}"))?;
    let mut doc = match &raw {
        Some(b) => Doc::parse(file.layout, &b.bytes).map_err(|e| format!("the container's config {e}"))?,
        None => Doc::empty(file.layout),
    };
    let original = doc.to_bytes();
    for name in was.global.difference(&now.global) {
        doc.remove_server(file.layout, name, opencode_v2);
    }
    for p in keep.iter().filter(|p| !p.folder) {
        doc.set_server(file.layout, &p.name, &p.value, opencode_v2);
    }
    if file.per_folder {
        if let Doc::Json(obj) = &mut doc {
            let entry = folder_entry(obj, map.container_root());
            let servers = entry.entry("mcpServers").or_insert_with(|| Value::Object(Map::new()));
            if !servers.is_object() {
                *servers = Value::Object(Map::new());
            }
            let servers = servers.as_object_mut().expect("an object");
            for name in was.folder.difference(&now.folder) {
                servers.remove(name);
            }
            for p in keep.iter().filter(|p| p.folder) {
                servers.insert(p.name.clone(), p.value.clone());
            }
            for (k, v) in answers {
                entry.insert(k, v);
            }
        }
    }
    let bytes = doc.to_bytes();
    if bytes != original || (raw.is_none() && !keep.is_empty()) {
        container.write(&path, &bytes).map_err(|e| format!("cannot write the container's config: {e}"))?;
    }
    for p in &keep {
        report.copied.push(McpServerRef { agent: file.agent.into(), name: p.name.clone() });
    }
    Ok(now)
}

/// Removes every server and OAuth login Abundio copied into the container
/// (the switch was turned off). Servers added inside stay.
pub fn remove_copied(container: &dyn ContainerFiles, home: &str, map: &PathMap) -> Result<usize, String> {
    let record = read_record(container, home)?;
    if record.is_empty() {
        return Ok(0);
    }
    let mut removed = 0;
    let mut errors = Vec::new();
    for (agent, copied) in &record {
        let Some(file) = file_for(agent) else { continue };
        let path = format!("{}/{}", home.trim_end_matches('/'), file.container_path);
        let result = (|| -> Result<(), String> {
            let Some(raw) = container.read(&path)? else { return Ok(()) };
            let mut doc = Doc::parse(file.layout, &raw.bytes)?;
            let v2 = doc.opencode_v2();
            for name in &copied.global {
                doc.remove_server(file.layout, name, v2);
                removed += 1;
            }
            if file.per_folder {
                if let Doc::Json(obj) = &mut doc {
                    let entry = folder_entry(obj, map.container_root());
                    if let Some(Value::Object(servers)) = entry.get_mut("mcpServers") {
                        for name in &copied.folder {
                            servers.remove(name);
                            removed += 1;
                        }
                    }
                }
            }
            container.write(&path, &doc.to_bytes())
        })();
        if let Err(e) = result {
            errors.push(format!("{}: {e}", agent_label(agent)));
        }
        let names: BTreeSet<String> = copied.global.union(&copied.folder).cloned().collect();
        if let Err(e) = remove_tokens(file, container, home, &names) {
            errors.push(format!("{}: {e}", agent_label(agent)));
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    write_record(container, home, &Record::new())?;
    Ok(removed)
}

// ── Claude Code's per-folder servers ────────────────────────────────────────

struct Folder {
    servers: Vec<(String, Value)>,
    /// `enabledMcpjsonServers` / `disabledMcpjsonServers` /
    /// `enableAllProjectMcpServers`, as the Host has them.
    answers: Vec<(String, Value)>,
}

const FOLDER_ANSWERS: &[&str] = &["enabledMcpjsonServers", "disabledMcpjsonServers", "enableAllProjectMcpServers"];

/// The Host's `projects` entry for the Workspace folder, in whatever form
/// Claude Code wrote its path (`C:\x`, `C:/x` on Windows).
fn claude_folder(obj: &Map<String, Value>, map: &PathMap) -> Option<Folder> {
    let projects = obj.get("projects")?.as_object()?;
    let (_, entry) = projects.iter().find(|(k, _)| map.to_container(k).as_deref() == Some(map.container_root()))?;
    let entry = entry.as_object()?;
    let servers = match entry.get("mcpServers") {
        Some(Value::Object(m)) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        _ => Vec::new(),
    };
    let answers = FOLDER_ANSWERS.iter().filter_map(|k| entry.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
    Some(Folder { servers, answers })
}

/// The container's `projects.<folder>` object, made when missing.
fn folder_entry<'a>(obj: &'a mut Map<String, Value>, folder: &str) -> &'a mut Map<String, Value> {
    let projects = obj.entry("projects").or_insert_with(|| Value::Object(Map::new()));
    if !projects.is_object() {
        *projects = Value::Object(Map::new());
    }
    let entry = projects.as_object_mut().expect("an object").entry(folder.to_string()).or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().expect("an object")
}

// ── Adapting a server for the container ─────────────────────────────────────

/// The server as the container needs it (Windows wrappers unwrapped, paths
/// in the Workspace folder translated), and what the container must have for
/// it to work, each with the reason it is skipped otherwise. `Err` is a
/// reason to skip it outright.
fn adapt(server: &Value, map: &PathMap) -> Result<(Value, Vec<(String, String)>), String> {
    let mut v = server.clone();
    let mut asks = Vec::new();
    for key in ["url", "httpUrl", "serverUrl"] {
        if let Some(Value::String(u)) = v.get(key) {
            if points_at_host(u) {
                return Err(format!("its address {u} is this computer's own, which the container can't reach"));
            }
        }
    }
    if let Some((cmd, args, array_form)) = command_parts(&v) {
        let (cmd, args) = unwrap_windows(cmd, args);
        let cmd = translate(&cmd, map);
        let cmd = strip_windows_ext(&cmd);
        if is_foreign_path(&cmd) {
            return Err(format!("its command {cmd} is a path on this computer"));
        }
        asks.push((format!("c:{cmd}"), format!("its command {cmd} isn't installed in the container")));
        let mut out = Vec::with_capacity(args.len());
        for a in args {
            let a = match a {
                Value::String(s) => {
                    let t = translate(&s, map);
                    if let Some(p) = path_of(&t) {
                        if is_foreign_path(p) {
                            return Err(format!("it uses {p}, a path on this computer"));
                        }
                        if p.starts_with('/') && !inside(p, map.container_root()) {
                            asks.push((format!("p:{p}"), format!("it uses {p}, which the container doesn't have")));
                        }
                    }
                    Value::String(t)
                }
                other => other,
            };
            out.push(a);
        }
        set_command_parts(&mut v, cmd, out, array_form);
    }
    if let Some(Value::String(cwd)) = v.get("cwd").cloned() {
        let t = translate(&cwd, map);
        if is_foreign_path(&t) {
            return Err(format!("it runs in {cwd}, a folder on this computer"));
        }
        if t.starts_with('/') && !inside(&t, map.container_root()) {
            asks.push((format!("p:{t}"), format!("it runs in {t}, which the container doesn't have")));
        }
        v["cwd"] = Value::String(t);
    }
    Ok((v, asks))
}

/// `(command, args, whether the command is an array)`: OpenCode keeps
/// `command: [cmd, ...args]`; the others `command` and `args`.
fn command_parts(v: &Value) -> Option<(String, Vec<Value>, bool)> {
    match v.get("command")? {
        Value::String(c) => {
            let args = match v.get("args") {
                Some(Value::Array(a)) => a.clone(),
                _ => Vec::new(),
            };
            Some((c.clone(), args, false))
        }
        Value::Array(a) => {
            let (first, rest) = a.split_first()?;
            Some((first.as_str()?.to_string(), rest.to_vec(), true))
        }
        _ => None,
    }
}

fn set_command_parts(v: &mut Value, cmd: String, args: Vec<Value>, array_form: bool) {
    let Some(obj) = v.as_object_mut() else { return };
    if array_form {
        let mut all = vec![Value::String(cmd)];
        all.extend(args);
        obj.insert("command".into(), Value::Array(all));
    } else {
        obj.insert("command".into(), Value::String(cmd));
        if !args.is_empty() || obj.contains_key("args") {
            obj.insert("args".into(), Value::Array(args));
        }
    }
}

/// `cmd /c npx -y x` → `npx -y x`, the way Windows users write a server.
fn unwrap_windows(cmd: String, args: Vec<Value>) -> (String, Vec<Value>) {
    let base = file_name(&cmd).to_ascii_lowercase();
    if (base == "cmd" || base == "cmd.exe") && args.len() >= 2 {
        if let Some(flag) = args[0].as_str() {
            if flag.eq_ignore_ascii_case("/c") || flag.eq_ignore_ascii_case("/k") {
                if let Some(real) = args[1].as_str() {
                    return (real.to_string(), args[2..].to_vec());
                }
            }
        }
    }
    (cmd, args)
}

/// `npx.cmd` → `npx`: a bare command name with a Windows ending.
fn strip_windows_ext(cmd: &str) -> String {
    if cmd.contains(['/', '\\']) {
        return cmd.to_string();
    }
    let lower = cmd.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat"] {
        if lower.ends_with(ext) && cmd.len() > ext.len() {
            return cmd[..cmd.len() - ext.len()].to_string();
        }
    }
    cmd.to_string()
}

fn file_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

/// A Host path inside the Workspace folder, as the container sees it; also
/// the value of `--flag=<path>`. Anything else unchanged.
fn translate(s: &str, map: &PathMap) -> String {
    if let Some(c) = map.to_container(s) {
        return c;
    }
    if let Some((flag, value)) = s.split_once('=') {
        if let Some(c) = map.to_container(value) {
            return format!("{flag}={c}");
        }
    }
    s.to_string()
}

/// The path an argument names (itself, or after `=`), if it looks like one.
fn path_of(s: &str) -> Option<&str> {
    let looks = |p: &str| p.starts_with('/') || p == "~" || p.starts_with("~/") || is_foreign_path(p);
    if looks(s) {
        return Some(s);
    }
    let (_, value) = s.split_once('=')?;
    looks(value).then_some(value)
}

/// A path the container can never have: a Windows drive or share path, or
/// one under the Host user's home (`~`).
fn is_foreign_path(p: &str) -> bool {
    let b = p.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    drive || p.starts_with("\\\\") || p == "~" || p.starts_with("~/") || p.starts_with("~\\")
}

fn inside(p: &str, root: &str) -> bool {
    p == root || p.starts_with(&format!("{}/", root.trim_end_matches('/')))
}

/// Whether a URL points at the computer it is read on.
fn points_at_host(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host.starts_with("127.")
        || host == "0.0.0.0"
        || host == "::1"
        || host == "host.docker.internal"
}

// ── Config documents ────────────────────────────────────────────────────────

enum Doc {
    Json(Map<String, Value>),
    Toml(toml_edit::DocumentMut),
}

impl Doc {
    fn empty(layout: Layout) -> Doc {
        if is_toml(layout) { Doc::Toml(toml_edit::DocumentMut::new()) } else { Doc::Json(Map::new()) }
    }

    fn parse(layout: Layout, bytes: &[u8]) -> Result<Doc, String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "is not text".to_string())?;
        if text.trim().is_empty() {
            return Ok(Doc::empty(layout));
        }
        if is_toml(layout) {
            return text.parse::<toml_edit::DocumentMut>().map(Doc::Toml).map_err(|_| "is not valid TOML".into());
        }
        match serde_json::from_str::<Value>(&strip_jsonc(text)) {
            Ok(Value::Object(m)) => Ok(Doc::Json(m)),
            _ => Err("is not valid JSON".into()),
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        match self {
            Doc::Json(m) => {
                let mut b = serde_json::to_vec_pretty(&Value::Object(m.clone())).unwrap_or_default();
                b.push(b'\n');
                b
            }
            Doc::Toml(d) => d.to_string().into_bytes(),
        }
    }

    /// OpenCode 2.x's shape: `mcp.servers` holding servers by name.
    fn opencode_v2(&self) -> bool {
        match self {
            Doc::Json(m) => matches!(
                m.get("mcp").and_then(|v| v.get("servers")),
                Some(Value::Object(s)) if !s.contains_key("type") && !s.contains_key("command")
            ),
            Doc::Toml(_) => false,
        }
    }

    fn json_map<'a>(m: &'a Map<String, Value>, layout: Layout, v2: bool) -> Option<&'a Map<String, Value>> {
        match layout {
            Layout::JsonMap(key) => m.get(key)?.as_object(),
            Layout::OpenCode if v2 => m.get("mcp")?.get("servers")?.as_object(),
            Layout::OpenCode => m.get("mcp")?.as_object(),
            _ => None,
        }
    }

    fn json_map_mut<'a>(m: &'a mut Map<String, Value>, layout: Layout, v2: bool) -> Option<&'a mut Map<String, Value>> {
        let ensure = |slot: &mut Value| {
            if !slot.is_object() {
                *slot = Value::Object(Map::new());
            }
        };
        match layout {
            Layout::JsonMap(key) => {
                let slot = m.entry(key).or_insert_with(|| Value::Object(Map::new()));
                ensure(slot);
                slot.as_object_mut()
            }
            Layout::OpenCode => {
                let mcp = m.entry("mcp").or_insert_with(|| Value::Object(Map::new()));
                ensure(mcp);
                if !v2 {
                    return mcp.as_object_mut();
                }
                let servers = mcp.as_object_mut()?.entry("servers").or_insert_with(|| Value::Object(Map::new()));
                ensure(servers);
                servers.as_object_mut()
            }
            _ => None,
        }
    }

    fn servers(&self, layout: Layout) -> Vec<(String, Value)> {
        match self {
            Doc::Json(m) => {
                let v2 = self.opencode_v2();
                Self::json_map(m, layout, v2)
                    .map(|s| s.iter().filter(|(_, v)| v.is_object()).map(|(k, v)| (k.clone(), v.clone())).collect())
                    .unwrap_or_default()
            }
            Doc::Toml(d) => match layout {
                Layout::TomlTables(key) => d
                    .get(key)
                    .and_then(|i| i.as_table_like())
                    .map(|t| {
                        t.iter()
                            .filter_map(|(k, i)| match item_to_json(i) {
                                Value::Object(o) => Some((k.to_string(), Value::Object(o))),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                Layout::TomlArray(key) => match d.get(key).map(item_to_json) {
                    Some(Value::Array(a)) => a
                        .into_iter()
                        .filter_map(|v| {
                            let name = v.get("name")?.as_str()?.to_string();
                            Some((name, v))
                        })
                        .collect(),
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            },
        }
    }

    fn set_server(&mut self, layout: Layout, name: &str, value: &Value, v2: bool) {
        match self {
            Doc::Json(m) => {
                if let Some(s) = Self::json_map_mut(m, layout, v2) {
                    s.insert(name.to_string(), value.clone());
                }
            }
            Doc::Toml(d) => match layout {
                Layout::TomlTables(key) => {
                    let parent = d.entry(key).or_insert_with(|| {
                        let mut t = toml_edit::Table::new();
                        t.set_implicit(true);
                        toml_edit::Item::Table(t)
                    });
                    if let Some(t) = parent.as_table_mut() {
                        t.insert(name, toml_edit::Item::Table(json_to_table(value)));
                    }
                }
                Layout::TomlArray(key) => {
                    let mut with_name = value.clone();
                    if let Some(o) = with_name.as_object_mut() {
                        o.insert("name".into(), Value::String(name.into()));
                    }
                    let item = d.entry(key).or_insert(toml_edit::Item::ArrayOfTables(Default::default()));
                    if let Some(arr) = item.as_array_of_tables_mut() {
                        let table = json_to_table(&with_name);
                        match (0..arr.len()).find(|i| table_name(arr.get(*i)) == Some(name)) {
                            Some(i) => *arr.get_mut(i).expect("in range") = table,
                            None => arr.push(table),
                        }
                    }
                }
                _ => {}
            },
        }
    }

    fn remove_server(&mut self, layout: Layout, name: &str, v2: bool) {
        match self {
            Doc::Json(m) => {
                if Self::json_map(m, layout, v2).is_some() {
                    if let Some(s) = Self::json_map_mut(m, layout, v2) {
                        s.remove(name);
                    }
                }
            }
            Doc::Toml(d) => match layout {
                Layout::TomlTables(key) => {
                    if let Some(t) = d.get_mut(key).and_then(|i| i.as_table_like_mut()) {
                        t.remove(name);
                    }
                }
                Layout::TomlArray(key) => {
                    if let Some(arr) = d.get_mut(key).and_then(|i| i.as_array_of_tables_mut()) {
                        arr.retain(|t| table_name(Some(t)) != Some(name));
                    }
                }
                _ => {}
            },
        }
    }
}

fn table_name(t: Option<&toml_edit::Table>) -> Option<&str> {
    t?.get("name")?.as_str()
}

/// JSON with comments and trailing commas (JSONC, as OpenCode and
/// Antigravity accept) as plain JSON. Strings are left alone.
pub fn strip_jsonc(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_str = false;
    let mut start = 0;
    let flush = |out: &mut String, from: usize, to: usize| out.push_str(&text[from..to]);
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => {
                in_str = true;
                i += 1;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                flush(&mut out, start, i);
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                start = i;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                flush(&mut out, start, i);
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(b.len());
                start = i;
            }
            _ => i += 1,
        }
    }
    flush(&mut out, start, b.len().max(start));
    // Trailing commas: a comma followed only by whitespace before } or ].
    let mut cleaned = String::with_capacity(out.len());
    let chars: Vec<char> = out.chars().collect();
    let mut in_str = false;
    let mut k = 0;
    while k < chars.len() {
        let c = chars[k];
        if in_str {
            cleaned.push(c);
            if c == '\\' && k + 1 < chars.len() {
                cleaned.push(chars[k + 1]);
                k += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            k += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
        }
        if c == ',' {
            let next = chars[k + 1..].iter().find(|c| !c.is_whitespace());
            if matches!(next, Some('}') | Some(']')) {
                k += 1;
                continue;
            }
        }
        cleaned.push(c);
        k += 1;
    }
    cleaned
}

fn item_to_json(item: &toml_edit::Item) -> Value {
    match item {
        toml_edit::Item::None => Value::Null,
        toml_edit::Item::Value(v) => value_to_json(v),
        toml_edit::Item::Table(t) => Value::Object(t.iter().map(|(k, i)| (k.to_string(), item_to_json(i))).collect()),
        toml_edit::Item::ArrayOfTables(a) => Value::Array(
            a.iter().map(|t| Value::Object(t.iter().map(|(k, i)| (k.to_string(), item_to_json(i))).collect())).collect(),
        ),
    }
}

fn value_to_json(v: &toml_edit::Value) -> Value {
    use toml_edit::Value as V;
    match v {
        V::String(s) => Value::String(s.value().clone()),
        V::Integer(i) => Value::from(*i.value()),
        V::Float(f) => serde_json::Number::from_f64(*f.value()).map(Value::Number).unwrap_or(Value::Null),
        V::Boolean(b) => Value::Bool(*b.value()),
        V::Datetime(d) => Value::String(d.value().to_string()),
        V::Array(a) => Value::Array(a.iter().map(value_to_json).collect()),
        V::InlineTable(t) => Value::Object(t.iter().map(|(k, v)| (k.to_string(), value_to_json(v))).collect()),
    }
}

fn json_to_table(v: &Value) -> toml_edit::Table {
    let mut t = toml_edit::Table::new();
    if let Value::Object(o) = v {
        for (k, v) in o {
            if let Some(tv) = json_to_value(v) {
                t.insert(k, toml_edit::Item::Value(tv));
            }
        }
    }
    t
}

fn json_to_value(v: &Value) -> Option<toml_edit::Value> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64()?.into(),
        },
        Value::String(s) => s.as_str().into(),
        Value::Array(a) => {
            let mut arr = toml_edit::Array::new();
            for x in a {
                if let Some(tv) = json_to_value(x) {
                    arr.push(tv);
                }
            }
            toml_edit::Value::Array(arr)
        }
        Value::Object(o) => {
            let mut t = toml_edit::InlineTable::new();
            for (k, x) in o {
                if let Some(tv) = json_to_value(x) {
                    t.insert(k, tv);
                }
            }
            toml_edit::Value::InlineTable(t)
        }
    })
}

// ── OAuth logins of copied servers ──────────────────────────────────────────

/// What one round of token comparisons did, per Agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenOutcome {
    pub to_container: usize,
    pub to_host: usize,
    /// Never with token bytes.
    pub errors: Vec<String>,
}

/// Keeps the OAuth logins of the servers Abundio copied the same on both
/// sides, newer wins per server (by its expiry). Run with the Shared sign-in
/// tick. `claude_login` is Claude Code's login row of the sign-in table.
pub fn sync_tokens(
    agents: &[String],
    host: &dyn HostConfig,
    logins: &dyn HostLogins,
    container: &dyn ContainerFiles,
    home: &str,
) -> TokenOutcome {
    let mut out = TokenOutcome::default();
    let record = match read_record(container, home) {
        Ok(r) => r,
        Err(e) => {
            out.errors.push(e);
            return out;
        }
    };
    for agent in agents {
        let (Some(file), Some(copied)) = (file_for(agent), record.get(agent.as_str())) else { continue };
        let names: BTreeSet<String> = copied.global.union(&copied.folder).cloned().collect();
        if names.is_empty() {
            continue;
        }
        let r = match file.tokens {
            Tokens::None => continue,
            Tokens::Claude => sync_claude_tokens(logins, container, home, &names),
            Tokens::TokenFile(rel) => sync_token_file(host, container, home, rel, &names),
        };
        match r {
            Ok((c, h)) => {
                out.to_container += c;
                out.to_host += h;
            }
            Err(e) => out.errors.push(format!("{}: {e}", agent_label(agent))),
        }
    }
    out
}

/// Which of two entries is newer: `Some(true)` the container's.
fn container_newer(h: &Value, c: &Value, expiry: &dyn Fn(&Value) -> Option<f64>) -> bool {
    match (expiry(h), expiry(c)) {
        (Some(he), Some(ce)) => ce > he,
        _ => false,
    }
}

/// Merges entries by key between two maps for `names`; returns the new maps
/// and how many moved each way.
fn merge_entries(
    host: &Map<String, Value>,
    cont: &Map<String, Value>,
    wanted: &dyn Fn(&str, &Value) -> bool,
    expiry: &dyn Fn(&Value) -> Option<f64>,
) -> (Map<String, Value>, Map<String, Value>, usize, usize) {
    let mut h = host.clone();
    let mut c = cont.clone();
    let (mut to_c, mut to_h) = (0, 0);
    let keys: BTreeSet<&String> = host.keys().chain(cont.keys()).collect();
    for k in keys {
        match (host.get(k), cont.get(k)) {
            (Some(hv), None) if wanted(k, hv) => {
                c.insert(k.clone(), hv.clone());
                to_c += 1;
            }
            (None, Some(cv)) if wanted(k, cv) => {
                h.insert(k.clone(), cv.clone());
                to_h += 1;
            }
            (Some(hv), Some(cv)) if hv != cv && wanted(k, hv) => {
                if container_newer(hv, cv, expiry) {
                    h.insert(k.clone(), cv.clone());
                    to_h += 1;
                } else {
                    c.insert(k.clone(), hv.clone());
                    to_c += 1;
                }
            }
            _ => {}
        }
    }
    (h, c, to_c, to_h)
}

fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

const CLAUDE_TOKENS_KEY: &str = "mcpOAuth";
const CLAUDE_CONTAINER_LOGIN: &str = ".claude/.credentials.json";

fn claude_login_entry() -> &'static crate::shared_signin::LoginEntry {
    crate::shared_signin::entries_for("claude").find(|e| e.item == "login").expect("Claude Code has a login row")
}

fn json_obj(bytes: Option<&[u8]>, side: &str) -> Result<Map<String, Value>, String> {
    match bytes {
        None => Ok(Map::new()),
        Some(b) if trim(b).is_empty() => Ok(Map::new()),
        Some(b) => match serde_json::from_slice::<Value>(b) {
            Ok(Value::Object(m)) => Ok(m),
            _ => Err(format!("{side} login is not valid JSON")),
        },
    }
}

fn sync_claude_tokens(
    logins: &dyn HostLogins,
    container: &dyn ContainerFiles,
    home: &str,
    names: &BTreeSet<String>,
) -> Result<(usize, usize), String> {
    let entry = claude_login_entry();
    let host_raw = logins.read(entry).map_err(|e| format!("cannot read this computer's login: {e}"))?;
    let mut host_obj = json_obj(host_raw.as_ref().map(|b| b.bytes.as_slice()), "this computer's")?;
    if !host_obj.contains_key(CLAUDE_TOKENS_KEY) && host_obj.contains_key("keychainOverflow") {
        return Err("its MCP logins are sealed in the Keychain and cannot be copied".into());
    }
    let path = format!("{}/{CLAUDE_CONTAINER_LOGIN}", home.trim_end_matches('/'));
    let cont_raw = container.read(&path).map_err(|e| format!("cannot read the container's login: {e}"))?;
    let mut cont_obj = json_obj(cont_raw.as_ref().map(|b| b.bytes.as_slice()), "the container's")?;
    let empty = Map::new();
    let hm = host_obj.get(CLAUDE_TOKENS_KEY).and_then(Value::as_object).unwrap_or(&empty).clone();
    let cm = cont_obj.get(CLAUDE_TOKENS_KEY).and_then(Value::as_object).unwrap_or(&empty).clone();
    // Claude Code keys each login `<server name>|<hash>`. The key must
    // belong to the server the entry names, or the container could plant a
    // login under the key of a server that was never copied.
    let wanted = |k: &str, v: &Value| {
        v.get("serverName")
            .and_then(Value::as_str)
            .is_some_and(|n| names.contains(n) && k.strip_prefix(n).is_some_and(|rest| rest.starts_with('|')))
    };
    let expiry = |v: &Value| number(v.get("expiresAt"));
    let (h, c, to_c, to_h) = merge_entries(&hm, &cm, &wanted, &expiry);
    if to_c > 0 {
        cont_obj.insert(CLAUDE_TOKENS_KEY.into(), Value::Object(c));
        let bytes = serde_json::to_vec_pretty(&Value::Object(cont_obj)).map_err(|e| e.to_string())?;
        container.write(&path, &bytes).map_err(|e| format!("cannot write the container's login: {e}"))?;
    }
    if to_h > 0 {
        if host_raw.is_none() {
            // No login here at all: don't make one for MCP logins alone.
            return Ok((to_c, 0));
        }
        host_obj.insert(CLAUDE_TOKENS_KEY.into(), Value::Object(h));
        let bytes = serde_json::to_vec(&Value::Object(host_obj)).map_err(|e| e.to_string())?;
        logins.write(entry, &bytes).map_err(|e| format!("cannot write this computer's login: {e}"))?;
    }
    Ok((to_c, to_h))
}

/// Gemini CLI / Qwen Code: an array of `{serverName, token, updatedAt}`.
fn sync_token_file(
    host: &dyn HostConfig,
    container: &dyn ContainerFiles,
    home: &str,
    rel: &str,
    names: &BTreeSet<String>,
) -> Result<(usize, usize), String> {
    let to_map = |bytes: Option<&[u8]>, side: &str| -> Result<Map<String, Value>, String> {
        let Some(b) = bytes.filter(|b| !trim(b).is_empty()) else { return Ok(Map::new()) };
        match serde_json::from_slice::<Value>(b) {
            Ok(Value::Array(a)) => Ok(a
                .into_iter()
                .filter_map(|v| Some((v.get("serverName")?.as_str()?.to_string(), v)))
                .collect()),
            _ => Err(format!("{side} MCP login file is not what Abundio expects")),
        }
    };
    let host_raw = host.read_home(rel).map_err(|e| format!("cannot read this computer's MCP logins: {e}"))?;
    let path = format!("{}/{rel}", home.trim_end_matches('/'));
    let cont_raw = container.read(&path).map_err(|e| format!("cannot read the container's MCP logins: {e}"))?;
    let hm = to_map(host_raw.as_deref(), "this computer's")?;
    let cm = to_map(cont_raw.as_ref().map(|b| b.bytes.as_slice()), "the container's")?;
    let wanted = |k: &str, _: &Value| names.contains(k);
    let expiry = |v: &Value| number(v.pointer("/token/expiresAt")).or_else(|| number(v.get("updatedAt")));
    let (h, c, to_c, to_h) = merge_entries(&hm, &cm, &wanted, &expiry);
    let to_bytes = |m: Map<String, Value>| serde_json::to_vec_pretty(&Value::Array(m.into_iter().map(|(_, v)| v).collect()));
    if to_c > 0 {
        let bytes = to_bytes(c).map_err(|e| e.to_string())?;
        container.write(&path, &bytes).map_err(|e| format!("cannot write the container's MCP logins: {e}"))?;
    }
    if to_h > 0 {
        let bytes = to_bytes(h).map_err(|e| e.to_string())?;
        host.write_home(rel, &bytes).map_err(|e| format!("cannot write this computer's MCP logins: {e}"))?;
    }
    Ok((to_c, to_h))
}

/// Removes the container's OAuth logins of `names` (the switch went off).
fn remove_tokens(file: &McpFile, container: &dyn ContainerFiles, home: &str, names: &BTreeSet<String>) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    match file.tokens {
        Tokens::None => Ok(()),
        Tokens::Claude => {
            let path = format!("{}/{CLAUDE_CONTAINER_LOGIN}", home.trim_end_matches('/'));
            let Some(raw) = container.read(&path)? else { return Ok(()) };
            let mut obj = json_obj(Some(&raw.bytes), "the container's")?;
            let Some(Value::Object(m)) = obj.get_mut(CLAUDE_TOKENS_KEY) else { return Ok(()) };
            let before = m.len();
            m.retain(|_, v| !v.get("serverName").and_then(Value::as_str).is_some_and(|n| names.contains(n)));
            if m.len() == before {
                return Ok(());
            }
            let bytes = serde_json::to_vec_pretty(&Value::Object(obj)).map_err(|e| e.to_string())?;
            container.write(&path, &bytes)
        }
        Tokens::TokenFile(rel) => {
            let path = format!("{}/{rel}", home.trim_end_matches('/'));
            let Some(raw) = container.read(&path)? else { return Ok(()) };
            let Ok(Value::Array(a)) = serde_json::from_slice::<Value>(&raw.bytes) else { return Ok(()) };
            let before = a.len();
            let kept: Vec<Value> = a
                .into_iter()
                .filter(|v| !v.get("serverName").and_then(Value::as_str).is_some_and(|n| names.contains(n)))
                .collect();
            if kept.len() == before {
                return Ok(());
            }
            let bytes = serde_json::to_vec_pretty(&Value::Array(kept)).map_err(|e| e.to_string())?;
            container.write(&path, &bytes)
        }
    }
}

// ── Small things ────────────────────────────────────────────────────────────

/// An Agent's name for messages.
pub fn agent_label(agent: &str) -> &str {
    match agent {
        "claude" => "Claude Code",
        "copilot" => "Copilot",
        "gemini" => "Gemini CLI",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        "qwen" => "Qwen Code",
        "kimi" => "Kimi Code",
        "grok" => "Grok Build",
        "vibe" => "Mistral Vibe",
        "agy" => "Antigravity",
        other => other,
    }
}

fn trim(b: &[u8]) -> &[u8] {
    let start = b.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(b.len());
    let end = b.iter().rposition(|c| !c.is_ascii_whitespace()).map_or(start, |i| i + 1);
    &b[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_signin::{LoginBlob, LoginEntry};
    use std::cell::RefCell;
    use std::collections::HashMap;

    const HOME: &str = "/home/u";

    #[derive(Default)]
    struct FakeContainer {
        files: RefCell<HashMap<String, Vec<u8>>>,
    }
    impl FakeContainer {
        fn put(&self, rel: &str, s: &str) {
            self.files.borrow_mut().insert(format!("{HOME}/{rel}"), s.as_bytes().to_vec());
        }
        fn get(&self, rel: &str) -> Option<String> {
            self.files.borrow().get(&format!("{HOME}/{rel}")).map(|b| String::from_utf8(b.clone()).unwrap())
        }
        fn json(&self, rel: &str) -> Value {
            serde_json::from_str(&self.get(rel).expect("written")).unwrap()
        }
    }
    impl ContainerFiles for FakeContainer {
        fn read(&self, path: &str) -> Result<Option<LoginBlob>, String> {
            Ok(self.files.borrow().get(path).map(|b| LoginBlob { bytes: b.clone(), modified: None }))
        }
        fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
            self.files.borrow_mut().insert(path.to_string(), bytes.to_vec());
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeHost {
        configs: HashMap<&'static str, String>,
        home: RefCell<HashMap<String, Vec<u8>>>,
        login: RefCell<Option<Vec<u8>>>,
    }
    impl HostConfig for FakeHost {
        fn read_config(&self, file: &McpFile) -> Result<Option<Vec<u8>>, String> {
            Ok(self.configs.get(file.agent).map(|s| s.as_bytes().to_vec()))
        }
        fn read_home(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self.home.borrow().get(rel).cloned())
        }
        fn write_home(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
            self.home.borrow_mut().insert(rel.into(), bytes.to_vec());
            Ok(())
        }
    }
    impl HostLogins for FakeHost {
        fn read(&self, _e: &LoginEntry) -> Result<Option<LoginBlob>, String> {
            Ok(self.login.borrow().clone().map(|bytes| LoginBlob { bytes, modified: None }))
        }
        fn write(&self, _e: &LoginEntry, bytes: &[u8]) -> Result<(), String> {
            *self.login.borrow_mut() = Some(bytes.to_vec());
            Ok(())
        }
    }

    /// Everything exists except the asks listed as missing.
    struct FakeProbe(Vec<&'static str>);
    impl Probe for FakeProbe {
        fn found(&self, asks: &[String]) -> Result<HashSet<String>, String> {
            Ok(asks.iter().filter(|a| !self.0.contains(&a.as_str())).cloned().collect())
        }
    }

    fn mac() -> PathMap {
        PathMap::for_host("/Users/me/api", "api", false)
    }

    fn agents(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn host_with(agent: &'static str, config: &str) -> FakeHost {
        let mut h = FakeHost::default();
        h.configs.insert(agent, config.to_string());
        h
    }

    #[test]
    fn claude_servers_merge_into_its_file_keeping_everything_else() {
        let host = host_with(
            "claude",
            r#"{"oauthAccount":{"x":1},"mcpServers":{"gh":{"type":"http","url":"https://api.example.com/mcp","headers":{"Authorization":"Bearer k"}}}}"#,
        );
        let c = FakeContainer::default();
        c.put(".claude.json", r#"{"theme":"dark","mcpServers":{"mine":{"command":"node","args":[]}}}"#);
        let r = copy_servers(&agents(&["claude"]), &host, &c, &FakeProbe(vec![]), HOME, &mac());
        assert_eq!(r.copied, vec![McpServerRef { agent: "claude".into(), name: "gh".into() }]);
        let j = c.json(".claude.json");
        assert_eq!(j["theme"], "dark");
        assert!(j.get("oauthAccount").is_none(), "only servers are copied");
        assert_eq!(j["mcpServers"]["gh"]["headers"]["Authorization"], "Bearer k");
        assert!(j["mcpServers"]["mine"].is_object(), "a server added inside stays");
    }

    #[test]
    fn a_server_removed_on_the_host_goes_only_if_abundio_copied_it() {
        let c = FakeContainer::default();
        let first = host_with("gemini", r#"{"mcpServers":{"a":{"command":"npx"},"b":{"command":"npx"}}}"#);
        copy_servers(&agents(&["gemini"]), &first, &c, &FakeProbe(vec![]), HOME, &mac());
        // Added inside by the user meanwhile.
        let mut j = c.json(".gemini/settings.json");
        j["mcpServers"]["inside"] = serde_json::json!({"command": "node"});
        c.put(".gemini/settings.json", &j.to_string());
        let second = host_with("gemini", r#"{"mcpServers":{"a":{"command":"npx"}}}"#);
        copy_servers(&agents(&["gemini"]), &second, &c, &FakeProbe(vec![]), HOME, &mac());
        let j = c.json(".gemini/settings.json");
        let names: Vec<&String> = j["mcpServers"].as_object().unwrap().keys().collect();
        assert_eq!(names, vec!["a", "inside"]);
        assert_eq!(c.json(RECORD)["gemini"]["global"], serde_json::json!(["a"]));
    }

    #[test]
    fn the_host_wins_for_a_name_it_has() {
        let c = FakeContainer::default();
        c.put(".kimi-code/mcp.json", r#"{"mcpServers":{"a":{"command":"old"}}}"#);
        let host = host_with("kimi", r#"{"mcpServers":{"a":{"command":"npx"}}}"#);
        copy_servers(&agents(&["kimi"]), &host, &c, &FakeProbe(vec![]), HOME, &mac());
        assert_eq!(c.json(".kimi-code/mcp.json")["mcpServers"]["a"]["command"], "npx");
    }

    #[test]
    fn servers_that_cannot_run_inside_are_skipped_with_the_reason() {
        let host = host_with(
            "claude",
            r#"{"mcpServers":{
                "brew":{"command":"/opt/homebrew/bin/thing"},
                "local":{"type":"http","url":"http://localhost:3845/mcp"},
                "v6":{"type":"http","url":"http://[::1]:9/mcp"},
                "files":{"command":"npx","args":["-y","fs","/Users/me/notes"]},
                "home":{"command":"npx","args":["--root=~/notes"]},
                "win":{"command":"npx","args":["C:\\Users\\me\\notes"]},
                "missing":{"command":"uvx","args":["x"]},
                "ok":{"command":"npx","args":["-y","fs","/Users/me/api/docs"]}
            }}"#,
        );
        let c = FakeContainer::default();
        let probe = FakeProbe(vec!["c:/opt/homebrew/bin/thing", "c:uvx", "p:/Users/me/notes"]);
        let r = copy_servers(&agents(&["claude"]), &host, &c, &probe, HOME, &mac());
        let skipped: BTreeMap<&str, &str> = r.skipped.iter().map(|s| (s.name.as_str(), s.reason.as_str())).collect();
        assert_eq!(skipped["brew"], "its command /opt/homebrew/bin/thing isn't installed in the container");
        assert!(skipped["local"].contains("this computer's own"));
        assert!(skipped["v6"].contains("this computer's own"));
        assert_eq!(skipped["files"], "it uses /Users/me/notes, which the container doesn't have");
        assert_eq!(skipped["home"], "it uses ~/notes, a path on this computer");
        assert!(skipped["win"].contains("C:\\Users\\me\\notes"));
        assert_eq!(skipped["missing"], "its command uvx isn't installed in the container");
        assert_eq!(r.copied.len(), 1);
        assert_eq!(c.json(".claude.json")["mcpServers"]["ok"]["args"][2], "/Users/me/api/docs");
    }

    #[test]
    fn a_windows_server_is_unwrapped_and_its_workspace_paths_translated() {
        let map = PathMap::for_host("C:\\src\\api", "api", true);
        let host = host_with(
            "copilot",
            r#"{"mcpServers":{"fs":{"command":"cmd","args":["/c","npx.cmd","-y","fs","C:\\src\\api\\docs","--out=C:/src/api/out"]}}}"#,
        );
        let c = FakeContainer::default();
        let r = copy_servers(&agents(&["copilot"]), &host, &c, &FakeProbe(vec![]), HOME, &map);
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        let s = &c.json(".copilot/mcp-config.json")["mcpServers"]["fs"];
        assert_eq!(s["command"], "npx");
        assert_eq!(s["args"], serde_json::json!(["-y", "fs", "/workspace/api/docs", "--out=/workspace/api/out"]));
    }

    #[test]
    fn claudes_servers_and_answers_for_this_folder_come_along_and_no_other_folders() {
        let map = PathMap::for_host("C:\\src\\api", "api", true);
        let host = host_with(
            "claude",
            r#"{"projects":{
                "C:/src/api":{"history":["secret"],"mcpServers":{"db":{"command":"npx"}},"enabledMcpjsonServers":["x"]},
                "C:/src/other":{"mcpServers":{"no":{"command":"npx"}}}
            }}"#,
        );
        let c = FakeContainer::default();
        let r = copy_servers(&agents(&["claude"]), &host, &c, &FakeProbe(vec![]), HOME, &map);
        assert_eq!(r.copied.len(), 1);
        let j = c.json(".claude.json");
        let entry = &j["projects"]["/workspace/api"];
        assert_eq!(entry["mcpServers"]["db"]["command"], "npx");
        assert_eq!(entry["enabledMcpjsonServers"], serde_json::json!(["x"]));
        assert!(entry.get("history").is_none());
        assert_eq!(j["projects"].as_object().unwrap().len(), 1);
        assert_eq!(c.json(RECORD)["claude"]["folder"], serde_json::json!(["db"]));
    }

    #[test]
    fn toml_servers_keep_the_rest_of_the_file() {
        let host = host_with(
            "codex",
            "model = \"x\"\n[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"-y\", \"d\"]\n[mcp_servers.docs.env]\nKEY = \"v\"\n",
        );
        let c = FakeContainer::default();
        c.put(".codex/config.toml", "# mine\nmodel = \"inside\"\n");
        copy_servers(&agents(&["codex"]), &host, &c, &FakeProbe(vec![]), HOME, &mac());
        let text = c.get(".codex/config.toml").unwrap();
        let doc: toml_edit::DocumentMut = text.parse().unwrap();
        assert!(text.starts_with("# mine"));
        assert_eq!(doc["model"].as_str(), Some("inside"));
        assert_eq!(doc["mcp_servers"]["docs"]["command"].as_str(), Some("npx"));
        assert_eq!(doc["mcp_servers"]["docs"]["env"]["KEY"].as_str(), Some("v"));
    }

    #[test]
    fn vibes_array_of_servers_is_matched_by_name() {
        let host = host_with(
            "vibe",
            "[[mcp_servers]]\nname = \"a\"\ntransport = \"stdio\"\ncommand = \"npx\"\n[[mcp_servers]]\nname = \"gone\"\ncommand = \"npx\"\n",
        );
        let c = FakeContainer::default();
        c.put(".vibe/config.toml", "[[mcp_servers]]\nname = \"inside\"\ncommand = \"node\"\n");
        copy_servers(&agents(&["vibe"]), &host, &c, &FakeProbe(vec![]), HOME, &mac());
        let again = host_with("vibe", "[[mcp_servers]]\nname = \"a\"\ncommand = \"uvx\"\n");
        copy_servers(&agents(&["vibe"]), &again, &c, &FakeProbe(vec![]), HOME, &mac());
        let doc: toml_edit::DocumentMut = c.get(".vibe/config.toml").unwrap().parse().unwrap();
        let names: Vec<(&str, &str)> = doc["mcp_servers"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .map(|t| (t["name"].as_str().unwrap(), t["command"].as_str().unwrap()))
            .collect();
        assert_eq!(names, vec![("inside", "node"), ("a", "uvx")]);
    }

    #[test]
    fn opencode_keeps_its_shape_and_reads_comments() {
        let v1 = host_with("opencode", "{\n // mine\n \"mcp\": {\"a\": {\"type\": \"local\", \"command\": [\"cmd\", \"/c\", \"npx\", \"x\"]},},\n}");
        let c = FakeContainer::default();
        copy_servers(&agents(&["opencode"]), &v1, &c, &FakeProbe(vec![]), HOME, &mac());
        assert_eq!(c.json(".config/opencode/opencode.json")["mcp"]["a"]["command"], serde_json::json!(["npx", "x"]));

        let v2 = host_with("opencode", r#"{"mcp":{"servers":{"b":{"url":"https://x.dev/mcp"}}}}"#);
        let c = FakeContainer::default();
        copy_servers(&agents(&["opencode"]), &v2, &c, &FakeProbe(vec![]), HOME, &mac());
        assert_eq!(c.json(".config/opencode/opencode.json")["mcp"]["servers"]["b"]["url"], "https://x.dev/mcp");
    }

    #[test]
    fn nothing_is_written_for_an_agent_without_servers() {
        let host = host_with("gemini", r#"{"theme":"x"}"#);
        let c = FakeContainer::default();
        let r = copy_servers(&agents(&["gemini", "codex"]), &host, &c, &FakeProbe(vec![]), HOME, &mac());
        assert_eq!(r, McpReport::default());
        assert!(c.files.borrow().is_empty());
    }

    #[test]
    fn a_broken_container_file_is_reported_and_never_overwritten() {
        let host = host_with("qwen", r#"{"mcpServers":{"a":{"command":"npx"}}}"#);
        let c = FakeContainer::default();
        c.put(".qwen/settings.json", "{ not json");
        let r = copy_servers(&agents(&["qwen"]), &host, &c, &FakeProbe(vec![]), HOME, &mac());
        assert_eq!(r.errors, vec!["Qwen Code: the container's config is not valid JSON".to_string()]);
        assert_eq!(c.get(".qwen/settings.json").unwrap(), "{ not json");
    }

    #[test]
    fn turning_it_off_removes_what_was_copied_and_its_logins() {
        let host = host_with(
            "claude",
            r#"{"mcpServers":{"a":{"command":"npx"}},"projects":{"/Users/me/api":{"mcpServers":{"f":{"command":"npx"}}}}}"#,
        );
        let c = FakeContainer::default();
        copy_servers(&agents(&["claude"]), &host, &c, &FakeProbe(vec![]), HOME, &mac());
        let mut j = c.json(".claude.json");
        j["mcpServers"]["inside"] = serde_json::json!({"command": "node"});
        c.put(".claude.json", &j.to_string());
        c.put(
            CLAUDE_CONTAINER_LOGIN,
            r#"{"claudeAiOauth":{"t":1},"mcpOAuth":{"a|1":{"serverName":"a"},"z|1":{"serverName":"z"}}}"#,
        );
        assert_eq!(remove_copied(&c, HOME, &mac()).unwrap(), 2);
        let j = c.json(".claude.json");
        assert_eq!(j["mcpServers"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["inside"]);
        assert!(j["projects"]["/Users/me/api"]["mcpServers"].as_object().unwrap().is_empty());
        let login = c.json(CLAUDE_CONTAINER_LOGIN);
        assert_eq!(login["claudeAiOauth"]["t"], 1);
        assert_eq!(login["mcpOAuth"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["z|1"]);
        assert_eq!(c.json(RECORD), serde_json::json!({}));
    }

    #[test]
    fn claude_mcp_logins_are_shared_per_server_newer_wins() {
        let c = FakeContainer::default();
        c.put(RECORD, r#"{"claude":{"global":["a","b","c"]}}"#);
        let host = FakeHost::default();
        *host.login.borrow_mut() = Some(
            br#"{"claudeAiOauth":{"k":1},"mcpOAuth":{
                "a|1":{"serverName":"a","expiresAt":200},
                "b|1":{"serverName":"b","expiresAt":100},
                "c|1":{"serverName":"c","expiresAt":5},
                "x|1":{"serverName":"x","expiresAt":9}}}"#
                .to_vec(),
        );
        c.put(
            CLAUDE_CONTAINER_LOGIN,
            r#"{"mcpOAuth":{"a|1":{"serverName":"a","expiresAt":100},"b|1":{"serverName":"b","expiresAt":300},"d|1":{"serverName":"d","expiresAt":1}}}"#,
        );
        let out = sync_tokens(&agents(&["claude"]), &host, &host, &c, HOME);
        assert_eq!((out.to_container, out.to_host, out.errors.len()), (2, 1, 0));
        let inside = c.json(CLAUDE_CONTAINER_LOGIN)["mcpOAuth"].clone();
        assert_eq!(inside["a|1"]["expiresAt"], 200);
        assert_eq!(inside["c|1"]["expiresAt"], 5);
        assert!(inside.get("x|1").is_none(), "a server not copied keeps its login here");
        let here: Value = serde_json::from_slice(host.login.borrow().as_ref().unwrap()).unwrap();
        assert_eq!(here["mcpOAuth"]["b|1"]["expiresAt"], 300);
        assert!(here["mcpOAuth"].get("d|1").is_none());
        assert_eq!(here["claudeAiOauth"]["k"], 1);
    }

    #[test]
    fn a_claude_login_under_another_servers_key_is_never_taken() {
        let c = FakeContainer::default();
        c.put(RECORD, r#"{"claude":{"global":["a"]}}"#);
        let host = FakeHost::default();
        *host.login.borrow_mut() = Some(br#"{"mcpOAuth":{"x|9":{"serverName":"x","expiresAt":1}}}"#.to_vec());
        c.put(
            CLAUDE_CONTAINER_LOGIN,
            r#"{"mcpOAuth":{"x|9":{"serverName":"a","expiresAt":999},"ab|1":{"serverName":"a","expiresAt":999}}}"#,
        );
        let out = sync_tokens(&agents(&["claude"]), &host, &host, &c, HOME);
        assert_eq!((out.to_container, out.to_host), (0, 0));
        let here: Value = serde_json::from_slice(host.login.borrow().as_ref().unwrap()).unwrap();
        assert_eq!(here["mcpOAuth"]["x|9"]["expiresAt"], 1);
    }

    #[test]
    fn gemini_token_files_are_shared_per_server() {
        let c = FakeContainer::default();
        c.put(RECORD, r#"{"gemini":{"global":["a","b"]}}"#);
        let host = FakeHost::default();
        host.home.borrow_mut().insert(
            ".gemini/mcp-oauth-tokens.json".into(),
            br#"[{"serverName":"a","token":{"expiresAt":50}},{"serverName":"other","token":{"expiresAt":1}}]"#.to_vec(),
        );
        c.put(".gemini/mcp-oauth-tokens.json", r#"[{"serverName":"a","token":{"expiresAt":10}},{"serverName":"b","token":{"expiresAt":7}}]"#);
        let out = sync_tokens(&agents(&["gemini"]), &host, &host, &c, HOME);
        assert_eq!((out.to_container, out.to_host), (1, 1));
        let inside = c.json(".gemini/mcp-oauth-tokens.json");
        assert_eq!(inside[0]["token"]["expiresAt"], 50);
        let here: Value = serde_json::from_slice(&host.home.borrow()[".gemini/mcp-oauth-tokens.json"]).unwrap();
        assert_eq!(here.as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_sealed_claude_login_is_an_error_not_a_wipe() {
        let c = FakeContainer::default();
        c.put(RECORD, r#"{"claude":{"global":["a"]}}"#);
        c.put(CLAUDE_CONTAINER_LOGIN, r#"{"mcpOAuth":{"a|1":{"serverName":"a","expiresAt":1}}}"#);
        let host = FakeHost::default();
        *host.login.borrow_mut() = Some(br#"{"keychainOverflow":"x"}"#.to_vec());
        let out = sync_tokens(&agents(&["claude"]), &host, &host, &c, HOME);
        assert_eq!(out.errors.len(), 1);
        assert_eq!(*host.login.borrow(), Some(br#"{"keychainOverflow":"x"}"#.to_vec()));
    }

    #[test]
    fn jsonc_comments_and_trailing_commas_are_dropped_but_strings_kept() {
        let t = strip_jsonc("{\"a\": \"// not a comment\", /* c */ \"b\": [1, 2,], // end\n}");
        assert_eq!(serde_json::from_str::<Value>(&t).unwrap(), serde_json::json!({"a": "// not a comment", "b": [1, 2]}));
    }

    #[test]
    fn localhost_in_every_spelling_is_this_computer() {
        for u in ["http://localhost:1/x", "http://127.0.0.1", "https://user@LOCALHOST/x", "http://[::1]:8/", "http://0.0.0.0:9", "http://a.localhost"] {
            assert!(points_at_host(u), "{u}");
        }
        for u in ["https://api.example.com/mcp", "http://localhost.example.com"] {
            assert!(!points_at_host(u), "{u}");
        }
    }

    #[test]
    fn every_built_in_agent_has_one_row() {
        let ids = ["claude", "copilot", "gemini", "codex", "opencode", "qwen", "kimi", "grok", "vibe", "agy"];
        for id in ids {
            assert_eq!(MCP_TABLE.iter().filter(|f| f.agent == id).count(), 1, "{id}");
        }
        assert_eq!(MCP_TABLE.len(), ids.len());
    }
}
