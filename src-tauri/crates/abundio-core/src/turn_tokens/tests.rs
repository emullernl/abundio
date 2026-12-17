//! Each Agent's reader against `fixtures/turn_tokens`: for Claude Code,
//! Copilot, Lumo, Vibe, Antigravity and OpenCode real sessions recorded in
//! December 2026 with every text removed and ids renamed. Codex, Qwen Code,
//! Kimi Code and Grok Build records are written after their source code.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;

use super::jsonl::rfc3339;
use super::*;

const NOW: i64 = 1_800_000_000_000;

/// A home folder of its own, with one of the recorded ones copied in.
fn home(recorded: &str) -> TempDir {
    fn copy(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for e in fs::read_dir(from).unwrap().flatten() {
            let to = to.join(e.file_name());
            if e.path().is_dir() { copy(&e.path(), &to) } else { fs::copy(e.path(), to).map(drop).unwrap() }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    if !recorded.is_empty() {
        copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/fixtures/turn_tokens").join(recorded), dir.path());
    }
    dir
}

fn lines(path: impl AsRef<Path>, all: &[Value]) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, all.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
}

fn append(path: impl AsRef<Path>, text: &str) {
    let path = path.as_ref();
    fs::write(path, fs::read_to_string(path).unwrap() + text).unwrap();
}

fn session(agent: &str, id: &str) -> SessionRef {
    SessionRef { agent: agent.into(), id: id.into(), transcript: None, subagents: vec![], prompts: vec![] }
}

fn at(time: &str) -> i64 {
    rfc3339(&format!("2026-01-05T{time}Z")).unwrap()
}

/// `(model, [input, cache write, cache read, output])`, largest first.
type Models = Vec<(String, [i64; 4])>;

fn ask(dir: &TempDir, ask: Ask) -> Result<Option<Models>, Unknown> {
    let home = HostHome::with_vars(dir.path().to_path_buf(), &[]);
    let found = parse_answer(&answer(&ask, &home, NOW)?)?;
    Ok(found.map(|all| {
        all.into_iter().map(|m| (m.model, [m.input, m.cache_write, m.cache_read, m.output])).collect()
    }))
}

fn read(dir: &TempDir, session: &SessionRef, since: i64, until: Option<i64>) -> Result<Option<Models>, Unknown> {
    let until_ago = until.map(|u| NOW - u);
    ask(dir, Ask::Read { session: session.clone(), since_ago: NOW - since, until_ago, mark: None, until_mark: None })
}

fn used(all: &[(&str, [i64; 4])]) -> Result<Option<Models>, Unknown> {
    Ok(Some(all.iter().map(|(m, n)| (m.to_string(), *n)).collect()))
}

// ── Claude Code ──

fn claude_session(dir: &TempDir) -> (SessionRef, PathBuf) {
    let file = dir.path().join("projects/-w/session-1.jsonl");
    (SessionRef { transcript: Some(file.to_str().unwrap().into()), ..session("claude", "session-1") }, file)
}

const CLAUDE: &[(&str, [i64; 4])] =
    &[("claude-opus-5-5", [8, 65165, 257303, 3598]), ("claude-haiku-5-5", [16, 59125, 73685, 5611])];

#[test]
fn claude_counts_each_message_once_and_its_subagents_by_their_own_model() {
    let dir = home("claude");
    let (s, _) = claude_session(&dir);
    assert_eq!(read(&dir, &s, at("10:00:00"), None), used(CLAUDE));
}

#[test]
fn claude_takes_the_last_usage_of_a_message() {
    let dir = home("");
    let (s, main) = claude_session(&dir);
    let reply = |output: i64| {
        json!({"type": "assistant", "timestamp": "2026-01-05T12:00:02Z",
            "message": {"id": "m-1", "model": "m", "usage": {"input_tokens": 5, "output_tokens": output}}})
    };
    lines(&main, &[reply(1), reply(90)]);
    assert_eq!(read(&dir, &s, at("12:00:00"), None), used(&[("m", [5, 0, 0, 90])]));
}

#[test]
fn claude_counts_only_the_turns_own_time() {
    let dir = home("claude");
    let (s, _) = claude_session(&dir);
    // The first reply only; it is written as two lines.
    let first = read(&dir, &s, at("10:00:00"), Some(at("10:00:24")));
    assert_eq!(first, used(&[("claude-opus-5-5", [2, 56002, 20825, 266])]));
    assert_eq!(read(&dir, &s, at("11:00:00"), None), Ok(None), "no records is not zero tokens");
}

#[test]
fn claude_counts_a_compaction_with_the_model_it_was_asked_of() {
    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    let calls = main.with_extension("").join("subagents/model-calls/calls.jsonl.record");
    fs::create_dir_all(calls.parent().unwrap()).unwrap();
    fs::rename(home("claude-compacted").keep().join("calls.jsonl.record"), &calls).unwrap();
    // It was asked before this time, and answered after.
    let late = read(&dir, &s, at("10:00:49.500"), Some(at("10:00:50.500"))).unwrap().unwrap();
    assert_eq!(late[0], ("claude-opus-5-5".into(), [20137, 1076, 311438, 8204]));
}

#[test]
fn claude_skips_its_copies_of_requests() {
    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    // Claude Code 2.1.335 and later: a copy of what it sent, with no time.
    let blob = json!({"type": "api-request-blob", "sessionId": "session-1", "hash": "6fc4",
        "message": {"role": "assistant", "content": [{"type": "text", "text": "Copying it in."}]}});
    append(&main, &format!("{blob}\n"));
    assert_eq!(read(&dir, &s, at("10:00:00"), None), used(CLAUDE));
}

#[test]
fn claude_is_unknown_without_a_subagents_file() {
    let dir = home("claude");
    let (mut s, main) = claude_session(&dir);
    s.subagents = vec![SubagentRef { id: "sub1".into() }];
    assert!(read(&dir, &s, at("10:00:00"), None).is_ok());
    fs::remove_file(main.with_extension("").join("subagents/agent-sub1.jsonl")).unwrap();
    assert!(read(&dir, &s, at("10:00:00"), None).is_err());
}

#[test]
fn claude_is_unknown_when_a_record_cannot_be_read() {
    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    append(&main, "{\"type\":\"assistant\",\"timestamp\":\"2026-01-05T10:0\n");
    assert!(read(&dir, &s, at("10:00:00"), None).is_err(), "a broken line");

    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    append(&main, "{\"type\":\"assistant\",\"timestamp\":\"2026-01-05T10:0");
    assert_eq!(read(&dir, &s, at("10:00:00"), None), used(CLAUDE), "a line still being written");

    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    fs::write(&main, fs::read_to_string(&main).unwrap().replace("output_tokens", "tokens_out")).unwrap();
    assert!(read(&dir, &s, at("10:00:00"), None).is_err(), "a changed format");
}

#[test]
fn claude_counts_what_a_cancelled_turn_saved_and_skips_its_own_words() {
    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    let usage = json!({"input_tokens": 0, "output_tokens": 0});
    let words = json!({"type": "assistant", "timestamp": "2026-01-05T12:00:03Z",
        "message": {"id": "m-x", "model": "<synthetic>", "usage": usage}});
    append(&main, &format!("{words}\n"));
    assert_eq!(read(&dir, &s, at("12:00:00"), None), Ok(None));
    let reply = json!({"type": "assistant", "timestamp": "2026-01-05T12:00:02Z",
        "message": {"id": "m-y", "model": "m", "usage": {"input_tokens": 5, "output_tokens": 1}}});
    append(&main, &format!("{reply}\n"));
    assert_eq!(read(&dir, &s, at("12:00:00"), None), used(&[("m", [5, 0, 0, 1])]));
}

#[test]
fn a_long_file_is_read_from_its_end() {
    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    let early = json!({"type": "user", "timestamp": "2026-01-04T10:00:00Z", "pad": "x".repeat(2000)});
    let broken = "{\"type\":\"assistant\", broken\n";
    let text = format!("{broken}{}{}", format!("{early}\n").repeat(1500), fs::read_to_string(&main).unwrap());
    fs::write(&main, &text).unwrap();
    assert!(text.len() > 3_000_000);
    assert_eq!(read(&dir, &s, at("10:00:00"), None), used(CLAUDE));
}

#[test]
fn a_hook_cannot_name_any_file() {
    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    let elsewhere = dir.path().join("session-1.jsonl");
    fs::copy(&main, &elsewhere).unwrap();
    let up = format!("{}/projects/-w/../-w/session-1.jsonl", dir.path().display());
    let other = format!("{}/projects/-w/session-2.jsonl", dir.path().display());
    for path in [elsewhere.to_str().unwrap(), &up, &other, "//server/projects/-w/session-1.jsonl",
        "\\\\server\\projects\\-w\\session-1.jsonl", "projects/-w/session-1.jsonl"]
    {
        let s = SessionRef { transcript: Some(path.into()), ..s.clone() };
        assert!(read(&dir, &s, at("10:00:00"), None).is_err(), "{path}");
    }
    let s = SessionRef { id: "../../x".into(), ..session("copilot", "") };
    assert!(read(&dir, &s, at("10:00:00"), None).is_err());
}

#[cfg(unix)]
#[test]
fn a_link_is_not_followed() {
    let dir = home("claude");
    let (s, main) = claude_session(&dir);
    let moved = dir.path().join("elsewhere.jsonl");
    fs::rename(&main, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &main).unwrap();
    assert!(read(&dir, &s, at("10:00:00"), None).is_err());
}

// ── Copilot ──

#[test]
fn copilot_takes_the_cached_tokens_out_of_its_input() {
    let dir = home("copilot");
    let s = session("copilot", "session-1");
    let first = read(&dir, &s, at("10:00:07"), Some(at("10:00:30")));
    assert_eq!(first, used(&[("claude-sonnet-5.5", [4, 34576, 0, 14])]));
    // Two Subagents, in the same file.
    let second = read(&dir, &s, at("10:00:34"), Some(at("10:42:42")));
    assert_eq!(second, used(&[("gpt-6-luna", [24, 30623, 71510, 815])]));
}

#[test]
fn copilot_counts_a_repeated_record_once() {
    let dir = home("copilot");
    let file = dir.path().join(".copilot/session-state/session-1/events.jsonl");
    let text = fs::read_to_string(&file).unwrap();
    append(&file, &text);
    let first = read(&dir, &session("copilot", "session-1"), at("10:00:07"), Some(at("10:00:30")));
    assert_eq!(first, used(&[("claude-sonnet-5.5", [4, 34576, 0, 14])]));
}

// ── Lumo ──

#[test]
fn lumo_names_the_model_that_served_each_reply() {
    let dir = home("lumo");
    let s = session("lumo", "abcdef12-0000-4000-8000-000000000000");
    let turn = read(&dir, &s, 1767607238377, Some(1767639464361));
    assert_eq!(
        turn,
        used(&[
            ("nvidia/nemotron-3.5-super-vl:free", [6621, 0, 0, 124]),
            ("nvidia/nemotron-3.5-lightning:free", [2118, 0, 4224, 213]),
        ])
    );
    // Another session with the same first eight characters.
    assert!(read(&dir, &session("lumo", "abcdef12-1111"), 1767607238377, None).is_err());
}

/// As Lumo 0.6.7 writes a Subagent, with the text removed.
#[test]
fn a_lumo_subagent_is_counted_by_the_name_its_call_gives() {
    const SUB: &str = "8a848735-1be4-4823-91a5-06817254cdb3";
    let reply = |seq: i64, ts: i64, model: &str, n: [i64; 3], calls: Value| {
        json!({"seq": seq, "ts": ts, "kind": "assistant", "body": {"served_by": model, "tool_calls": calls,
            "usage": {"prompt_tokens": n[0], "cached_tokens": n[1], "completion_tokens": n[2]}}})
    };
    let head = |ts: i64, id: &str| {
        json!({"seq": 0, "ts": ts, "kind": "session", "body": {"session_id": id, "model": "openrouter/free"}})
    };
    let id = "9806e306-e437-4edd-8df2-96a09e1743af";
    let s = session("lumo", id);
    let call = json!([{"id": "call-1", "name": "agent__explore"}]);
    let run = |result: Option<Value>, sub_at: Option<i64>| {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(".lumo/sessions/w");
        let mut main = vec![head(1000, id), reply(1, 5000, "a", [6107, 4336, 234], call.clone())];
        main.extend(result.map(|body| json!({"seq": 2, "ts": 7000, "kind": "tool_result", "body": body})));
        main.push(reply(3, 8000, "a", [6205, 4336, 25], json!([])));
        lines(folder.join("1000_9806e306.jsonl"), &main);
        if let Some(at) = sub_at {
            let sub = [head(at, SUB), reply(1, at + 1, "b", [2970, 0, 49], json!([]))];
            lines(folder.join("subagents/6000_8a848735.jsonl"), &sub);
        }
        read(&dir, &s, 4000, Some(9000))
    };
    let named = json!({"call_id": "call-1", "traces": [{"session_id": SUB}]});
    let refused = json!({"call_id": "call-1", "is_error": true, "traces": []});
    let own = ("a", [3640, 0, 8672, 259]);
    assert_eq!(run(Some(named.clone()), Some(6000)), used(&[own, ("b", [2970, 0, 0, 49])]));
    assert!(run(Some(named), None).is_err(), "its file is gone");
    assert!(run(None, Some(6000)).is_err(), "cancelled while it ran");
    assert_eq!(run(Some(refused), Some(2000)), used(&[own]), "never ran; the file is an earlier Turn's");
}

// ── Codex ──

fn codex_record(time: &str, id: &str, model: Option<&str>, n: [i64; 4]) -> Value {
    let [input, cached, write, output] = n;
    let mut payload = json!({"thread_id": "t", "response_id": id, "usage": {"input_tokens": input,
        "cached_input_tokens": cached, "cache_write_input_tokens": write, "output_tokens": output,
        "reasoning_output_tokens": 1, "total_tokens": input + output}});
    if let Some(m) = model {
        payload["model"] = m.into();
    }
    json!({"timestamp": format!("2026-01-05T{time}Z"), "type": "token_usage_record", "payload": payload})
}

fn codex_meta(id: &str, root: &str, parent: Option<&str>) -> Value {
    let mut payload = json!({"id": id, "session_id": root});
    if let Some(p) = parent {
        payload["parent_thread_id"] = p.into();
    }
    json!({"timestamp": "2026-01-05T09:00:00Z", "type": "session_meta", "payload": payload})
}

#[test]
fn codex_adds_its_subagents_threads_and_command_checks() {
    let dir = home("");
    let day = dir.path().join("sessions/2026/01/05");
    let main = day.join("rollout-2026-01-05T09-00-00-main.jsonl");
    lines(
        &main,
        &[
            codex_meta("main", "main", None),
            codex_record("09:30:00", "r0", Some("gpt-a"), [999, 0, 0, 9]),
            json!({"timestamp": "2026-01-05T09:59:59Z", "type": "turn_context", "payload": {"model": "gpt-old"}}),
            codex_record("10:00:05", "r1", Some("gpt-a"), [100, 40, 10, 7]),
            codex_record("10:00:05", "r1", Some("gpt-a"), [100, 40, 10, 7]),
            // Before 0.174 a record did not name its model.
            codex_record("10:00:06", "r2", None, [50, 0, 0, 5]),
            json!({"timestamp": "2026-01-05T10:00:07Z", "type": "event_msg", "payload": {"type": "token_count"}}),
            json!({"timestamp": "2026-01-05T10:00:08Z", "type": "event_msg", "payload": {
                "type": "raw_response_completed", "response_id": "g1", "guardian": {"model": "gpt-guard"},
                "token_usage": {"input_tokens": 20, "cached_input_tokens": 0, "output_tokens": 2}}}),
        ],
    );
    // The Subagent began the day before.
    let child = dir.path().join("sessions/2026/01/04/rollout-2026-01-04T23-00-00-child.jsonl");
    lines(
        &child,
        &[codex_meta("child", "main", Some("main")), codex_record("10:00:06", "c1", Some("gpt-a"), [30, 0, 0, 3])],
    );
    // Days before the session began are not looked at: there can be thousands.
    lines(
        dir.path().join("sessions/2025/12/31/rollout-x-old.jsonl"),
        &[codex_meta("old", "main", Some("main")), codex_record("10:00:06", "o1", Some("gpt-a"), [5000, 0, 0, 5])],
    );
    // A fork has the same root but is the user's own, and so is another session.
    lines(
        day.join("rollout-x-fork.jsonl"),
        &[codex_meta("fork", "main", None), codex_record("10:00:06", "f1", Some("gpt-a"), [7000, 0, 0, 7])],
    );
    let s = SessionRef {
        transcript: Some(main.to_str().unwrap().into()),
        subagents: vec![SubagentRef { id: "child".into() }],
        ..session("codex", "main")
    };
    assert_eq!(
        read(&dir, &s, at("10:00:00"), None),
        used(&[("gpt-a", [80, 10, 40, 10]), ("gpt-old", [50, 0, 0, 5]), ("gpt-guard", [20, 0, 0, 2])])
    );
    fs::remove_file(child).unwrap();
    assert!(read(&dir, &s, at("10:00:00"), None).is_err(), "the Subagent's file is gone");
}

// ── Qwen Code ──

#[test]
fn qwen_tells_from_the_total_whether_output_has_the_thoughts() {
    let dir = home("");
    let event = |id: &str, n: [i64; 5]| {
        json!({"type": "system", "subtype": "ui_telemetry", "timestamp": "2026-01-05T10:00:05Z", "uuid": id,
            "systemPayload": {"uiEvent": {"event.name": "qwen-code.api_response", "execution_id": id, "model": "qwen",
            "input_token_count": n[0], "cached_content_token_count": n[1], "output_token_count": n[2],
            "thoughts_token_count": n[3], "total_token_count": n[4]}}})
    };
    let file = dir.path().join(".qwen/projects/w/chats/s1.jsonl");
    let with = event("a", [100, 30, 20, 5, 120]);
    let without = event("b", [10, 0, 20, 5, 35]);
    // The same call as an assistant line.
    let again = json!({"type": "assistant", "timestamp": "2026-01-05T10:00:05Z", "usageMetadata": {"promptTokenCount": 100}});
    lines(&file, &[with.clone(), with, without, again]);
    let s = session("qwen", "s1");
    assert_eq!(read(&dir, &s, at("10:00:00"), None), used(&[("qwen", [80, 0, 30, 45])]));
    append(&file, &format!("{}\n", event("c", [0; 5])));
    assert!(read(&dir, &s, at("10:00:00"), None).is_err(), "the provider gave no counts");
    for odd in [[100, 0, 20, 500, 0], [100, 0, 20, 5, 150]] {
        lines(&file, &[event("d", odd)]);
        assert!(read(&dir, &s, at("10:00:00"), None).is_err(), "{odd:?}: thoughts that are in neither");
    }
}

// ── Kimi Code ──

#[test]
fn kimi_adds_every_agent_of_the_session_but_no_guesses() {
    let dir = home("");
    let record = |scope: &str, n: i64| {
        json!({"type": "usage.record", "usageScope": scope, "model": "kimi-k3", "time": at("10:00:05"),
            "usage": {"inputOther": n, "output": 2, "inputCacheRead": 30, "inputCacheCreation": 4}})
    };
    let agents = dir.path().join(".kimi-code/sessions/wd_1/session_1/agents");
    let head = json!({"type": "metadata", "protocol_version": "1.5"});
    let step = json!({"type": "step.end", "time": at("10:00:05"), "usage": {"inputOther": 10}});
    lines(agents.join("main/wire.jsonl"), &[head.clone(), record("turn", 10), step, record("prediction", 500)]);
    lines(agents.join("agent-1/wire.jsonl"), &[head, record("turn", 1), record("session", 100)]);
    let s = session("kimi", "session_1");
    assert_eq!(read(&dir, &s, at("10:00:00"), None), used(&[("kimi-k3", [111, 12, 90, 6])]));
    fs::remove_dir_all(agents.join("main")).unwrap();
    assert!(read(&dir, &s, at("10:00:00"), None).is_err());
}

// ── Grok Build ──

#[test]
fn grok_waits_for_each_prompts_own_total() {
    let dir = home("");
    let done = |prompt: &str, more: Value| {
        let mut usage = json!({"inputTokens": 100, "outputTokens": 9, "cachedReadTokens": 60, "modelCalls": 2,
            "modelUsage": {"grok-5": {"inputTokens": 100, "outputTokens": 9, "cachedReadTokens": 60, "cacheCreationTokens": 10}}});
        usage.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!({"timestamp": 1767607205, "method": "_x.ai/session/update", "params": {"sessionId": "s1",
            "update": {"sessionUpdate": "turn_completed", "prompt_id": prompt, "usage": usage}}})
    };
    let file = dir.path().join(".grok/sessions/w/s1/updates.jsonl");
    lines(&file, &[done("p1", json!({})), done("p3", json!({"usageIsIncomplete": true}))]);
    let s = |prompts: &[&str]| SessionRef {
        prompts: prompts.iter().map(|p| p.to_string()).collect(),
        ..session("grok", "s1")
    };
    assert_eq!(read(&dir, &s(&["p1"]), 0, None), used(&[("grok-5", [30, 10, 60, 9])]));
    assert!(read(&dir, &s(&["p1", "p2"]), 0, None).is_err(), "p2 is not there yet");
    assert!(read(&dir, &s(&["p3"]), 0, None).is_err(), "Grok says it is incomplete");
    assert!(read(&dir, &s(&[]), 0, None).is_err());
}

// ── Databases ──

fn recorded_rows(agent: &str) -> Vec<Value> {
    let all: Value = serde_json::from_str(include_str!("../fixtures/turn_tokens/databases.json")).unwrap();
    all[agent].as_array().unwrap().clone()
}

fn opencode_db(dir: &TempDir) -> Connection {
    let file = dir.path().join(".local/share/opencode/opencode.db");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let db = Connection::open(file).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE session_v2 (id TEXT PRIMARY KEY, parent_id TEXT);
         CREATE TABLE session_message (session_id TEXT, type TEXT, time_created INTEGER, data TEXT);
         INSERT INTO session_v2 VALUES ('ses_1', NULL), ('ses_2', 'ses_1'), ('ses_3', NULL);",
    )
    .unwrap();
    for row in recorded_rows("opencode") {
        add_message(&db, row["session"].as_str().unwrap(), row["at"].as_i64().unwrap(), &row["data"]);
    }
    db
}

