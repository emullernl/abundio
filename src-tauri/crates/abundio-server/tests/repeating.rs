//! ABUNDIO-58 (ADR-0103, ADR-0104): Repeating tasks on a real server, most
//! of the time with no app connected. The Agent is a script of the test's own
//! named `claude` that reports hooks as Claude Code does, never the real one.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use abundio_core::host_client::{HostClient, HostListener, HostProcess};
use serde_json::{json, Value};

const PROFILE: &str = "00000000-0000-0000-0000-000000000001";

/// Does what the first word of its prompt says, then what the test writes
/// into `do` (or, as a line for `abundio`, into `cli-<that word>`), and logs every start, reminder and answer of `abundio`.
const CLAUDE: &str = r#"#!/bin/bash
prompt=
while [ $# -gt 0 ]; do
  case "$1" in
    --resume) echo "resumed" >> "$FAKE_CLAUDE/log"; resumed=1; shift 2;;
    *) prompt=$1; shift;;
  esac
done
word=${prompt%%[^a-z]*}
me=${resumed:+resumed}
me=${me:-$word}
# What it lists as running at the end of a Turn; nothing: it sends no list.
tasks=
hook() {
  curl -s -m 5 -o /dev/null -X POST -H "X-Abundio-Token: $ABUNDIO_HOOK_TOKEN" --data "{\"session_id\":\"s-$$\"${tasks:+,\"background_tasks\":$tasks}}" \
    "http://127.0.0.1:$ABUNDIO_HOOK_PORT/hook?event=$1&agent=claude&pty=$ABUNDIO_PTY_ID"
}
report() { echo "said $(abundio task "$@" 2>&1)" >> "$FAKE_CLAUDE/log"; }
trap 'hook SessionEnd; exit 143' TERM
echo "start $word" >> "$FAKE_CLAUDE/log"
if [ -n "$prompt" ]; then
  hook UserPromptSubmit
  echo "this is $word"
  case "$prompt" in *"abundio task done --last"*) ;; *) echo "not told how to report" >> "$FAKE_CLAUDE/log";; esac
  case "$prompt" in *"abundio task wait"*) echo "told to wait" >> "$FAKE_CLAUDE/log";; esac
  case "$word" in
    done) report done "it is done"; hook Stop;;
    last) report done --last "nothing left"; hook Stop;;
    failed) report failed "no network"; hook Stop;;
    wait) report wait 3 "No open items"; hook Stop;;
    silent) tasks='[]'; hook Stop;;
    unlisted) hook Stop;;
    shell) tasks='[{"id":"b1","type":"shell","status":"running"}]'; hook Stop;;
    helper)
      hook Stop
      # One wait that times out, then one that is interrupted.
      (
        echo "waited $(abundio agent wait 'Claude 1' --timeout 3500 2>&1)" >> "$FAKE_CLAUDE/log"
        abundio agent wait 'Claude 1' --timeout 0 & wait=$!
        sleep 3; kill $wait; wait $wait; echo "interrupted" >> "$FAKE_CLAUDE/log"
      ) >/dev/null 2>&1 </dev/null & ;;
    crash) exit 3;;
    work) ;;
  esac
fi
while :; do
  # A line that comes in parts is kept until its end.
  if IFS= read -r -t 0.05 line; then
    line=$part$line; part=
    case "$line" in *"not reported this run"*) echo "reminded" >> "$FAKE_CLAUDE/log"; [ -n "$deaf" ] && continue; hook UserPromptSubmit; hook Stop;; esac
  else
    part=$part$line
  fi
  if mv "$FAKE_CLAUDE/do" "$FAKE_CLAUDE/doing" 2>/dev/null; then
    case "$(cat "$FAKE_CLAUDE/doing")" in
      ask) hook PermissionRequest;;
      deaf) deaf=1;;
      done) report done "late but done"; hook Stop;;
    esac
  fi
  if mv "$FAKE_CLAUDE/cli-$me" "$FAKE_CLAUDE/asked-$me" 2>/dev/null; then
    eval "abundio $(cat "$FAKE_CLAUDE/asked-$me")" > "$FAKE_CLAUDE/saying-$me" 2>&1 </dev/null
    mv "$FAKE_CLAUDE/saying-$me" "$FAKE_CLAUDE/said-$me"
    case "$(cat "$FAKE_CLAUDE/asked-$me")" in "task done"*) hook Stop;; esac
  fi
