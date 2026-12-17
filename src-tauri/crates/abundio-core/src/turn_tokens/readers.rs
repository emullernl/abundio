//! The Agents that keep their sessions as JSON lines. What each format means
//! was read from real files (Claude Code, Copilot, Lumo) or from the Agent's
//! source (Codex, Qwen Code, Kimi Code, Grok Build) in December 2026.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::jsonl::{first_line, lines_in, timestamp};
use super::{agent_home, count, count_or_0, local_path, safe_id, split_input, Found, SessionRef, Unknown, Window};
use crate::container_files::HostHome;

fn text<'a>(v: &'a Value, pointer: &str) -> Option<&'a str> {
    v.pointer(pointer).and_then(Value::as_str).filter(|t| !t.is_empty())
}

fn named(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or_default()
}

/// What is in a folder; nothing when it does not exist.
pub(super) fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|all| all.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

/// The session file a hook named, if it is where that Agent keeps them.
fn transcript(session: &SessionRef, fits: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    local_path(session.transcript.as_deref()?).filter(|p| fits(p))
}

/// The one `<root>/<any folder>/<rest>` that exists.
fn under_any(root: &Path, rest: &str) -> Result<PathBuf, Unknown> {
    let mut all = entries(root).into_iter().map(|d| d.join(rest)).filter(|p| p.exists());
    match (all.next(), all.next()) {
        (Some(one), None) => Ok(one),
        (None, _) => Err("the session file is not there".into()),
        _ => Err("more than one session file".into()),
    }
}

/// `projects/<project>/<session>.jsonl`, each Subagent's own file beside it in
/// `<session>/subagents/agent-<id>.jsonl`, and the calls that compact the
/// conversation in `<session>/subagents/model-calls/calls.jsonl.record`.
pub fn claude(session: &SessionRef, window: Window) -> Result<Found, Unknown> {
    let id = safe_id(&session.id)?;
    let main = transcript(session, |p| {
        named(p) == format!("{id}.jsonl") && p.ancestors().nth(2).is_some_and(|d| named(d) == "projects")
    })
    .ok_or("no session file named")?;
    let subagents = main.with_extension("").join("subagents");
    for s in &session.subagents {
        if !subagents.join(format!("agent-{}.jsonl", safe_id(&s.id)?)).exists() {
            return Err("a Subagent's file is missing".into());
        }
    }
    let mut files = vec![main];
    files.extend(
        entries(&subagents).into_iter().filter(|p| named(p).starts_with("agent-") && named(p).ends_with(".jsonl")),
    );

    let mut found = Found::default();
    // One message is written as several lines, each with its usage so far.
    let mut messages = HashMap::new();
    for file in files {
        // Not `"assistant"`: Claude Code's copies of its requests
        // (`api-request-blob`) hold `"role":"assistant"` and have no time.
        for line in lines_in(&file, window, &["\"type\":\"assistant\""], timestamp)? {
            // The needle also matches a record that holds a reply nested
            // inside it (such as `progress`): only a top-level one counts.
            let Some(usage) = line.pointer("/message/usage").filter(|_| line["type"] == "assistant") else { continue };
            let model = text(&line, "/message/model").ok_or("no model")?;
            let id = text(&line, "/message/id").ok_or("no message id")?;
            // `<synthetic>`: Claude Code's own words, such as an API error.
            if model != "<synthetic>" {
                messages.insert(id.to_string(), (model.to_string(), claude_usage(usage)?));
            }
        }
    }
    for (model, usage) in messages.values() {
        found.add(model, *usage)?;
    }
    let calls = subagents.join("model-calls/calls.jsonl.record");
    if calls.exists() {
        // The request, with the model, comes before the answer: read further
        // back for it.
        let wide = Window { since: window.since - 60 * 60_000, until: window.until };
        let mut model = None;
        for line in lines_in(&calls, wide, &["\"model_call\""], timestamp)? {
            if let Some(m) = text(&line, "/attachment/sent/model") {
                model = Some(m.to_string());
            }
            let Some(usage) = line.pointer("/attachment/came/usage").filter(|u| u.is_object()) else { continue };
            if timestamp(&line).is_some_and(|t| window.has(t)) {
                found.add(model.as_deref().ok_or("no model")?, claude_usage(usage)?)?;
            }
        }
    }
    Ok(found)
}

/// Anthropic's counts: the input does not include the cached tokens.
fn claude_usage(u: &Value) -> Result<[i64; 4], Unknown> {
    Ok([
        count(u, "input_tokens")?,
        count_or_0(u, "cache_creation_input_tokens")?,
        count_or_0(u, "cache_read_input_tokens")?,
        count(u, "output_tokens")?,
    ])
}

