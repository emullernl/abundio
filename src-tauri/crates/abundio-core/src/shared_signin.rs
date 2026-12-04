//! **Shared sign-in** (ADR-0073): Agents in a container use the login of the
//! Host they run on. For each built-in Agent, [`LOGIN_TABLE`] names where its
//! login lives on the Host and inside the container home. Only those logins
//! are copied, never whole config folders. Both sides are compared when a
//! container pane starts and about once a minute ([`SignInSync`]); the newer
//! one is copied across ([`newer`]), judged by the expiry inside the login
//! where it has one, else by its change time.
//!
//! Nothing here holds Docker or a Keychain: the Host side is [`HostLogins`]
//! (the real one is [`SystemLogins`]) and the container side is
//! [`ContainerFiles`], so [`sync_once`] is tested with fakes.
//!
//! **Secrets never reach text.** No error, log line or [`SyncOutcome`] carries
//! login bytes. Errors name the Agent and what failed, nothing else (serde's
//! own error text is dropped too, as a precaution).
//!
//! See docs/plans/container-workspaces.md.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

// ── The login table ─────────────────────────────────────────────────────────

/// How sure we are that a row matches what the Agent really does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    /// Read from the installed CLI's own code or verified on a real machine.
    High,
    /// From official docs, or a well-known file layout not verified here.
    Medium,
    /// From secondary sources; the next release may well differ.
    Low,
}

/// The unit of an expiry (or freshness) value inside a login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Millis,
    Seconds,
    /// An RFC 3339 timestamp string.
    Rfc3339,
}

/// Where the newer-wins comparison finds a time inside the login. A bigger
/// value means a newer login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expiry {
    /// A JSON pointer into the login as [`Shape`] extracts it.
    pub pointer: &'static str,
    pub unit: Unit,
}

/// Which part of a stored file is "the login". The same shape is used on the
/// Host and in the container, so only that part is ever copied and the rest of
/// each file stays as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// The whole file.
    Whole,
    /// One top-level key of a JSON object (copied as its JSON value).
    JsonKey(&'static str),
    /// One `KEY=value` line of a dotenv file (copied as the bare value).
    EnvKey(&'static str),
}

/// A Host file path, relative to the home folder, or under a folder an
/// environment variable names when the Agent honours one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostPath {
    /// The variable that moves the folder, if the Agent honours one.
    pub env: Option<&'static str>,
    /// The path under that variable's folder.
    pub under_env: &'static str,
    /// The path relative to home when the variable is unset or empty.
    pub default: &'static str,
}

/// The Keychain account of a macOS login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account {
    /// The user name (`$USER`), as Claude Code uses.
    User,
    Fixed(&'static str),
}

/// What a macOS Keychain item holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainValue {
    /// The same text as the Linux file (Claude Code: the same JSON).
    SameAsFile,
    /// The bare login value (Mistral Vibe: just the API key).
    Bare,
}

/// A login that macOS keeps in the Keychain instead of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keychain {
    pub service: &'static str,
    pub account: Account,
    pub value: KeychainValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A login, synced both ways, newer wins.
    Login { shape: Shape, expiry: Option<Expiry> },
    /// Some top-level fields of a JSON file, copied Host → container only and
    /// merged into the container's file, whose other keys are kept.
    MergedFields { fields: &'static [&'static str] },
    /// Shared sign-in does not handle this Agent yet; nothing is copied and no
    /// error is reported.
    Unsupported { reason: &'static str },
}

/// One row of the login table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginEntry {
    /// The built-in Agent id (`lib/agents.ts`).
    pub agent: &'static str,
    /// A short name for this row, for logs ("login", "account").
    pub item: &'static str,
    pub kind: EntryKind,
    /// The file on a Host that keeps it in a file (Linux always; macOS when
    /// `keychain` is `None`).
    pub host: HostPath,
    /// Where macOS keeps it instead of `host`.
    pub keychain: Option<Keychain>,
    /// The path relative to the container home (a Linux container, whose
    /// environment Abundio sets, so no overrides apply there).
    pub container_path: &'static str,
    pub confidence: Confidence,
}

const CLAUDE_ACCOUNT_FIELDS: &[&str] = &["oauthAccount", "hasCompletedOnboarding", "lastOnboardingVersion", "userID"];

