//! The Agents a Host can start by itself (ADR-0100): the built-in ones from
//! `agents.json`, which the app reads too (`src/lib/agents.ts`), and the
//! custom ones of its **Host settings**. How each is started, given a first
//! prompt, resumed and named.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::host_settings::HostSettings;

/// The element of `task_args` the prompt replaces.
const PROMPT: &str = "{prompt}";
/// The text in `resume_args` an **Agent session id** replaces.
const SESSION: &str = "{session}";

/// One Agent. A custom Agent's record (`CodingAgent`) reads as one too.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDef {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// How it takes a first prompt and stays interactive; `None`: it cannot.
    #[serde(default)]
    pub task_args: Option<Vec<String>>,
    #[serde(default)]
    pub resume_args: Option<Vec<String>>,
    /// A built-in's **Handle prefix**.
    #[serde(default)]
    pub handle_prefix: Option<String>,
    /// **Watched** on this Host.
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// The built-in Agents, in the app's order.
pub fn builtins() -> &'static [AgentDef] {
    static DEFS: OnceLock<Vec<AgentDef>> = OnceLock::new();
    DEFS.get_or_init(|| serde_json::from_str(include_str!("../agents.json")).expect("agents.json, checked by a test"))
}

/// This Host's Agents: the built-ins with its switches, then its custom ones.
/// Before its settings were ever written every built-in is on, as in the app.
pub fn of_host(settings: Option<&HostSettings>) -> Vec<AgentDef> {
    let mut out: Vec<AgentDef> = builtins()
        .iter()
        .cloned()
        .map(|mut a| {
            a.enabled = settings.is_none_or(|s| s.agent_switches.get(&a.id).copied().unwrap_or(false));
            a
        })
        .collect();
    if let Some(s) = settings {
        out.extend(s.custom_agents.iter().filter_map(|a| serde_json::from_value(a.clone()).ok()));
    }
    out
}

/// An id safe to type into a shell: it comes from a hook payload, which any
/// process in the pane could forge. Never starting with `-`, which a resume
/// flag with an optional value would read as an option (ADR-0050).
pub fn is_safe_session_id(id: &str) -> bool {
    id.len() <= 128
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A prompt starting with `-` would be read as an option; one leading space
/// makes every Agent's parser take it as a value (`optionSafePrompt`).
fn option_safe(prompt: &str) -> String {
    if prompt.starts_with('-') {
        format!(" {prompt}")
    } else {
        prompt.to_string()
    }
}

impl AgentDef {
    /// The command and its own arguments. A custom Agent's command may be
    /// several words (`npx my-agent`).
    pub fn base_argv(&self) -> Vec<String> {
        self.command.split_whitespace().map(str::to_string).chain(self.args.iter().cloned()).collect()
    }

    /// The argv that starts it with `extra` arguments and, if given, a first
    /// `prompt` as one element. `None`: it cannot take a first prompt.
    pub fn start_argv(&self, prompt: Option<&str>, extra: &[String]) -> Option<Vec<String>> {
        let mut argv = self.base_argv();
        argv.extend(extra.iter().cloned());
        if let Some(prompt) = prompt {
            let form = self.task_args.as_ref()?;
            if form.iter().filter(|a| *a == PROMPT).count() != 1 {
                return None;
            }
            argv.extend(form.iter().map(|a| if a == PROMPT { option_safe(prompt) } else { a.clone() }));
        }
        Some(argv)
    }

    /// The line typed to relaunch it: its session by id when there is a safe
    /// one and `resume` is on, else plain (`agentRelaunchCommandFor`).
    pub fn relaunch_line(&self, session: Option<&str>, resume: bool) -> String {
        let mut line = vec![self.command.clone()];
        line.extend(self.args.iter().cloned());
        if let (true, Some(id), Some(form)) = (resume, session.filter(|s| is_safe_session_id(s)), &self.resume_args) {
            if form.join(" ").matches(SESSION).count() == 1 {
                line.extend(form.iter().map(|a| a.replace(SESSION, id)));
            }
        }
        line.join(" ")
    }

    /// Its **Handle prefix**: a built-in's own word, else the first word of
    /// its name (`agent_names::handle_prefix` checks it).
    pub fn prefix(&self) -> Option<&str> {
        self.handle_prefix.as_deref().or_else(|| self.name.split_whitespace().next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(id: &str) -> AgentDef {
        builtins().iter().find(|a| a.id == id).unwrap().clone()
    }

    #[test]
    fn the_built_ins_are_the_ones_rust_lists_and_each_id_is_its_command() {
        let ids: Vec<&str> = builtins().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, crate::host_settings::BUILTIN_AGENT_IDS);
        for a in builtins() {
            assert_eq!(a.id, a.command);
            let prefix = a.handle_prefix.as_deref();
            assert!(prefix.is_some_and(|p| crate::agent_names::handle_prefix(Some(p)) == p), "{}", a.id);
        }
    }

    #[test]
    fn starts_with_the_prompt_as_one_argument() {
        let argv = def("copilot").start_argv(Some("fix it; rm -rf"), &["--model".into(), "x".into()]).unwrap();
        assert_eq!(argv, ["copilot", "--model", "x", "-i", "fix it; rm -rf"]);
        assert_eq!(def("claude").start_argv(Some("- a list"), &[]).unwrap(), ["claude", " - a list"]);
        assert_eq!(def("kimi").start_argv(Some("go"), &[]), None, "no form for a first prompt");
        assert_eq!(def("kimi").start_argv(None, &[]).unwrap(), ["kimi"]);
    }

    #[test]
    fn relaunches_by_a_safe_session_id_only() {
        let claude = def("claude");
        assert_eq!(claude.relaunch_line(Some("abc-1"), true), "claude --resume abc-1");
        assert_eq!(claude.relaunch_line(Some("abc-1"), false), "claude");
        for bad in ["--danger", "a;b", "", "a b", "$(x)"] {
            assert_eq!(claude.relaunch_line(Some(bad), true), "claude", "{bad}");
        }
        assert_eq!(def("copilot").relaunch_line(Some("s1"), true), "copilot --resume=s1");
    }

    #[test]
    fn a_hosts_agents_have_its_switches_and_its_custom_ones() {
        let mut s = HostSettings::from_installed(|c| c == "codex");
        s.custom_agents.push(serde_json::json!({
            "id": "custom-1", "name": "My Agent", "command": "npx my-agent", "args": ["-v"],
            "taskArgs": ["{prompt}"], "builtin": false, "enabled": true
        }));
        let all = of_host(Some(&s));
        let on: Vec<&str> = all.iter().filter(|a| a.enabled).map(|a| a.id.as_str()).collect();
        assert_eq!(on, ["codex", "custom-1"]);
        let mine = all.last().unwrap();
        assert_eq!(mine.start_argv(Some("go"), &[]).unwrap(), ["npx", "my-agent", "-v", "go"]);
        assert_eq!(mine.prefix(), Some("My"));
        assert!(of_host(None).iter().all(|a| a.enabled));
    }
}