fn add_message(db: &Connection, session: &str, at: i64, data: &Value) {
    db.execute("INSERT INTO session_message VALUES (?1, 'assistant', ?2, ?3)", (session, at, data.to_string())).unwrap();
}

#[test]
fn opencode_counts_thinking_as_output_and_child_sessions() {
    let dir = home("");
    // Still open, as OpenCode has it: its last writes are not in the file yet.
    let db = opencode_db(&dir);
    let s = session("opencode", "ses_1");
    let first = read(&dir, &s, 1767607200000, Some(1767607280000));
    assert_eq!(first, used(&[("deepseek-v4.1-flash-free", [17322, 0, 5248, 124])]));
    // A reply that failed has no counts; the child session is counted.
    let rest = read(&dir, &s, 1767607300000, None);
    assert_eq!(rest, used(&[("deepseek-v4.1-flash-free", [8909, 0, 25216, 314])]));
    add_message(&db, "ses_2", 1767607390000, &json!({"model": {"id": "m"}}));
    assert!(read(&dir, &s, 1767607300000, None).is_err(), "a reply still being written");
    assert!(read(&dir, &session("opencode", "ses_3"), 0, None) == Ok(None));
}

#[test]
fn an_opencode_call_belongs_to_the_turn_it_was_done_in() {
    let dir = home("");
    let db = opencode_db(&dir);
    // Begun a moment before the hook that says the Turn began arrived.
    let done = json!({"model": {"id": "m"}, "time": {"created": 990, "completed": 1600},
        "tokens": {"input": 7, "output": 2, "cache": {"read": 0, "write": 0}}});
    add_message(&db, "ses_3", 990, &done);
    let s = session("opencode", "ses_3");
    assert_eq!(read(&dir, &s, 1000, None), used(&[("m", [7, 0, 0, 2])]));
    assert_eq!(read(&dir, &s, 0, Some(1000)), Ok(None));
}