/// The per-Agent login table. Checked per release: each Agent's storage is
/// undocumented and changes (ADR-0073).
pub const LOGIN_TABLE: &[LoginEntry] = &[
    // Claude Code. HIGH: read from the installed CLI (2.1.335, bundled JS).
    // macOS: Keychain generic password, service `Claude Code-credentials`
    // (plus `-<first 8 hex of sha256(config dir)>` when CLAUDE_CONFIG_DIR is
    // set, see `claude_service`), account `$USER` (or `claude-code-user` if it
    // has unusual characters). Item attributes verified on this Mac. Linux:
    // `$CLAUDE_CONFIG_DIR/.credentials.json`, default `~/.claude/`, the same
    // JSON. Only the `claudeAiOauth` key is copied: the rest of the item holds
    // per-machine MCP logins and, on macOS, possibly a `keychainOverflow`
    // pointer to sealed sections that exist only in that Keychain.
    LoginEntry {
        agent: "claude",
        item: "login",
        kind: EntryKind::Login {
            shape: Shape::JsonKey("claudeAiOauth"),
            expiry: Some(Expiry { pointer: "/expiresAt", unit: Unit::Millis }),
        },
        host: HostPath { env: Some("CLAUDE_CONFIG_DIR"), under_env: ".credentials.json", default: ".claude/.credentials.json" },
        keychain: Some(Keychain { service: "Claude Code-credentials", account: Account::User, value: KeychainValue::SameAsFile }),
        container_path: ".claude/.credentials.json",
        confidence: Confidence::High,
    },
    // Claude Code's account record. HIGH on the key names (verified in this
    // Mac's ~/.claude.json, keys only). Without `oauthAccount` and
    // `hasCompletedOnboarding` a fresh container shows the onboarding and
    // login screens even with valid tokens. The file moves into
    // CLAUDE_CONFIG_DIR when that is set.
    LoginEntry {
        agent: "claude",
        item: "account",
        kind: EntryKind::MergedFields { fields: CLAUDE_ACCOUNT_FIELDS },
        host: HostPath { env: Some("CLAUDE_CONFIG_DIR"), under_env: ".claude.json", default: ".claude.json" },
        keychain: None,
        container_path: ".claude.json",
        confidence: Confidence::High,
    },
    // GitHub Copilot CLI. LOW, unsupported: official docs say the token is in
    // the OS keychain (service `copilot-cli`, an account per GitHub login), with
    // a plaintext fallback inside `~/.copilot/config.json` (`COPILOT_HOME`)
    // mixed with app state. Not installed here; the account name and the
    // fallback's key are unverified. Users can set COPILOT_GITHUB_TOKEN.
    LoginEntry {
        agent: "copilot",
        item: "login",
        kind: EntryKind::Unsupported { reason: "Copilot keeps its token in the keychain under a per-user account" },
        host: HostPath { env: Some("COPILOT_HOME"), under_env: "config.json", default: ".copilot/config.json" },
        keychain: None,
        container_path: ".copilot/config.json",
        confidence: Confidence::Low,
    },
    // Gemini CLI. MEDIUM-LOW: `~/.gemini/oauth_creds.json` (Google OAuth
    // shape, `expiry_date` in ms) is the long-standing file; newer releases
    // may move it into the macOS keychain (`gemini-cli-oauth`, secondary
    // sources only), in which case the Host side reads as missing. Not
    // installed here (only Antigravity's folders exist under ~/.gemini).
    LoginEntry {
        agent: "gemini",
        item: "login",
        kind: EntryKind::Login { shape: Shape::Whole, expiry: Some(Expiry { pointer: "/expiry_date", unit: Unit::Millis }) },
        host: HostPath { env: None, under_env: "", default: ".gemini/oauth_creds.json" },
        keychain: None,
        container_path: ".gemini/oauth_creds.json",
        confidence: Confidence::Low,
    },
    // Codex. MEDIUM: `$CODEX_HOME/auth.json`, default `~/.codex/auth.json`
    // (file storage is the default; `cli_auth_credentials_store = "keyring"`
    // would move it). No expiry field; `last_refresh` (RFC 3339) says which
    // side refreshed last. Not installed here.
    LoginEntry {
        agent: "codex",
        item: "login",
        kind: EntryKind::Login { shape: Shape::Whole, expiry: Some(Expiry { pointer: "/last_refresh", unit: Unit::Rfc3339 }) },
        host: HostPath { env: Some("CODEX_HOME"), under_env: "auth.json", default: ".codex/auth.json" },
        keychain: None,
        container_path: ".codex/auth.json",
        confidence: Confidence::Medium,
    },
    // OpenCode. HIGH on the folder (`~/.local/share/opencode/` exists here on
    // macOS too: OpenCode uses XDG paths everywhere); `auth.json` holds one
    // entry per provider, so there is no single expiry: modification time.
    LoginEntry {
        agent: "opencode",
        item: "login",
        kind: EntryKind::Login { shape: Shape::Whole, expiry: None },
        host: HostPath { env: Some("XDG_DATA_HOME"), under_env: "opencode/auth.json", default: ".local/share/opencode/auth.json" },
        keychain: None,
        container_path: ".local/share/opencode/auth.json",
        confidence: Confidence::High,
    },
    // Qwen Code. MEDIUM: a Gemini CLI fork; Qwen OAuth is kept in
    // `~/.qwen/oauth_creds.json` with `expiry_date` in ms. Not installed here.
    LoginEntry {
        agent: "qwen",
        item: "login",
        kind: EntryKind::Login { shape: Shape::Whole, expiry: Some(Expiry { pointer: "/expiry_date", unit: Unit::Millis }) },
        host: HostPath { env: None, under_env: "", default: ".qwen/oauth_creds.json" },
        keychain: None,
        container_path: ".qwen/oauth_creds.json",
        confidence: Confidence::Medium,
    },
    // Kimi Code. MEDIUM-LOW: official docs (kimi.com data locations) put
    // provider OAuth at `$KIMI_CODE_HOME/credentials/<name>.json`, default
    // `~/.kimi-code/`, example `managed:kimi-code.json`, files 0600. Expiry
    // field unverified: modification time. Older releases used `~/.kimi/`.
    LoginEntry {
        agent: "kimi",
        item: "login",
        kind: EntryKind::Login { shape: Shape::Whole, expiry: None },
        host: HostPath { env: Some("KIMI_CODE_HOME"), under_env: "credentials/managed:kimi-code.json", default: ".kimi-code/credentials/managed:kimi-code.json" },
        keychain: None,
        container_path: ".kimi-code/credentials/managed:kimi-code.json",
        confidence: Confidence::Low,
    },
    // Grok Build. MEDIUM: xAI's user guide says `~/.grok/auth.json` (0600,
    // refreshed in the background). Schema undocumented: modification time.
    // GROK_HOME is mentioned in the docs but not confirmed to move it (LOW).
    LoginEntry {
        agent: "grok",
        item: "login",
        kind: EntryKind::Login { shape: Shape::Whole, expiry: None },
        host: HostPath { env: Some("GROK_HOME"), under_env: "auth.json", default: ".grok/auth.json" },
        keychain: None,
        container_path: ".grok/auth.json",
        confidence: Confidence::Medium,
    },
    // Mistral Vibe. HIGH: read from the installed source (mistral-vibe 3.1.3,
    // `vibe/utils/keyring.py`, `vibe/core/paths`): macOS uses `security` with
    // service `ai.mistral.vibe`, account `MISTRAL_API_KEY`, the bare key
    // (item verified here); without a keyring it reads `$VIBE_HOME/.env`
    // (default `~/.vibe/.env`), which it loads into the environment at start.
    // An API key has no expiry: modification time.
    LoginEntry {
        agent: "vibe",
        item: "login",
        kind: EntryKind::Login { shape: Shape::EnvKey("MISTRAL_API_KEY"), expiry: None },
        host: HostPath { env: Some("VIBE_HOME"), under_env: ".env", default: ".vibe/.env" },
        keychain: Some(Keychain { service: "ai.mistral.vibe", account: Account::Fixed("MISTRAL_API_KEY"), value: KeychainValue::Bare }),
        container_path: ".vibe/.env",
        confidence: Confidence::High,
    },
    // Antigravity (`agy`). LOW, unsupported: on macOS the login is the
    // Keychain item service `gemini`, account `antigravity` (verified here);
    // the binary uses zalando/go-keyring, which on Linux needs a Secret
    // Service over D-Bus that containers lack, and no file fallback was found
    // in it. So there is nowhere in a container to put it.
    LoginEntry {
        agent: "agy",
        item: "login",
        kind: EntryKind::Unsupported { reason: "Antigravity keeps its login only in an OS keyring" },
        host: HostPath { env: None, under_env: "", default: "" },
        keychain: Some(Keychain { service: "gemini", account: Account::Fixed("antigravity"), value: KeychainValue::Bare }),
        container_path: "",
        confidence: Confidence::Low,
    },
];

/// The table's rows for one Agent (none for a custom Agent).
pub fn entries_for(agent: &str) -> impl Iterator<Item = &'static LoginEntry> + '_ {
    LOGIN_TABLE.iter().filter(move |e| e.agent == agent)
}

// ── The two sides ───────────────────────────────────────────────────────────

/// Stored bytes and when they last changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginBlob {
    pub bytes: Vec<u8>,
    pub modified: Option<SystemTime>,
}

/// Files inside a container. Paths are absolute container paths.
///
/// `read` returns `Ok(None)` for a missing file. `write` must create missing
/// parent folders, write the file with mode 0600, and leave it (and any folder
/// it made) owned by the container user, not root: that is the
/// implementer's job. Errors must not contain file contents.
pub trait ContainerFiles {
    fn read(&self, path: &str) -> Result<Option<LoginBlob>, String>;
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String>;
}

/// The Host's logins, read and written whole (a file's bytes, or a Keychain
/// item's value). `Ok(None)` when there is none. Errors must not contain
/// secret bytes.
pub trait HostLogins {
    fn read(&self, entry: &LoginEntry) -> Result<Option<LoginBlob>, String>;
    fn write(&self, entry: &LoginEntry, bytes: &[u8]) -> Result<(), String>;
    /// Whether `read`/`write` go to a Keychain item holding the bare value
    /// ([`KeychainValue::Bare`]) instead of the entry's file shape.
    fn holds_bare_value(&self, _entry: &LoginEntry) -> bool {
        false
    }
}

/// The real Host side: files under `home`, and on macOS the Keychain through
/// `/usr/bin/security`.
pub struct SystemLogins {
    pub home: PathBuf,
    /// The environment overrides in effect (CLAUDE_CONFIG_DIR, …, USER).
    vars: Vec<(String, String)>,
}

