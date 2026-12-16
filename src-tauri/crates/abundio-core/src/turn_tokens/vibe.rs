//! Mistral Vibe 3: a folder per session, a Subagent's too, under
//! `logs/session/unified`. `CURRENT` names the newest snapshot (a
//! "generation") with the session's total so far; the model calls since are
//! in the journal, which is folded into a new snapshot now and then. So the
//! total is always known but not when each part of it was used: a Turn is the
//! total now less the total at its start.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::jsonl::lines_in;
use super::readers::entries;
use super::{agent_home, count, count_or_0, safe_id, split_input, Found, SessionRef, Unknown, Window};
use crate::container_files::HostHome;

const MAX_SNAPSHOT: u64 = 256 * 1024 * 1024;

/// `[input with cached, cached, output]` of a whole session.
type Total = [i64; 3];

fn read_json(path: &Path) -> Result<Value, Unknown> {
    let fail = |e: std::io::Error| format!("cannot read Vibe's {:?}: {}", path.file_name().unwrap_or_default(), e.kind());
    let meta = std::fs::symlink_metadata(path).map_err(fail)?;
    if !meta.is_file() || meta.len() > MAX_SNAPSHOT {
        return Err("not a Vibe session file".into());
    }
    serde_json::from_slice(&std::fs::read(path).map_err(fail)?).map_err(|e| e.to_string())
}

fn snapshot(dir: &Path) -> Result<(PathBuf, i64), Unknown> {
    let current = read_json(&dir.join("CURRENT"))?;
    let generation = safe_id(current["generation"].as_str().ok_or("no snapshot named")?)?;
    Ok((dir.join("generations").join(generation), count(&current, "snapshot_sequence")?))
}

fn add(total: &mut Total, usage: &Value, input: &str, cached: &str, output: &str) -> Result<(), Unknown> {
    let more = [count(usage, input)?, count_or_0(usage, cached)?, count(usage, output)?];
    for (sum, n) in total.iter_mut().zip(more) {
        *sum = sum.saturating_add(n);
    }
    Ok(())
}

/// Everything a session has used, and the model it runs.
fn total(dir: &Path) -> Result<(Total, Option<String>), Unknown> {
    let (generation, folded) = snapshot(dir)?;
    let projection = read_json(&generation.join("projection-state.json"))?;
    let session = &projection["snapshot"]["session"];
    if !session.is_object() {
        return Err("no session in the snapshot".into());
    }
    let mut total = [0; 3];
    if session["tokenUsage"].is_object() {
        add(&mut total, &session["tokenUsage"], "inputTokens", "cachedInputTokens", "outputTokens")?;
    }
    let always = Window { since: i64::MIN / 2, until: None };
    for segment in entries(&dir.join("journal")) {
        // Segments from before the snapshot stay for a while.
        for line in lines_in(&segment, always, &["\"core_input\""], |_| Some(0))? {
            let usage = &line["payload"]["input"]["command"]["result"]["usage"];
            if line["type"] == "core_input" && count(&line, "sequence")? > folded && usage.is_object() {
                add(&mut total, usage, "input_tokens", "cached_input_tokens", "output_tokens")?;
            }
        }
    }
    // It folded the journal while it was read: try again.
    if snapshot(dir)?.0 != generation {
        return Err("the session changed while it was read".into());
    }
    let model = projection.pointer("/session_api/agent_config/completion/model").and_then(Value::as_str);
    let model = match model {
        Some(model) => Some(model.to_string()),
        None => metadata(dir).and_then(|m| Some(m["active_model"].as_str()?.to_string())),
    };
    Ok((total, model))
}

/// The model a Subagent runs when its own session does not say: its parent's,
/// unless it was started as one of the user's agent types, which may name
/// another.
fn inherited_model(root: &Path, id: &str) -> Option<String> {
    let mut id = id.to_string();
    for _ in 0..8 {
        let parent = metadata(&root.join(&id))?["parent_session_id"].as_str()?.to_string();
        let dir = root.join(safe_id(&parent).ok()?);
        let state = read_json(&snapshot(&dir).ok()?.0.join("runtime-state.json")).ok()?;
        let children = state["subagents"]["children"].as_object()?;
        let child = children.values().find(|c| c["child_session_id"] == id.as_str())?;
        if !child.get("agent_type")?.is_null() {
            return None;
        }
        if let (_, Some(model)) = total(&dir).ok()? {
            return Some(model);
        }
        id = parent;
    }
    None
}

