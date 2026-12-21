//! The images a **Container workspace** is built from (ADR-0071):
//!
//! - the **Default image** (`DEFAULT_DOCKERFILE`): tools only, used when a
//!   project has no dev container of its own;
//! - the **Agent layer** (`agent_layer_dockerfile`): on top of the Default
//!   image or the project's own image, the container's user (the Host
//!   user's UID and GID, passwordless sudo) and the built-in Agents turned
//!   on in Settings;
//! - the helper image (`HELPER_DOCKERFILE`) that sets the **Network fence**
//!   (ADR-0074, `container_fence`).
//!
//! Pure: this writes Dockerfiles, it never runs Docker.
//!
//! # Agent installs
//!
//! Each built-in Agent is installed with its official Linux install. Those
//! that are npm packages are installed globally as root; those with an
//! install script are installed per user, as the container's user, and
//! linked into `/usr/local/bin` (a login shell's `PATH` is reset by
//! `/etc/profile` and `/etc/zsh/zshenv`, so a `PATH` set in the image would
//! not reach the panes). A missing tool (npm, curl, bash) or a failing
//! install prints an `abundio:` line and the build goes on: one Agent never
//! fails the whole layer.
//!
//! | Agent | Install | Where | Confidence |
//! | --- | --- | --- | --- |
//! | claude | `curl -fsSL https://claude.ai/install.sh \| bash` | `~/.local/bin/claude` | high |
//! | copilot | `npm install -g @github/copilot` (Node 22+) | npm prefix | high |
//! | gemini | `npm install -g @google/gemini-cli` (Node 20+) | npm prefix | high |
//! | codex | `npm install -g @openai/codex` | npm prefix | high |
//! | opencode | `curl -fsSL https://opencode.ai/v2/install \| bash` (OpenCode 2; `/install` is 1.x) | `~/.opencode/bin/opencode` | high |
//! | qwen | `npm install -g @qwen-code/qwen-code` (Node 22+) | npm prefix | high |
//! | kimi | `curl -fsSL https://code.kimi.com/kimi-code/install.sh \| bash` (glibc only; npm needs Node 24) | `~/.kimi-code/bin/kimi` | medium |
//! | grok | `curl -fsSL https://x.ai/cli/install.sh \| bash` | `~/.grok/bin/grok` | medium |
//! | vibe | `curl -LsSf https://mistral.ai/vibe/install.sh \| bash` (installs uv, then `uv tool install mistral-vibe`) | `~/.local/bin/vibe` | medium |
//! | agy | `curl -fsSL https://antigravity.google/cli/install.sh \| bash` | `~/.local/bin/agy` | medium |
//! | lumo | `curl -fsSL https://lumo.protondownload.com/code/latest/install.sh \| bash` | `~/.local/bin/lumo` | medium |
//!
//! Every one of them ships for both amd64 and arm64 Linux today, so
//! `install_line` answers for both; the `Arch` parameter is where an Agent
//! without a build for a CPU would answer `None`.
//!
//! The home folder is a named volume in the container; Docker fills a new
//! volume from the image, so per-user installs are there on first start.
//!
//! See docs/plans/container-workspaces.md.

/// The **Default image**: Debian stable (13, trixie) with common development tools, Node.js 22,
/// Python 3 and the GitHub CLI. No Agents and no user: the Agent layer
/// adds both. Node comes from nodejs.org's tarball for the CPU, checked
/// against its `SHASUMS256.txt`.
pub const DEFAULT_DOCKERFILE: &str = r#"FROM debian:trixie-slim
ENV DEBIAN_FRONTEND=noninteractive \
    LANG=en_US.UTF-8 \
    LC_ALL=en_US.UTF-8
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl wget gnupg git zsh bash ripgrep fd-find jq less procps iproute2 sudo \
      unzip xz-utils openssh-client build-essential python3 python3-pip python3-venv locales \
 && sed -i 's/^# *en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/' /etc/locale.gen \
 && locale-gen \
 && ln -s /usr/bin/fdfind /usr/local/bin/fd \
 && install -d -m 0755 /etc/apt/keyrings \
 && curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg -o /etc/apt/keyrings/githubcli-archive-keyring.gpg \
 && chmod go+r /etc/apt/keyrings/githubcli-archive-keyring.gpg \
 && echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" > /etc/apt/sources.list.d/github-cli.list \
 && apt-get update \
 && apt-get install -y --no-install-recommends gh \
 && rm -rf /var/lib/apt/lists/*