const VARS: &[&str] =
    &["CLAUDE_CONFIG_DIR", "CODEX_HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "GROK_HOME", "KIMI_CODE_HOME", "VIBE_HOME", "COPILOT_HOME", "USER"];

impl SystemLogins {
    /// The current user's home and environment.
    pub fn for_user() -> SystemLogins {
        let vars = VARS.iter().filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v))).collect();
        SystemLogins { home: dirs::home_dir().unwrap_or_default(), vars }
    }

    /// A given home and environment (tests, a remote Host's own user).
    pub fn with_vars(home: PathBuf, vars: &[(&str, &str)]) -> SystemLogins {
        SystemLogins { home, vars: vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
    }

    fn var(&self, name: &str) -> Option<&str> {
        self.vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
    }

    fn expand(&self, p: &str) -> PathBuf {
        match p.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None if p == "~" => self.home.clone(),
            None => PathBuf::from(p),
        }
    }

    /// The entry's Host file, with environment overrides applied.
    pub fn host_file(&self, entry: &LoginEntry) -> PathBuf {
        self.resolve(&entry.host)
    }

    /// A [`HostPath`] on this Host, with environment overrides applied.
    pub fn resolve(&self, host: &HostPath) -> PathBuf {
        match host.env.and_then(|k| self.var(k)) {
            Some(dir) => self.expand(dir).join(host.under_env),
            None => self.home.join(host.default),
        }
    }

    /// The Keychain service and account, when this Host keeps the entry in
    /// the Keychain (macOS only).
    pub fn keychain_item(&self, entry: &LoginEntry) -> Option<(String, String)> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        self.keychain_item_any_os(entry)
    }

    fn keychain_item_any_os(&self, entry: &LoginEntry) -> Option<(String, String)> {
        if !matches!(entry.kind, EntryKind::Login { .. }) {
            return None;
        }
        let kc = entry.keychain?;
        let service = if entry.agent == "claude" {
            claude_service(kc.service, self.var("CLAUDE_CONFIG_DIR"))
        } else {
            kc.service.to_string()
        };
        let account = match kc.account {
            Account::Fixed(a) => a.to_string(),
            Account::User => claude_account(self.var("USER")),
        };
        Some((service, account))
    }
}

/// Claude Code's Keychain service: a config dir from CLAUDE_CONFIG_DIR adds
/// `-` and the first 8 hex digits of its sha256 (read from the CLI's code;
/// it hashes the NFC-normalised path, which equals the bytes for ASCII paths).
fn claude_service(base: &str, config_dir: Option<&str>) -> String {
    match config_dir {
        Some(dir) => format!("{base}-{}", &hex(&sha256(dir.as_bytes()))[..8]),
        None => base.to_string(),
    }
}

/// Claude Code's Keychain account: `$USER`, or `claude-code-user` when that
/// is missing or has characters outside `[a-zA-Z0-9._-]`.
fn claude_account(user: Option<&str>) -> String {
    let user = user.map(str::to_string).or_else(|| dirs::home_dir().and_then(|h| h.file_name().map(|n| n.to_string_lossy().into_owned())));
    match user {
        Some(u) if !u.is_empty() && u.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) => u,
        _ => "claude-code-user".to_string(),
    }
}

impl HostLogins for SystemLogins {
    fn read(&self, entry: &LoginEntry) -> Result<Option<LoginBlob>, String> {
        if let Some((service, account)) = self.keychain_item(entry) {
            return keychain_read(&service, &account);
        }
        let path = self.host_file(entry);
        match std::fs::read(&path) {
            Ok(bytes) => {
                let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                Ok(Some(LoginBlob { bytes, modified }))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {}", path.display(), e.kind())),
        }
    }

    fn write(&self, entry: &LoginEntry, bytes: &[u8]) -> Result<(), String> {
        if let Some((service, account)) = self.keychain_item(entry) {
            return keychain_write(&service, &account, bytes);
        }
        write_private_file(&self.host_file(entry), bytes)
    }

    fn holds_bare_value(&self, entry: &LoginEntry) -> bool {
        self.keychain_item(entry).is_some() && entry.keychain.map(|k| k.value) == Some(KeychainValue::Bare)
    }
}

/// Writes a file readable only by its owner: a temporary file in the same
/// folder (mode 0600), then a rename, so a reader never sees half a login.
pub(crate) fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or("a login path has no folder")?;
    if !dir.exists() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir).map_err(|e| format!("cannot create {}: {}", dir.display(), e.kind()))?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.abundio-{}", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {}", path.display(), e.kind()));
    }
    Ok(())
}

// ── macOS Keychain through /usr/bin/security ──

const SECURITY: &str = "/usr/bin/security";

/// `security`'s exit status for "the item could not be found".
const SECURITY_NOT_FOUND: i32 = 44;

/// The longest line `security -i` reads whole. Verified on macOS 26: a line
/// over its ~4 KiB buffer is split and the first piece *runs*, storing a
/// truncated password. Stay well under.
const SECURITY_LINE_MAX: usize = 3900;

fn keychain_read(service: &str, account: &str) -> Result<Option<LoginBlob>, String> {
    let out = std::process::Command::new(SECURITY)
        .args(["find-generic-password", "-s", service, "-a", account, "-w"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run security: {}", e.kind()))?;
    if out.status.code() == Some(SECURITY_NOT_FOUND) {
        return Ok(None);
    }
    if !out.status.success() {
        return Err(format!("the Keychain refused to read {service:?} (security exit {:?})", out.status.code()));
    }
    let mut bytes = out.stdout;
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    Ok(Some(LoginBlob { bytes, modified: keychain_modified(service, account) }))
}

/// The item's `mdat`, from its attributes (no secret is printed: no `-w`/`-g`).
fn keychain_modified(service: &str, account: &str) -> Option<SystemTime> {
    let out = std::process::Command::new(SECURITY)
        .args(["find-generic-password", "-s", service, "-a", account])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    parse_mdat(&String::from_utf8_lossy(&out.stdout))
}

/// Reads `"mdat"<timedate>=0x… "20261203103413Z\000"` from `security`'s
/// attribute listing.
fn parse_mdat(listing: &str) -> Option<SystemTime> {
    let line = listing.lines().find(|l| l.trim_start().starts_with("\"mdat\""))?;
    let start = line.rfind("  \"")? + 3;
    let stamp = line.get(start..start + 14)?;
    let t = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d%H%M%S").ok()?;
    let secs = u64::try_from(t.and_utc().timestamp()).ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(secs))
}

/// Adds or updates the item. A value short enough goes in through
/// `security -i` on stdin, hex-encoded (`-X`), so it never appears on any
/// process's argv. A longer one must go on argv (`-w <value>`), where other
/// local processes of the same user could briefly see it in `ps`: piping it
/// to `-w` as a prompt was tried and `security` cuts a prompted password at
/// 128 bytes, and `-i` cuts lines at ~4 KiB.
fn keychain_write(service: &str, account: &str, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    if service.contains(['"', '\n', ' ']) || account.contains(['"', '\n', ' ']) {
        // `-i` splits its line on spaces; quoting rules are undocumented.
        return keychain_write_argv(service, account, bytes);
    }
    let line = format!("add-generic-password -U -s {service} -a {account} -X {}\n", hex(bytes));
    if line.len() > SECURITY_LINE_MAX {
        return keychain_write_argv(service, account, bytes);
    }
    let mut child = Command::new(SECURITY)
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run security: {}", e.kind()))?;
    let wrote = child.stdin.take().map(|mut s| s.write_all(line.as_bytes()));
    let status = child.wait().map_err(|e| format!("security failed: {}", e.kind()))?;
    // `security -i` exits 0 even when its command failed, so read it back.
    if !matches!(wrote, Some(Ok(()))) || !status.success() {
        return Err(format!("the Keychain refused to write {service:?}"));
    }
    match keychain_read(service, account)? {
        Some(b) if b.bytes == bytes => Ok(()),
        _ => Err(format!("the Keychain did not keep the new value of {service:?}")),
    }
}

fn keychain_write_argv(service: &str, account: &str, bytes: &[u8]) -> Result<(), String> {
    let value = std::str::from_utf8(bytes).map_err(|_| "a Keychain login must be text".to_string())?;
    let out = std::process::Command::new(SECURITY)
        .args(["add-generic-password", "-U", "-s", service, "-a", account, "-w", value])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run security: {}", e.kind()))?;
    if !out.status.success() {
        return Err(format!("the Keychain refused to write {service:?} (security exit {:?})", out.status.code()));
    }
    Ok(())
}

// ── Newer wins ──────────────────────────────────────────────────────────────

/// Which way a login should be copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    ToContainer,
    ToHost,
    /// Both sides hold the same login.
    Same,
    /// Neither side has one.
    Nothing,
}