/// `sessions/<year>/<month>/<day>/rollout-<time>-<thread>.jsonl`, one file per
/// thread. A Subagent is a thread of its own with the same `session_id`.
pub fn codex(session: &SessionRef, window: Window) -> Result<Found, Unknown> {
    let id = safe_id(&session.id)?;
    let main = transcript(session, |p| {
        named(p).starts_with("rollout-")
            && named(p).ends_with(&format!("-{id}.jsonl"))
            && p.ancestors().nth(4).is_some_and(|d| named(d) == "sessions")
    })
    .ok_or("no session file named")?;
    let meta = |p: &Path| first_line(p).filter(|m| m["type"] == "session_meta");
    let root = meta(&main).ok_or("no session header")?;
    let root = text(&root, "/payload/session_id").unwrap_or(id).to_string();

    let sessions = main.ancestors().nth(4).ok_or("no sessions folder")?.to_path_buf();
    let changed_since = |p: &Path| {
        let modified = std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let ms = modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
        ms.is_none_or(|ms| ms + 1000 >= window.since)
    };
    let mut files = vec![main.clone()];
    // A Subagent never began before its session, so older days are not looked
    // at. It may be from an earlier Turn, so this Turn's days are not enough.
    // One day more: the folders are named in local time, which can change.
    let mut days: Vec<_> =
        entries(&sessions).into_iter().flat_map(|y| entries(&y)).flat_map(|m| entries(&m)).collect();
    days.sort();
    let first = days.iter().position(|d| Some(d.as_path()) == main.parent()).ok_or("no day folder")?;
    for file in days[first.saturating_sub(1)..].iter().flat_map(|d| entries(d)) {
        if file == main || !named(&file).starts_with("rollout-") || !changed_since(&file) {
            continue;
        }
        // Packed once it is old; off by default.
        if named(&file).ends_with(".zst") {
            continue;
        }
        let Some(meta) = meta(&file) else { continue };
        let child = text(&meta, "/payload/parent_thread_id").is_some();
        if child && text(&meta, "/payload/session_id") == Some(&root) {
            files.push(file);
        }
    }
    for s in &session.subagents {
        let end = format!("-{}.jsonl", safe_id(&s.id)?);
        if !files.iter().any(|f| named(f).ends_with(&end)) {
            return Err("a Subagent's file is missing".into());
        }
    }

    let mut found = Found::default();
    let mut seen = HashSet::new();
    // Older records have no model: the `turn_context` before them names it.
    let wide = Window { since: window.since - 60 * 60_000, until: window.until };
    for file in files {
        let mut turn_model = None;
        let needles = ["\"token_usage_record\"", "\"turn_context\"", "\"raw_response_completed\""];
        for line in lines_in(&file, wide, &needles, timestamp)? {
            let payload = &line["payload"];
            let (usage, model) = match line["type"].as_str() {
                Some("turn_context") => {
                    turn_model = text(payload, "/model").map(str::to_string);
                    continue;
                }
                Some("token_usage_record") => (&payload["usage"], text(payload, "/model")),
                // The check of a command by a second model ("Guardian").
                Some("event_msg") if payload["type"] == "raw_response_completed" && payload["guardian"].is_object() => {
                    (&payload["token_usage"], text(payload, "/guardian/model"))
                }
                _ => continue,
            };
            if !timestamp(&line).is_some_and(|t| window.has(t)) || usage.is_null() {
                continue;
            }
            if !seen.insert(text(payload, "/response_id").ok_or("no response id")?.to_string()) {
                continue;
            }
            let numbers = split_input(
                count(usage, "input_tokens")?,
                count_or_0(usage, "cache_write_input_tokens")?,
                count_or_0(usage, "cached_input_tokens")?,
                count(usage, "output_tokens")?,
            )?;
            found.add(model.or(turn_model.as_deref()).ok_or("no model")?, numbers)?;
        }
    }
    Ok(found)
}

/// `session-state/<session>/events.jsonl`; a Subagent's calls are in it too.
pub fn copilot(home: &HostHome, session: &SessionRef, window: Window) -> Result<Found, Unknown> {
    let file = agent_home(home, "COPILOT_HOME", ".copilot")
        .join("session-state")
        .join(safe_id(&session.id)?)
        .join("events.jsonl");
    let mut found = Found::default();
    let mut seen = HashSet::new();
    for line in lines_in(&file, window, &["\"session.usage_record\""], timestamp)? {
        if line["type"] != "session.usage_record" {
            continue;
        }
        let usage = &line["data"]["usage"];
        if !seen.insert(text(usage, "/accounting/usageId").ok_or("no usage id")?.to_string()) {
            continue;
        }
        let numbers = split_input(
            count(usage, "inputTokens")?,
            count_or_0(usage, "cacheWriteTokens")?,
            count_or_0(usage, "cacheReadTokens")?,
            count(usage, "outputTokens")?,
        )?;
        found.add(text(usage, "/model").ok_or("no model")?, numbers)?;
    }
    Ok(found)
}