#[test]
fn a_locked_database_is_waited_for_or_unknown_but_never_changed() {
    let dir = home("");
    let db = opencode_db(&dir);
    db.execute_batch("PRAGMA journal_mode = DELETE; BEGIN EXCLUSIVE;").unwrap();
    assert!(read(&dir, &session("opencode", "ses_1"), 0, None).is_err());
    db.execute_batch("COMMIT;").unwrap();
    assert!(read(&dir, &session("opencode", "ses_1"), 0, None).is_ok());
}

#[test]
fn a_closed_database_is_read_without_leaving_files_beside_it() {
    let outer = tempfile::tempdir().unwrap();
    // Signs that mean something in a SQLite URI.
    let dir = tempfile::Builder::new().prefix("a b?#%20").tempdir_in(outer.path()).unwrap();
    drop(opencode_db(&dir));
    let folder = dir.path().join(".local/share/opencode");
    let files = || fs::read_dir(&folder).unwrap().count();
    assert_eq!(files(), 1);
    assert!(matches!(read(&dir, &session("opencode", "ses_1"), 0, None), Ok(Some(_))));
    assert_eq!(files(), 1);
}

fn varint(mut n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
    out
}

fn block(field: u64, data: &[u8]) -> Vec<u8> {
    [varint(field << 3 | 2), varint(data.len() as u64), data.to_vec()].concat()
}