/// What a session says of itself: its parent, its model.
fn metadata(dir: &Path) -> Option<Value> {
    let listed = read_json(&dir.join("listing-summary.json")).ok();
    let listed = listed.map(|l| l["entry"]["metadata"].clone()).filter(Value::is_object);
    listed.or_else(|| {
        let state = read_json(&snapshot(dir).ok()?.0.join("runtime-state.json")).ok()?;
        Some(state["session_metadata"].clone()).filter(Value::is_object)
    })
}

/// The session and its Subagents, theirs too. A fork also names a parent, but
/// was not spawned by it.
fn family(root: &Path, id: &str) -> BTreeSet<String> {
    let children: Vec<(String, String)> = entries(root)
        .into_iter()
        .filter_map(|dir| {
            let own = dir.file_name()?.to_str()?.to_string();
            let about = metadata(&dir)?;
            about["subagent_spawn_key"].as_str()?;
            Some((about["parent_session_id"].as_str()?.to_string(), own))
        })
        .collect();
    let mut family = BTreeSet::from([id.to_string()]);
    loop {
        let more: Vec<String> = children
            .iter()
            .filter(|(parent, own)| family.contains(parent) && !family.contains(own))
            .map(|(_, own)| own.clone())
            .collect();
        if more.is_empty() {
            return family;
        }
        family.extend(more);
    }
}

/// Subagents the session closed whose folder is gone, and their usage with it.
fn lost(root: &Path, id: &str) -> Vec<String> {
    let closed = std::fs::read_to_string(root.join(id).join("subagents-closed.jsonl")).unwrap_or_default();
    closed
        .lines()
        .filter_map(|l| Some(serde_json::from_str::<Value>(l).ok()?["child_session_id"].as_str()?.to_string()))
        .filter(|child| safe_id(child).is_err() || !root.join(child).exists())
        .collect()
}

fn sessions(home: &HostHome) -> PathBuf {
    agent_home(home, "VIBE_HOME", ".vibe").join("logs/session/unified")
}

pub fn mark(home: &HostHome, session: &SessionRef) -> Result<Value, Unknown> {
    let root = sessions(home);
    let id = safe_id(&session.id)?;
    let mut totals = BTreeMap::new();
    for one in family(&root, id) {
        // A new session gets its folder with its first prompt.
        if root.join(&one).exists() {
            totals.insert(one.clone(), json!(total(&root.join(&one))?.0));
        }
    }
    for gone in lost(&root, id) {
        totals.insert(gone, Value::Null);
    }
    Ok(json!(totals))
}

pub fn read(
    home: &HostHome,
    session: &SessionRef,
    mark: Option<&Value>,
    until: Option<&Value>,
) -> Result<Found, Unknown> {
    let root = sessions(home);
    let id = safe_id(&session.id)?;
    let mark = mark.and_then(Value::as_object).ok_or("the Turn's start was not marked")?;
    if lost(&root, id).iter().any(|gone| !mark.contains_key(gone)) {
        return Err("a Subagent's session is gone".into());
    }
    let marked = |at: &Value| -> Result<Total, Unknown> {
        serde_json::from_value(at.clone()).map_err(|_| "an unreadable mark".to_string())
    };
    let mut found = Found::default();
    for one in family(&root, id) {
        let (now, model) = total(&root.join(&one))?;
        let start = mark.get(&one).map(marked).transpose()?.unwrap_or_default();
        let end = match until {
            Some(until) => match until.get(&one) {
                Some(at) => marked(at)?,
                None => continue, // It began in a later Turn.
            },
            None => now,
        };
        let [input, cached, output] = [0, 1, 2].map(|i| end[i] - start[i]);
        if input < 0 || cached < 0 || output < 0 {
            return Err("the session's total went back".into());
        }
        if input + output > 0 {
            let model = model.or_else(|| inherited_model(&root, &one)).ok_or("no model")?;
            found.add(&model, split_input(input, 0, cached, output)?)?;
        }
    }
    Ok(found)
}
