//! **Tokens** of a **Turn** (ADR-0093): how much an Agent read and wrote for
//! one prompt, from the files it keeps of its own sessions.
//!
//! Hooks say *when* (a Turn starts, a Turn ends) and *which* session; the
//! session files say how much. [`PaneTurns`] remembers, per PTY, the sessions
//! its hooks named and when its Turns started. Once the Window has saved a
//! finished Turn, [`finish`] reads the usage the Agent recorded from that
//! Turn's start until the next one's, in the background, and saves it.
//!
//! All or nothing: anything unreadable or in doubt leaves the Turn "not
//! measured", and so does finding no records at all, which looks the same as
//! a changed file format. These files are not official interfaces.
//!
//! [`answer`] is the part that touches files. For a Container workspace it
//! runs inside the container (`abundio-server turn-tokens`), where the files
//! are. Only numbers and model names leave it; no conversation text is kept,
//! logged or returned.

mod jsonl;
mod pane;
mod readers;
mod sqlite;
mod vibe;

pub use pane::{finish, start_marking, FinishedTurn, PaneTurns, Place};

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::container_files::{HostHome, HostPath};

/// What one model used in a Turn. "Tokens in" is `input + cache_write` (both
/// are newly processed text), "cached" is `cache_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTokens {
    pub model: String,
    /// Fresh input: neither read from nor written to the cache.
    pub input: i64,
    pub cache_write: i64,
    pub cache_read: i64,
    /// Thinking included.
    pub output: i64,
}

/// Sent to every Window when a Turn's tokens were saved, seconds after it
/// ended. Payload-free: an open Statistics overlay reads again.
pub const SAVED_EVENT: &str = "turn-tokens-saved";

/// Why a Turn's tokens cannot be known. Never shown; for the debug log.
pub type Unknown = String;

/// A Subagent a hook named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentRef {
    pub id: String,
}

/// The session a pane's Agent is in, as its hooks named it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    pub agent: String,
    pub id: String,
    /// The session file, when a hook named it. Checked before use.
    pub transcript: Option<String>,
    pub subagents: Vec<SubagentRef>,
    /// The ids of the prompts in the Turn, when its hooks gave any (Grok).
    pub prompts: Vec<String>,
}

/// A question for [`answer`]. Times are milliseconds ago, so that a
/// container's clock need not agree with the Host's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Ask {
    /// What the records without a time amount to now (Antigravity, Vibe).
    Mark { session: SessionRef },
    Read {
        session: SessionRef,
        since_ago: i64,
        until_ago: Option<i64>,
        /// The answers to `Mark` at both ends.
        mark: Option<Value>,
        until_mark: Option<Value>,
    },
}

/// The time range a Turn's records are in.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Window {
    pub since: i64,
    pub until: Option<i64>,
}

impl Window {
    pub fn has(&self, at: i64) -> bool {
        at >= self.since && self.until.is_none_or(|u| at < u)
    }
}

/// Whether this Agent's records carry no time, so a `Mark` is needed.
pub fn needs_mark(agent: &str) -> bool {
    matches!(agent, "agy" | "vibe")
}

/// Whether Abundio can read this Agent's usage at all.
pub fn is_measured(agent: &str) -> bool {
    needs_mark(agent)
        || matches!(agent, "claude" | "codex" | "copilot" | "opencode" | "lumo" | "qwen" | "kimi" | "grok")
}

/// Answer a question from the files under `home`. `Null` for "no records".
pub fn answer(ask: &Ask, home: &HostHome, now: i64) -> Result<Value, Unknown> {
    match ask {
        Ask::Mark { session } => match session.agent.as_str() {
            "agy" => sqlite::agy_mark(home, session),
            "vibe" => vibe::mark(home, session),
            other => Err(format!("{other} needs no mark")),
        },
        Ask::Read { session, since_ago, until_ago, mark, until_mark } => {
            let window = Window { since: now - since_ago, until: until_ago.map(|ago| now - ago) };
            let found = match session.agent.as_str() {
                "claude" => readers::claude(session, window),
                "codex" => readers::codex(session, window),
                "copilot" => readers::copilot(home, session, window),
                "lumo" => readers::lumo(home, session, window),
                "qwen" => readers::qwen(home, session, window),
                "kimi" => readers::kimi(home, session, window),
                "grok" => readers::grok(home, session),
                "opencode" => sqlite::opencode(home, session, window),
                "agy" => sqlite::agy(home, session, window.since, mark.as_ref(), until_mark.as_ref()),
                "vibe" => vibe::read(home, session, mark.as_ref(), until_mark.as_ref()),
                other => Err(format!("{other} is not measured")),
            }?;
            let models = found.into_models();
            Ok(if models.is_empty() { Value::Null } else { serde_json::to_value(models).map_err(|e| e.to_string())? })
        }
    }
}

/// What `abundio-server turn-tokens` prints.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Inside {
    pub answer: Value,
    /// How many milliseconds the answer took from when the question was read.
    /// The rest of the time Docker took, and by that the times may be off.
    pub took: i64,
}