/// A `gen_metadata` row as Antigravity writes it.
fn agy_row(row: &Value) -> Vec<u8> {
    let usage = row["usage"].as_object().unwrap();
    let usage: Vec<u8> = usage
        .iter()
        .flat_map(|(n, v)| [varint(n.parse::<u64>().unwrap() << 3), varint(v.as_u64().unwrap())].concat())
        .collect();
    block(1, &[block(4, &usage), block(19, row["model"].as_str().unwrap().as_bytes())].concat())
}

fn agy_db(dir: &TempDir, id: &str, root: &str) -> Connection {
    let file = dir.path().join(format!(".gemini/antigravity-cli/conversations/{id}.db"));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let db = Connection::open(file).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);
         CREATE TABLE trajectory_metadata_blob (id TEXT, data BLOB);",
    )
    .unwrap();
    db.execute("INSERT INTO trajectory_metadata_blob VALUES ('main', ?1)", [block(3, root.as_bytes())]).unwrap();
    db
}

fn agy_add(db: &Connection, rows: &[Value]) {
    for row in rows {
        db.execute("INSERT INTO gen_metadata VALUES ((SELECT COUNT(*) FROM gen_metadata), ?1)", [agy_row(row)]).unwrap();
    }
}

fn mark(dir: &TempDir, s: &SessionRef) -> Value {
    answer(&Ask::Mark { session: s.clone() }, &HostHome::with_vars(dir.path().to_path_buf(), &[]), NOW).unwrap()
}