/// Which side holds the newer login. `host` and `container` are the logins as
/// [`Shape`] extracts them. Equal bytes → `Same`; one missing → copy the other;
/// both present → the bigger expiry read through the entry's pointer; when
/// either side's expiry is missing or unreadable, the later modification time;
/// a tie, or no way to tell, → the Host wins.
pub fn newer(host: Option<&LoginBlob>, container: Option<&LoginBlob>, entry: &LoginEntry) -> Direction {
    let (h, c) = match (host, container) {
        (None, None) => return Direction::Nothing,
        (Some(_), None) => return Direction::ToContainer,
        (None, Some(_)) => return Direction::ToHost,
        (Some(h), Some(c)) => (h, c),
    };
    if h.bytes == c.bytes {
        return Direction::Same;
    }
    let expiry = match entry.kind {
        EntryKind::Login { expiry, .. } => expiry,
        _ => None,
    };
    if let Some(ex) = expiry {
        if let (Some(he), Some(ce)) = (read_expiry(&h.bytes, ex), read_expiry(&c.bytes, ex)) {
            return if ce > he { Direction::ToHost } else { Direction::ToContainer };
        }
    }
    match (h.modified, c.modified) {
        (Some(hm), Some(cm)) if cm > hm => Direction::ToHost,
        _ => Direction::ToContainer,
    }
}

/// The expiry inside a login, in milliseconds since the epoch.
fn read_expiry(bytes: &[u8], ex: Expiry) -> Option<i128> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let at = v.pointer(ex.pointer)?;
    let number = |n: f64| match ex.unit {
        Unit::Millis => Some(n as i128),
        Unit::Seconds => Some((n * 1000.0) as i128),
        Unit::Rfc3339 => None,
    };
    match (at, ex.unit) {
        (Value::String(s), Unit::Rfc3339) => {
            chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| i128::from(t.timestamp_millis()))
        }
        (Value::Number(n), _) => n.as_f64().filter(|f| f.is_finite()).and_then(number),
        (Value::String(s), _) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).and_then(number),
        _ => None,
    }
}

// ── Shapes: the login inside a stored file ──

const BAD_JSON: &str = "is not valid JSON";

/// The login inside stored bytes, or `None` when there is none.
fn extract(shape: Shape, raw: &[u8], bare: bool) -> Result<Option<Vec<u8>>, String> {
    if bare || shape == Shape::Whole {
        let t = trim_ascii(raw);
        return Ok(if t.is_empty() { None } else { Some(if bare { t.to_vec() } else { raw.to_vec() }) });
    }
    match shape {
        Shape::Whole => unreachable!(),
        Shape::JsonKey(key) => {
            if trim_ascii(raw).is_empty() {
                return Ok(None);
            }
            let v: Value = serde_json::from_slice(raw).map_err(|_| BAD_JSON.to_string())?;
            let obj = v.as_object().ok_or_else(|| BAD_JSON.to_string())?;
            match obj.get(key) {
                Some(Value::Null) | None if obj.contains_key("keychainOverflow") => {
                    Err("the login is sealed in Claude Code's Keychain overflow, which cannot be copied".into())
                }
                Some(Value::Null) | None => Ok(None),
                Some(inner) => Ok(Some(serde_json::to_vec(inner).map_err(|_| BAD_JSON.to_string())?)),
            }
        }
        Shape::EnvKey(key) => {
            let text = std::str::from_utf8(raw).map_err(|_| "is not text".to_string())?;
            Ok(text.lines().find_map(|l| env_line_value(l, key)).filter(|v| !v.is_empty()).map(String::into_bytes))
        }
    }
}

/// Puts `login` into the stored bytes `existing`, keeping everything else.
fn embed(shape: Shape, existing: Option<&[u8]>, login: &[u8], bare: bool) -> Result<Vec<u8>, String> {
    if bare || shape == Shape::Whole {
        return Ok(login.to_vec());
    }
    match shape {
        Shape::Whole => unreachable!(),
        Shape::JsonKey(key) => {
            let mut obj = json_object(existing)?;
            let inner: Value = serde_json::from_slice(login).map_err(|_| BAD_JSON.to_string())?;
            obj.insert(key.to_string(), inner);
            serde_json::to_vec_pretty(&Value::Object(obj)).map_err(|_| BAD_JSON.to_string())
        }
        Shape::EnvKey(key) => {
            let value = std::str::from_utf8(login).map_err(|_| "is not text".to_string())?;
            let line = env_line(key, value)?;
            let text = match existing {
                Some(b) => std::str::from_utf8(b).map_err(|_| "is not text".to_string())?.to_string(),
                None => String::new(),
            };
            let mut replaced = false;
            let mut out: Vec<String> = Vec::new();
            for l in text.lines() {
                if env_line_value(l, key).is_some() {
                    if !replaced {
                        out.push(line.clone());
                        replaced = true;
                    }
                } else {
                    out.push(l.to_string());
                }
            }
            if !replaced {
                out.push(line);
            }
            Ok(format!("{}\n", out.join("\n")).into_bytes())
        }
    }
}

/// The JSON object in `existing` (an empty one for no file). A file that is
/// there but not a JSON object is an error, so it is never overwritten.
fn json_object(existing: Option<&[u8]>) -> Result<Map<String, Value>, String> {
    match existing {
        None => Ok(Map::new()),
        Some(b) if trim_ascii(b).is_empty() => Ok(Map::new()),
        Some(b) => match serde_json::from_slice::<Value>(b) {
            Ok(Value::Object(m)) => Ok(m),
            _ => Err(BAD_JSON.to_string()),
        },
    }
}

/// The value of `key` on one dotenv line (`KEY=v`, `export KEY="v"`).
fn env_line_value(line: &str, key: &str) -> Option<String> {
    let l = line.trim_start();
    let l = l.strip_prefix("export ").map(str::trim_start).unwrap_or(l);
    let rest = l.strip_prefix(key)?.trim_start().strip_prefix('=')?.trim();
    for q in ['\'', '"'] {
        if let Some(inner) = rest.strip_prefix(q).and_then(|r| r.split(q).next()) {
            return Some(inner.to_string());
        }
    }
    Some(rest.split(" #").next().unwrap_or("").trim().to_string())
}

fn env_line(key: &str, value: &str) -> Result<String, String> {
    if value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '+' | '=' | ':')) {
        Ok(format!("{key}={value}"))
    } else if !value.contains(['\'', '\n', '\r']) {
        Ok(format!("{key}='{value}'"))
    } else {
        Err("the login has characters a .env line cannot hold".into())
    }
}

fn trim_ascii(b: &[u8]) -> &[u8] {
    let start = b.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(b.len());
    let end = b.iter().rposition(|c| !c.is_ascii_whitespace()).map_or(start, |i| i + 1);
    &b[start..end]
}

// ── One round of comparisons ────────────────────────────────────────────────

/// What one row of the table did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOutcome {
    pub agent: String,
    /// The row's [`LoginEntry::item`].
    pub item: &'static str,
    pub direction: Direction,
    /// Never contains login bytes.
    pub error: Option<String>,
}

/// Compares and copies the logins of `agents` once. Agents without rows
/// (custom ones) are skipped; unsupported ones report `Nothing` with no error.
pub fn sync_once(
    agents: &[String],
    host: &dyn HostLogins,
    container: &dyn ContainerFiles,
    container_home: &str,
) -> Vec<SyncOutcome> {
    let mut out = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for agent in agents {
        if seen.contains(&agent.as_str()) {
            continue;
        }
        seen.push(agent);
        for entry in entries_for(agent) {
            let path = format!("{}/{}", container_home.trim_end_matches('/'), entry.container_path);
            let (direction, error) = match entry.kind {
                EntryKind::Unsupported { .. } => (Direction::Nothing, None),
                EntryKind::Login { shape, .. } => match sync_login(entry, shape, host, container, &path) {
                    Ok(d) => (d, None),
                    Err((d, e)) => (d, Some(e)),
                },
                EntryKind::MergedFields { fields } => match sync_fields(entry, fields, host, container, &path) {
                    Ok(d) => (d, None),
                    Err(e) => (Direction::Nothing, Some(e)),
                },
            };
            out.push(SyncOutcome { agent: agent.clone(), item: entry.item, direction, error });
        }
    }
    out
}

