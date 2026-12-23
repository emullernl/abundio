//! ABUNDIO-65 (ADR-0100): the real `abundio` command against the real
//! server, with no app connected, with one that never answers, and with
//! several. The Agents are a script of the test's own, never a real one.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use abundio_core::host_client::{HostClient, HostListener, HostProcess};
use serde_json::{json, Value};

const PROFILE: &str = "00000000-0000-0000-0000-000000000001";

/// Killed when the test ends however it ends.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        // Neatly first: it ends its terminals then.
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until<T>(what: &str, secs: u64, mut done: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = done() {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(secs), "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A desktop app: what it heard, and how its Window answers what a Client is
/// asked (`None`: not at all, as one whose computer sleeps).
type Answers = Box<dyn Fn(&Value) -> Option<Value> + Send + Sync>;

struct App {
    client: Arc<HostClient>,
    window: String,
    heard: Arc<Heard>,
    connection: HostProcess,
}

struct Heard {
    events: Mutex<Vec<(String, Value)>>,
    asked: crossbeam_channel::Sender<Value>,
}

impl HostListener for Heard {
    fn event(&self, _client: Option<&str>, name: &str, payload: Value) {
        if name == "agent-control-request" {
            let _ = self.asked.send(payload.clone());
        }
        self.events.lock().unwrap().push((name.to_string(), payload));
    }
    fn pty(&self, _client: &str, _pty_id: &str, _bytes: &[u8]) {}
    fn closed(&self, _why: &str) {}
}

impl App {
    fn call(&self, command: &str, args: Value) -> Value {
        self.client
            .request(&self.window, command, args, Some(Duration::from_secs(15)))
            .unwrap_or_else(|e| panic!("{command}: {e:?}"))
    }
    fn heard(&self, event: &str) -> Vec<Value> {
        self.heard.events.lock().unwrap().iter().filter(|(n, _)| n == event).map(|(_, p)| p.clone()).collect()
    }
    fn workspaces(&self) -> Vec<Value> {
        self.call("workspace_list", json!({ "profileId": PROFILE })).as_array().unwrap().clone()
    }
    fn opened(&self) -> Vec<String> {
        let set = self.call("workspace_restore_set", json!({ "profileId": PROFILE }));
        set["opened"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
    }
}

struct Setup {
    // First: the server ends before its folders go.
    _server: Server,
    dir: tempfile::TempDir,
    work: tempfile::TempDir,
    /// The caller's Workspace, on the main worktree of a repository.
    repo: PathBuf,
    home: String,
    pane: String,
    calls: AtomicU32,
}

/// Any app's calls: the script an Agent `stub` runs. As the caller it carries
/// out the commands the test leaves in its folder; else it says what it was
/// started with, and stays.
const STUB: &str = r#"#!/bin/bash
if [ "$1" = queue ]; then
  cd "$2"
  while :; do
    for f in *.cmd; do
      [ -f "$f" ] || continue
      n=${f%.cmd}
      mv "$f" "$n.run"
      ( cd "$ABUNDIO_TEST_REPO"; bash "$2/$n.run" >"$2/$n.out" 2>&1 </dev/null; echo $? >"$2/$n.tmp"; mv "$2/$n.tmp" "$2/$n.code" ) &
    done
    sleep 0.05
  done
fi
printf 'stub-args'
printf ' <%s>' "$@"
printf '\n'
while read -r line; do echo "heard: $line"; [ "$line" = quit ] && exit 0; done
"#;

impl Setup {
    /// A Host with one repository open, an Agent running in its first pane
    /// that carries out `abundio` calls, and no app connected any more.
    fn new() -> Self {
        let (dir, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let work_path = work.path().canonicalize().unwrap();
        let (repo, bin, queue) = (work_path.join("repo"), work_path.join("bin"), work_path.join("queue"));
        for d in [&repo, &bin, &queue] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(bin.join("stub"), STUB).unwrap();
        std::fs::set_permissions(bin.join("stub"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);

        let mut server = Command::new(env!("CARGO_BIN_EXE_abundio-server"))
            .args(["run", "--data-dir"])
            .arg(dir.path())
            .env("HOME", &home)
            .env("ABUNDIO_TEST_REPO", &repo)
            .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
            .env_remove("XDG_CONFIG_HOME")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let log = BufReader::new(server.stderr.take().unwrap());
        let server = Server(server);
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

        let mut s = Setup { _server: server, dir, work, repo, home: String::new(), pane: String::new(), calls: AtomicU32::new(0) };
        let app = s.app("main", Box::new(|_| None));
        let mut settings = app.call("host_settings_get", json!({}));
        // Only the test's own Agent, whatever is installed on this computer.
        settings["agentSwitches"] = json!({});
        settings["agentHooksEnabled"] = json!(false);
        settings["shellPath"] = json!("/bin/bash");
        settings["customAgents"] = json!([{
            "id": "stub", "name": "Stub", "command": "stub", "enabled": true,
            "taskArgs": ["{prompt}"], "resumeArgs": ["--resume", "{session}"],
        }]);
        app.call("host_settings_set", json!({ "settings": settings }));
        app.call("agent_control_set_enabled", json!({ "enabled": true }));
        let ws = app.call("workspace_create", json!({ "name": "Repo", "rootFolder": s.repo, "profileId": PROFILE }));
        s.home = ws["id"].as_str().unwrap().to_string();
        app.call("workspace_set_restore_opened", json!({ "id": s.home, "opened": true }));
        let tree: Value = serde_json::from_str(ws["tabs"][0]["layoutJson"].as_str().unwrap()).unwrap();
        s.pane = tree["id"].as_str().unwrap().to_string();
        app.call(
            "pty_spawn",
            json!({
                "cwd": s.repo, "cols": 200, "rows": 50, "ptyId": "caller", "shell": "/bin/bash",
                "workspaceId": s.home, "logId": s.pane, "windowLabel": "main",
            }),
        );
        // As the Window does once its terminal runs.
        let patch = json!({ "op": "patch", "id": s.pane, "set": { "ptyId": "caller" }, "unset": [] });
        app.call("layout_apply", json!({ "tabId": ws["tabs"][0]["id"], "ops": [patch] }));
        app.call("status_apply", json!({ "ops": [{ "op": "init", "ptyId": "caller", "mode": null }] }));
        app.call("pty_write", json!({ "ptyId": "caller", "data": format!("stub queue {}\r", queue.display()) }));
        until("the caller's Agent never started", 30, || {
            let r = s.cli(&["agent", "list"]);
            (r.0 == 0 && r.1["agents"].as_array().is_some_and(|a| !a.is_empty())).then_some(())
        });
        s
    }

    fn app(&self, window: &str, answers: Answers) -> App {
        let (tx, rx) = crossbeam_channel::unbounded::<Value>();
        let heard = Arc::new(Heard { events: Mutex::default(), asked: tx });
        let mut connect = Command::new(env!("CARGO_BIN_EXE_abundio-server"));
        connect.args(["connect", "--data-dir"]).arg(self.dir.path());
        let (client, connection) = HostProcess::spawn(connect, heard.clone()).unwrap();
        let app = App { client: client.clone(), window: window.to_string(), heard, connection };
        app.call("client_profile_set", json!({ "profileId": PROFILE }));
        let window = window.to_string();
        std::thread::spawn(move || {
            while let Ok(asked) = rx.recv() {
                if let Some(reply) = answers(&asked["request"]) {
                    let args = json!({ "id": asked["id"], "reply": reply });
                    let _ = client.request(&window, "agent_control_reply", args, Some(Duration::from_secs(5)));
                }
            }
        });
        app
    }

    /// Start `abundio <args>` in the caller's pane.
    fn start(&self, args: &[&str]) -> u32 {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let queue = self.work.path().canonicalize().unwrap().join("queue");
        let line: Vec<String> = args.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''"))).collect();
        std::fs::write(queue.join(format!("{n}.new")), format!("exec abundio {}\n", line.join(" "))).unwrap();
        std::fs::rename(queue.join(format!("{n}.new")), queue.join(format!("{n}.cmd"))).unwrap();
        n
    }

    fn answer(&self, n: u32, secs: u64) -> (i32, Value) {
        let queue = self.work.path().join("queue");
        let code = until(&format!("call {n} never ended"), secs, || std::fs::read_to_string(queue.join(format!("{n}.code"))).ok());
        let out = std::fs::read_to_string(queue.join(format!("{n}.out"))).unwrap();
        (code.trim().parse().unwrap(), serde_json::from_str(out.trim()).unwrap_or(Value::String(out)))
    }

    /// Run `abundio <args>` in the caller's pane: its exit code and answer.
    fn cli(&self, args: &[&str]) -> (i32, Value) {
        self.answer(self.start(args), 60)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, answer) = self.cli(args);
        assert_eq!(code, 0, "abundio {args:?}: {answer}");
        answer
    }

    fn refused(&self, args: &[&str], code: &str) -> String {
        let (exit, answer) = self.cli(args);
        let text = answer.as_str().map(str::to_string).unwrap_or_else(|| answer.to_string());
        assert!(exit != 0 && text.contains(code), "abundio {args:?} was not refused with {code}: {exit} {text}");
        text
    }

    fn shows(&self, pane: &str, workspace: &str, text: &str) {
        until(&format!("{pane} of {workspace} never showed {text:?}"), 30, || {
            let r = self.ok(&["pane", "read", pane, "--workspace", workspace]);
            r.to_string().contains(text).then_some(())
        });
    }
}

/// Everything an Agent can do, one after the other. `frozen`: with an app
/// connected that never answers.
fn everything(s: &Setup) {
    // Terminals beside the caller, and in Tabs.
    let split = s.ok(&["pane", "split", "--direction", "right"]);
    assert_eq!((split["mode"].as_str(), split["self"].as_bool()), (Some("shell"), Some(false)), "{split}");
    let label = split["pane"].as_str().unwrap().to_string();
    s.ok(&["pane", "run", &label, "echo in-$((40+2))"]);
    s.shows(&label, "Repo", "in-42");
    let tab = s.ok(&["tab", "new", "--name", "Server"]);
    assert_eq!(tab["tab"], "Server", "{tab}");

    // An Agent with a name and a prompt, beside the caller.
    let agent = s.ok(&["agent", "start", "--handle", "Reviewer", "--kind", "stub", "--prompt", "look at this; $(date)"]);
    assert_eq!((agent["handle"].as_str(), agent["agent"].as_str()), (Some("Reviewer"), Some("stub")), "{agent}");
    s.shows("Reviewer", "Repo", "stub-args <look at this; $(date)>");
    s.refused(&["agent", "start", "--handle", "reviewer", "--kind", "stub"], "handle");
    s.refused(&["agent", "start", "--kind", "claude"], "not_found");
    // One without a name gets the next Default handle.
    let second = s.ok(&["agent", "start", "--kind", "stub", "--tab"]);
    assert!(second["handle"].as_str().unwrap().starts_with("Stub "), "{second}");

    // A line of new output, or a pattern that cannot be used.
    let watch = s.start(&["pane", "watch", &label, "--match", "ready on [0-9]+$"]);
    until("the watch never began", 10, || {
        s.ok(&["pane", "run", &label, "echo ready on $((8000+80))"]);
        std::thread::sleep(Duration::from_millis(500));
        s.work.path().join(format!("queue/{watch}.code")).exists().then_some(())
    });
    assert_eq!(s.answer(watch, 5).1["line"], "ready on 8080");
    assert!(s.refused(&["pane", "watch", &label, "--match", "a(?=b)"], "invalid_pattern").contains("lookahead"));

    let closed = s.ok(&["pane", "close", &label]);
    assert_eq!(closed["closed"], true);
    s.refused(&["pane", "read", &label], "not_found");

    // The notes.
    s.ok(&["notes", "append", "- [ ] first"]);
    s.ok(&["notes", "edit", "--old", "- [ ] first", "--new", "- [x] first"]);
    assert!(s.ok(&["notes", "read"]).to_string().contains("- [x] first"));
    s.refused(&["notes", "edit", "--old", "nope", "--new", "x"], "not_found");
    s.ok(&["notes", "write", "only **this**"]);
    assert_eq!(s.ok(&["notes", "read"])["notes"], "only **this**");

    // What the user sees of it.
    assert_eq!(s.ok(&["progress", "step 2 of 3"])["progress"], "step 2 of 3");
    assert_eq!(s.ok(&["notify", "Please look"])["flagged"], true);

    // Worktrees: with an Agent, its prompt and more arguments; without one.
    let made = s.ok(&[
        "worktree", "new", "fix/one", "--agent", "stub", "--prompt", "do it", "--handle", "Fixer", "--agent-arg", "--fast",
    ]);
    assert_eq!(made["branch"], "fix/one", "{made}");
    assert_eq!(made["agent"]["handle"], "Fixer", "{made}");
    let one = made["workspace"].as_str().unwrap().to_string();
    let folder = s.repo.parent().unwrap().join("repo.worktrees/fix-one");
    assert_eq!(made["folder"], json!(folder));
    s.shows("Fixer", &one, "stub-args <--fast> <do it>");
    // Its name is held for no other pane.
    assert_eq!(s.ok(&["agent", "rename", "Fixer", "Fixer", "--workspace", &one])["handle"], "Fixer");
    s.refused(&["worktree", "new", "fix/one"], "branch_in_use");
    std::fs::create_dir_all(s.repo.parent().unwrap().join("repo.worktrees/fix-two")).unwrap();
    std::fs::write(s.repo.parent().unwrap().join("repo.worktrees/fix-two/x"), "x").unwrap();
    s.refused(&["worktree", "new", "fix-two"], "exists");
    let plain = s.ok(&["worktree", "new", "plain"]);
    let plain = plain["workspace"].as_str().unwrap().to_string();

    // Both are open, app or not.
    let listed = s.ok(&["workspace", "list"]);
    let open = |name: &str| {
        let rows = listed["workspaces"].as_array().unwrap();
        rows.iter().find(|w| w["name"] == name || w["workspace"] == name).unwrap_or_else(|| panic!("{name}: {listed}"))["open"].clone()
    };
    assert_eq!((open("Repo"), open(&one), open(&plain)), (json!(true), json!(true), json!(true)));

    // A Workspace closed, and used again: its Agent comes back.
    s.refused(&["workspace", "close", "Repo"], "own_workspace");
    assert_eq!(s.ok(&["workspace", "close", &one, "--force"])["closed"], true);
    assert_eq!(s.ok(&["workspace", "close", &one])["alreadyClosed"], true);
    let back = s.ok(&["agent", "list", "--workspace", &one]);
    assert_eq!(back["agents"][0]["handle"], "Fixer", "{back}");
    s.shows("Fixer", &one, "stub-args");

    // Its worktree goes, its branch stays.
    let gone = s.ok(&["worktree", "remove", &one, "--force"]);
    assert_eq!(gone["branch"], "fix/one", "{gone}");
    assert!(!folder.exists());
    assert!(git(&s.repo, &["branch", "--list", "fix/one"]).contains("fix/one"));

    // Another folder added, closed and taken off the list.
    let other = s.repo.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert_eq!(s.ok(&["workspace", "add", other.to_str().unwrap()])["workspace"], "other");
    s.refused(&["workspace", "add", other.to_str().unwrap()], "folder_taken");
    s.refused(&["workspace", "add", s.repo.parent().unwrap().join("missing").to_str().unwrap()], "");
    assert_eq!(s.ok(&["workspace", "close", "other"])["closed"], true);
    assert_eq!(s.ok(&["workspace", "remove", "other"])["removed"], json!(["other"]));
    assert!(other.is_dir(), "removing a Workspace deletes no files");
}

#[test]
fn an_agent_does_everything_with_no_app_connected() {
    let s = Setup::new();
    assert_eq!(s.ok(&["workspace", "list"])["appConnected"], false);
    everything(&s);
    // The one call a Client carries out.
    let why = s.refused(&["file", "open", "README.md"], "");
    assert!(why.contains("not_found") || why.contains("no_app"), "{why}");
    std::fs::write(s.repo.join("README.md"), "hello").unwrap();
    let why = s.refused(&["file", "open", "README.md"], "no_app");
    assert!(why.contains("abundio notify") && why.contains("README.md"), "{why}");
    let note = s.ok(&["notify", "Look again"]);
    assert_eq!(note["appConnected"], false);

    // One that connects now finds it all, and starts nothing twice.
    let app = s.app("window-late", Box::new(|_| None));
    let signals = app.call("agent_signals_list", json!({ "profileId": PROFILE }));
    assert_eq!(signals[0]["flag"]["message"], "Look again", "{signals}");
    assert_eq!(signals[0]["progress"], "step 2 of 3");
    let plain = app.workspaces().into_iter().find(|w| w["name"] == "plain").expect("the new Workspace");
    assert!(app.opened().contains(&plain["id"].as_str().unwrap().to_string()));
    let repo = app.workspaces().into_iter().find(|w| w["id"] == s.home.as_str()).unwrap();
    let reviewer = panes(&repo).into_iter().find(|p| p["agentHandle"] == "Reviewer").unwrap();
    let again = app.call(
        "pty_spawn",
        json!({ "cwd": s.repo, "cols": 80, "rows": 24, "workspaceId": s.home, "logId": reviewer["id"], "windowLabel": "window-late" }),
    );
    assert_eq!(again, reviewer["ptyId"], "it attaches to the running terminal");
}

fn panes(workspace: &Value) -> Vec<Value> {
    fn walk(n: &Value, out: &mut Vec<Value>) {
        if n["type"] == "split" {
            walk(&n["first"], out);
            walk(&n["second"], out);
        } else {
            out.push(n.clone());
        }
    }
    let mut out = Vec::new();
    for t in workspace["tabs"].as_array().unwrap() {
        walk(&serde_json::from_str(t["layoutJson"].as_str().unwrap()).unwrap(), &mut out);
    }
    out
}

#[test]
fn an_app_that_never_answers_holds_nothing_up() {
    let s = Setup::new();
    let app = s.app("main", Box::new(|_| None));
    assert_eq!(s.ok(&["workspace", "list"])["appConnected"], true);
    everything(&s);
    std::fs::write(s.repo.join("README.md"), "hello").unwrap();
    let started = Instant::now();
    s.refused(&["file", "open", "README.md"], "no_app");
    assert!(started.elapsed() >= Duration::from_secs(9), "it had its ten seconds");
    // It was told of everything all the same.
    assert!(!app.heard("agent-signals-changed").is_empty());
    assert!(!app.heard("note-changed").is_empty());
    assert!(!app.heard("agent-control-effect").is_empty());
}

#[test]
fn two_apps_share_what_an_agent_does() {
    let s = Setup::new();
    // Both call their Window the same, as two desktop apps do.
    let laptop = s.app("window-a", Box::new(|r| (r["op"] == "unsaved.check").then(|| json!({ "result": { "unsaved": [] } }))));
    let desk = s.app(
        "window-a",
        Box::new(|r| match r["op"].as_str() {
            Some("file.open") => Some(json!({ "result": { "opened": true } })),
            Some("unsaved.check") => Some(json!({ "result": { "unsaved": ["draft.txt"] } })),
            _ => None,
        }),
    );
    let made = s.ok(&["worktree", "new", "shared"]);
    let name = made["workspace"].as_str().unwrap();
    let id = laptop.workspaces().into_iter().find(|w| w["name"] == name).unwrap()["id"].clone();
    for app in [&laptop, &desk] {
        until("an app was not told to open the worktree", 10, || {
            app.heard("workspaces-changed").iter().any(|p| p["opened"] == json!([id])).then_some(())
        });
    }
    assert_eq!(laptop.workspaces().iter().filter(|w| w["name"] == name).count(), 1);

    // Both show the flag; seen in one, it goes in the other.
    s.ok(&["notify", "Ready"]);
    let flag = |app: &App| app.heard("agent-signals-changed").last().map(|p| p["flag"].clone());
    until("no flag on the desk", 10, || flag(&desk).filter(|f| !f.is_null()));
    let shown = until("no flag on the laptop", 10, || flag(&laptop).filter(|f| !f.is_null()));
    laptop.call("agent_signal_clear", json!({ "profileId": "another", "paneId": s.pane, "flagId": shown["id"] }));
    assert_eq!(laptop.call("agent_signals_list", json!({ "profileId": PROFILE }))[0]["flag"]["id"], shown["id"]);
    laptop.call("agent_signal_clear", json!({ "profileId": PROFILE, "paneId": s.pane, "flagId": shown["id"] }));
    until("the flag stayed on the desk", 10, || flag(&desk).filter(Value::is_null));

    // The one the user types in shows the file.
    std::fs::write(s.repo.join("README.md"), "hello").unwrap();
    desk.call("pty_write", json!({ "ptyId": "caller", "data": "" }));
    s.ok(&["file", "open", "README.md"]);
    assert_eq!(desk.heard("agent-control-request").len(), 1);

    // Text not saved on the desk stops a close; with it gone, it ends for both.
    let why = s.refused(&["workspace", "close", name, "--force"], "unsaved");
    assert!(why.contains("draft.txt"), "{why}");
    drop(desk.connection);
    let gone = |app: &App| app.heard("workspaces-changed").iter().any(|p| p["closed"] == json!([id]));
    until("the desk never went", 10, || {
        let (code, _) = s.cli(&["workspace", "close", name, "--force"]);
        (code == 0).then_some(())
    });
    until("the laptop was not told of the close", 10, || gone(&laptop).then_some(()));
    assert!(!laptop.opened().contains(&id.as_str().unwrap().to_string()));

    // The app that started the caller's terminal went long ago; so did this
    // one. The calls go on.
    drop(laptop.connection);
    until("an app is still counted", 10, || (s.ok(&["workspace", "list"])["appConnected"] == false).then_some(()));
    s.ok(&["pane", "split"]);
}

#[test]
fn an_outdated_note_never_overwrites_an_agents() {
    let s = Setup::new();
    let app = s.app("main", Box::new(|_| None));
    let set = |content: &str, base: i64| {
        app.call("note_set", json!({ "workspaceId": s.home, "content": content, "baseRevision": base }))
    };
    let doc = |text: &str| json!({ "type": "doc", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": text }] }] }).to_string();
    assert_eq!(set(&doc("mine"), 0), json!({ "saved": true, "revision": 1 }));
    s.ok(&["notes", "append", "theirs"]);
    let late = set(&doc("mine, longer"), 1);
    assert_eq!(late["saved"], false, "{late}");
    assert_eq!(late["note"]["revision"], 2);
    let heard = until("the app never heard of the append", 10, || app.heard("note-changed").pop());
    assert_eq!((&heard["change"]["op"], &heard["baseRevision"], &heard["revision"]), (&json!("append"), &json!(1), &json!(2)));
    let text = s.ok(&["notes", "read"]).to_string();
    assert!(text.contains("mine") && text.contains("theirs") && !text.contains("longer"), "{text}");
}

/// ABUNDIO-60.
#[test]
fn a_new_worktree_runs_each_setup_command_on_its_own() {
    let s = Setup::new();
    let app = s.app("main", Box::new(|_| None));
    let setup = "echo one-$((1+1))\n\n  false\r\necho 'two  words' > made.txt; echo done-$((2+2))\n";
    app.call("workspace_update", json!({ "id": s.home, "updates": { "worktreeSetupCommands": setup } }));
    let made = s.ok(&["worktree", "new", "set-up"]);
    let name = made["workspace"].as_str().unwrap();
    let pane = s.ok(&["pane", "list", "--workspace", name])["panes"][0]["pane"].as_str().unwrap().to_string();
    s.shows(&pane, name, "one-2");
    s.shows(&pane, name, "done-4");
    let file = Path::new(made["folder"].as_str().unwrap()).join("made.txt");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "two  words\n");
}

/// ABUNDIO-59.
#[test]
fn a_new_worktree_compares_against_the_main_ones_base_branch() {
    let s = Setup::new();
    let app = s.app("main", Box::new(|_| None));
    let base = |name: &str| {
        let row = app.workspaces().into_iter().find(|w| w["name"] == name);
        row.unwrap_or_else(|| panic!("no Workspace {name}"))["baseBranch"].clone()
    };
    let set = |id: &str, to: Value| {
        app.call("workspace_update", json!({ "id": id, "updates": { "baseBranch": to } }));
    };
    let new = |branch: &str| s.ok(&["worktree", "new", branch])["workspace"].as_str().unwrap().to_string();

    let auto = new("auto");
    assert_eq!(base(&auto), Value::Null);

    set(&s.home, json!("develop"));
    let one = new("one");
    assert_eq!(base(&one), "develop");
    assert_eq!(base(&auto), Value::Null, "one that was there already keeps its own");

    // Asked from a linked worktree's Workspace, still the main one's.
    let id = app.workspaces().into_iter().find(|w| w["name"] == one.as_str()).unwrap()["id"].clone();
    set(id.as_str().unwrap(), json!("release"));
    let two = s.ok(&["worktree", "new", "two", "--workspace", &one])["workspace"].as_str().unwrap().to_string();
    assert_eq!(base(&two), "develop");

    // Worktrees made with git, added by an Agent: the one named and the rest.
    for name in ["by-hand", "beside"] {
        let folder = s.repo.parent().unwrap().join(name);
        git(&s.repo, &["worktree", "add", "-q", "-b", name, folder.to_str().unwrap()]);
    }
    s.ok(&["workspace", "add", s.repo.parent().unwrap().join("by-hand").to_str().unwrap()]);
    assert_eq!((base("by-hand"), base("beside")), (json!("develop"), json!("develop")));
}

#[test]
fn a_worktree_that_cannot_be_finished_leaves_nothing_behind() {
    let s = Setup::new();
    // Its Workspace's name is taken by an Agent already: refused up front.
    s.ok(&["agent", "start", "--handle", "Busy", "--kind", "stub"]);
    s.refused(&["worktree", "new", "later", "--agent", "stub", "--handle", "busy"], "handle");
    assert!(!s.repo.parent().unwrap().join("repo.worktrees/later").exists());
    s.refused(&["worktree", "new", "later", "--agent", "codex"], "not_found");
    assert!(git(&s.repo, &["branch", "--list", "later"]).trim().is_empty());
}

#[test]
fn a_worktree_whose_terminal_cannot_start_is_taken_back() {
    let s = Setup::new();
    let app = s.app("main", Box::new(|_| None));
    let set_shell = |path: &str| {
        let mut settings = app.call("host_settings_get", json!({}));
        settings["shellPath"] = json!(path);
        app.call("host_settings_set", json!({ "settings": settings }));
    };
    // There, but it cannot be run.
    let broken = s.repo.parent().unwrap().join("bin/bash");
    std::fs::write(&broken, "").unwrap();
    set_shell(broken.to_str().unwrap());
    let (code, why) = s.cli(&["worktree", "new", "halfway", "--agent", "stub"]);
    assert_ne!(code, 0, "{why}");
    assert!(!s.repo.parent().unwrap().join("repo.worktrees/halfway").exists(), "{why}");
    assert!(!git(&s.repo, &["worktree", "list"]).contains("halfway"));
    assert_eq!(app.workspaces().len(), 1);
    // The same call works once the cause is gone.
    set_shell("/bin/bash");
    s.ok(&["worktree", "new", "halfway", "--agent", "stub"]);

    // A Workspace kept from an earlier worktree there keeps its notes.
    let id = app.workspaces().into_iter().find(|w| w["name"] == "halfway").unwrap()["id"].clone();
    s.ok(&["notes", "append", "keep me", "--workspace", "halfway"]);
    s.ok(&["workspace", "close", "halfway", "--force"]);
    let folder = s.repo.parent().unwrap().join("repo.worktrees/halfway");
    git(&s.repo, &["worktree", "remove", "--force", folder.to_str().unwrap()]);
    set_shell(broken.to_str().unwrap());
    let (code, why) = s.cli(&["worktree", "new", "halfway", "--agent", "stub"]);
    assert_ne!(code, 0, "{why}");
    assert!(!folder.exists());
    assert!(app.call("note_get", json!({ "workspaceId": id }))["content"].to_string().contains("keep me"));
}

#[test]
fn a_workspace_whose_folder_is_gone_starts_nothing() {
    let s = Setup::new();
    let other = s.repo.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    s.ok(&["workspace", "add", other.to_str().unwrap()]);
    s.ok(&["workspace", "close", "other", "--force"]);
    std::fs::remove_dir(&other).unwrap();
    s.refused(&["agent", "start", "--kind", "stub", "--workspace", "other"], "folder_missing");
    s.refused(&["tab", "new", "--workspace", "other"], "folder_missing");
}

#[test]
fn a_file_of_a_closed_workspace_opens_it_in_every_app() {
    let s = Setup::new();
    let other = s.repo.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("a.md"), "hello").unwrap();
    s.ok(&["workspace", "add", other.to_str().unwrap()]);
    s.ok(&["workspace", "close", "other", "--force"]);
    let shows = |r: &Value| match r["op"].as_str() {
        Some("file.open") => Some(json!({ "result": { "opened": "tab" } })),
        _ => None,
    };
    let (one, two) = (s.app("window-a", Box::new(shows)), s.app("window-b", Box::new(shows)));
    let file = other.join("a.md");
    let shown = s.ok(&["file", "open", file.to_str().unwrap(), "--workspace", "other"]);
    assert_eq!(shown["opened"], "tab");
    let id = one.workspaces().into_iter().find(|w| w["name"] == "other").unwrap()["id"].clone();
    for app in [&one, &two] {
        until("an app was not told to open it", 10, || {
            app.heard("workspaces-changed").iter().any(|p| p["opened"] == json!([id])).then_some(())
        });
    }
    let asked = one.heard("agent-control-request").len() + two.heard("agent-control-request").len();
    assert_eq!(asked, 1, "one app shows the file");
}

#[test]
fn a_workspace_an_agent_opened_ends_once_both_apps_closed_it() {
    let s = Setup::new();
    let (one, two) = (s.app("main", Box::new(|_| None)), s.app("main", Box::new(|_| None)));
    // A call that comes in over the second app's connection.
    let folder = s.repo.parent().unwrap().join("shared");
    std::fs::create_dir_all(&folder).unwrap();
    let made = two.call(
        "control_call",
        json!({ "profileId": PROFILE, "label": "Agent One", "owner": "p", "requestId": "r1",
                "argv": ["workspace", "add", folder] }),
    );
    let id = one.workspaces().into_iter().find(|w| w["name"] == "shared").unwrap_or_else(|| panic!("{made}"))["id"].clone();
    let first = one.call("workspace_close", json!({ "id": id, "forget": true }));
    assert!(first.to_string().contains("kept"), "{first}");
    let last = two.call("workspace_close", json!({ "id": id, "forget": true }));
    assert!(!last.to_string().contains("kept"), "{last}");
}

#[test]
fn a_workspace_only_remembered_as_open_is_opened_for_a_call() {
    let s = Setup::new();
    let app = s.app("main", Box::new(|_| None));
    let folder = s.repo.parent().unwrap().join("later");
    std::fs::create_dir_all(&folder).unwrap();
    s.ok(&["workspace", "add", folder.to_str().unwrap()]);
    s.ok(&["agent", "start", "--kind", "stub", "--handle", "Sleeper", "--workspace", "later"]);
    s.ok(&["workspace", "close", "later", "--force"]);
    let id = app.workspaces().into_iter().find(|w| w["name"] == "later").unwrap()["id"].clone();
    // On the restore list, as after a start that reopens nothing.
    app.call("workspace_set_restore_opened", json!({ "id": id, "opened": true }));
    drop(app.connection);
    until("an app is still counted", 10, || (s.ok(&["workspace", "list"])["appConnected"] == false).then_some(()));
    let there = s.ok(&["agent", "list", "--workspace", "later"]);
    assert_eq!(there["agents"][0]["handle"], "Sleeper", "{there}");
}