fn between(dir: &TempDir, s: &SessionRef, from: &Value, to: Option<&Value>) -> Result<Option<Models>, Unknown> {
    let (session, mark, until_mark) = (s.clone(), Some(from.clone()), to.cloned());
    ask(dir, Ask::Read { session, since_ago: 0, until_ago: None, mark, until_mark })
}

#[test]
fn antigravity_counts_the_rows_added_since_the_turns_start() {
    let dir = home("");
    let s = session("agy", "conv-main");
    let rows = recorded_rows("antigravity");
    let db = agy_db(&dir, "conv-main", "conv-main");
    agy_db(&dir, "conv-other", "conv-other");
    agy_add(&db, &rows[..3]);
    let start = mark(&dir, &s);
    assert_eq!(between(&dir, &s, &start, None), Ok(None));
    agy_add(&db, &rows[3..]);
    let turn = used(&[("gemini-4-hydrogen", [14619, 0, 10272, 177])]);
    assert_eq!(between(&dir, &s, &start, None), turn);

    // The next Turn begins, with a Subagent of its own.
    let end = mark(&dir, &s);
    agy_add(&db, &rows[..1]);
    agy_add(&agy_db(&dir, "conv-child", "conv-main"), &rows[2..3]);
    assert_eq!(between(&dir, &s, &start, Some(&end)), turn);
    assert_eq!(between(&dir, &s, &end, None), used(&[("gemini-4-hydrogen", [13821, 0, 9841, 226])]));

    // A conversation taken back to before the Turn.
    db.execute("DELETE FROM gen_metadata WHERE idx >= 1", []).unwrap();
    assert!(between(&dir, &s, &start, None).is_err());
}