/// `sessions/<folder>/<time>_<start of the id>.jsonl`, each Subagent's own in
/// `subagents/` beside it, named by the result of the call that ran it. The
/// model asked for can be a router, so each reply says which one served it.
pub fn lumo(home: &HostHome, session: &SessionRef, window: Window) -> Result<Found, Unknown> {
    let root = agent_home(home, "LUMO_HOME", ".lumo").join("sessions");
    let files: Vec<PathBuf> = entries(&root).into_iter().flat_map(|d| entries(&d)).collect();
    let mains = lumo_files(&files, safe_id(&session.id)?)?;
    if mains.is_empty() {
        return Err("the session file is not there".into());
    }
    let mut found = Found::default();
    for main in mains {
        let beside = main.parent().map(|d| entries(&d.join("subagents"))).unwrap_or_default();
        let mut seen = HashSet::from([session.id.clone()]);
        let mut open = vec![main];
        let mut all_named = true;
        while let Some(file) = open.pop() {
            let head = first_line(&file).ok_or("no header")?;
            let mut calls = HashSet::new();
            for line in lines_in(&file, window, &["\"assistant\"", "\"tool_result\""], |v| v.get("ts")?.as_i64())? {
                if line["kind"] == "tool_result" {
                    let traces = line.pointer("/body/traces").and_then(Value::as_array).filter(|t| !t.is_empty());
                    let Some(traces) = traces else { continue };
                    calls.remove(text(&line, "/body/call_id").unwrap_or_default());
                    for trace in traces {
                        let id = safe_id(text(trace, "/session_id").ok_or("a Subagent without an id")?)?;
                        if seen.insert(id.to_string()) {
                            let own = lumo_files(&beside, id)?;
                            if own.is_empty() {
                                return Err("a Subagent's file is missing".into());
                            }
                            open.extend(own);
                        }
                    }
                }
                if line["kind"] != "assistant" {
                    continue;
                }
                for call in line.pointer("/body/tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    if text(call, "/name").is_some_and(|n| n.starts_with("agent__")) {
                        calls.insert(text(call, "/id").unwrap_or_default().to_string());
                    }
                }
                // A reply cut short by a cancel has none.
                let Some(usage) = line.pointer("/body/usage").filter(|u| u.is_object()) else { continue };
                let model = text(&line, "/body/served_by").or(text(&head, "/body/model")).ok_or("no model")?;
                let numbers = split_input(
                    count(usage, "prompt_tokens")?,
                    0,
                    count_or_0(usage, "cached_tokens")?,
                    count(usage, "completion_tokens")?,
                )?;
                found.add(model, numbers)?;
            }
            all_named &= calls.is_empty();
        }
        // A Subagent that was cut short is named nowhere. One that began in
        // this Turn may be it.
        let unnamed = |file: &PathBuf| {
            first_line(file).is_none_or(|head| {
                head["ts"].as_i64().is_none_or(|t| window.has(t))
                    && text(&head, "/body/session_id").is_none_or(|id| !seen.contains(id))
            })
        };
        if !all_named && beside.iter().any(unnamed) {
            return Err("a Subagent nobody names".into());
        }
    }
    Ok(found)
}

/// The files of one session among `files`.
fn lumo_files(files: &[PathBuf], id: &str) -> Result<Vec<PathBuf>, Unknown> {
    let end = format!("_{}.jsonl", id.get(..8).ok_or("unusual session id")?);
    let own = |f: &&PathBuf| {
        named(f).ends_with(&end) && first_line(f).is_some_and(|h| text(&h, "/body/session_id") == Some(id))
    };
    Ok(files.iter().filter(own).cloned().collect())
}

