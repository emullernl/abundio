//! ABUNDIO-66 (ADR-0101): a real server that is stopped or killed and
//! started again on the same data, and what becomes of its Agents. The Agent
//! is a script of the test's own named `claude` that reports hooks as Claude
//! Code does, never the real one.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use abundio_core::bring_back::{CONTINUE_PROMPT, NOT_CONTINUED, NOT_REOPENED, WAS_WAITING};
use abundio_core::host_client::{HostClient, HostListener, HostProcess};
use serde_json::{json, Value};

const PROFILE: &str = "00000000-0000-0000-0000-000000000001";

/// Logs what it was started with, reports a Turn when it gets a prompt, and
/// then does what the test writes into `<session>.do`.
const CLAUDE: &str = r#"#!/bin/bash
cd "$FAKE_CLAUDE"
session=new-$RANDOM$RANDOM; prompt=
all="$*"
while [ $# -gt 0 ]; do
  case "$1" in
    --resume) session=$2; shift 2;;
    *) prompt=$1; shift;;
  esac
done
printf '%s|%s|%s\n' "$session" "${prompt:0:40}" "$PPID" >> runs
if [ -e "$session.gone" ]; then echo "No conversation found with session ID: $session"; exit 1; fi
hook() {
  curl -s -m 5 -o /dev/null -X POST -H "X-Abundio-Token: $ABUNDIO_HOOK_TOKEN" --data "{\"session_id\":\"$session\"}" \
    "http://127.0.0.1:$ABUNDIO_HOOK_PORT/hook?event=$1&agent=claude&pty=$ABUNDIO_PTY_ID"
}
trap 'hook SessionEnd; exit 143' TERM
[ -n "$prompt" ] && [ ! -e silent ] && hook UserPromptSubmit
while :; do
  if [ -e "$session.do" ]; then
    todo=$(cat "$session.do"); rm "$session.do"
    [ "$todo" = quit ] && { hook SessionEnd; exit 0; }
    hook "$todo"
    touch "$session.done"
  fi
  sleep 0.05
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

#[derive(Default)]
struct Heard(Mutex<Vec<(String, Value)>>);
impl HostListener for Heard {
    fn event(&self, _client: Option<&str>, name: &str, payload: Value) {
        self.0.lock().unwrap().push((name.to_string(), payload));
    }
    fn pty(&self, _client: &str, _pty_id: &str, _bytes: &[u8]) {}
    fn closed(&self, _why: &str) {}
}

struct App {
    client: Arc<HostClient>,
    _connection: HostProcess,
}

impl App {
    fn call(&self, command: &str, args: Value) -> Value {
        self.client
            .request("main", command, args, Some(Duration::from_secs(60)))
            .unwrap_or_else(|e| panic!("{command}: {e:?}"))
    }
    fn flags(&self) -> Vec<(String, String)> {
        let list = self.call("agent_signals_list", json!({ "profileId": PROFILE }));
        let mut flags: Vec<(String, String)> = list
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["flag"].is_object())
            .map(|s| (s["paneId"].as_str().unwrap().into(), s["flag"]["message"].as_str().unwrap().into()))
            .collect();
        flags.sort();
        flags
    }
    /// What the restart did, once nothing is being started any more.
    fn summary(&self) -> Value {
        until("the restart never ended", || {
            let s = self.call("server_restart_get", json!({}));
            (s["phase"] != "starting").then_some(s)
        })
    }
}

struct Server(Child);

impl Server {
    fn signal(&mut self, signal: nix::sys::signal::Signal) {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.0.id() as i32), signal);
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

impl Drop for Server {
    fn drop(&mut self) {
        self.signal(nix::sys::signal::Signal::SIGTERM);
    }
}

struct Pane {
    workspace: String,
    pane: String,
    tab: String,
    folder: PathBuf,
}

struct Setup {
    // First: the server ends before its folders go.
    server: Option<Server>,
    dir: tempfile::TempDir,
    work: tempfile::TempDir,
    /// `ABUNDIO_TEST_BRING_BACK`.
    timing: String,
}