/// `abundio-server turn-tokens`: one [`Ask`] on stdin, its answer on stdout.
pub fn answer_stdin() -> Result<(), String> {
    let ask: Ask = serde_json::from_reader(std::io::stdin().lock()).map_err(|e| e.to_string())?;
    let begun = std::time::Instant::now();
    let answer = answer(&ask, &HostHome::for_user(), crate::hook_apply::now_ms())?;
    let inside = Inside { answer, took: i64::try_from(begun.elapsed().as_millis()).unwrap_or(i64::MAX) };
    println!("{}", serde_json::to_string(&inside).map_err(|e| e.to_string())?);
    Ok(())
}

/// More than any Turn uses: a number above it was misread.
const MAX_TOKENS: i64 = 1_000_000_000_000;
const MAX_MODEL_NAME: usize = 200;
const MAX_MODELS: usize = 100;

/// Reads what [`answer`] printed. It may come from a container, where any
/// program can print anything, so every value is checked.
pub fn parse_answer(value: &Value) -> Result<Option<Vec<ModelTokens>>, Unknown> {
    if value.is_null() {
        return Ok(None);
    }
    let models: Vec<ModelTokens> = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    let mut names = std::collections::HashSet::new();
    let sound = models.iter().all(|m| {
        let numbers = [m.input, m.cache_write, m.cache_read, m.output];
        good_model(&m.model).is_some()
            && numbers.iter().all(|n| (0..=MAX_TOKENS).contains(n))
            && numbers.iter().any(|n| *n > 0)
            && names.insert(m.model.as_str())
    });
    if !sound || models.is_empty() || models.len() > MAX_MODELS {
        return Err("implausible answer".into());
    }
    Ok(Some(models))
}

fn good_model(name: &str) -> Option<&str> {
    let fine = !name.is_empty() && name.len() <= MAX_MODEL_NAME && !name.chars().any(char::is_control);
    fine.then_some(name)
}

/// Usage being added up, per model.
#[derive(Debug, Default)]
pub(crate) struct Found {
    by_model: std::collections::BTreeMap<String, [i64; 4]>,
}

impl Found {
    /// Add one model call. `[fresh input, cache write, cache read, output]`.
    pub fn add(&mut self, model: &str, numbers: [i64; 4]) -> Result<(), Unknown> {
        if numbers.iter().any(|n| !(0..=MAX_TOKENS).contains(n)) {
            return Err(format!("implausible numbers {numbers:?}"));
        }
        let model = good_model(model).ok_or("no usable model name")?;
        let sums = self.by_model.entry(model.to_string()).or_default();
        for (sum, n) in sums.iter_mut().zip(numbers) {
            *sum = sum.saturating_add(n);
        }
        Ok(())
    }

    /// Largest first. Models that used nothing (an error reply) are left out.
    fn into_models(self) -> Vec<ModelTokens> {
        let mut models: Vec<ModelTokens> = self
            .by_model
            .into_iter()
            .filter(|(_, n)| n.iter().any(|n| *n > 0))
            .map(|(model, [input, cache_write, cache_read, output])| ModelTokens {
                model,
                input,
                cache_write,
                cache_read,
                output,
            })
            .collect();
        models.sort_by_key(|m| std::cmp::Reverse(m.input + m.cache_write + m.output));
        models
    }
}

/// A token count that must be there.
pub(crate) fn count(v: &Value, key: &str) -> Result<i64, Unknown> {
    v.get(key).and_then(Value::as_i64).filter(|n| *n >= 0).ok_or_else(|| format!("no count {key}"))
}

/// A token count that may be left out, for 0.
pub(crate) fn count_or_0(v: &Value, key: &str) -> Result<i64, Unknown> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(_) => count(v, key),
    }
}

/// `[fresh, write, read, output]` from a total input that already includes
/// the cached tokens.
pub(crate) fn split_input(total: i64, write: i64, read: i64, output: i64) -> Result<[i64; 4], Unknown> {
    let fresh = total - write - read;
    if fresh < 0 {
        return Err("more cached tokens than input".into());
    }
    Ok([fresh, write, read, output])
}

/// A path a hook named, if it may be opened: absolute, and no network path
/// (opening one on Windows sends the user's credentials to its server).
pub(crate) fn local_path(path: &str) -> Option<PathBuf> {
    if path.starts_with("\\\\") || path.starts_with("//") {
        return None;
    }
    let path = PathBuf::from(path);
    let plain = !path.components().any(|c| matches!(c, std::path::Component::ParentDir));
    (path.is_absolute() && plain).then_some(path)
}

/// An id used in a file name: nothing that could leave its folder.
pub(crate) fn safe_id(id: &str) -> Result<&str, Unknown> {
    let fine = !id.is_empty() && id.len() <= 200 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    fine.then_some(id).ok_or_else(|| "unusual session id".into())
}

/// An Agent's own folder: `default` in the home folder, or where `env` says.
pub(crate) fn agent_home(home: &HostHome, env: &'static str, default: &'static str) -> PathBuf {
    home.resolve(&HostPath { env: Some(env), under_env: "", default })
}

#[cfg(test)]
mod tests;
