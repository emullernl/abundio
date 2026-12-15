//! Files on both sides of a **Container workspace**: an Agent's config file
//! on the Host (its home folder, moved by the variables the Agent honours)
//! and files in the container home, which Abundio reads and writes through
//! `docker exec` (provisioning, **Shared MCP servers**).
//!
//! Nothing here touches a login: Agents sign in again inside a container
//! and their logins are never copied in either direction (ADR-0076).

use std::path::PathBuf;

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

/// Files inside a container. Paths are absolute container paths.
///
/// `read` returns `Ok(None)` for a missing file. `write` must create missing
/// parent folders and leave the file (and any folder it made) owned by the
/// container user, not root. Errors must not contain file contents.
pub trait ContainerFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String>;
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String>;
}

/// The variables Agents honour to move their config folders.
const VARS: &[&str] =
    &["CLAUDE_CONFIG_DIR", "CODEX_HOME", "XDG_CONFIG_HOME", "GROK_HOME", "KIMI_CODE_HOME", "VIBE_HOME", "COPILOT_HOME", "LUMO_HOME"];

/// The Host user's home and the overrides in effect.
pub struct HostHome {
    pub home: PathBuf,
    vars: Vec<(String, String)>,
}

impl HostHome {
    /// The current user's home and environment.
    pub fn for_user() -> HostHome {
        let vars = VARS.iter().filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v))).collect();
        HostHome { home: dirs::home_dir().unwrap_or_default(), vars }
    }

    /// A given home and environment (tests).
    pub fn with_vars(home: PathBuf, vars: &[(&str, &str)]) -> HostHome {
        HostHome { home, vars: vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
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

    /// A [`HostPath`] on this Host, with environment overrides applied.
    pub fn resolve(&self, host: &HostPath) -> PathBuf {
        match host.env.and_then(|k| self.var(k)) {
            Some(dir) => self.expand(dir).join(host.under_env),
            None => self.home.join(host.default),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variable_moves_the_folder_and_an_empty_one_does_not() {
        let hp = HostPath { env: Some("CODEX_HOME"), under_env: "config.toml", default: ".codex/config.toml" };
        let home = PathBuf::from("/home/u");
        assert_eq!(HostHome::with_vars(home.clone(), &[]).resolve(&hp), PathBuf::from("/home/u/.codex/config.toml"));
        assert_eq!(
            HostHome::with_vars(home.clone(), &[("CODEX_HOME", "~/cx")]).resolve(&hp),
            PathBuf::from("/home/u/cx/config.toml")
        );
        assert_eq!(
            HostHome::with_vars(home.clone(), &[("CODEX_HOME", "/opt/cx")]).resolve(&hp),
            PathBuf::from("/opt/cx/config.toml")
        );
        assert_eq!(
            HostHome::with_vars(home, &[("CODEX_HOME", "")]).resolve(&hp),
            PathBuf::from("/home/u/.codex/config.toml")
        );
    }
}