fn sync_login(
    entry: &LoginEntry,
    shape: Shape,
    host: &dyn HostLogins,
    container: &dyn ContainerFiles,
    path: &str,
) -> Result<Direction, (Direction, String)> {
    let fail = |e: String| (Direction::Nothing, e);
    let bare = host.holds_bare_value(entry);
    let host_raw = host.read(entry).map_err(|e| fail(format!("cannot read the Host's {}: {e}", entry.item)))?;
    let cont_raw = container.read(path).map_err(|e| fail(format!("cannot read the container's {}: {e}", entry.item)))?;
    let host_login = login_of(shape, host_raw.as_ref(), bare).map_err(|e| fail(format!("the Host's {} {e}", entry.item)))?;
    let cont_login =
        login_of(shape, cont_raw.as_ref(), false).map_err(|e| fail(format!("the container's {} {e}", entry.item)))?;
    let direction = newer(host_login.as_ref(), cont_login.as_ref(), entry);
    match direction {
        Direction::ToContainer => {
            let login = &host_login.as_ref().expect("ToContainer has a Host login").bytes;
            let bytes = embed(shape, cont_raw.as_ref().map(|b| b.bytes.as_slice()), login, false)
                .map_err(|e| (direction, format!("the container's {} {e}", entry.item)))?;
            container.write(path, &bytes).map_err(|e| (direction, format!("cannot write the container's {}: {e}", entry.item)))?;
        }
        Direction::ToHost => {
            let login = &cont_login.as_ref().expect("ToHost has a container login").bytes;
            let bytes = embed(shape, host_raw.as_ref().map(|b| b.bytes.as_slice()), login, bare)
                .map_err(|e| (direction, format!("the Host's {} {e}", entry.item)))?;
            host.write(entry, &bytes).map_err(|e| (direction, format!("cannot write the Host's {}: {e}", entry.item)))?;
        }
        Direction::Same | Direction::Nothing => {}
    }
    Ok(direction)
}

/// The login inside a stored blob, keeping its modification time.
fn login_of(shape: Shape, raw: Option<&LoginBlob>, bare: bool) -> Result<Option<LoginBlob>, String> {
    let Some(raw) = raw else { return Ok(None) };
    Ok(extract(shape, &raw.bytes, bare)?.map(|bytes| LoginBlob { bytes, modified: raw.modified }))
}

/// Copies `fields` of the Host's JSON file into the container's, Host →
/// container only, keeping the container file's other keys.
fn sync_fields(
    entry: &LoginEntry,
    fields: &[&str],
    host: &dyn HostLogins,
    container: &dyn ContainerFiles,
    path: &str,
) -> Result<Direction, String> {
    let Some(host_raw) = host.read(entry).map_err(|e| format!("cannot read the Host's {}: {e}", entry.item))? else {
        return Ok(Direction::Nothing);
    };
    let host_obj = json_object(Some(&host_raw.bytes)).map_err(|e| format!("the Host's {} {e}", entry.item))?;
    let wanted: Vec<(&str, &Value)> = fields.iter().filter_map(|f| host_obj.get(*f).map(|v| (*f, v))).collect();
    if wanted.is_empty() {
        return Ok(Direction::Nothing);
    }
    let cont_raw = container.read(path).map_err(|e| format!("cannot read the container's {}: {e}", entry.item))?;
    let mut obj =
        json_object(cont_raw.as_ref().map(|b| b.bytes.as_slice())).map_err(|e| format!("the container's {} {e}", entry.item))?;
    if wanted.iter().all(|(k, v)| obj.get(*k) == Some(*v)) {
        return Ok(Direction::Same);
    }
    for (k, v) in wanted {
        obj.insert(k.to_string(), v.clone());
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(obj)).map_err(|_| BAD_JSON.to_string())?;
    container.write(path, &bytes).map_err(|e| format!("cannot write the container's {}: {e}", entry.item))?;
    Ok(Direction::ToContainer)
}

// ── The timer ───────────────────────────────────────────────────────────────

struct Shared {
    /// (stop, poked)
    state: Mutex<(bool, bool)>,
    wake: Condvar,
}

/// Runs a tick now and then every interval on its own thread, until stopped
/// or dropped. What a tick does is the caller's.
pub struct SignInSync {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl SignInSync {
    pub fn start(interval: Duration, tick: impl Fn() + Send + 'static) -> SignInSync {
        let shared = Arc::new(Shared { state: Mutex::new((false, false)), wake: Condvar::new() });
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("shared-signin".into())
            .spawn(move || loop {
                tick();
                let mut st = s.state.lock().unwrap();
                let deadline = std::time::Instant::now() + interval;
                while !st.0 && !st.1 {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    st = s.wake.wait_timeout(st, left).unwrap().0;
                }
                if st.0 {
                    return;
                }
                st.1 = false;
            })
            .ok();
        SignInSync { shared, thread }
    }

    /// Makes the next tick run now (a container pane is starting).
    pub fn poke(&self) {
        self.shared.state.lock().unwrap().1 = true;
        self.shared.wake.notify_all();
    }

    /// Stops the thread after its current tick and waits for it.
    pub fn stop(&mut self) {
        self.shared.state.lock().unwrap().0 = true;
        self.shared.wake.notify_all();
        if let Some(t) = self.thread.take() {
            if t.thread().id() != std::thread::current().id() {
                let _ = t.join();
            }
        }
    }
}

impl Drop for SignInSync {
    fn drop(&mut self) {
        self.stop();
    }
}

// ── SHA-256 (for Claude Code's Keychain service name; the crate has no sha2) ──

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn t(secs: u64) -> Option<SystemTime> {
        Some(UNIX_EPOCH + Duration::from_secs(secs))
    }

    fn blob(s: &str, modified: Option<SystemTime>) -> LoginBlob {
        LoginBlob { bytes: s.as_bytes().to_vec(), modified }
    }