#[test]
fn an_unreadable_antigravity_conversation_matters_only_when_it_was_written_to() {
    let dir = home("");
    let s = session("agy", "conv-main");
    let rows = recorded_rows("antigravity");
    let db = agy_db(&dir, "conv-main", "conv-main");
    let damaged = dir.path().join(".gemini/antigravity-cli/conversations/conv-old.db");
    fs::write(&damaged, "").unwrap();
    let start = mark(&dir, &s);
    assert_eq!(start, json!({"conv-main": 0, "conv-old": null}));
    agy_add(&db, &rows[..1]);
    let written = |at: i64| {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(at as u64);
        fs::File::options().write(true).open(&damaged).unwrap().set_modified(at).unwrap();
    };
    written(NOW + 100);
    assert!(between(&dir, &s, &start, None).is_err(), "it may be a Subagent of this Turn");
    written(NOW - 60_000);
    assert!(matches!(between(&dir, &s, &start, None), Ok(Some(_))));
    // Readable after all, and the Subagent's: how much it had is unknown.
    fs::remove_file(&damaged).unwrap();
    agy_add(&agy_db(&dir, "conv-old", "conv-main"), &rows[..1]);
    assert!(between(&dir, &s, &start, None).is_err());
}

#[test]
fn antigravity_is_unknown_when_the_output_does_not_add_up() {
    let dir = home("");
    let s = session("agy", "conv-main");
    let db = agy_db(&dir, "conv-main", "conv-main");
    let start = mark(&dir, &s);
    agy_add(&db, &[json!({"model": "m", "usage": {"2": 10, "3": 5, "9": 1, "10": 3}})]);
    assert!(between(&dir, &s, &start, None).is_err());
    db.execute("UPDATE gen_metadata SET data = x'0affff'", []).unwrap();
    assert!(between(&dir, &s, &start, None).is_err());
}