impl Setup {
    fn new() -> Self {
        let (dir, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for d in [dir.path().join("home"), work.path().join("bin"), work.path().join("claude")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let bin = work.path().join("bin/claude");
        std::fs::write(&bin, CLAUDE).unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let timing = "retry=200,place_max=600,resume_window=4000".to_string();
        let mut s = Setup { server: None, dir, work, timing };
        s.start();
        s.set(|settings| {
            settings["agentSwitches"] = json!({ "claude": true });
            settings["agentHooksEnabled"] = json!(false);
            settings["shellPath"] = json!("/bin/bash");
        });
        s
    }

    fn set(&self, change: impl Fn(&mut Value)) {
        let app = self.app();
        let mut settings = app.call("host_settings_get", json!({}));
        change(&mut settings);
        app.call("host_settings_set", json!({ "settings": settings }));
    }

    fn start(&mut self) {
        let mut server = Command::new(env!("CARGO_BIN_EXE_abundio-server"))
            .args(["run", "--data-dir"])
            .arg(self.dir.path())
            .env("HOME", self.dir.path().join("home"))
            .env("FAKE_CLAUDE", self.work.path().join("claude"))
            .env("ABUNDIO_TEST_BRING_BACK", &self.timing)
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

    /// As `systemctl stop` or an update does.
    fn stop(&mut self) {
        drop(self.server.take());
    }

    /// As a power cut or a crash does.
    fn kill(&mut self) {
        self.server.take().unwrap().signal(nix::sys::signal::Signal::SIGKILL);
    }

    fn app(&self) -> App {
        let mut connect = Command::new(env!("CARGO_BIN_EXE_abundio-server"));
        connect.args(["connect", "--data-dir"]).arg(self.dir.path());
        let (client, connection) = HostProcess::spawn(connect, Arc::new(Heard::default())).unwrap();
        let app = App { client, _connection: connection };
        app.call("client_profile_set", json!({ "profileId": PROFILE }));
        app
    }

    /// Start every Agent's log afresh.
    fn forget_runs(&self) {
        let _ = std::fs::remove_file(self.work.path().join("claude/runs"));
    }

    /// Each start of the Agent so far: its session and its prompt's start.
    fn runs(&self) -> Vec<(String, String)> {
        let text = std::fs::read_to_string(self.work.path().join("claude/runs")).unwrap_or_default();
        let mut runs: Vec<(String, String)> = text
            .lines()
            .map(|l| {
                let mut f = l.split('|');
                (f.next().unwrap().to_string(), f.next().unwrap().to_string())
            })
            .collect();
        runs.sort();
        runs
    }

    /// Let the Agent in `session` report `event`, and wait until it did.
    fn tell(&self, session: &str, event: &str) {
        let at = |ext: &str| self.work.path().join(format!("claude/{session}.{ext}"));
        let _ = std::fs::remove_file(at("done"));
        std::fs::write(at("new"), event).unwrap();
        std::fs::rename(at("new"), at("do")).unwrap();
        if event != "quit" {
            until("the Agent never reported", || at("done").exists().then_some(()));
        }
    }

    /// Open a Workspace whose pane runs an Agent in `session`.
    fn open(&self, app: &App, session: &str) -> Pane {
        let folder = self.work.path().join(format!("ws-{session}"));
        std::fs::create_dir_all(&folder).unwrap();
        let ws = app.call("workspace_create", json!({ "name": session, "rootFolder": folder, "profileId": PROFILE }));
        let id = ws["id"].as_str().unwrap().to_string();
        app.call("workspace_set_restore_opened", json!({ "id": id, "opened": true }));
        let tree: Value = serde_json::from_str(ws["tabs"][0]["layoutJson"].as_str().unwrap()).unwrap();
        let p = Pane {
            workspace: id,
            pane: tree["id"].as_str().unwrap().to_string(),
            tab: ws["tabs"][0]["id"].as_str().unwrap().to_string(),
            folder,
        };
        self.run_agent(app, &p, session);
        p
    }

    fn run_agent(&self, app: &App, p: &Pane, session: &str) {
        let pty = format!("pty-{session}");
        app.call("pty_spawn", spawn_args(p, &pty));
        let patch = json!({ "op": "patch", "id": p.pane, "set": { "ptyId": pty }, "unset": [] });
        app.call("layout_apply", json!({ "tabId": p.tab, "ops": [patch] }));
        app.call("status_apply", json!({ "ops": [{ "op": "init", "ptyId": pty, "mode": null }] }));
        app.call("pty_write", json!({ "ptyId": pty, "data": format!("claude --resume {session}\r") }));
        // Claude Code first says its session with a Turn.
        self.tell(session, "UserPromptSubmit");
        until("the pane never remembered its session", || (node(app, p)["agentSessionId"] == session).then_some(()));
        self.tell(session, "Stop");
    }

    /// The runs, once there are `n`, and no more come.
    fn ran(&self, n: usize) -> Vec<(String, String)> {
        until(&format!("not {n} Agents: {:?}", self.runs()), || (self.runs().len() >= n).then_some(()));
        std::thread::sleep(Duration::from_millis(500));
        self.runs()
    }
}

fn spawn_args(p: &Pane, pty: &str) -> Value {
    json!({
        "cwd": p.folder, "cols": 100, "rows": 30, "ptyId": pty, "workspaceId": p.workspace, "logId": p.pane,
        "windowLabel": "main",
    })
}

/// The pane as its layout has it.
fn node(app: &App, p: &Pane) -> Value {
    let list = app.call("workspace_list", json!({ "profileId": PROFILE }));
    let ws = list.as_array().unwrap().iter().find(|w| w["id"] == p.workspace.as_str()).unwrap().clone();
    serde_json::from_str(ws["tabs"][0]["layoutJson"].as_str().unwrap()).unwrap()
}

fn resumed(session: &str) -> (String, String) {
    (session.into(), String::new())
}

fn continued(session: &str) -> (String, String) {
    (session.into(), CONTINUE_PROMPT[..40].into())
}

/// Every Agent of the open Workspaces comes back in its session, the busy
/// one is told to go on, and the others are not, with no Client anywhere.
fn everyone_comes_back(end: fn(&mut Setup)) {
    let mut s = Setup::new();
    let app = s.app();
    let working = s.open(&app, "working");
    let waiting = s.open(&app, "waiting");
    let idle = s.open(&app, "idle");
    let ready = s.open(&app, "ready");
    let quit = s.open(&app, "quit");
    let closed = s.open(&app, "closed");
    for session in ["working", "waiting", "ready", "closed"] {
        s.tell(session, "UserPromptSubmit");
    }
    s.tell("waiting", "PermissionRequest");
    s.tell("ready", "Stop");
    s.tell("quit", "quit");
    until("the quit Agent was not forgotten", || node(&app, &quit).get("agentId").is_none().then_some(()));
    app.call("workspace_set_restore_opened", json!({ "id": closed.workspace, "opened": false }));
    drop(app);
    std::thread::sleep(Duration::from_millis(300));
    s.forget_runs();

    end(&mut s);
    s.start();
    assert_eq!(s.ran(4), [resumed("idle"), resumed("ready"), resumed("waiting"), continued("working")]);

    let app = s.app();
    let summary = app.summary();
    assert_eq!((&summary["cameBack"], &summary["continued"]), (&json!(4), &json!(1)), "{summary}");
    assert_eq!(summary["needsYou"].as_array().unwrap().len(), 1, "{summary}");
    assert_eq!(summary["needsYou"][0]["paneId"], waiting.pane);
    assert_eq!(app.flags(), [(waiting.pane.clone(), WAS_WAITING.to_string())]);
    // Each pane shows the terminal the server started, and one only.
    for p in [&working, &waiting, &idle, &ready] {
        let pty = node(&app, p)["ptyId"].clone();
        assert_eq!(app.call("pty_spawn", spawn_args(p, "mine")), pty);
    }
    assert_eq!(s.runs().len(), 4);
    // The one that went on is Working again, so a next restart tells it again.
    s.forget_runs();
    end(&mut s);
    s.start();
    assert_eq!(s.ran(4)[3], continued("working"));
}

#[test]
fn the_agents_come_back_after_a_neat_stop() {
    everyone_comes_back(Setup::stop);
}

#[test]
fn the_agents_come_back_after_a_kill() {
    everyone_comes_back(Setup::kill);
}

#[test]
fn an_agent_is_told_at_most_once() {
    let mut s = Setup::new();
    let p = s.open(&s.app(), "one");
    s.tell("one", "UserPromptSubmit");
    std::thread::sleep(Duration::from_millis(300));
    // It never gets to its Turn.
    std::fs::write(s.work.path().join("claude/silent"), "").unwrap();
    s.kill();
    s.forget_runs();
    s.start();
    assert_eq!(s.ran(1), [continued("one")]);
    assert_eq!(s.app().flags(), []);
    s.forget_runs();
    s.kill();
    s.start();
    assert_eq!(s.ran(1), [resumed("one")]);
    let app = s.app();
    app.summary();
    assert_eq!(app.flags(), [(p.pane.clone(), NOT_CONTINUED.to_string())]);
    // The user looks at it: a next restart has nothing more to say of it.
    let flag = app.call("agent_signals_list", json!({ "profileId": PROFILE }))[0]["flag"]["id"].clone();
    app.call("agent_signal_clear", json!({ "profileId": PROFILE, "paneId": p.pane, "flagId": flag }));
    drop(app);
    s.stop();
    s.forget_runs();
    s.start();
    assert_eq!(s.ran(1), [resumed("one")]);
    let app = s.app();
    assert_eq!(app.summary()["needsYou"], json!([]));
    assert_eq!(app.flags(), []);
}

/// What keeps a Working Agent from being told to go on.
fn is_only_marked(change: impl Fn(&mut Setup), run: Option<(String, String)>, why: &str) {
    let mut s = Setup::new();
    let p = s.open(&s.app(), "one");
    s.tell("one", "UserPromptSubmit");
    std::thread::sleep(Duration::from_millis(300));
    change(&mut s);
    s.stop();
    s.forget_runs();
    s.start();
    let runs = s.ran(1);
    match run {
        Some(run) => assert_eq!(runs, [run]),
        None => assert!(runs.len() == 1 && runs[0].0.starts_with("new-") && runs[0].1.is_empty(), "{runs:?}"),
    }
    let app = s.app();
    until("it was never marked", || (app.flags() == [(p.pane.clone(), why.to_string())]).then_some(()));
    let summary = app.summary();
    assert_eq!((&summary["continued"], summary["needsYou"].as_array().unwrap().len()), (&json!(0), 1), "{summary}");
}

#[test]
fn with_session_resume_off_it_starts_afresh_and_is_marked() {
    is_only_marked(|s| s.set(|v| v["resumeAgentSessions"] = json!(false)), None, NOT_CONTINUED);
}

#[test]
fn after_a_day_away_it_is_marked() {
    is_only_marked(|s| s.timing.push_str(",stale_after=0"), Some(resumed("one")), NOT_CONTINUED);
}

#[test]
fn an_agent_whose_conversation_is_gone_is_marked() {
    let gone = |s: &mut Setup| std::fs::write(s.work.path().join("claude/one.gone"), "").unwrap();
    is_only_marked(gone, Some(continued("one")), NOT_REOPENED);
}

#[test]
fn a_shell_that_cannot_take_a_prompt_leaves_it_marked() {
    // `sh` has no shell integration, so the typed line waits its 5 s.
    is_only_marked(|s| s.set(|v| v["shellPath"] = json!("/bin/sh")), Some(resumed("one")), NOT_CONTINUED);
}

#[test]
fn a_client_that_connects_at_once_attaches_to_the_servers_start() {
    let mut s = Setup::new();
    let panes: Vec<Pane> = {
        let app = s.app();
        (0..5).map(|i| s.open(&app, &format!("s{i}"))).collect()
    };
    s.tell("s4", "UserPromptSubmit");
    std::thread::sleep(Duration::from_millis(300));
    s.kill();
    s.forget_runs();
    s.start();
    // Last first: the one the server gets to last.
    let app = s.app();
    let ptys: Vec<Value> = panes.iter().rev().map(|p| app.call("pty_spawn", spawn_args(p, &format!("mine-{}", p.pane)))).collect();
    assert!(ptys.iter().all(|p| !p.as_str().unwrap().starts_with("mine")), "{ptys:?}");
    assert_eq!(s.ran(5), [resumed("s0"), resumed("s1"), resumed("s2"), resumed("s3"), continued("s4")]);
}

#[test]
fn a_folder_that_comes_late_holds_up_nobody_else() {
    let mut s = Setup::new();
    let (late, never) = {
        let app = s.app();
        let late = s.open(&app, "late");
        let never = s.open(&app, "never");
        s.open(&app, "other");
        (late, never)
    };
    s.tell("late", "UserPromptSubmit");
    s.tell("never", "UserPromptSubmit");
    std::thread::sleep(Duration::from_millis(300));
    s.stop();
    let away = s.work.path().join("away");
    std::fs::rename(&late.folder, &away).unwrap();
    std::fs::remove_dir_all(&never.folder).unwrap();
    s.forget_runs();
    s.timing.push_str(",give_up=6000");
    s.start();
    assert_eq!(s.ran(1), [resumed("other")]);
    let app = s.app();
    let first = app.summary();
    assert_eq!((&first["phase"], &first["cameBack"]), (&json!("retrying"), &json!(1)), "{first}");
    assert_eq!(first["retrying"].as_array().unwrap().len(), 2, "{first}");
    assert_eq!(app.call("server_restart_claim", json!({ "id": first["id"] }))["cameBack"], 1);
    assert_eq!(app.call("server_restart_get", json!({})), Value::Null, "nothing new to say yet");
    std::fs::rename(&away, &late.folder).unwrap();
    assert_eq!(s.ran(2), [continued("late"), resumed("other")]);
    // What came after is told after.
    let then = until("the late ones were never reported", || {
        let s = app.call("server_restart_get", json!({}));
        (s["phase"] == "done").then_some(s)
    });
    assert_eq!((&then["cameBack"], &then["continued"]), (&json!(1), &json!(1)), "{then}");
    assert_eq!(then["notStarted"][0]["workspaceId"], never.workspace);
    assert_eq!(app.flags(), [(never.pane.clone(), NOT_CONTINUED.to_string())]);
}

#[test]
fn a_third_crash_in_a_short_time_starts_nothing() {
    let mut s = Setup::new();
    let p = s.open(&s.app(), "one");
    s.tell("one", "UserPromptSubmit");
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..2 {
        s.kill();
        s.forget_runs();
        s.start();
        assert_eq!(s.ran(1), [continued("one")]);
        std::thread::sleep(Duration::from_millis(300));
    }
    s.kill();
    s.forget_runs();
    s.start();
    let app = s.app();
    let summary = app.summary();
    assert_eq!((&summary["crashLimit"], &summary["cameBack"]), (&json!(true), &json!(0)), "{summary}");
    assert_eq!(app.flags(), [(p.pane.clone(), NOT_CONTINUED.to_string())]);
    assert_eq!(s.runs(), []);
    // A Client starts it as it always did.
    assert_eq!(app.call("pty_spawn", spawn_args(&p, "mine")), "mine");
    app.call("pty_write", json!({ "ptyId": "mine", "data": "claude --resume one\r" }));
    assert_eq!(s.ran(1), [resumed("one")]);
    // Neat stops never count, and end the count.
    for _ in 0..4 {
        s.stop();
        s.forget_runs();
        s.start();
        assert_eq!(s.ran(1), [resumed("one")]);
    }
}

#[test]
fn the_orchestrator_comes_back_only_if_it_ran() {
    let mut s = Setup::new();
    let app = s.app();
    let ws = app.call("orchestrator_ensure", json!({ "profileId": PROFILE }));
    let tree: Value = serde_json::from_str(ws["tabs"][0]["layoutJson"].as_str().unwrap()).unwrap();
    let p = Pane {
        workspace: ws["id"].as_str().unwrap().into(),
        pane: tree["id"].as_str().unwrap().into(),
        tab: ws["tabs"][0]["id"].as_str().unwrap().into(),
        folder: ws["rootFolder"].as_str().unwrap().into(),
    };
    s.run_agent(&app, &p, "boss");
    s.tell("boss", "UserPromptSubmit");
    drop(app);
    std::thread::sleep(Duration::from_millis(300));
    s.stop();
    s.forget_runs();
    s.start();
    assert_eq!(s.ran(1), [continued("boss")]);
    // Its conversation is gone: it starts afresh, with no message.
    std::thread::sleep(Duration::from_millis(300));
    s.stop();
    s.forget_runs();
    std::fs::write(s.work.path().join("claude/boss.gone"), "").unwrap();
    s.start();
    let runs = s.ran(2);
    assert_eq!(runs[0], continued("boss"));
    assert!(runs[1].0.starts_with("new-") && runs[1].1.is_empty(), "{runs:?}");
    let app = s.app();
    until("it was never marked", || (app.flags() == [(p.pane.clone(), NOT_REOPENED.to_string())]).then_some(()));
    let summary = app.summary();
    assert_eq!((&summary["cameBack"], &summary["continued"]), (&json!(1), &json!(0)), "{summary}");
    // It is quit: it stays away.
    s.tell(&runs[1].0, "quit");
    std::thread::sleep(Duration::from_millis(3000));
    drop(app);
    s.stop();
    s.forget_runs();
    s.start();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(s.runs(), []);
}

#[test]
fn switched_off_nothing_happens_and_nothing_is_said() {
    let mut s = Setup::new();
    let p = s.open(&s.app(), "one");
    s.tell("one", "UserPromptSubmit");
    std::thread::sleep(Duration::from_millis(300));
    s.set(|v| v["bringAgentsBack"] = json!(false));
    s.stop();
    s.forget_runs();
    s.start();
    let app = s.app();
    assert_eq!(app.call("server_restart_get", json!({})), Value::Null);
    assert_eq!(app.flags(), []);
    assert_eq!(app.call("pty_spawn", spawn_args(&p, "mine")), "mine");
    assert_eq!(s.runs(), []);
}

#[test]
fn a_workspace_closed_before_its_turn_does_not_start() {
    let mut s = Setup::new();
    let p = s.open(&s.app(), "one");
    s.tell("one", "UserPromptSubmit");
    std::thread::sleep(Duration::from_millis(300));
    s.stop();
    let away = s.work.path().join("away");
    std::fs::rename(&p.folder, &away).unwrap();
    s.forget_runs();
    s.start();
    let app = s.app();
    assert_eq!(app.summary()["phase"], "retrying");
    app.call("workspace_set_restore_opened", json!({ "id": p.workspace, "opened": false }));
    std::fs::rename(&away, &p.folder).unwrap();
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(s.runs(), []);
    assert_eq!(app.call("server_restart_get", json!({})), Value::Null);
}

#[test]
fn one_client_shows_what_happened() {
    let mut s = Setup::new();
    s.open(&s.app(), "one");
    s.stop();
    s.start();
    let (a, b) = (s.app(), s.app());
    let id = a.summary()["id"].clone();
    // One notification, which leaves the notice for whoever looks first.
    assert_eq!(a.call("server_restart_notify", json!({ "id": id })), true);
    assert_eq!(b.call("server_restart_notify", json!({ "id": id })), false);
    assert_eq!(b.call("server_restart_claim", json!({ "id": id }))["cameBack"], 1);
    assert_eq!(a.call("server_restart_claim", json!({ "id": id })), Value::Null);
    assert_eq!(a.call("server_restart_get", json!({})), Value::Null);
}