    fn entry(agent: &str, item: &str) -> &'static LoginEntry {
        LOGIN_TABLE.iter().find(|e| e.agent == agent && e.item == item).unwrap()
    }

    // ── fakes ──

    #[derive(Default)]
    struct FakeHost {
        files: RefCell<HashMap<(&'static str, &'static str), LoginBlob>>,
        bare: bool,
        fail_read: bool,
        writes: RefCell<usize>,
    }
    impl FakeHost {
        fn with(agent: &'static str, item: &'static str, b: LoginBlob) -> FakeHost {
            let h = FakeHost::default();
            h.files.borrow_mut().insert((agent, item), b);
            h
        }
        fn get(&self, agent: &'static str, item: &'static str) -> Option<String> {
            self.files.borrow().get(&(agent, item)).map(|b| String::from_utf8(b.bytes.clone()).unwrap())
        }
    }
    impl HostLogins for FakeHost {
        fn read(&self, e: &LoginEntry) -> Result<Option<LoginBlob>, String> {
            if self.fail_read {
                return Err("locked".into());
            }
            Ok(self.files.borrow().get(&(e.agent, e.item)).cloned())
        }
        fn write(&self, e: &LoginEntry, bytes: &[u8]) -> Result<(), String> {
            *self.writes.borrow_mut() += 1;
            self.files.borrow_mut().insert((e.agent, e.item), LoginBlob { bytes: bytes.to_vec(), modified: t(9_999) });
            Ok(())
        }
        fn holds_bare_value(&self, e: &LoginEntry) -> bool {
            self.bare && e.keychain.is_some()
        }
    }

    #[derive(Default)]
    struct FakeContainer {
        files: RefCell<HashMap<String, LoginBlob>>,
        fail_write: bool,
    }
    impl FakeContainer {
        fn put(&self, path: &str, s: &str, m: Option<SystemTime>) {
            self.files.borrow_mut().insert(path.to_string(), blob(s, m));
        }
        fn get(&self, path: &str) -> Option<String> {
            self.files.borrow().get(path).map(|b| String::from_utf8(b.bytes.clone()).unwrap())
        }
    }
    impl ContainerFiles for FakeContainer {
        fn read(&self, path: &str) -> Result<Option<LoginBlob>, String> {
            Ok(self.files.borrow().get(path).cloned())
        }
        fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
            if self.fail_write {
                return Err("read-only".into());
            }
            self.files.borrow_mut().insert(path.to_string(), LoginBlob { bytes: bytes.to_vec(), modified: t(9_999) });
            Ok(())
        }
    }

    fn agents(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    // ── the table ──

    #[test]
    fn table_covers_every_built_in_once_per_item() {
        for id in ["claude", "copilot", "gemini", "codex", "opencode", "qwen", "kimi", "grok", "vibe", "agy"] {
            assert!(entries_for(id).any(|e| e.item == "login"), "{id} has no login row");
        }
        let mut keys: Vec<_> = LOGIN_TABLE.iter().map(|e| (e.agent, e.item)).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), LOGIN_TABLE.len());
        for e in LOGIN_TABLE {
            if !matches!(e.kind, EntryKind::Unsupported { .. }) {
                assert!(!e.container_path.starts_with('/') && !e.container_path.is_empty());
                assert!(!e.host.default.starts_with('/'));
                if let EntryKind::Login { expiry: Some(ex), .. } = e.kind {
                    assert!(ex.pointer.starts_with('/'));
                }
            }
        }
    }

    // ── newer ──

    #[test]
    fn newer_missing_sides() {
        let e = entry("codex", "login");
        let b = blob("{}", None);
        assert_eq!(newer(None, None, e), Direction::Nothing);
        assert_eq!(newer(Some(&b), None, e), Direction::ToContainer);
        assert_eq!(newer(None, Some(&b), e), Direction::ToHost);
    }

    #[test]
    fn newer_equal_bytes_are_same_whatever_the_times() {
        let e = entry("opencode", "login");
        assert_eq!(newer(Some(&blob("x", t(1))), Some(&blob("x", t(5))), e), Direction::Same);
    }

    #[test]
    fn newer_bigger_expiry_wins_against_modification_time() {
        let e = entry("claude", "login");
        let h = blob(r#"{"accessToken":"a","expiresAt":2000}"#, t(100));
        let c = blob(r#"{"accessToken":"b","expiresAt":1000}"#, t(900));
        assert_eq!(newer(Some(&h), Some(&c), e), Direction::ToContainer);
        assert_eq!(newer(Some(&c), Some(&h), e), Direction::ToHost);
    }

    #[test]
    fn newer_expiry_tie_goes_to_the_host() {
        let e = entry("gemini", "login");
        let h = blob(r#"{"a":1,"expiry_date":5}"#, t(1));
        let c = blob(r#"{"a":2,"expiry_date":5}"#, t(9));
        assert_eq!(newer(Some(&h), Some(&c), e), Direction::ToContainer);
    }

    #[test]
    fn newer_reads_numbers_as_strings_and_rfc3339() {
        let g = entry("qwen", "login");
        assert_eq!(
            newer(Some(&blob(r#"{"expiry_date":"10"}"#, None)), Some(&blob(r#"{"expiry_date":20}"#, None)), g),
            Direction::ToHost
        );
        let c = entry("codex", "login");
        let h = blob(r#"{"last_refresh":"2026-12-03T10:00:00Z"}"#, t(50));
        let k = blob(r#"{"last_refresh":"2026-12-03T11:00:00+00:00"}"#, t(1));
        assert_eq!(newer(Some(&h), Some(&k), c), Direction::ToHost);
    }

    #[test]
    fn newer_falls_back_to_modification_time() {
        let e = entry("codex", "login");
        // One side has no expiry field.
        let h = blob(r#"{"last_refresh":"2026-12-03T10:00:00Z"}"#, t(10));
        let c = blob(r#"{"OPENAI_API_KEY":"k"}"#, t(20));
        assert_eq!(newer(Some(&h), Some(&c), e), Direction::ToHost);
        // An unparseable timestamp.
        let c2 = blob(r#"{"last_refresh":"yesterday"}"#, t(5));
        assert_eq!(newer(Some(&h), Some(&c2), e), Direction::ToContainer);
        // No expiry in the table at all.
        let o = entry("grok", "login");
        assert_eq!(newer(Some(&blob("a", t(1))), Some(&blob("b", t(2))), o), Direction::ToHost);
        assert_eq!(newer(Some(&blob("a", t(2))), Some(&blob("b", t(1))), o), Direction::ToContainer);
    }

    #[test]
    fn newer_malformed_json_uses_times_and_never_panics() {
        let e = entry("claude", "login");
        for junk in ["", "{", "null", "[]", "{\"expiresAt\":}", "\u{0}\u{1}", "{\"expiresAt\":\"soon\"}", "{\"expiresAt\":true}"] {
            let h = blob(junk, t(1));
            let c = blob(r#"{"expiresAt":1}"#, t(2));
            assert_eq!(newer(Some(&h), Some(&c), e), Direction::ToHost, "{junk:?}");
            assert_eq!(newer(Some(&c), Some(&h), e), Direction::ToContainer, "{junk:?}");
        }
    }

    #[test]
    fn newer_without_times_goes_to_the_host() {
        let e = entry("kimi", "login");
        assert_eq!(newer(Some(&blob("a", None)), Some(&blob("b", t(5))), e), Direction::ToContainer);
        assert_eq!(newer(Some(&blob("a", t(5))), Some(&blob("b", None)), e), Direction::ToContainer);
        assert_eq!(newer(Some(&blob("a", t(5))), Some(&blob("b", t(5))), e), Direction::ToContainer);
    }

    // ── shapes ──

    #[test]
    fn json_key_extracts_only_the_login_and_embeds_keeping_the_rest() {
        let s = Shape::JsonKey("claudeAiOauth");
        let raw = br#"{"claudeAiOauth":{"expiresAt":1,"accessToken":"a"},"mcpOAuth":{"x":1}}"#;
        let login = extract(s, raw, false).unwrap().unwrap();
        let v: Value = serde_json::from_slice(&login).unwrap();
        assert_eq!(v["expiresAt"], 1);
        assert!(v.get("mcpOAuth").is_none());
        let out = embed(s, Some(br#"{"mcpOAuth":{"y":2},"claudeAiOauth":{"old":true}}"#), &login, false).unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["mcpOAuth"]["y"], 2);
        assert_eq!(v["claudeAiOauth"]["accessToken"], "a");
        assert!(v["claudeAiOauth"].get("old").is_none());
        assert_eq!(extract(s, br#"{"mcpOAuth":{}}"#, false).unwrap(), None);
        assert_eq!(extract(s, b"", false).unwrap(), None);
        assert!(extract(s, b"{oops", false).is_err());
        assert!(embed(s, Some(b"{oops"), b"{}", false).is_err(), "a broken file is never overwritten");
    }

    #[test]
    fn json_key_is_canonical_so_key_order_does_not_count_as_a_change() {
        let s = Shape::JsonKey("claudeAiOauth");
        let a = extract(s, br#"{"claudeAiOauth":{"a":1,"b":2}}"#, false).unwrap();
        let b = extract(s, br#"{ "claudeAiOauth" : { "b":2, "a":1 } }"#, false).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn sealed_claude_keychain_item_is_an_error_not_a_missing_login() {
        let s = Shape::JsonKey("claudeAiOauth");
        let e = extract(s, br#"{"keychainOverflow":{"slot":"a","key":"k"}}"#, false).unwrap_err();
        assert!(e.contains("overflow"));
    }

    #[test]
    fn env_key_reads_and_replaces_one_line() {
        let s = Shape::EnvKey("MISTRAL_API_KEY");
        let raw = b"# c\nHTTP_PROXY=http://p\nexport MISTRAL_API_KEY=\"abc\"\n";
        assert_eq!(extract(s, raw, false).unwrap().unwrap(), b"abc");
        assert_eq!(extract(s, b"MISTRAL_API_KEY='q r'\n", false).unwrap().unwrap(), b"q r");
        assert_eq!(extract(s, b"MISTRAL_API_KEY=\n", false).unwrap(), None);
        assert_eq!(extract(s, b"OTHER=1\n", false).unwrap(), None);
        let out = String::from_utf8(embed(s, Some(raw), b"xyz", false).unwrap()).unwrap();
        assert_eq!(out, "# c\nHTTP_PROXY=http://p\nMISTRAL_API_KEY=xyz\n");
        assert_eq!(String::from_utf8(embed(s, None, b"xyz", false).unwrap()).unwrap(), "MISTRAL_API_KEY=xyz\n");
        assert_eq!(String::from_utf8(embed(s, None, b"a b", false).unwrap()).unwrap(), "MISTRAL_API_KEY='a b'\n");
        assert!(embed(s, None, b"a'b", false).is_err());
    }

    #[test]
    fn bare_keychain_value_is_taken_whole() {
        let s = Shape::EnvKey("MISTRAL_API_KEY");
        assert_eq!(extract(s, b"key123\n", true).unwrap().unwrap(), b"key123");
        assert_eq!(embed(s, Some(b"old"), b"new", true).unwrap(), b"new");
    }

    // ── sync_once ──

    const HOME: &str = "/home/abundio";

    #[test]
    fn host_login_goes_into_an_empty_container() {
        let host = FakeHost::with("codex", "login", blob(r#"{"tokens":{}}"#, t(1)));
        let cont = FakeContainer::default();
        let out = sync_once(&agents(&["codex"]), &host, &cont, "/home/abundio/");
        assert_eq!(out, vec![SyncOutcome { agent: "codex".into(), item: "login", direction: Direction::ToContainer, error: None }]);
        assert_eq!(cont.get("/home/abundio/.codex/auth.json").unwrap(), r#"{"tokens":{}}"#);
    }

    #[test]
    fn newer_container_login_comes_back_to_the_host() {
        let host = FakeHost::with("gemini", "login", blob(r#"{"expiry_date":1}"#, t(5)));
        let cont = FakeContainer::default();
        cont.put("/home/abundio/.gemini/oauth_creds.json", r#"{"expiry_date":2}"#, t(1));
        let out = sync_once(&agents(&["gemini"]), &host, &cont, HOME);
        assert_eq!(out[0].direction, Direction::ToHost);
        assert_eq!(host.get("gemini", "login").unwrap(), r#"{"expiry_date":2}"#);
    }

    #[test]
    fn claude_syncs_the_oauth_key_and_merges_account_fields() {
        let host = FakeHost::with(
            "claude",
            "login",
            blob(r#"{"claudeAiOauth":{"accessToken":"new","expiresAt":20},"mcpOAuth":{"host":1}}"#, t(1)),
        );
        host.files.borrow_mut().insert(
            ("claude", "account"),
            blob(r#"{"oauthAccount":{"emailAddress":"e"},"hasCompletedOnboarding":true,"projects":{"/x":{}},"numStartups":9}"#, t(1)),
        );
        let cont = FakeContainer::default();
        cont.put(
            "/home/abundio/.claude/.credentials.json",
            r#"{"claudeAiOauth":{"accessToken":"old","expiresAt":10},"mcpOAuth":{"container":1}}"#,
            t(50),
        );
        cont.put("/home/abundio/.claude.json", r#"{"numStartups":1,"theme":"dark"}"#, t(1));
        let out = sync_once(&agents(&["claude"]), &host, &cont, HOME);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|o| o.direction == Direction::ToContainer && o.error.is_none()), "{out:?}");
        let creds: Value = serde_json::from_str(&cont.get("/home/abundio/.claude/.credentials.json").unwrap()).unwrap();
        assert_eq!(creds["claudeAiOauth"]["accessToken"], "new");
        assert_eq!(creds["mcpOAuth"]["container"], 1);
        assert!(creds["mcpOAuth"].get("host").is_none(), "the Host's other sections stay on the Host");
        let account: Value = serde_json::from_str(&cont.get("/home/abundio/.claude.json").unwrap()).unwrap();
        assert_eq!(account["oauthAccount"]["emailAddress"], "e");
        assert_eq!(account["hasCompletedOnboarding"], true);
        assert_eq!(account["theme"], "dark");
        assert_eq!(account["numStartups"], 1, "only the listed fields are copied");
        assert!(account.get("projects").is_none());

        // A second round finds both the same and writes nothing.
        let out = sync_once(&agents(&["claude"]), &host, &cont, HOME);
        assert!(out.iter().all(|o| o.direction == Direction::Same), "{out:?}");
    }

    #[test]
    fn claude_account_fields_never_go_back_to_the_host() {
        let host = FakeHost::default();
        let cont = FakeContainer::default();
        cont.put("/home/abundio/.claude.json", r#"{"oauthAccount":{"x":1}}"#, t(1));
        let out = sync_once(&agents(&["claude"]), &host, &cont, HOME);
        assert!(out.iter().all(|o| o.direction == Direction::Nothing && o.error.is_none()), "{out:?}");
        assert_eq!(*host.writes.borrow(), 0);
    }

    #[test]
    fn container_login_back_to_a_claude_keychain_item_keeps_its_other_sections() {
        let host = FakeHost::with("claude", "login", blob(r#"{"claudeAiOauth":{"expiresAt":1},"mcpOAuth":{"m":1}}"#, t(1)));
        let cont = FakeContainer::default();
        cont.put("/home/abundio/.claude/.credentials.json", r#"{"claudeAiOauth":{"expiresAt":2}}"#, t(1));
        sync_once(&agents(&["claude"]), &host, &cont, HOME);
        let v: Value = serde_json::from_str(&host.get("claude", "login").unwrap()).unwrap();
        assert_eq!(v["claudeAiOauth"]["expiresAt"], 2);
        assert_eq!(v["mcpOAuth"]["m"], 1);
    }

    #[test]
    fn vibe_bare_keychain_value_becomes_an_env_line_and_back() {
        let host = FakeHost { bare: true, ..FakeHost::with("vibe", "login", blob("k1\n", t(1))) };
        let cont = FakeContainer::default();
        cont.put("/home/abundio/.vibe/.env", "HTTP_PROXY=x\n", t(1));
        sync_once(&agents(&["vibe"]), &host, &cont, HOME);
        assert_eq!(cont.get("/home/abundio/.vibe/.env").unwrap(), "HTTP_PROXY=x\nMISTRAL_API_KEY=k1\n");
        assert_eq!(sync_once(&agents(&["vibe"]), &host, &cont, HOME)[0].direction, Direction::Same);
        cont.put("/home/abundio/.vibe/.env", "MISTRAL_API_KEY=k2\n", t(100));
        assert_eq!(sync_once(&agents(&["vibe"]), &host, &cont, HOME)[0].direction, Direction::ToHost);
        assert_eq!(host.get("vibe", "login").unwrap(), "k2");
    }

    #[test]
    fn unsupported_and_custom_agents_report_nothing_and_no_error() {
        let host = FakeHost { fail_read: true, ..FakeHost::default() };
        let cont = FakeContainer::default();
        let out = sync_once(&agents(&["copilot", "agy", "my-custom-agent"]), &host, &cont, HOME);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|o| o.direction == Direction::Nothing && o.error.is_none()));
    }

    #[test]
    fn repeated_agents_sync_once() {
        let host = FakeHost::with("grok", "login", blob("g", t(1)));
        let cont = FakeContainer::default();
        assert_eq!(sync_once(&agents(&["grok", "grok"]), &host, &cont, HOME).len(), 1);
    }

    #[test]
    fn errors_never_carry_login_bytes() {
        const SECRET: &str = "sk-very-secret-token";
        // Host read fails.
        let host = FakeHost { fail_read: true, ..FakeHost::default() };
        let out = sync_once(&agents(&["codex"]), &host, &FakeContainer::default(), HOME);
        assert!(out[0].error.as_deref().unwrap().contains("Host"));
        // Malformed container JSON holding a secret.
        let host = FakeHost::with("claude", "login", blob(&format!(r#"{{"claudeAiOauth":{{"accessToken":"{SECRET}"}}}}"#), t(1)));
        let cont = FakeContainer::default();
        cont.put("/home/abundio/.claude/.credentials.json", &format!(r#"{{"claudeAiOauth": "{SECRET}"#), t(1));
        let out = sync_once(&agents(&["claude"]), &host, &cont, HOME);
        let e = out[0].error.clone().unwrap();
        assert!(!e.contains(SECRET), "{e}");
        assert!(cont.get("/home/abundio/.claude/.credentials.json").unwrap().ends_with(SECRET), "a broken file is left alone");
        // A write that fails.
        let host = FakeHost::with("codex", "login", blob(SECRET, t(1)));
        let cont = FakeContainer { fail_write: true, ..FakeContainer::default() };
        let out = sync_once(&agents(&["codex"]), &host, &cont, HOME);
        assert_eq!(out[0].direction, Direction::ToContainer);
        let e = out[0].error.clone().unwrap();
        assert!(!e.contains(SECRET) && e.contains("read-only"), "{e}");
    }

    // ── SystemLogins paths ──

    #[test]
    fn host_paths_honour_overrides() {
        let home = PathBuf::from("/Users/u");
        let plain = SystemLogins::with_vars(home.clone(), &[]);
        assert_eq!(plain.host_file(entry("claude", "login")), home.join(".claude/.credentials.json"));
        assert_eq!(plain.host_file(entry("claude", "account")), home.join(".claude.json"));
        assert_eq!(plain.host_file(entry("opencode", "login")), home.join(".local/share/opencode/auth.json"));
        let o = SystemLogins::with_vars(
            home.clone(),
            &[("CLAUDE_CONFIG_DIR", "/c"), ("CODEX_HOME", "~/cx"), ("XDG_DATA_HOME", "/xdg"), ("VIBE_HOME", "")],
        );
        assert_eq!(o.host_file(entry("claude", "login")), PathBuf::from("/c/.credentials.json"));
        assert_eq!(o.host_file(entry("claude", "account")), PathBuf::from("/c/.claude.json"));
        assert_eq!(o.host_file(entry("codex", "login")), home.join("cx/auth.json"));
        assert_eq!(o.host_file(entry("opencode", "login")), PathBuf::from("/xdg/opencode/auth.json"));
        assert_eq!(o.host_file(entry("vibe", "login")), home.join(".vibe/.env"), "an empty variable is unset");
    }

    #[test]
    fn claude_keychain_service_and_account() {
        let s = SystemLogins::with_vars(PathBuf::from("/h"), &[("USER", "emil")]);
        assert_eq!(
            s.keychain_item_any_os(entry("claude", "login")),
            Some(("Claude Code-credentials".into(), "emil".into()))
        );
        assert_eq!(s.keychain_item_any_os(entry("claude", "account")), None);
        assert_eq!(
            s.keychain_item_any_os(entry("vibe", "login")),
            Some(("ai.mistral.vibe".into(), "MISTRAL_API_KEY".into()))
        );
        let d = SystemLogins::with_vars(PathBuf::from("/h"), &[("USER", "a b"), ("CLAUDE_CONFIG_DIR", "/tmp/x")]);
        let expect = format!("Claude Code-credentials-{}", &hex(&sha256(b"/tmp/x"))[..8]);
        assert_eq!(d.keychain_item_any_os(entry("claude", "login")), Some((expect, "claude-code-user".into())));
    }

    #[test]
    fn sha256_matches_the_reference() {
        use sha2::Digest;
        for input in [&b""[..], b"abc", b"/Users/someone/.claude-work", &[7u8; 200]] {
            assert_eq!(hex(&sha256(input)), hex(&sha2::Sha256::digest(input)));
        }
    }

    #[test]
    fn parses_keychain_mdat() {
        let listing = "keychain: \"x\"\nattributes:\n    \"mdat\"<timedate>=0x32303236313230333130333431335A00  \"20261203103413Z\\000\"\n";
        let got = parse_mdat(listing).unwrap();
        assert_eq!(got.duration_since(UNIX_EPOCH).unwrap().as_secs(), 1_796_294_053);
        assert_eq!(parse_mdat("nothing"), None);
    }

    #[test]
    fn system_logins_files_round_trip_with_private_mode() {
        let dir = tempfile::tempdir().unwrap();
        let s = SystemLogins::with_vars(dir.path().to_path_buf(), &[]);
        let e = entry("grok", "login");
        assert_eq!(s.read(e).unwrap(), None);
        s.write(e, b"one").unwrap();
        s.write(e, b"two").unwrap();
        let got = s.read(e).unwrap().unwrap();
        assert_eq!(got.bytes, b"two");
        assert!(got.modified.is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(s.host_file(e)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let leftovers: Vec<_> = std::fs::read_dir(dir.path().join(".grok")).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "no temporary file left behind");
    }

    /// Real Keychain, a throwaway item. Run by hand:
    /// `ABUNDIO_KEYCHAIN_TEST=1 cargo test -p abundio-core shared_signin::tests::keychain -- --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_round_trip_on_a_throwaway_item() {
        if std::env::var("ABUNDIO_KEYCHAIN_TEST").ok().as_deref() != Some("1") {
            return;
        }
        let service = format!("abundio-test-{}", uuid::Uuid::new_v4().simple());
        let cleanup = || {
            let _ = std::process::Command::new(SECURITY).args(["delete-generic-password", "-s", &service, "-a", "t"]).output();
        };
        assert_eq!(keychain_read(&service, "t").unwrap(), None);
        let short = br#"{"claudeAiOauth":{"accessToken":"a b \"q\"","expiresAt":1}}"#;
        keychain_write(&service, "t", short).unwrap();
        let got = keychain_read(&service, "t").unwrap().unwrap();
        assert_eq!(got.bytes, short);
        assert!(got.modified.is_some());
        let long = format!("{{\"k\":\"{}\"}}", "x".repeat(6000));
        keychain_write(&service, "t", long.as_bytes()).unwrap();
        assert_eq!(keychain_read(&service, "t").unwrap().unwrap().bytes, long.as_bytes());
        cleanup();
    }

    // ── the timer ──

    #[test]
    fn sign_in_sync_ticks_at_once_on_poke_and_stops_on_drop() {
        let n = Arc::new(AtomicUsize::new(0));
        let m = n.clone();
        let sync = SignInSync::start(Duration::from_secs(3600), move || {
            m.fetch_add(1, Ordering::SeqCst);
        });
        let wait_for = |want: usize| {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while n.load(Ordering::SeqCst) < want && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            n.load(Ordering::SeqCst)
        };
        assert_eq!(wait_for(1), 1, "ticks immediately");
        sync.poke();
        assert_eq!(wait_for(2), 2, "a poke runs the next tick now");
        drop(sync);
        let after = n.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(n.load(Ordering::SeqCst), after);
    }

    #[test]
    fn sign_in_sync_repeats_on_its_interval() {
        let n = Arc::new(AtomicUsize::new(0));
        let m = n.clone();
        let _sync = SignInSync::start(Duration::from_millis(10), move || {
            m.fetch_add(1, Ordering::SeqCst);
        });
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while n.load(Ordering::SeqCst) < 3 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(n.load(Ordering::SeqCst) >= 3);
    }
}