RUN case "$(dpkg --print-architecture)" in \
      amd64) NODE_ARCH=x64 ;; \
      arm64) NODE_ARCH=arm64 ;; \
      *) echo "abundio: no Node.js build for $(dpkg --print-architecture)" >&2; exit 1 ;; \
    esac \
 && cd /tmp \
 && curl -fsSLO https://nodejs.org/dist/latest-v22.x/SHASUMS256.txt \
 && NODE_FILE="$(grep -o "node-v22\.[0-9.]*-linux-$NODE_ARCH\.tar\.xz" SHASUMS256.txt | head -n 1)" \
 && curl -fsSLO "https://nodejs.org/dist/latest-v22.x/$NODE_FILE" \
 && grep " $NODE_FILE\$" SHASUMS256.txt | sha256sum -c - \
 && tar -xJf "$NODE_FILE" -C /usr/local --strip-components=1 --no-same-owner \
 && rm -f "$NODE_FILE" SHASUMS256.txt /usr/local/CHANGELOG.md /usr/local/LICENSE /usr/local/README.md \
 && node --version && npm --version
"#;

/// The helper image that sets the Network fence: Alpine with both iptables
/// backends (nf_tables and legacy).
pub const HELPER_DOCKERFILE: &str = "FROM alpine:3.20\nRUN apk add --no-cache iptables iptables-legacy ip6tables\n";

/// The Default image's tag: this version of Abundio and its Dockerfile, so
/// a changed Dockerfile builds a new image (and existing containers are
/// told a newer one is available) even within one version.
pub fn default_image_tag(app_version: &str) -> String {
    format!("abundio-default:{app_version}-{}", short_hash(DEFAULT_DOCKERFILE))
}

/// The first 12 hex digits of `text`'s SHA-256.
fn short_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// The helper image's tag for this version of Abundio.
pub fn helper_image_tag(app_version: &str) -> String {
    format!("abundio-helper:{app_version}")
}

/// The Agent layer's tag on the Default image: `abundio-agents:<first 12 hex
/// of its Dockerfile's SHA-256>`. Every Workspace on the Default image with
/// the same Agents shares it, so `docker image ls` lists it once.
pub fn shared_layer_tag(dockerfile: &str) -> String {
    format!("abundio-agents:{}", short_hash(dockerfile))
}

/// The Agent layer's tag on a project's own dev container:
/// `abundio-workspace-<Workspace name, as a hostname>:<first 12 hex of its
/// Dockerfile's SHA-256>`, so `docker image ls` shows whose it is.
pub fn layer_tag(workspace_slug: &str, dockerfile: &str) -> String {
    format!("abundio-workspace-{workspace_slug}:{}", short_hash(dockerfile))
}

/// The tag Agent layers had before they were named after their Dockerfile:
/// one per Workspace (its short id). Only removed now.
pub fn legacy_layer_tag(workspace_short: &str) -> String {
    format!("abundio-ws-{workspace_short}:latest")
}

/// A CPU the Docker engine runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    Amd64,
    Arm64,
}

impl Arch {
    /// Reads Docker's (or `uname -m`'s) name for a CPU: `aarch64` and
    /// `arm64` are Arm64; `x86_64`, `amd64` and anything else are Amd64.
    pub fn from_docker(name: &str) -> Arch {
        match name.trim().to_ascii_lowercase().as_str() {
            "aarch64" | "arm64" | "arm64/v8" => Arch::Arm64,
            _ => Arch::Amd64,
        }
    }
}

/// What goes into a Workspace's Agent layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerSpec {
    /// The image it is built on: the Default image's tag, or the project's.
    pub base_image: String,
    /// The Host user's UID and GID.
    pub uid: u32,
    pub gid: u32,
    /// A dev container's `remoteUser`: used instead of `abundio`.
    pub user: Option<String>,
    /// Built-in Agent ids to install.
    pub agents: Vec<String>,
    pub arch: Arch,
    /// When the Agents were last asked for afresh (`agents_stamp`): a new
    /// value misses Docker's build cache, so each Agent's newest release is
    /// installed again.
    pub agents_stamp: String,
}

/// How a set of Agents is installed: npm lines (as root), install script
/// lines (as the user, in its home), and the root lines that link a script
/// Agent's command into `/usr/local/bin`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentInstall {
    pub npm: Vec<String>,
    pub scripts: Vec<String>,
    pub links: Vec<String>,
    /// Agents left out, and why.
    pub skipped: Vec<(String, String)>,
}

/// The install lines for `agents`, each Agent once.
pub fn agent_install(agents: &[String], arch: Arch, home: &str) -> AgentInstall {
    let mut out = AgentInstall::default();
    let mut seen: Vec<&str> = Vec::new();
    for agent in agents {
        if seen.contains(&agent.as_str()) {
            continue;
        }
        seen.push(agent);
        match (how(agent), install_line(agent, arch)) {
            (None, _) => out.skipped.push((agent.clone(), "not a built-in Agent".to_string())),
            (Some(_), None) => out.skipped.push((agent.clone(), format!("no Linux build for {arch:?}").to_lowercase())),
            (Some(How::Npm(_)), Some(line)) => out.npm.push(line),
            (Some(How::Script { .. }), Some(line)) => {
                if let Some(link) = link_line(agent, home) {
                    out.links.push(link);
                }
                out.scripts.push(line);
            }
        }
    }
    out
}