// ── Vibe ──

#[test]
fn vibe_counts_the_same_before_and_after_it_folds_its_journal() {
    let dir = home("vibe");
    let root = dir.path().join(".vibe/logs/session/unified");
    let s = session("vibe", "session-1");
    let before = json!({"session-1": [8499, 6912, 50]});
    let turn = used(&[("mistral-model", [5809, 0, 11520, 196])]);
    assert_eq!(between(&dir, &s, &before, None), turn);
    // The old journal stays where it is.
    let current = json!({"generation": "0000000000000044", "snapshot_sequence": 44});
    fs::write(root.join("session-1/CURRENT"), current.to_string()).unwrap();
    assert_eq!(between(&dir, &s, &before, None), turn);
    let end = mark(&dir, &s);
    assert_eq!(end, json!({"session-1": [25828, 18432, 246]}));
    assert_eq!(between(&dir, &s, &before, Some(&end)), turn);
    assert!(between(&dir, &s, &json!({"session-1": [99999, 0, 0]}), None).is_err(), "the total went back");
    assert_eq!(mark(&dir, &session("vibe", "not-there-yet")), json!({}));
}

#[test]
fn vibe_counts_subagents_but_not_forks() {
    let dir = home("vibe");
    let root = dir.path().join(".vibe/logs/session/unified");
    let s = session("vibe", "session-1");
    let start = mark(&dir, &s);
    for (id, key) in [("child", json!("key")), ("fork", Value::Null)] {
        for file in ["CURRENT", "generations/0000000000000014/projection-state.json"] {
            fs::create_dir_all(root.join(id).join(file).parent().unwrap()).unwrap();
            fs::copy(root.join("session-1").join(file), root.join(id).join(file)).unwrap();
        }
        let about = json!({"entry": {"metadata": {"parent_session_id": "session-1", "subagent_spawn_key": key}}});
        fs::write(root.join(id).join("listing-summary.json"), about.to_string()).unwrap();
    }
    assert_eq!(between(&dir, &s, &start, None), used(&[("mistral-model", [1587, 0, 6912, 50])]));
    lines(root.join("session-1/subagents-closed.jsonl"), &[json!({"child_session_id": "child"})]);
    assert!(between(&dir, &s, &start, None).is_ok());
    fs::remove_dir_all(root.join("child")).unwrap();
    assert!(between(&dir, &s, &start, None).is_err(), "its usage went with it");
}