/// `projects/<folder>/chats/<session>.jsonl`. Its `ui_telemetry` lines cover
/// Subagents too; what the assistant lines and Subagent files say repeats it.
pub fn qwen(home: &HostHome, session: &SessionRef, window: Window) -> Result<Found, Unknown> {
    let id = safe_id(&session.id)?;
    let file = match transcript(session, |p| {
        named(p) == format!("{id}.jsonl") && p.parent().is_some_and(|d| named(d) == "chats")
    }) {
        Some(file) => file,
        None => under_any(&home.home.join(".qwen/projects"), &format!("chats/{id}.jsonl"))?,
    };
    let mut found = Found::default();
    let mut seen = HashSet::new();
    for line in lines_in(&file, window, &["qwen-code.api_response"], timestamp)? {
        let event = &line["systemPayload"]["uiEvent"];
        if event["event.name"] != "qwen-code.api_response" {
            continue;
        }
        let id = text(event, "/execution_id").or(text(&line, "/uuid")).ok_or("no id")?;
        if !seen.insert(id.to_string()) {
            continue;
        }
        let input = count(event, "input_token_count")?;
        let answer = count(event, "output_token_count")?;
        let thoughts = count_or_0(event, "thoughts_token_count")?;
        let total = count_or_0(event, "total_token_count")?;
        if input + answer + thoughts + total == 0 {
            return Err("a model call with no counts".into());
        }
        // Whether the output includes the thoughts depends on the provider;
        // the total tells.
        let output = match total - input {
            _ if thoughts == 0 && total == 0 => answer,
            rest if (answer..=answer + thoughts).contains(&rest) => rest,
            _ => return Err("the total does not fit its parts".into()),
        };
        let numbers = split_input(input, 0, count_or_0(event, "cached_content_token_count")?, output)?;
        found.add(text(event, "/model").ok_or("no model")?, numbers)?;
    }
    Ok(found)
}

/// `sessions/<folder>/<session>/agents/<agent>/wire.jsonl`: `main`, and one
/// folder per Subagent.
pub fn kimi(home: &HostHome, session: &SessionRef, window: Window) -> Result<Found, Unknown> {
    let root = agent_home(home, "KIMI_CODE_HOME", ".kimi-code").join("sessions");
    let agents = under_any(&root, &format!("{}/agents", safe_id(&session.id)?))?;
    if !agents.join("main/wire.jsonl").exists() {
        return Err("the session file is not there".into());
    }
    let mut found = Found::default();
    for file in entries(&agents).into_iter().map(|d| d.join("wire.jsonl")).filter(|f| f.exists()) {
        for line in lines_in(&file, window, &["\"usage.record\""], |v| v.get("time")?.as_i64())? {
            // `prediction`: a guess at the user's next prompt, not the Turn's.
            if line["type"] != "usage.record" || line["usageScope"] == "prediction" {
                continue;
            }
            let usage = &line["usage"];
            let numbers = [
                count(usage, "inputOther")?,
                count_or_0(usage, "inputCacheCreation")?,
                count_or_0(usage, "inputCacheRead")?,
                count(usage, "output")?,
            ];
            found.add(text(&line, "/model").ok_or("no model")?, numbers)?;
        }
    }
    Ok(found)
}

/// `sessions/<folder>/<session>/updates.jsonl`: one `turn_completed` per
/// prompt, Subagents included. It can come minutes after the `Stop` hook and
/// its time has whole seconds, so prompts are matched by id, not by time.
pub fn grok(home: &HostHome, session: &SessionRef) -> Result<Found, Unknown> {
    let id = safe_id(&session.id)?;
    if session.prompts.is_empty() {
        return Err("no prompt id".into());
    }
    let root = agent_home(home, "GROK_HOME", ".grok").join("sessions");
    let file = under_any(&root, &format!("{id}/updates.jsonl"))?;
    let always = Window { since: i64::MIN / 2, until: None };
    let mut found = Found::default();
    let mut open: HashSet<&str> = session.prompts.iter().map(String::as_str).collect();
    for line in lines_in(&file, always, &["\"turn_completed\""], |_| Some(0))? {
        let update = &line["params"]["update"];
        if update["sessionUpdate"] != "turn_completed" || text(&line, "/params/sessionId") != Some(id) {
            continue;
        }
        if !open.remove(text(update, "/prompt_id").unwrap_or_default()) {
            continue;
        }
        let usage = &update["usage"];
        if usage["usageIsIncomplete"] == true || count(usage, "modelCalls")? == 0 {
            return Err("the Agent's own count is not complete".into());
        }
        let models = usage["modelUsage"].as_object().filter(|m| !m.is_empty()).ok_or("no models")?;
        for (model, usage) in models {
            let numbers = split_input(
                count(usage, "inputTokens")?,
                count_or_0(usage, "cacheCreationTokens")?,
                count_or_0(usage, "cachedReadTokens")?,
                count(usage, "outputTokens")?,
            )?;
            found.add(model, numbers)?;
        }
    }
    if open.is_empty() { Ok(found) } else { Err("a prompt's usage is not there yet".into()) }
}