impl AgentInstall {
    pub fn is_empty(&self) -> bool {
        self.npm.is_empty() && self.scripts.is_empty()
    }

    /// The npm installs, run as root; `None` with none.
    pub fn npm_script(&self) -> Option<String> {
        (!self.npm.is_empty()).then(|| join_lines(&self.npm))
    }

    /// The install scripts, run as the user in `home`; `None` with none.
    pub fn user_script(&self, home: &str) -> Option<String> {
        (!self.scripts.is_empty()).then(|| {
            let mut lines = vec![format!("export HOME={home}"), format!("cd {home}")];
            lines.extend(self.scripts.iter().cloned());
            join_lines(&lines)
        })
    }

    /// The links, run as root; `None` with none.
    pub fn link_script(&self) -> Option<String> {
        (!self.links.is_empty()).then(|| join_lines(&self.links))
    }
}

/// Shell lines, each ended with `;`, one per line.
fn join_lines(lines: &[String]) -> String {
    lines.iter().map(|l| format!("{l};")).collect::<Vec<_>>().join("\n")
}

/// `stamp` with only the characters a stamp has (digits, letters, `-`, `:`).
fn clean_stamp(stamp: &str) -> String {
    stamp.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':')).take(40).collect()
}

/// The Agent layer's Dockerfile, and which Agents were left out and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerPlan {
    pub dockerfile: String,
    pub skipped: Vec<(String, String)>,
    /// The user panes run as.
    pub user: String,
    /// That user's home folder (where the home volume is mounted).
    pub home: String,
}

/// The user made when the project names none.
pub const DEFAULT_USER: &str = "abundio";

/// How one Agent is installed.
enum How {
    /// A global npm package, installed as root.
    Npm(&'static str),
    /// An install script piped to bash as the container's user. `bin` is
    /// where it leaves the command, relative to the home folder; `env` is
    /// put before `bash` (`NAME=value`, may be empty); `args` is given to
    /// the script (may be empty).
    Script { url: &'static str, curl_flags: &'static str, env: &'static str, args: &'static str, bin: &'static str },
}

/// The install table: one row per built-in Agent (`BUILTIN_AGENT_IDS`).
fn how(agent: &str) -> Option<How> {
    Some(match agent {
        "claude" => How::Script { url: "https://claude.ai/install.sh", curl_flags: "-fsSL", env: "", args: "", bin: ".local/bin/claude" },
        "copilot" => How::Npm("@github/copilot"),
        "gemini" => How::Npm("@google/gemini-cli"),
        "codex" => How::Npm("@openai/codex"),
        "opencode" => How::Script {
            url: "https://opencode.ai/v2/install",
            curl_flags: "-fsSL",
            env: "",
            args: "--no-modify-path",
            bin: ".opencode/bin/opencode",
        },
        "qwen" => How::Npm("@qwen-code/qwen-code"),
        "kimi" => How::Script {
            url: "https://code.kimi.com/kimi-code/install.sh",
            curl_flags: "-fsSL",
            env: "KIMI_NO_MODIFY_PATH=1",
            args: "",
            bin: ".kimi-code/bin/kimi",
        },
        "grok" => How::Script { url: "https://x.ai/cli/install.sh", curl_flags: "-fsSL", env: "", args: "", bin: ".grok/bin/grok" },
        "vibe" => How::Script { url: "https://mistral.ai/vibe/install.sh", curl_flags: "-LsSf", env: "", args: "", bin: ".local/bin/vibe" },
        "agy" => How::Script { url: "https://antigravity.google/cli/install.sh", curl_flags: "-fsSL", env: "", args: "", bin: ".local/bin/agy" },
        "lumo" => How::Script {
            url: "https://lumo.protondownload.com/code/latest/install.sh",
            curl_flags: "-fsSL",
            env: "",
            args: "",
            bin: ".local/bin/lumo",
        },
        _ => return None,
    })
}

/// Whether an Agent has a Linux build for `arch`. Every built-in does
/// today (see the table at the top).
fn builds_for(_agent: &str, _arch: Arch) -> bool {
    true
}

/// The shell line that installs one Agent, or `None` for an unknown Agent
/// or one with no build for `arch`. An npm line runs as root; a script line
/// runs as the container's user. Neither ever fails: a missing tool or a
/// failed install prints an `abundio:` line instead.
pub fn install_line(agent: &str, arch: Arch) -> Option<String> {
    if !builds_for(agent, arch) {
        return None;
    }
    Some(match how(agent)? {
        How::Npm(package) => format!(
            "if command -v npm >/dev/null 2>&1; then npm install -g --no-fund --no-audit {package} || echo \"abundio: {agent} install failed\"; else echo \"abundio: {agent} skipped: npm is not installed\"; fi"
        ),
        How::Script { url, curl_flags, env, args, .. } => {
            let env = if env.is_empty() { String::new() } else { format!("{env} ") };
            let args = if args.is_empty() { String::new() } else { format!(" -s -- {args}") };
            format!(
                "if command -v curl >/dev/null 2>&1 && command -v bash >/dev/null 2>&1; then curl {curl_flags} {url} | {env}bash{args} || echo \"abundio: {agent} install failed\"; else echo \"abundio: {agent} skipped: curl or bash is not installed\"; fi"
            )
        }
    })
}

/// For a per-user Agent, the root line that links its command into
/// `/usr/local/bin`; `None` for an npm Agent.
fn link_line(agent: &str, home: &str) -> Option<String> {
    match how(agent)? {
        How::Npm(_) => None,
        How::Script { bin, .. } => {
            let command = bin.rsplit('/').next().unwrap_or(agent);
            Some(format!(
                "if [ -x {home}/{bin} ]; then ln -sf {home}/{bin} /usr/local/bin/{command}; else echo \"abundio: {agent} was not installed\"; fi"
            ))
        }
    }
}

/// Whether `name` is safe as a Linux user name (and so in a Dockerfile and
/// a shell line): `[a-z_][a-z0-9_-]*`, at most 32 characters.
fn valid_user(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && name.len() <= 32
}

/// Whether `image` is safe on a `FROM` line: an image reference's
/// characters only, no spaces, no leading `-`.
fn valid_image(image: &str) -> bool {
    !image.is_empty()
        && image.len() <= 512
        && !image.starts_with('-')
        && image.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '@'))
}