#[test]
fn a_vibe_subagent_runs_its_parents_model_unless_it_has_a_type() {
    let dir = home("vibe");
    let root = dir.path().join(".vibe/logs/session/unified");
    let s = session("vibe", "session-1");
    let start = mark(&dir, &s);
    // As Vibe 3.2.4 writes a Subagent: no model, its usage in the journal.
    let child = root.join("child");
    let write = |path: PathBuf, value: Value| lines(path, &[value]);
    write(child.join("CURRENT"), json!({"generation": "0000000000000001", "snapshot_sequence": 1}));
    write(
        child.join("generations/0000000000000001/projection-state.json"),
        json!({"snapshot": {"session": {"tokenUsage": null}}}),
    );
    let about = json!({"active_model": null, "parent_session_id": "session-1", "subagent_spawn_key": "k"});
    write(child.join("listing-summary.json"), json!({"entry": {"metadata": about}}));
    let usage = json!({"input_tokens": 9627, "cached_input_tokens": 2304, "output_tokens": 3});
    write(
        child.join("journal/0000000000000002.jsonl"),
        json!({"type": "core_input", "sequence": 2, "payload": {"input": {"command": {"result": {"usage": usage}}}}}),
    );
    let parent_says = |agent_type: Value| {
        let children = json!({"c": {"child_session_id": "child", "agent_type": agent_type}});
        let state = root.join("session-1/generations/0000000000000014/runtime-state.json");
        write(state, json!({"subagents": {"children": children}}));
    };
    assert!(between(&dir, &s, &start, None).is_err(), "nothing says which model");
    parent_says(Value::Null);
    assert_eq!(between(&dir, &s, &start, None), used(&[("mistral-model", [7323, 0, 2304, 3])]));
    parent_says(json!("reviewer"));
    assert!(between(&dir, &s, &start, None).is_err(), "its type may name another model");
}

// ── Answers ──

#[test]
fn an_answer_from_a_container_is_checked() {
    let one = |model: &str, n: i64| json!({"model": model, "input": n, "cacheWrite": 0, "cacheRead": 0, "output": 1});
    assert_eq!(parse_answer(&json!([one("m", 5)])).unwrap().unwrap()[0].input, 5);
    let long = "x".repeat(300);
    for bad in [
        json!([]),
        json!("text"),
        json!([one("", 5)]),
        json!([one(&long, 5)]),
        json!([one("a\u{1b}[2J", 5)]),
        json!([one("m", -5)]),
        json!([one("m", i64::MAX)]),
        json!([one("m", 5), one("m", 6)]),
    ] {
        assert!(parse_answer(&bad).is_err(), "{bad}");
    }
}