done
"#;

fn until<T>(what: &str, mut done: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = done() {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(40), "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct Deaf;
impl HostListener for Deaf {
    fn event(&self, _client: Option<&str>, _name: &str, _payload: Value) {}
    fn pty(&self, _client: &str, _pty_id: &str, _bytes: &[u8]) {}
    fn closed(&self, _why: &str) {}
}

struct App {
    client: Arc<HostClient>,
    _connection: HostProcess,
}

impl App {
    fn try_call(&self, command: &str, args: Value) -> Result<Value, String> {
        self.client.request("main", command, args, Some(Duration::from_secs(60))).map_err(|e| format!("{e:?}"))
    }
    fn call(&self, command: &str, args: Value) -> Value {
        self.try_call(command, args).unwrap_or_else(|e| panic!("{command}: {e}"))
    }
    fn act(&self, t: &Task, action: &str) -> Result<Value, String> {
        self.try_call("repeating_task_act", json!({ "workspaceId": t.workspace, "taskId": t.id, "action": action }))
    }
    fn task(&self, t: &Task) -> Value {
        let list = self.call("repeating_tasks_list", json!({ "profileId": PROFILE }));
        list.as_array().unwrap().iter().find(|x| x["id"] == t.id.as_str()).expect("the task").clone()
    }
    /// Its Runs, the oldest first.
    fn runs(&self, t: &Task) -> Vec<Value> {
        let runs = self.call("repeating_task_runs", json!({ "workspaceId": t.workspace, "taskId": t.id }));
        runs.as_array().unwrap().iter().rev().cloned().collect()
    }
    fn states(&self, t: &Task) -> Vec<String> {
        self.runs(t).iter().map(|r| r["state"].as_str().unwrap().to_string()).collect()
    }
    /// The last Run, once it is in `state`.
    fn run_in(&self, t: &Task, state: &str) -> Value {
        until(&format!("no {state} run: {:?}", self.runs(t)), || self.runs(t).pop().filter(|r| r["state"] == state))
    }
    fn notices(&self) -> Vec<String> {
        let list = self.call("repeating_notices_claim", json!({ "profileId": PROFILE }));
        list.as_array().unwrap().iter().map(|n| n["text"].as_str().unwrap().to_string()).collect()
    }
    /// The names of the Workspace's Tabs, and their panes.
    fn tabs(&self, workspace: &str) -> Vec<(String, Value)> {
        let tabs = self.call("tab_list", json!({ "workspaceId": workspace }));
        let pane = |t: &Value| serde_json::from_str(t["layoutJson"].as_str().unwrap()).unwrap();
        tabs.as_array().unwrap().iter().map(|t| (t["name"].as_str().unwrap().to_string(), pane(t))).collect()
    }
    fn flags(&self) -> usize {
        let list = self.call("agent_signals_list", json!({ "profileId": PROFILE }));
        list.as_array().unwrap().iter().filter(|s| s["flag"].is_object()).count()
    }
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Task {
    workspace: String,
    id: String,
}

struct Setup {
    // First: the server ends before its folders go.
    server: Option<Server>,
    dir: tempfile::TempDir,
    work: tempfile::TempDir,
}

impl Setup {
    fn new() -> Self {
        let (dir, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for d in [dir.path().join("home"), work.path().join("bin"), work.path().join("claude"), work.path().join("ws")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let bin = work.path().join("bin/claude");
        std::fs::write(&bin, CLAUDE).unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut s = Setup { server: None, dir, work };
        s.start();
        let app = s.app();
        let mut settings = app.call("host_settings_get", json!({}));
        settings["agentSwitches"] = json!({ "claude": true });
        settings["agentHooksEnabled"] = json!(false);
        settings["shellPath"] = json!("/bin/bash");
        app.call("host_settings_set", json!({ "settings": settings }));
        s
    }

    fn start(&mut self) {
        let mut server = Command::new(env!("CARGO_BIN_EXE_abundio-server"))
            .args(["run", "--data-dir"])
            .arg(self.dir.path())
            .env("HOME", self.dir.path().join("home"))
            .env("FAKE_CLAUDE", self.work.path().join("claude"))
            .env("ABUNDIO_TEST_REPEATING", "tick=100,quiet=2000,long=5000,turn_end=4000,gone=500,error=500,minute=1500,typing=1500,closed=500")
            .env("PATH", format!("{}:{}", self.work.path().join("bin").display(), std::env::var("PATH").unwrap_or_default()))
            .env_remove("XDG_CONFIG_HOME")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let log = BufReader::new(server.stderr.take().unwrap());
        self.server = Some(Server(server));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in log.lines().map_while(Result::ok) {
                if line.contains("waiting for a Client") {
                    let _ = tx.send(());
                }
                if std::env::var_os("SHOW_SERVER_LOG").is_some() {
                    eprintln!("{line}");
                }
            }
        });
        rx.recv_timeout(Duration::from_secs(30)).expect("the server did not start");
    }

    fn stop(&mut self) {
        drop(self.server.take());
    }

    fn app(&self) -> App {
        let mut connect = Command::new(env!("CARGO_BIN_EXE_abundio-server"));
        connect.args(["connect", "--data-dir"]).arg(self.dir.path());
        let (client, connection) = HostProcess::spawn(connect, Arc::new(Deaf)).unwrap();
        let app = App { client, _connection: connection };
        app.call("client_profile_set", json!({ "profileId": PROFILE, "timeZone": "Asia/Tokyo" }));
        app
    }

    fn workspace(&self, app: &App) -> String {
        let folder = self.work.path().join("ws");
        let ws = app.call("workspace_create", json!({ "name": "App", "rootFolder": folder, "profileId": PROFILE }));
        let id = ws["id"].as_str().unwrap().to_string();
        app.call("workspace_set_restore_opened", json!({ "id": id, "opened": true }));
        id
    }

    /// A task whose Agent does `word`, back-to-back, changed by `with`.
    fn task(&self, app: &App, workspace: &str, word: &str, with: Value) -> Task {
        let mut task = json!({
            "name": format!("Task {word}"), "input": word, "prompt": format!("{word} it"), "agentId": "claude",
            "targetPaneId": null, "schedule": { "kind": "backToBack", "pauseMinutes": 0 },
            "maxRuns": null, "endsAt": null, "timeLimitMinutes": null,
        });
        for (k, v) in with.as_object().unwrap() {
            task[k] = v.clone();
        }
        let made = app.call("repeating_task_create", json!({ "workspaceId": workspace, "task": task }));
        Task { workspace: workspace.into(), id: made["id"].as_str().unwrap().into() }
    }

    fn log(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.work.path().join("claude/log")).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }
    fn logged(&self, line: &str) -> usize {
        self.log().iter().filter(|l| l.starts_with(line)).count()
    }

    /// What `abundio <line>` answers the Agent whose prompt began with `who`.
    fn cli(&self, who: &str, line: &str) -> Value {
        let at = |name: &str| self.work.path().join("claude").join(format!("{name}-{who}"));
        std::fs::write(at("new"), line).unwrap();
        std::fs::rename(at("new"), at("cli")).unwrap();
        let said = until(&format!("{who} never ran {line}"), || std::fs::read_to_string(at("said")).ok());
        std::fs::remove_file(at("said")).unwrap();
        serde_json::from_str(said.trim()).unwrap_or(Value::String(said))
    }
    fn refused(&self, who: &str, line: &str, code: &str) {
        let answer = self.cli(who, line).to_string();
        assert!(answer.contains(code), "{line} was not refused with {code}: {answer}");
    }

    /// Start an Agent as the user does, in the Workspace's first pane.
    fn type_agent(&self, app: &App, workspace: &str, prompt: &str) -> Value {
        let (_, pane) = app.tabs(workspace).remove(0);
        let id = &pane["id"];
        app.call("pty_spawn", json!({
            "cwd": self.work.path().join("ws"), "cols": 100, "rows": 30, "ptyId": "own", "workspaceId": workspace,
            "logId": id, "windowLabel": "main",
        }));
        // The name a Window gives it.
        let patch = json!({ "op": "patch", "id": id, "set": { "ptyId": "own", "agentHandle": "Claude 1" }, "unset": [] });
        let tab = app.call("tab_list", json!({ "workspaceId": workspace }))[0]["id"].clone();
        app.call("layout_apply", json!({ "tabId": tab, "ops": [patch] }));
        app.call("status_apply", json!({ "ops": [{ "op": "init", "ptyId": "own", "mode": null }] }));
        app.call("pty_write", json!({ "ptyId": "own", "data": format!("claude {prompt}\r") }));
        pane["id"].clone()
    }

    /// Let the running Agent do `what`.
    fn tell(&self, what: &str) {
        let at = |name: &str| self.work.path().join("claude").join(name);
        let _ = std::fs::remove_file(at("doing"));
        std::fs::write(at("new"), what).unwrap();
        std::fs::rename(at("new"), at("do")).unwrap();
        until("the Agent never looked", || at("doing").exists().then_some(()));
    }
}

const INTERVAL: &str = r#"{ "schedule": { "kind": "interval", "minutes": 60 } }"#;

fn hourly(more: Value) -> Value {
    let mut v: Value = serde_json::from_str(INTERVAL).unwrap();
    for (k, x) in more.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

/// Good Runs come one after another with nobody there, each in a Tab that
/// closes again, until the limit; what happened waits for the next app.
#[test]
fn runs_go_on_with_no_app_and_their_tabs_close() {
    let s = Setup::new();
    let task = {
        let app = s.app();
        let ws = s.workspace(&app);
        s.task(&app, &ws, "done", json!({ "maxRuns": 3 }))
    };
    until("not three runs", || (s.logged("said") >= 3).then_some(()));
    let app = s.app();
    let now = until("it never ended", || Some(app.task(&task)).filter(|t| t["state"] == "ended"));
    assert_eq!(now["stateReason"], "All 3 runs are done");
    assert_eq!(app.states(&task), ["good", "good", "good"]);
    assert_eq!(app.runs(&task)[0]["finalText"], "it is done");
    assert_eq!(app.tabs(&task.workspace).len(), 1, "only the Workspace's own");
    assert_eq!(app.notices(), ["Task done ended: All 3 runs are done"]);
    assert_eq!(app.notices(), [""; 0], "told once");
    assert_eq!((app.flags(), s.logged("not told"), s.logged("start done")), (0, 0, 3));

    // The Agent can end it too.
    let task = s.task(&app, &task.workspace, "last", json!({}));
    until("it never ended", || (app.task(&task)["state"] == "ended").then_some(()));
    assert_eq!(app.states(&task), ["good"]);
}

/// A Run that finds no work asks to wait: its Tab closes, and the next one
/// comes after the wait, not before, also with no app there.
#[test]
fn a_run_with_nothing_to_do_waits_before_the_next() {
    let s = Setup::new();
    let app = s.app();
    let ws = s.workspace(&app);
    let task = s.task(&app, &ws, "wait", json!({ "maxRuns": 1 }));
    let first = app.run_in(&task, "nothingToDo");
    assert_eq!((&first["reason"], &first["times"]), (&json!("No open items"), &json!(1)));
    let due = app.task(&task)["nextAt"].as_i64().unwrap();
    assert_eq!(due, first["endedAt"].as_i64().unwrap() + 3000);
    until("its Tab stays", || (app.tabs(&ws).len() == 1).then_some(()));
    drop(app);
    until("no second run", || (s.logged("said") == 2).then_some(()));
    let app = s.app();
    let second = until("not one line", || app.runs(&task).pop().filter(|r| r["times"] == 2));
    assert_eq!(app.states(&task), ["nothingToDo"]);
    assert_eq!(second["firstStartedAt"], first["startedAt"]);
    assert!(second["startedAt"].as_i64().unwrap() >= due, "{second} before {due}");
    assert_eq!((app.flags(), app.notices().len(), s.logged("told to wait")), (0, 0, 2));
    assert_eq!(app.task(&task)["runsStarted"], 0);
    app.act(&task, "pause").unwrap();

    // Refused where the user chose the times; the Run can still be reported.
    let fixed = s.task(&app, &ws, "wait", hourly(json!({})));
    until("not refused", || s.log().iter().any(|l| l.contains("not_back_to_back")).then_some(()));
    assert_eq!(app.states(&fixed), ["running"]);
    s.tell("done");
    app.run_in(&fixed, "good");
    assert_eq!(s.logged("told to wait"), 2, "not told of it either");
}

#[test]
fn a_failed_run_keeps_its_tab_and_the_third_pauses_the_task() {
    let s = Setup::new();
    let app = s.app();
    let ws = s.workspace(&app);
    let task = s.task(&app, &ws, "failed", json!({}));
    let now = until("it never paused", || Some(app.task(&task)).filter(|t| t["state"] == "paused"));
    assert_eq!(now["stateReason"], "3 runs in a row failed");
    assert_eq!(app.states(&task), ["failed", "failed", "failed"]);
    assert_eq!(app.runs(&task)[0]["reason"], "no network");
    let tabs = app.tabs(&ws);
    assert_eq!(tabs.iter().filter(|(name, _)| name == "Task failed").count(), 3);
    assert_eq!(tabs[1].1["agentId"], "claude");
    assert!(tabs[1].1["agentHandle"].as_str().unwrap().starts_with("Claude "), "{tabs:?}");
    assert_eq!(app.flags(), 3);
    assert!(app.notices().contains(&"Task failed paused: 3 runs in a row failed".to_string()));

    // One that ends at once fails too, whatever its exit code.
    let crash = s.task(&app, &ws, "crash", hourly(json!({})));
    app.run_in(&crash, "failed");
    app.act(&crash, "delete").unwrap();
    assert!(app.act(&crash, "pause").is_err(), "gone");
}

#[test]
fn a_silent_run_is_reminded_once_fails_and_is_corrected_later() {
    let s = Setup::new();
    let app = s.app();
    let ws = s.workspace(&app);
    let task = s.task(&app, &ws, "silent", hourly(json!({})));
    let run = app.run_in(&task, "failed");
    assert_eq!(run["reason"], "The agent did not say how it went");
    assert!(run["finalText"].as_str().unwrap().contains("this is silent"), "{run}");
    assert_eq!((s.logged("reminded"), app.tabs(&ws).len(), app.flags()), (1, 2, 1));
    s.tell("done");
    let run = app.run_in(&task, "good");
    assert_eq!(run["finalText"], "late but done");
    until("its Tab stays", || (app.tabs(&ws).len() == 1).then_some(()));
    assert_eq!(app.flags(), 0);
}

/// ABUNDIO-71: a background shell the Agent lists keeps its Run going, with a
/// reminder now and then, until the Agent no longer answers one.
#[test]
fn a_run_with_a_listed_shell_goes_on_while_its_agent_answers() {
    let s = Setup::new();
    let app = s.app();
    let ws = s.workspace(&app);
    let task = s.task(&app, &ws, "shell", hourly(json!({})));
    until("no Agent", || (s.logged("start shell") == 1).then_some(()));
    std::thread::sleep(Duration::from_millis(3500));
    assert_eq!((s.logged("reminded"), app.states(&task)), (0, vec!["running".to_string()]), "not yet");
    until("no second reminder", || (s.logged("reminded") == 2).then_some(()));
    assert_eq!((app.states(&task), app.flags(), app.notices().len()), (vec!["running".to_string()], 0, 0));
    s.tell("deaf");
    let run = app.run_in(&task, "failed");
    assert_eq!((&run["reason"], s.logged("reminded")), (&json!("The agent did not say how it went"), 3));
}

/// One that does not say what runs is trusted once it answers: the user is
/// asked to look, once, and a good end takes that back.
#[test]
fn a_run_whose_agent_lists_nothing_goes_on_after_an_answer_and_is_marked_once() {
    let s = Setup::new();
    let app = s.app();
    let ws = s.workspace(&app);
    let task = s.task(&app, &ws, "unlisted", hourly(json!({})));
    until("no mark", || (app.flags() == 1).then_some(()));
    assert_eq!((s.logged("reminded"), app.states(&task)), (1, vec!["running".to_string()]));
    assert_eq!(app.notices(), ["Task unlisted is still going, but its agent has not said why it waits"]);
    until("no second reminder", || (s.logged("reminded") == 2).then_some(()));
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!((app.flags(), app.notices().len(), app.states(&task)), (1, 0, vec!["running".to_string()]));
    s.tell("done");
    app.run_in(&task, "good");
    until("the mark stays", || (app.flags() == 0).then_some(()));
    assert_eq!(app.notices(), [""; 0]);
}

/// A wait on another pane is never interrupted by a reminder. Once it timed
/// out or was cancelled, the Run is quiet as any other.
#[test]
fn a_run_that_waits_on_another_pane_is_left_alone() {
    let s = Setup::new();
    let app = s.app();
    app.call("agent_control_set_enabled", json!({ "enabled": true }));
    let ws = s.workspace(&app);
    s.type_agent(&app, &ws, "work");
    until("no worker", || (s.logged("start work") == 1).then_some(()));
    let task = s.task(&app, &ws, "helper", hourly(json!({})));
    until("no Run", || (s.logged("start helper") == 1).then_some(()));
    until("the waits never ended", || (s.logged("interrupted") == 1).then_some(()));
    assert!(s.log().iter().any(|l| l.starts_with("waited") && l.contains("timeout")), "{:?}", s.log());
    assert_eq!((s.logged("reminded"), app.states(&task), app.flags()), (0, vec!["running".to_string()], 0));
    until("no reminder", || (s.logged("reminded") == 1).then_some(()));
    assert_eq!(s.cli("helper", "task done 'late but done'")["run"], "good");
    app.run_in(&task, "good");
}

/// The Agent asks something with nobody there; the user answers later, and
/// has a hand in the pane from then on.
#[test]
fn a_question_waits_for_the_user_and_a_pane_typed_in_stays() {
    let s = Setup::new();
    let app = s.app();
    let ws = s.workspace(&app);
    let task = s.task(&app, &ws, "work", hourly(json!({ "timeLimitMinutes": 2 })));
    until("no Agent", || (s.logged("start work") == 1).then_some(()));
    drop(app);
    std::thread::sleep(Duration::from_millis(300));
    s.tell("ask");
    // Longer than its time limit, which does not run meanwhile.
    std::thread::sleep(Duration::from_millis(3500));
    let app = s.app();
    assert_eq!(app.notices(), ["Task work: the agent asks you something"]);
    assert_eq!(app.states(&task), ["running"]);
    let pty = app.tabs(&ws)[1].1["ptyId"].as_str().unwrap().to_string();
    app.call("pty_write", json!({ "ptyId": pty, "data": "yes\r" }));
    s.tell("done");
    app.run_in(&task, "good");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(app.tabs(&ws).len(), 2);
}

#[test]
fn the_time_limit_and_the_user_end_a_run() {
    let s = Setup::new();
    let app = s.app();
    let ws = s.workspace(&app);
    let task = s.task(&app, &ws, "work", hourly(json!({ "timeLimitMinutes": 1 })));
    assert!(app.run_in(&task, "failed")["reason"].as_str().unwrap().contains("time limit (1 min)"));
    let pty = app.tabs(&ws)[1].1["ptyId"].as_str().unwrap().to_string();
    assert_eq!(app.call("pty_alive", json!({ "ptyIds": [pty] })), json!([]), "its Agent ended");

    // Run now works on a paused task, one at a time, and leaves it paused.
    let task = s.task(&app, &ws, "work", hourly(json!({})));
    until("no Agent", || (s.logged("start work") == 2).then_some(()));
    app.act(&task, "pause").unwrap();
    assert!(app.act(&task, "runNow").unwrap_err().contains("going on"));
    app.act(&task, "stop").unwrap();
    assert_eq!(app.states(&task), ["stopped"]);
    app.act(&task, "runNow").unwrap();
    until("no Agent", || (s.logged("start work") == 3).then_some(()));
    assert_eq!(app.task(&task)["state"], "paused");
    // Closing its Tab is no failure either.
    let tabs = app.call("tab_list", json!({ "workspaceId": ws }));
    let last = tabs.as_array().unwrap().last().unwrap();
    let pty = serde_json::from_str::<Value>(last["layoutJson"].as_str().unwrap()).unwrap()["ptyId"].clone();
    app.call("tab_delete", json!({ "id": last["id"] }));
    app.call("pty_kill", json!({ "ptyId": pty }));
    assert_eq!(app.run_in(&task, "stopped")["reason"], "Its pane was closed");
}

/// Every Run takes the pane of an Agent that is there already, once it is
/// free, with a new terminal, and leaves it open.
#[test]
fn an_existing_agent_takes_every_run() {
    let s = Setup::new();
    let app = s.app();
    let ws = s.workspace(&app);
    let name = app.tabs(&ws).remove(0).0;
    let id = s.type_agent(&app, &ws, "done");
    let id = id.as_str().unwrap();
    // Its own pane has no Run to report.
    until("it said nothing", || s.log().iter().any(|l| l.starts_with("said") && l.contains("no_run")).then_some(()));

    let task = s.task(&app, &ws, "done", json!({ "targetPaneId": id, "maxRuns": 2 }));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(app.task(&task)["held"], true, "the user typed a moment ago");
    until("it never ended", || (app.task(&task)["state"] == "ended").then_some(()));
    assert_eq!(app.states(&task), ["good", "good"]);
    let tabs = app.tabs(&ws);
    assert_eq!((tabs.len(), &tabs[0].0), (1, &name));
    let now = tabs[0].1["ptyId"].as_str().unwrap().to_string();
    assert_eq!(tabs[0].1["id"], id);
    assert_eq!(app.call("pty_alive", json!({ "ptyIds": ["own", now] })), json!([now]), "one terminal, a new one");
    assert_eq!(s.logged("resumed"), 0);
}

/// A server that stops during a Run: no failure, the Agent comes back as any
/// other, and the task goes on with no app.
#[test]
fn a_task_goes_on_after_the_server_restarts() {
    let mut s = Setup::new();
    let (task, paused) = {
        let app = s.app();
        let ws = s.workspace(&app);
        let paused = s.task(&app, &ws, "done", hourly(json!({})));
        app.run_in(&paused, "good");
        app.act(&paused, "pause").unwrap();
        (s.task(&app, &ws, "work", json!({})), paused)
    };
    until("no Agent", || (s.logged("start work") == 1).then_some(()));
    // Its session is known by its first hook.
    std::thread::sleep(Duration::from_millis(3000));
    s.stop();
    s.start();
    until("no second run", || (s.logged("start work") == 2).then_some(()));
    until("the first Agent was not brought back", || (s.logged("resumed") == 1).then_some(()));
    let app = s.app();
    assert_eq!(app.states(&task), ["interrupted", "running"]);
    assert_eq!(app.notices(), [""; 0]);
    assert_eq!((app.task(&paused)["state"].clone(), app.states(&paused)), (json!("paused"), vec!["good".to_string()]));
    // A closed Workspace starts nothing; the Run that was due is skipped,
    // maybe before the first look.
    app.call("workspace_close", json!({ "id": task.workspace, "forget": true }));
    let stopped = until("no stopped run", || app.runs(&task).into_iter().find(|r| r["state"] == "stopped"));
    assert_eq!(stopped["reason"], "The Workspace was closed");
    until("the next one is not skipped", || (app.states(&task) == ["interrupted", "stopped", "skipped"]).then_some(()));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(s.logged("start work"), 2);
}

/// ABUNDIO-69: an Agent makes and manages them with `abundio task`, with no
/// app connected: the times are the user's, and a Run cannot make more.
#[test]
fn an_agent_makes_and_manages_tasks_with_no_app() {
    let mut s = Setup::new();
    let app = s.app();
    app.call("agent_control_set_enabled", json!({ "enabled": true }));
    let ws = s.workspace(&app);
    let folder = s.work.path().join("other");
    std::fs::create_dir_all(&folder).unwrap();
    let other = app.call("workspace_create", json!({ "name": "Other", "rootFolder": folder, "profileId": PROFILE }));
    let other = other["id"].as_str().unwrap().to_string();
    let opened = |app: &App| app.call("workspace_restore_set", json!({ "profileId": PROFILE }))["opened"].to_string().contains(&other);
    s.type_agent(&app, &ws, "chat");
    until("no Agent", || (s.logged("start chat") == 1).then_some(()));
    // One that says nonsense changes nothing.
    app.call("client_profile_set", json!({ "profileId": PROFILE, "timeZone": "Nowhere/Land" }));
    drop(app);

    let made = s.cli("chat", "task create 'done daily' --at 09:00 --name Daily --max-runs 9");
    let daily = &made["task"];
    assert_eq!((&daily["schedule"], &daily["timeZone"]), (&json!("every day at 09:00"), &json!("Asia/Tokyo")), "{made}");
    assert!(daily["nextRun"]["text"].as_str().unwrap().ends_with(" 09:00"), "{made}");
    assert!(daily["createdBy"].as_str().unwrap().starts_with("Claude"), "{made}");

    // A Run looks at all of them, and changes only its own.
    let made = s.cli("chat", "task create 'work hard' --every 1h --name Work");
    assert_eq!(made["task"]["agent"], "claude", "{made}");
    until("no Run", || (s.logged("start work") == 1).then_some(()));
    s.refused("work", "task create 'done' --every 1h", "in_run");
    s.refused("work", "task pause Daily", "in_run");
    s.refused("work", "task run Work", "in_run");
    assert_eq!(s.cli("work", "task list")["tasks"].as_array().unwrap().len(), 2);
    let changed = s.cli("work", "task update Work --every 3h");
    assert_eq!((&changed["task"]["schedule"], &changed["task"]["lastRun"]["state"]), (&json!("every 3 hours"), &json!("running")));
    assert!(changed["task"]["changedBy"].as_str().unwrap().starts_with("Claude"), "{changed}");
    // Nor does a helper it starts.
    s.cli("work", "agent start --kind claude --tab --prompt 'help out'");
    until("no helper", || (s.logged("start help") == 1).then_some(()));
    s.refused("help", "task create 'done' --every 1h", "in_run");
    assert_eq!(s.cli("work", "task done 'late but done'")["run"], "good");
    let shown = until("its Run never ended", || {
        Some(s.cli("chat", "task show work")).filter(|v| v["runs"][0]["state"] == "good")
    });
    assert_eq!(shown["runs"][0]["finalText"], "late but done");

    // Only making one opens a closed Workspace, and only a good one.
    s.refused("chat", "task create 'done' --every 1h --kind nope --workspace Other", "not_found");
    assert_eq!(s.cli("chat", "task list --workspace Other")["tasks"], json!([]));
    let app = s.app();
    assert!(!opened(&app));
    drop(app);
    let there = s.cli("chat", "task create 'done there' --back-to-back --max-runs 1 --name There --workspace Other");
    assert_eq!(there["task"]["workspace"], "Other", "{there}");
    let ended = until("it never ended", || {
        Some(s.cli("chat", "task show There --workspace Other")).filter(|v| v["task"]["state"] == "ended")
    });
    assert_eq!(ended["runs"].as_array().unwrap().len(), 1, "{ended}");
    let app = s.app();
    assert!(opened(&app));
    // The user's own edit takes the changer away.
    let list = app.call("repeating_tasks_list", json!({ "profileId": PROFILE }));
    let work = list.as_array().unwrap().iter().find(|t| t["name"] == "Work").unwrap();
    app.call("repeating_task_update", json!({ "workspaceId": ws, "taskId": work["id"], "task": work }));
    drop(app);
    let work = s.cli("chat", "task pause Work");
    assert_eq!(work["task"]["changedBy"], Value::Null, "{work}");
    assert!(work["task"]["stateReason"].as_str().unwrap().starts_with("Paused by Claude"), "{work}");

    // The user's time zone outlives a restart, still with no app.
    std::thread::sleep(Duration::from_millis(3000));
    s.stop();
    s.start();
    until("the Agent was not brought back", || (s.logged("resumed") >= 1).then_some(()));
    let made = s.cli("resumed", "task create 'done' --at 09:00 --days mon --kind claude");
    assert_eq!((&made["task"]["schedule"], &made["task"]["timeZone"]), (&json!("Mon at 09:00"), &json!("Asia/Tokyo")), "{made}");
    assert_eq!(s.cli("resumed", "task delete Daily")["deleted"], true);

    let app = s.app();
    app.call("agent_control_set_enabled", json!({ "enabled": false }));
    s.refused("resumed", "task list", "disabled");
    s.refused("resumed", "task done x", "no_run");
}