/// One `RUN` instruction from a shell script written one statement per
/// line: the lines are joined with Dockerfile line continuations, so each
/// line must end where a space may follow (`;`, `then`, `do`, `else`, `||`, `&&`).
fn run(script: &str) -> String {
    let lines: Vec<&str> = script.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    format!("RUN {}\n", lines.join(" \\\n    "))
}

/// The root script that makes (or adopts) the container's user. `create`
/// is true for `abundio`, which takes over a user that already has the UID
/// (such as Ubuntu's `ubuntu`); a project's user is kept and only gets the
/// UID and GID when they are free.
fn user_script(user: &str, home: &str, uid: u32, gid: u32, create: bool) -> String {
    let adopt = if create { "1" } else { "0" };
    format!(
        r#"set -e;
N={user}; H={home}; U={uid}; G={gid}; ADOPT={adopt};
SH=$(command -v zsh || command -v bash || echo /bin/sh);
uid_of() {{ awk -F: -v n="$1" '$1==n {{ print $3; exit }}' /etc/passwd; }};
gid_of() {{ awk -F: -v n="$1" '$1==n {{ print $4; exit }}' /etc/passwd; }};
user_with_uid() {{ awk -F: -v id="$1" '$3==id {{ print $1; exit }}' /etc/passwd; }};
group_with_gid() {{ awk -F: -v id="$1" '$3==id {{ print $1; exit }}' /etc/group; }};
GRP=$(group_with_gid "$G");
if [ -z "$GRP" ]; then
  if command -v groupadd >/dev/null 2>&1; then groupadd -g "$G" "$N" 2>/dev/null || groupadd -g "$G" "abundio-$G"; else addgroup -g "$G" "$N" 2>/dev/null || addgroup -g "$G" "abundio-$G"; fi;
  GRP=$(group_with_gid "$G");
fi;
OLD=$(user_with_uid "$U");
if [ -n "$(uid_of "$N")" ]; then
  if [ "$(uid_of "$N")" != "$U" ] && [ -z "$OLD" ] && command -v usermod >/dev/null 2>&1; then usermod -u "$U" "$N"; fi;
  if command -v usermod >/dev/null 2>&1; then usermod -d "$H" "$N"; if [ "$ADOPT" = 1 ]; then usermod -g "$GRP" "$N"; fi; fi;
elif [ -n "$OLD" ] && [ "$ADOPT" = 1 ] && command -v usermod >/dev/null 2>&1; then
  echo "abundio: renaming user $OLD (UID $U) to $N";
  usermod -l "$N" -d "$H" -g "$GRP" -s "$SH" "$OLD";
else
  if [ -n "$OLD" ] && [ "$ADOPT" = 1 ]; then deluser "$OLD" >/dev/null 2>&1 || true; fi;
  if command -v useradd >/dev/null 2>&1; then useradd -o -u "$U" -g "$GRP" -d "$H" -M -s "$SH" "$N"; else adduser -D -u "$U" -G "$GRP" -h "$H" -s "$SH" "$N"; fi;
fi;
mkdir -p "$H";
[ -e "$H/.zshrc" ] || touch "$H/.zshrc";
chown -R "$(uid_of "$N"):$(gid_of "$N")" "$H";
if ! command -v sudo >/dev/null 2>&1; then
  if command -v apt-get >/dev/null 2>&1; then (apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends sudo && rm -rf /var/lib/apt/lists/*) >/dev/null 2>&1 || true;
  elif command -v apk >/dev/null 2>&1; then apk add --no-cache sudo >/dev/null 2>&1 || true;
  elif command -v dnf >/dev/null 2>&1; then dnf install -y sudo >/dev/null 2>&1 || true;
  elif command -v microdnf >/dev/null 2>&1; then microdnf install -y sudo >/dev/null 2>&1 || true;
  fi;
fi;
if command -v sudo >/dev/null 2>&1; then
  mkdir -p /etc/sudoers.d;
  printf '%s ALL=(ALL) NOPASSWD:ALL\n' "$N" > /etc/sudoers.d/abundio;
  chmod 0440 /etc/sudoers.d/abundio;
else
  echo "abundio: sudo is not installed in this image";
fi
"#
    )
}

/// Where the Agent layer leaves Starship's shell init scripts, generated
/// at build time so the wrapper rc files only `source` a file (no `eval`).
pub const PROMPT_DIR: &str = "/usr/local/share/abundio";

/// The prompt in a container: Starship, in Omarchy's style. Copied from
/// Omarchy's `config/starship.toml` (https://github.com/basecamp/omarchy,
/// MIT License, Copyright (c) David Heinemeier Hansson). Used only when the
/// container user has no `starship.toml` of their own.
pub const STARSHIP_TOML: &str = r##"add_newline = true
command_timeout = 200
format = "[$directory$git_branch$git_status]($style)$character"

[character]
error_symbol = "[✗](bold cyan)"
success_symbol = "[❯](bold cyan)"

[directory]
truncation_length = 2
truncation_symbol = "…/"
repo_root_style = "bold cyan"
repo_root_format = "[$repo_root]($repo_root_style)[$path]($style)[$read_only]($read_only_style) "

[git_branch]
format = "[$branch]($style) "
style = "italic cyan"

[git_status]
format     = '[$all_status]($style)'
style      = "cyan"
ahead      = "⇡${count} "
diverged   = "⇕⇡${ahead_count}⇣${behind_count} "
behind     = "⇣${count} "
conflicted = " "
up_to_date = " "
untracked  = "? "
modified   = " "
stashed    = ""
staged     = ""
renamed    = ""
deleted    = ""
"##;

/// The root script that installs Starship (unless the image has it) and
/// writes its init scripts for zsh and bash. Never fails the build.
fn prompt_script() -> String {
    format!(
        r#"if ! command -v starship >/dev/null 2>&1 && ! command -v curl >/dev/null 2>&1; then
if command -v apt-get >/dev/null 2>&1; then (apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends curl ca-certificates && rm -rf /var/lib/apt/lists/*) >/dev/null 2>&1 || true;
elif command -v apk >/dev/null 2>&1; then apk add --no-cache curl ca-certificates >/dev/null 2>&1 || true;
elif command -v dnf >/dev/null 2>&1; then dnf install -y curl ca-certificates >/dev/null 2>&1 || true;
elif command -v microdnf >/dev/null 2>&1; then microdnf install -y curl ca-certificates >/dev/null 2>&1 || true;
fi;
fi;
if command -v starship >/dev/null 2>&1; then :;
elif command -v curl >/dev/null 2>&1; then (curl -fsSL https://starship.rs/install.sh | sh -s -- -y -b /usr/local/bin) >/dev/null 2>&1 || echo "abundio: Starship could not be installed, so the container keeps a plain prompt";
else echo "abundio: no curl in this image, so the container keeps a plain prompt";
fi;
if command -v starship >/dev/null 2>&1; then
mkdir -p {PROMPT_DIR};
starship init zsh --print-full-init > {PROMPT_DIR}/starship.zsh;
starship init bash --print-full-init > {PROMPT_DIR}/starship.bash;
fi
"#
    )
}

/// A base image name that is not safe on a `FROM` line never reaches the
/// Dockerfile: this stands in for it, and the build fails on it.
pub const REFUSED_IMAGE: &str = "abundio-refused-unsafe-image-name";

/// What is wrong with `spec`'s names, which come from the project's files:
/// the base image and the dev container's user. `agent_layer_dockerfile`
/// never writes either into the Dockerfile when this objects.
pub fn check_layer_spec(spec: &LayerSpec) -> Result<(), String> {
    if !valid_image(&spec.base_image) {
        return Err(format!("Not an image name: {:?}", spec.base_image));
    }
    if let Some(u) = &spec.user {
        if !valid_user(u) {
            return Err(format!("Not a user name: {u:?}"));
        }
    }
    Ok(())
}

/// The Agent layer's Dockerfile for `spec`. Names from the project's files
/// are checked first (`check_layer_spec`): an unsafe dev container user is
/// replaced by `abundio`, and an unsafe base image by `REFUSED_IMAGE`, so
/// the build fails; each is listed in `skipped` (as `remoteUser` / `image`).
pub fn agent_layer_dockerfile(spec: &LayerSpec) -> LayerPlan {
    let mut skipped = Vec::new();
    let base_image = if valid_image(&spec.base_image) {
        spec.base_image.as_str()
    } else {
        skipped.push(("image".to_string(), format!("{:?} is not an image name", spec.base_image)));
        REFUSED_IMAGE
    };
    let (user, create) = match &spec.user {
        Some(u) if !valid_user(u) => {
            skipped.push(("remoteUser".to_string(), format!("{u:?} is not a user name; using {DEFAULT_USER}")));
            if spec.uid == 0 { ("root".to_string(), false) } else { (DEFAULT_USER.to_string(), true) }
        }
        Some(u) => (u.clone(), false),
        None if spec.uid == 0 => ("root".to_string(), false),
        None => (DEFAULT_USER.to_string(), true),
    };
    let home = if user == "root" { "/root".to_string() } else { format!("/home/{user}") };
    let install = agent_install(&spec.agents, spec.arch, &home);
    skipped.extend(install.skipped.iter().cloned());

    let mut d = format!("FROM {base_image}\n");
    d.push_str(&format!("LABEL dev.abundio.user=\"{user}\" dev.abundio.home=\"{home}\"\n"));
    d.push_str("USER root\n");
    if user != "root" {
        d.push_str(&run(&user_script(&user, &home, spec.uid, spec.gid, create)));
    }
    d.push_str(&run(&prompt_script()));
    if !install.is_empty() {
        // A new stamp changes this line, so Docker installs every Agent
        // afresh instead of reusing the cached install.
        d.push_str(&format!("RUN echo \"abundio: Agents of {}\"\n", clean_stamp(&spec.agents_stamp)));
    }
    if let Some(script) = install.npm_script() {
        d.push_str(&run(&script));
    }
    if let Some(script) = install.user_script(&home) {
        d.push_str(&format!("USER {user}\n"));
        d.push_str(&run(&script));
        d.push_str("USER root\n");
        if let Some(links) = install.link_script() {
            d.push_str(&run(&links));
        }
    }
    d.push_str(&format!("USER {user}\n"));
    // Its own home, whatever the project's image set: the container's home
    // volume is mounted there, by this checked path, never by the image's.
    d.push_str(&format!("ENV HOME={home}\n"));
    d.push_str(&format!("WORKDIR {home}\n"));
    LayerPlan { dockerfile: d, skipped, user, home }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_settings::BUILTIN_AGENT_IDS;

    #[test]
    fn every_layer_gets_the_starship_prompt_and_its_init_scripts() {
        let plan = agent_layer_dockerfile(&spec(&[]));
        assert!(plan.dockerfile.contains("starship.rs/install.sh"));
        assert!(plan.dockerfile.contains("starship init bash --print-full-init > /usr/local/share/abundio/starship.bash"));
        assert!(plan.dockerfile.contains("starship init zsh --print-full-init > /usr/local/share/abundio/starship.zsh"));
        // Omarchy's look, credited above.
        assert!(STARSHIP_TOML.contains(r#"success_symbol = "[❯](bold cyan)""#));
    }

    fn spec(agents: &[&str]) -> LayerSpec {
        LayerSpec {
            base_image: default_image_tag("4.3.0"),
            uid: 501,
            gid: 20,
            user: None,
            agents: agents.iter().map(|a| a.to_string()).collect(),
            arch: Arch::Arm64,
            agents_stamp: "2026-W49".into(),
        }
    }

    #[test]
    fn a_new_agents_stamp_changes_the_layer() {
        let a = agent_layer_dockerfile(&spec(&["claude"])).dockerfile;
        assert!(a.contains("RUN echo \"abundio: Agents of 2026-W49\"\n"), "{a}");
        let mut s = spec(&["claude"]);
        s.agents_stamp = "2026-12-04T09:15:00Z".into();
        let b = agent_layer_dockerfile(&s).dockerfile;
        assert!(b.contains("RUN echo \"abundio: Agents of 2026-12-04T09:15:00Z\"\n"));
        assert_ne!(shared_layer_tag(&a), shared_layer_tag(&b));
        // The line comes before the installs, so they run again.
        assert!(b.find("Agents of").unwrap() < b.find("claude.ai/install.sh").unwrap());
        // Only a stamp's own characters reach the Dockerfile.
        s.agents_stamp = "x\"; rm -rf /".into();
        assert!(agent_layer_dockerfile(&s).dockerfile.contains("Agents of xrm-rf\"\n"));
        // No Agents: nothing to install afresh.
        assert!(!agent_layer_dockerfile(&spec(&[])).dockerfile.contains("Agents of"));
    }

    #[test]
    fn tags() {
        let d = default_image_tag("4.3.0");
        assert!(d.starts_with("abundio-default:4.3.0-") && d.len() == "abundio-default:4.3.0-".len() + 12, "{d}");
        assert_eq!(helper_image_tag("4.3.0"), "abundio-helper:4.3.0");
        assert_eq!(legacy_layer_tag("3f2a9c1e77b0"), "abundio-ws-3f2a9c1e77b0:latest");
        let a = layer_tag("project1", "FROM x\n");
        let prefix = "abundio-workspace-project1:";
        assert!(a.starts_with(prefix) && a.len() == prefix.len() + 12, "{a}");
        assert_eq!(a, layer_tag("project1", "FROM x\n"));
        assert_ne!(a, layer_tag("project1", "FROM y\n"));
        let s = shared_layer_tag("FROM x\n");
        assert!(s.starts_with("abundio-agents:") && s.len() == "abundio-agents:".len() + 12, "{s}");
        assert_eq!(s.rsplit(':').next(), a.rsplit(':').next());
    }

    #[test]
    fn arch_from_docker() {
        assert_eq!(Arch::from_docker("x86_64"), Arch::Amd64);
        assert_eq!(Arch::from_docker("amd64"), Arch::Amd64);
        assert_eq!(Arch::from_docker("aarch64"), Arch::Arm64);
        assert_eq!(Arch::from_docker("ARM64\n"), Arch::Arm64);
        assert_eq!(Arch::from_docker("riscv64"), Arch::Amd64);
    }

    #[test]
    fn default_dockerfile_has_the_tools() {
        let d = DEFAULT_DOCKERFILE;
        assert!(d.starts_with("FROM debian:trixie-slim\n"));
        for tool in [
            "git", "zsh", "bash", "curl", "wget", "ca-certificates", "ripgrep", "fd-find", "jq", "less", "procps",
            "iproute2", "sudo", "unzip", "openssh-client", "build-essential", "python3-pip", "python3-venv", "locales", " gh",
        ] {
            assert!(d.contains(tool), "{tool}");
        }
        assert!(d.contains("latest-v22.x"));
        assert!(d.contains("sha256sum -c"));
        assert!(d.contains("rm -rf /var/lib/apt/lists/*"));
        assert!(d.contains("en_US.UTF-8"));
        assert!(!d.contains("useradd"), "the Default image makes no user");
        assert_eq!(d.matches("\nRUN ").count(), 2, "few layers");
    }

    #[test]
    fn helper_dockerfile() {
        assert!(HELPER_DOCKERFILE.starts_with("FROM alpine:3.20\n"));
        assert!(HELPER_DOCKERFILE.contains("iptables iptables-legacy ip6tables"));
    }

    #[test]
    fn every_builtin_has_an_install_line_on_both_cpus() {
        for id in BUILTIN_AGENT_IDS {
            for arch in [Arch::Amd64, Arch::Arm64] {
                let line = install_line(id, arch).unwrap_or_else(|| panic!("{id} {arch:?}"));
                assert!(line.contains(&format!("abundio: {id} install failed")), "{line}");
                assert!(line.contains("skipped"), "{line}");
                assert!(line.ends_with("fi"), "{line}");
            }
        }
        assert_eq!(install_line("aider", Arch::Amd64), None);
    }

    #[test]
    fn npm_installs_are_guarded() {
        let line = install_line("codex", Arch::Amd64).unwrap();
        assert!(line.starts_with("if command -v npm >/dev/null 2>&1; then npm install -g"));
        assert!(line.contains("@openai/codex"));
        let line = install_line("claude", Arch::Amd64).unwrap();
        assert!(line.starts_with("if command -v curl >/dev/null 2>&1 && command -v bash"));
        assert!(line.contains("https://claude.ai/install.sh | bash"));
        let opencode = install_line("opencode", Arch::Amd64).unwrap();
        assert!(opencode.contains("curl -fsSL https://opencode.ai/v2/install | bash -s -- --no-modify-path ||"), "{opencode}");
        assert!(link_line("opencode", "/home/u").unwrap().contains("ln -sf /home/u/.opencode/bin/opencode /usr/local/bin/opencode"));
        assert!(install_line("kimi", Arch::Amd64).unwrap().contains("| KIMI_NO_MODIFY_PATH=1 bash"));
    }

    #[test]
    fn layer_makes_abundio_with_the_host_ids() {
        let plan = agent_layer_dockerfile(&spec(&["claude", "codex"]));
        let d = &plan.dockerfile;
        assert_eq!(plan.user, "abundio");
        assert_eq!(plan.home, "/home/abundio");
        assert!(d.starts_with(&format!("FROM {}\n", default_image_tag("4.3.0"))));
        assert!(d.contains("N=abundio; H=/home/abundio; U=501; G=20; ADOPT=1;"));
        assert!(d.contains("NOPASSWD:ALL"));
        assert!(d.contains("usermod -l \"$N\""), "takes over a user that has the UID");
        assert!(d.trim_end().ends_with("USER abundio\nENV HOME=/home/abundio\nWORKDIR /home/abundio"));
        assert!(plan.skipped.is_empty());
    }

    #[test]
    fn layer_runs_npm_as_root_and_scripts_as_the_user() {
        let d = agent_layer_dockerfile(&spec(&["codex", "claude", "grok"])).dockerfile;
        let npm = d.find("@openai/codex").unwrap();
        let as_user = d.find("USER abundio\n").unwrap();
        let claude = d.find("claude.ai/install.sh").unwrap();
        let grok = d.find("x.ai/cli/install.sh").unwrap();
        let back_to_root = d[as_user..].find("USER root\n").unwrap() + as_user;
        let link = d.find("ln -sf /home/abundio/.local/bin/claude /usr/local/bin/claude").unwrap();
        assert!(npm < as_user && as_user < claude && claude < grok && grok < back_to_root && back_to_root < link);
        assert!(d.contains("ln -sf /home/abundio/.grok/bin/grok /usr/local/bin/grok"));
        assert!(d.contains("export HOME=/home/abundio;"));
    }

    #[test]
    fn layer_without_agents_installs_only_the_prompt() {
        let d = agent_layer_dockerfile(&spec(&[])).dockerfile;
        assert!(!d.contains("npm"));
        // The user, then Starship.
        assert_eq!(d.matches("RUN ").count(), 2);
        assert_eq!(d.matches("curl").count(), prompt_script().matches("curl").count(), "only Starship's install uses curl");
    }

    #[test]
    fn unknown_agents_are_skipped_and_duplicates_dropped() {
        let plan = agent_layer_dockerfile(&spec(&["claude", "aider", "claude"]));
        assert_eq!(plan.skipped, vec![("aider".to_string(), "not a built-in Agent".to_string())]);
        assert_eq!(plan.dockerfile.matches("claude.ai/install.sh").count(), 1);
    }

    #[test]
    fn remote_user_is_used_not_created() {
        let mut s = spec(&["claude"]);
        s.user = Some("vscode".into());
        let plan = agent_layer_dockerfile(&s);
        assert_eq!(plan.user, "vscode");
        assert_eq!(plan.home, "/home/vscode");
        assert!(plan.dockerfile.contains("N=vscode; H=/home/vscode; U=501; G=20; ADOPT=0;"));
        assert!(plan.dockerfile.contains("ln -sf /home/vscode/.local/bin/claude"));
        assert!(plan.dockerfile.trim_end().ends_with("USER vscode\nENV HOME=/home/vscode\nWORKDIR /home/vscode"));
    }

    #[test]
    fn root_user_skips_user_setup() {
        let mut s = spec(&["claude"]);
        s.user = Some("root".into());
        let plan = agent_layer_dockerfile(&s);
        assert_eq!(plan.home, "/root");
        assert!(!plan.dockerfile.contains("ADOPT"));
        assert!(plan.dockerfile.contains("ln -sf /root/.local/bin/claude"));

        let mut s = spec(&[]);
        s.uid = 0;
        s.gid = 0;
        assert_eq!(agent_layer_dockerfile(&s).user, "root");
    }

    #[test]
    fn rejects_unsafe_names_from_project_files() {
        for user in ["Bad", "a b", "x;id", "$(id)", "-x", "", "a\nRUN id"] {
            let mut s = spec(&[]);
            s.user = Some(user.into());
            assert!(check_layer_spec(&s).is_err(), "{user:?}");
            let plan = agent_layer_dockerfile(&s);
            assert_eq!(plan.user, DEFAULT_USER, "{user:?}");
            assert_eq!(plan.skipped[0].0, "remoteUser");
        }
        for image in ["node:22\nRUN id", "node 22", "-x", "", "a;b"] {
            let mut s = spec(&[]);
            s.base_image = image.into();
            assert!(check_layer_spec(&s).is_err(), "{image:?}");
            let plan = agent_layer_dockerfile(&s);
            assert!(plan.dockerfile.starts_with(&format!("FROM {REFUSED_IMAGE}\n")), "{image:?}");
            assert!(!plan.dockerfile.contains("RUN id"));
            assert_eq!(plan.skipped[0].0, "image");
        }
        let mut s = spec(&[]);
        s.base_image = "mcr.microsoft.com/devcontainers/base:bookworm@sha256:abc".into();
        assert!(check_layer_spec(&s).is_ok());
        assert!(agent_layer_dockerfile(&s).skipped.is_empty());
    }

    /// Every RUN's lines must join into valid `sh` (checked with `sh -n`).
    #[cfg(unix)]
    #[test]
    fn run_instructions_are_valid_sh() {
        let mut s = spec(BUILTIN_AGENT_IDS);
        s.user = None;
        let d = agent_layer_dockerfile(&s).dockerfile + DEFAULT_DOCKERFILE;
        let joined = d.replace(" \\\n", " ");
        for line in joined.lines().filter(|l| l.starts_with("RUN ")) {
            let script = &line[4..];
            let out = std::process::Command::new("sh").arg("-n").arg("-c").arg(script).output().unwrap();
            assert!(out.status.success(), "{}\n{script}", String::from_utf8_lossy(&out.stderr));
        }
    }
}
