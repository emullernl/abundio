//! The real binary, run with a data folder of its own.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The server, killed when the test ends however it ends: a failed check
/// must not leave it running (it holds the test's output open).
struct Server(Child);

impl std::ops::Deref for Server {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}

impl std::ops::DerefMut for Server {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn server(dir: &std::path::Path) -> Server {
    // A home of its own: the server provisions Agent hooks and the skill at
    // start (Host settings, ADR-0064), never into the real user's configs.
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    Server(
        Command::new(env!("CARGO_BIN_EXE_abundio-server"))
            .args(["run", "--data-dir"])
            .arg(dir)
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}

/// Read the server's log until a line contains `needle`.
/// A process's log, line by line, read on a thread of its own: a line not
/// coming within 30 s ends it, so a test fails rather than hangs when the
/// server stops talking (a CI run once waited 45 minutes on one).
struct LogLines(std::sync::mpsc::Receiver<String>);

impl Iterator for LogLines {
    type Item = String;
    fn next(&mut self) -> Option<String> {
        self.0.recv_timeout(Duration::from_secs(30)).ok()
    }
}

fn log_lines(stderr: impl std::io::Read + Send + 'static) -> LogLines {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    LogLines(rx)
}

fn wait_for(lines: &mut impl Iterator<Item = String>, needle: &str) -> String {
    let start = Instant::now();
    for line in lines {
        if line.contains(needle) {
            return line;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "no {needle:?} in the log");
    }
    panic!("the log ended before {needle:?}");
}

#[test]
fn starts_alone_on_its_data_folder_and_stops_on_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = server(dir.path());
    let mut log = log_lines(first.stderr.take().unwrap());
    wait_for(&mut log, "hook server on 127.0.0.1:");
    wait_for(&mut log, "waiting for a Client");
    assert!(dir.path().join(abundio_core::app_paths::DATA_EPOCH).join("abundio.db").exists());
    // What a pane runs with is in the server's own folder.
    assert!(dir.path().join("hooks").join("abundio-hook.sh").exists());
    let integration = dir.path().join(abundio_core::app_paths::DATA_EPOCH).join("shell-integration");
    for name in [".zshrc", "abundio", "abundio-env"] {
        assert!(integration.join(name).exists(), "{name}");
    }
    let key = dir.path().join("env-master.key");
    assert_eq!(std::fs::read(&key).unwrap().len(), 32);
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
    }

    // A second server on the same folder is refused.
    let second = Command::new(env!("CARGO_BIN_EXE_abundio-server"))
        .args(["run", "--data-dir"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&second.stderr).contains("already running"));

    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(first.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    wait_for(&mut log, "stopped");
    assert!(first.wait().unwrap().success());
}

#[test]
fn stops_neatly_on_sigint() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(server.id() as i32), nix::sys::signal::Signal::SIGINT).unwrap();
    wait_for(&mut log, "SIGINT: stopping");
    wait_for(&mut log, "stopped");
    assert!(server.wait().unwrap().success());
}

/// A server with one terminal in it, running bash. bash on purpose: it hands
/// a blocked signal on to the programs it runs, while zsh unblocks it and
/// would hide the bug the two tests below are for.
struct BashOnAServer {
    client: std::sync::Arc<abundio_core::host_client::HostClient>,
    pty: String,
    _connection: abundio_core::host_client::HostProcess,
    _server: Server,
    _dirs: [tempfile::TempDir; 2],
}

impl BashOnAServer {
    fn start() -> Self {
        let (dir, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut server = server(dir.path());
        let mut log = log_lines(server.stderr.take().unwrap());
        wait_for(&mut log, "waiting for a Client");
        let (client, connection) =
            abundio_core::host_client::HostProcess::spawn(connect_command(dir.path()), std::sync::Arc::new(Quiet))
                .unwrap();
        let mut bash = BashOnAServer {
            client,
            pty: String::new(),
            _connection: connection,
            _server: server,
            _dirs: [dir, folder],
        };
        let folder = bash._dirs[1].path();
        let profile = "00000000-0000-0000-0000-000000000001";
        let ws = bash.call(
            "workspace_create",
            serde_json::json!({ "name": "R", "rootFolder": folder, "profileId": profile }),
        );
        let pty = bash.call(
            "pty_spawn",
            serde_json::json!({
                "cwd": folder, "cols": 80, "rows": 24, "workspaceId": ws["id"],
                "command": "bash --norc -i",
            }),
        );
        bash.pty = pty.as_str().unwrap().to_string();
        bash
    }

    fn call(&self, command: &str, args: serde_json::Value) -> serde_json::Value {
        self.client.request("w", command, args, Some(Duration::from_secs(10))).unwrap()
    }

    fn type_in(&self, data: &str) {
        self.call("pty_write", serde_json::json!({ "ptyId": self.pty, "data": data }));
    }

    /// Whether the screen shows `text`. The terminal echoes what is typed, so
    /// look for something only a command's output has.
    fn shows(&self, text: &str) -> bool {
        self.call("pty_read_screen", serde_json::json!({ "ptyId": self.pty, "visible": true }))
            .to_string()
            .contains(text)
    }
}

// In both, the sleep far outlasts the time allowed.

#[test]
fn ctrl_c_stops_a_program_in_its_terminal() {
    let bash = BashOnAServer::start();
    // The program says so itself, so it runs in the foreground by then.
    bash.type_in("sh -c 'echo RUNNING$((1+1)); exec sleep 300'\r");
    until("bash did not start the sleep", 20, || bash.shows("RUNNING2"));
    bash.type_in("\x03");
    bash.type_in("echo PROMPT$((1+1))\r");
    until("Ctrl+C did not stop the sleep", 10, || bash.shows("PROMPT2"));
}

#[test]
fn kill_stops_a_program_in_its_terminal() {
    let bash = BashOnAServer::start();
    // 143 is 128 + SIGTERM: the sleep ended by it.
    bash.type_in("sleep 300 & kill $!; wait $!; echo ENDED$?\r");
    until("kill did not stop the sleep", 10, || bash.shows("ENDED143"));
}

#[test]
fn prints_its_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_abundio-server")).arg("version").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("abundio-server "));
}

/// Host Check compares a login with the one the server started with.
#[test]
fn says_what_login_the_server_started_with() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let session = || {
        let out = Command::new(env!("CARGO_BIN_EXE_abundio-server"))
            .args(["session", "--data-dir"])
            .arg(dir.path())
            // As `server` starts it: `/etc/environment` may name it.
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        serde_json::from_str::<abundio_core::login_session::Report>(&text).unwrap()
    };
    assert_eq!(session().snapshot, None);
    let mut server = server(dir.path());
    let mut lines = log_lines(server.stderr.take().unwrap());
    wait_for(&mut lines, "waiting for a Client");
    let said = session();
    let saved = said.snapshot.unwrap();
    assert_eq!(saved.pid, server.id());
    assert!(abundio_core::login_session::differences(&saved.facts, &said.fresh).lines.is_empty());
    let mode = std::fs::metadata(dir.path().join("login-session.json")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

struct Quiet;

impl abundio_core::host_client::HostListener for Quiet {
    fn event(&self, _client: Option<&str>, _name: &str, _payload: serde_json::Value) {}
    fn pty(&self, _client: &str, _pty_id: &str, _bytes: &[u8]) {}
    fn closed(&self, _why: &str) {}
}

fn connect_command(dir: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_abundio-server"));
    c.args(["connect", "--data-dir"]).arg(dir);
    c
}

#[test]
fn the_app_reaches_the_server_through_connect() {
    use abundio_core::host_client::HostProcess;
    let dir = tempfile::tempdir().unwrap();

    // No server yet: connect says so.
    let Err(e) = HostProcess::spawn(connect_command(dir.path()), std::sync::Arc::new(Quiet)) else {
        panic!("connected to no server");
    };
    assert!(e.contains("no Abundio server is running"), "{e}");

    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    let hook_line = wait_for(&mut log, "hook server on 127.0.0.1:");
    let port: u16 = hook_line.rsplit(':').next().unwrap().trim().parse().unwrap();
    wait_for(&mut log, "waiting for a Client");
    // Agent control is answered on the Host: a token no pane holds is refused.
    {
        use std::io::{Read, Write};
        let mut http = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(http, "POST /control HTTP/1.1\r\nHost: x\r\nX-Abundio-Agent-Token: nope\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut answer = String::new();
        http.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        assert!(answer.contains("unauthorized"), "{answer}");
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.path().join("server.sock")), 0o600);
        assert_eq!(mode(dir.path()), 0o700);
    }

    let (client, process) = HostProcess::spawn(connect_command(dir.path()), std::sync::Arc::new(Quiet)).unwrap();
    assert_eq!(client.server_version, env!("CARGO_PKG_VERSION"));
    let pong = client
        .request("window-1", "server_ping", serde_json::Value::Null, Some(Duration::from_secs(10)))
        .unwrap();
    assert_eq!(pong["version"], env!("CARGO_PKG_VERSION"));
    wait_for(&mut log, "a Client connection opened");

    // The host commands run on the server: a Workspace, then a terminal in it.
    let call = |command: &str, args: serde_json::Value| {
        client.request("window-1", command, args, Some(Duration::from_secs(10)))
    };
    let profile = "00000000-0000-0000-0000-000000000001";
    let folder = tempfile::tempdir().unwrap();
    let ws = call(
        "workspace_create",
        serde_json::json!({ "name": "Remote", "rootFolder": folder.path(), "profileId": profile }),
    )
    .unwrap();
    let listed = call("workspace_list", serde_json::json!({ "profileId": profile })).unwrap();
    assert_eq!(listed[0]["id"], ws["id"]);
    let pty = call(
        "pty_spawn",
        serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24,
            "command": "/bin/echo made-on-the-host", "workspaceId": ws["id"],
        }),
    )
    .unwrap();
    let pty = pty.as_str().unwrap().to_string();
    let start = Instant::now();
    loop {
        let screen = call("pty_read_screen", serde_json::json!({ "ptyId": pty, "visible": true })).unwrap();
        if screen.as_array().unwrap().iter().any(|l| l.as_str().unwrap_or("").contains("made-on-the-host")) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no output: {screen}");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Files on the Host.
    let file = folder.path().join("notes.md");
    call("fs_write_file", serde_json::json!({ "path": file, "content": "# on the host" })).unwrap();
    let read = call("fs_read_file", serde_json::json!({ "path": file })).unwrap();
    assert_eq!(read["content"], "# on the host");
    let listed = call("fs_list_dir", serde_json::json!({ "path": folder.path() })).unwrap();
    assert_eq!(listed[0]["name"], "notes.md");
    // Notes and Prompt actions live on the Host too.
    call("note_set", serde_json::json!({ "workspaceId": ws["id"], "content": "remember", "baseRevision": 0 })).unwrap();
    assert_eq!(call("note_get", serde_json::json!({ "workspaceId": ws["id"] })).unwrap()["content"], "remember");
    let before = call("prompt_actions_list", serde_json::Value::Null).unwrap().as_array().unwrap().len();
    call(
        "prompt_action_create",
        serde_json::json!({ "action": { "name": "Review", "body": "Review this" } }),
    )
    .unwrap();
    let after = call("prompt_actions_list", serde_json::Value::Null).unwrap().as_array().unwrap().len();
    assert_eq!(after, before + 1);
    // A host command's error reaches the app as the command's own.
    let err = call("pty_resize", serde_json::json!({ "ptyId": "nope", "cols": 1, "rows": 1 })).unwrap_err();
    assert!(format!("{err:?}").contains("PTY not found"), "{err:?}");

    // The app goes: the server notices and keeps running.
    process.kill();
    wait_for(&mut log, "a Client connection closed");
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(server.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(server.wait().unwrap().success());
}

#[derive(Default)]
struct Windows {
    events: std::sync::Mutex<Vec<(String, String)>>,
    frames: std::sync::Mutex<Vec<(String, Vec<u8>)>>,
}

impl abundio_core::host_router::WindowSink for Windows {
    fn emit_to(&self, window: &str, event: &str, _payload: serde_json::Value) {
        self.events.lock().unwrap().push((window.to_string(), event.to_string()));
    }
    fn pty_frame(&self, window: &str, frame: &[u8]) {
        self.frames.lock().unwrap().push((window.to_string(), frame.to_vec()));
    }
}

#[test]
fn windows_on_a_host_get_its_answers_events_and_output() {
    let dir = tempfile::tempdir().unwrap();
    let target = abundio_core::host_router::HostTarget::Direct {
        server: env!("CARGO_BIN_EXE_abundio-server").into(),
        data_dir: Some(dir.path().to_string_lossy().into_owned()),
    };
    routes_windows_to(target, dir.path());
}

/// A login refresh keeps this app away from the Host: its connection ends,
/// nothing makes another, and its Windows are back by themselves after.
#[test]
fn a_paused_host_gets_no_connection_until_it_is_over() {
    use abundio_core::host_router::{ConnectMode, HostRouter, HostTarget};
    let dir = tempfile::tempdir().unwrap();
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let target = HostTarget::Direct {
        server: env!("CARGO_BIN_EXE_abundio-server").into(),
        data_dir: Some(dir.path().to_string_lossy().into_owned()),
    };
    let windows = std::sync::Arc::new(Windows::default());
    let router = HostRouter::new(windows.clone());
    router.set_backoff(vec![Duration::from_millis(50)]);
    router.bind("w1", Some("box"));
    router.connect("box", &target, &ConnectMode::Batch).unwrap();

    let first = router.pause("box");
    let second = router.pause("box");
    assert!(!router.is_connected("box"));
    assert!(windows.events.lock().unwrap().iter().any(|(w, e)| w == "w1" && e == "host-connection-lost"));
    assert!(router.connect("box", &target, &ConnectMode::Batch).unwrap_err().contains("new login"));
    router.retry_in_background("box", Duration::from_millis(1));
    drop(first);
    std::thread::sleep(Duration::from_millis(600));
    assert!(!router.is_connected("box"), "still kept away from by the second");
    drop(second);
    until("the Window did not get its Host back", 10, || router.is_connected("box"));
}

/// A server on `dir`, reached through `target`: answers, events and output
/// reach the Windows on it; it stops and comes back, and the router finds
/// it again by itself.
fn routes_windows_to(target: abundio_core::host_router::HostTarget, dir: &std::path::Path) {
    use abundio_core::host_router::HostRouter;
    let mut server = server(dir);
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");

    let windows = std::sync::Arc::new(Windows::default());
    let router = HostRouter::new(windows.clone());
    router.set_backoff(vec![Duration::from_millis(100), Duration::from_millis(300)]);
    if let Err(e) = router.connect("box", &target, &abundio_core::host_router::ConnectMode::Batch) {
        panic!("could not connect: {e}");
    }
    router.bind("w1", Some("box"));
    router.bind("w2", Some("box"));
    // A Window on this computer is not routed.
    assert!(router.call("local", "workspace_list", serde_json::json!({})).is_none());

    let call = |w: &str, command: &str, args: serde_json::Value| router.call(w, command, args).unwrap().unwrap();
    let profile = "00000000-0000-0000-0000-000000000001";
    let folder = tempfile::tempdir().unwrap();
    let ws = call("w1", "workspace_create", serde_json::json!({ "name": "R", "rootFolder": folder.path(), "profileId": profile }));
    let pty = format!("pty-{}", std::process::id());
    call("w1", "status_apply", serde_json::json!({ "ops": [{ "op": "init", "ptyId": pty, "mode": "shell" }] }));
    call(
        "w1",
        "pty_spawn",
        serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24, "ptyId": pty,
            "command": "/bin/echo routed-output", "workspaceId": ws["id"],
        }),
    );

    // The output reaches both Windows on the Host, framed as local output.
    let start = Instant::now();
    loop {
        let frames = windows.frames.lock().unwrap().clone();
        let seen = |w: &str| {
            frames.iter().any(|(win, f)| win == w && String::from_utf8_lossy(f).contains("routed-output"))
        };
        if seen("w1") && seen("w2") {
            assert!(frames.iter().all(|(w, _)| w != "local"));
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no output reached the Windows");
        std::thread::sleep(Duration::from_millis(50));
    }

    // A command that fails: its status goes to the Window that owns it only.
    let failing = format!("failing-{}", std::process::id());
    call("w1", "status_apply", serde_json::json!({ "ops": [{ "op": "init", "ptyId": failing, "mode": "shell" }] }));
    call(
        "w1",
        "pty_spawn",
        serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24, "ptyId": failing,
            "command": "/usr/bin/false", "workspaceId": ws["id"],
        }),
    );
    let start = Instant::now();
    loop {
        let events = windows.events.lock().unwrap().clone();
        if events.iter().any(|(w, e)| w == "w1" && e == "status-updates") {
            assert!(!events.iter().any(|(w, e)| w == "w2" && e == "status-updates"));
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no status update: {events:?}");
        std::thread::sleep(Duration::from_millis(50));
    }

    // The server goes: every Window on it hears so, and calls say so.
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(server.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(server.wait().unwrap().success());
    let start = Instant::now();
    while !windows.events.lock().unwrap().iter().any(|(w, e)| w == "w2" && e == "host-connection-lost") {
        assert!(start.elapsed() < Duration::from_secs(10), "no connection-lost event");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(router.call("w1", "workspace_list", serde_json::json!({})).unwrap().is_err());

    // It comes back: the router finds it again by itself, and its Windows
    // hear so. Until then each retry says when the next one is.
    let start = Instant::now();
    while !windows.events.lock().unwrap().iter().any(|(w, e)| w == "w1" && e == "host-reconnecting") {
        assert!(start.elapsed() < Duration::from_secs(10), "no retry was reported");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut again = self::server(dir);
    let mut log = log_lines(again.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let start = Instant::now();
    while !router.is_connected("box") {
        assert!(start.elapsed() < Duration::from_secs(15), "the router did not reconnect");
        std::thread::sleep(Duration::from_millis(50));
    }
    let start = Instant::now();
    while !windows.events.lock().unwrap().iter().any(|(w, e)| w == "w2" && e == "host-connected") {
        assert!(start.elapsed() < Duration::from_secs(5), "no host-connected event");
        std::thread::sleep(Duration::from_millis(50));
    }
    // The Workspace made before is there again.
    let list = call("w1", "workspace_list", serde_json::json!({ "profileId": profile }));
    assert!(list.to_string().contains(ws["id"].as_str().unwrap()), "{list}");
}

/// A Bundle on a Host, exported: written there, and as text for the app to
/// write on the user's computer.
#[test]
fn a_host_exports_a_bundle_to_its_disk_and_as_text() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let router = abundio_core::host_router::HostRouter::new(std::sync::Arc::new(Windows::default()));
    let target = abundio_core::host_router::HostTarget::Direct {
        server: env!("CARGO_BIN_EXE_abundio-server").into(),
        data_dir: Some(dir.path().to_str().unwrap().into()),
    };
    router.connect("box", &target, &abundio_core::host_router::ConnectMode::Batch).unwrap();
    router.bind("w1", Some("box"));
    let call = |command: &str, args: serde_json::Value| router.call_on("box", "w1", command, args);

    let folder = tempfile::tempdir().unwrap();
    let ws = call(
        "workspace_create",
        serde_json::json!({
            "name": "R", "rootFolder": folder.path(), "profileId": "00000000-0000-0000-0000-000000000001",
        }),
    )
    .unwrap();
    let id = &ws["id"];
    call(
        "env_vars_upsert",
        serde_json::json!({ "workspaceId": id, "bundle": "prod", "name": "KEY", "value": "a b" }),
    )
    .unwrap();

    let text = call("env_export_text", serde_json::json!({ "workspaceId": id, "bundle": "prod", "workspaceName": "R" })).unwrap();
    let text = text.as_str().unwrap();
    assert!(text.starts_with("# Abundio environment export — R / prod"), "{text}");
    assert!(text.ends_with("KEY=\"a b\"\n"), "{text}");

    let path = folder.path().join("prod.env");
    call(
        "env_export_to_path",
        serde_json::json!({ "workspaceId": id, "bundle": "prod", "workspaceName": "R", "path": path }),
    )
    .unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().ends_with("KEY=\"a b\"\n"));
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);

    // A Bundle that is not there is an error, never an empty text.
    assert!(call("env_export_text", serde_json::json!({ "workspaceId": id, "bundle": "nope", "workspaceName": "R" })).is_err());
}

/// What each Window of a `HostRouter` was told, with the payloads.
#[derive(Default)]
struct Told(std::sync::Mutex<Vec<(String, String, serde_json::Value)>>);

impl abundio_core::host_router::WindowSink for Told {
    fn emit_to(&self, window: &str, event: &str, payload: serde_json::Value) {
        self.0.lock().unwrap().push((window.to_string(), event.to_string(), payload));
    }
    fn pty_frame(&self, _window: &str, _frame: &[u8]) {}
}

impl Told {
    fn of(&self, window: &str, event: &str) -> Vec<serde_json::Value> {
        let told = self.0.lock().unwrap();
        told.iter().filter(|(w, e, _)| w == window && e == event).map(|(_, _, p)| p.clone()).collect()
    }
}

/// The **Watch offer** on a Host: typing a built-in Agent that is off there
/// reaches the Window through the app's router, its answer reaches every
/// Window on the Host, and *Not now* holds further offers back.
#[test]
fn typing_an_agent_that_is_off_on_a_host_offers_to_watch_it() {
    use abundio_core::host_router::{ConnectMode, HostRouter, HostTarget};
    let (dir, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let windows = std::sync::Arc::new(Told::default());
    let router = HostRouter::new(windows.clone());
    let target = HostTarget::Direct {
        server: env!("CARGO_BIN_EXE_abundio-server").into(),
        data_dir: Some(dir.path().to_string_lossy().into_owned()),
    };
    router.connect("box", &target, &ConnectMode::Batch).unwrap();
    // A remote Window, and one on this computer with a Joined profile.
    router.bind("remote", Some("box"));
    router.join("joined", "box");
    let call = |command: &str, args: serde_json::Value| router.call_on("box", "joined", command, args).unwrap();

    let mut settings = call("host_settings_get", serde_json::json!({}));
    settings["agentSwitches"]["codex"] = false.into();
    call("host_settings_set", serde_json::json!({ "settings": settings }));

    // A stand-in, typed by its path, so no real Agent on this machine starts.
    let codex = folder.path().join("codex");
    std::fs::write(&codex, "#!/bin/sh\necho RAN$((1+1))-$1\n").unwrap();
    std::fs::set_permissions(&codex, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let profile = "00000000-0000-0000-0000-000000000001";
    let ws = call("workspace_create", serde_json::json!({ "name": "R", "rootFolder": folder.path(), "profileId": profile }));
    let pty = format!("offer-{}", std::process::id());
    call("status_apply", serde_json::json!({ "ops": [{ "op": "init", "ptyId": pty, "mode": "shell" }] }));
    call(
        "pty_spawn",
        serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24, "ptyId": pty,
            "shell": "/bin/bash", "workspaceId": ws["id"],
        }),
    );
    let type_in = |data: &str| call("pty_write", serde_json::json!({ "ptyId": pty, "data": data }));
    let shows = |text: &str| {
        call("pty_read_screen", serde_json::json!({ "ptyId": pty, "visible": true })).to_string().contains(text)
    };

    type_in("./codex first\r");
    until("no Watch offer reached the Window", 30, || !windows.of("joined", "watch-offer").is_empty());
    assert_eq!(
        windows.of("joined", "watch-offer"),
        [serde_json::json!({ "ptyId": pty, "agentId": "codex", "kind": "watch", "fromHost": "box" })]
    );
    until("the stand-in never ran", 30, || shows("RAN2-first"));

    call("watch_offer_close", serde_json::json!({ "agentId": "codex", "paneId": "a", "snooze": true, "watched": false }));
    for window in ["joined", "remote"] {
        until("the answer did not reach a Window", 10, || !windows.of(window, "watch-offer-closed").is_empty());
        assert_eq!(
            windows.of(window, "watch-offer-closed"),
            [serde_json::json!({ "agentId": "codex", "watched": false, "paneId": "a", "paneOnly": false, "fromHost": "box" })]
        );
    }

    // After Not now: typed again, it runs and nothing is offered.
    type_in("./codex second\r");
    until("the stand-in did not run again", 30, || shows("RAN2-second"));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(windows.of("joined", "watch-offer").len(), 1);
}

/// What one desktop app heard from the server.
#[derive(Default)]
struct Heard {
    events: std::sync::Mutex<Vec<(Option<String>, String)>>,
}

impl abundio_core::host_client::HostListener for Heard {
    fn event(&self, client: Option<&str>, name: &str, _payload: serde_json::Value) {
        self.events.lock().unwrap().push((client.map(String::from), name.to_string()));
    }
    fn pty(&self, _client: &str, _pty_id: &str, _bytes: &[u8]) {}
    fn closed(&self, _why: &str) {}
}

fn until(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(secs), "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Phase 9: two desktop apps on one Host, each with a Window on the same
/// Profile. What one changes reaches the other; a pane's PTY takes the size
/// of whichever app last acted on it.
#[test]
fn two_apps_on_one_host_share_its_profile_and_take_turns_sizing_a_pane() {
    use abundio_core::host_client::HostProcess;
    let dir = tempfile::tempdir().unwrap();
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let (heard_a, heard_b) = (std::sync::Arc::new(Heard::default()), std::sync::Arc::new(Heard::default()));
    let (a, _pa) = HostProcess::spawn(connect_command(dir.path()), heard_a.clone()).unwrap();
    let (b, _pb) = HostProcess::spawn(connect_command(dir.path()), heard_b.clone()).unwrap();
    let call = |app: &abundio_core::host_client::HostClient, w: &str, command: &str, args: serde_json::Value| {
        app.request(w, command, args, Some(Duration::from_secs(10))).unwrap()
    };
    let profile = "00000000-0000-0000-0000-000000000001";
    call(&a, "laptop", "client_profile_set", serde_json::json!({ "profileId": profile }));
    call(&b, "desk", "client_profile_set", serde_json::json!({ "profileId": profile }));

    // A Tab made on the laptop reaches the desk's Window.
    let folder = tempfile::tempdir().unwrap();
    let ws = call(&a, "laptop", "workspace_create", serde_json::json!({ "name": "R", "rootFolder": folder.path(), "profileId": profile }));
    call(&a, "laptop", "tab_create", serde_json::json!({ "workspaceId": ws["id"], "name": "Two" }));
    until("the desk never heard of the new Tab", 10, || {
        heard_b.events.lock().unwrap().iter().any(|(c, e)| c.as_deref() == Some("desk") && e == "tabs-changed")
    });
    assert!(!heard_a.events.lock().unwrap().iter().any(|(_, e)| e == "tabs-changed"), "the laptop made it");

    // A pane that prints its size whenever it changes.
    let script = folder.path().join("sizes.sh");
    std::fs::write(&script, "trap 'stty size' WINCH\nstty size\nwhile :; do sleep 0.1; done\n").unwrap();
    let pty = call(
        &a,
        "laptop",
        "pty_spawn",
        serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24, "workspaceId": ws["id"],
            "command": format!("/bin/sh {}", script.display()),
        }),
    );
    let pty = pty.as_str().unwrap().to_string();
    let last_size = || {
        let screen = call(&b, "desk", "pty_read_screen", serde_json::json!({ "ptyId": pty, "visible": true }));
        screen
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|l| l.as_str())
            .filter(|l| l.split_whitespace().count() == 2 && l.split_whitespace().all(|w| w.parse::<u16>().is_ok()))
            .last()
            .map(|l| l.trim().to_string())
    };
    until("the pane never printed its size", 10, || last_size().as_deref() == Some("24 80"));

    // The desk app opens the Profile: the laptop's pane still runs, so it
    // reattaches (no second shell) and takes the pane's status as it is.
    let alive = call(&b, "desk", "pty_alive", serde_json::json!({ "ptyIds": [pty, "gone-pty"] }));
    assert_eq!(alive, serde_json::json!([pty]));
    call(&a, "laptop", "status_apply", serde_json::json!({ "ops": [{ "op": "init", "ptyId": pty, "mode": "shell" }] }));
    let joined = call(&b, "desk", "status_apply", serde_json::json!({ "ops": [{ "op": "init", "ptyId": pty, "mode": null }] }));
    assert_eq!(joined[0]["ptyId"], pty, "the desk did not get the pane's status");
    // A rename and a note save on the laptop reach the desk.
    call(&a, "laptop", "workspace_update", serde_json::json!({ "id": ws["id"], "updates": { "name": "Renamed" } }));
    call(&a, "laptop", "note_set", serde_json::json!({ "workspaceId": ws["id"], "content": "from the laptop", "baseRevision": 0 }));
    until("the desk never heard of the rename and the note", 10, || {
        let heard = heard_b.events.lock().unwrap().clone();
        let has = |e: &str| heard.iter().any(|(c, n)| c.as_deref() == Some("desk") && n == e);
        has("workspaces-changed") && has("note-changed")
    });
    // Each app sizes its own view: the last one wins.
    call(&a, "laptop", "pty_resize", serde_json::json!({ "ptyId": pty, "cols": 100, "rows": 30 }));
    until("the laptop's resize", 10, || last_size().as_deref() == Some("30 100"));
    call(&b, "desk", "pty_resize", serde_json::json!({ "ptyId": pty, "cols": 160, "rows": 50 }));
    until("the desk's resize", 10, || last_size().as_deref() == Some("50 160"));
    // Typing on the laptop gives the pane the laptop's size again.
    call(&a, "laptop", "pty_write", serde_json::json!({ "ptyId": pty, "data": "" }));
    until("typing on the laptop", 10, || last_size().as_deref() == Some("30 100"));
    // The laptop app goes: its size no longer counts.
    drop(_pa);
    call(&b, "desk", "pty_write", serde_json::json!({ "ptyId": pty, "data": "" }));
    until("typing on the desk", 10, || last_size().as_deref() == Some("50 160"));

    nix::sys::signal::kill(nix::unistd::Pid::from_raw(server.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(server.wait().unwrap().success());
}

/// Phase 9 skip-ahead: an app that stops reading while a pane floods its
/// output falls behind on that pane; once it reads again it gets the pane's
/// screen as a snapshot, then live output, and the PTY never waited for it.
#[test]
fn an_app_that_falls_behind_skips_ahead_to_the_screen() {
    use abundio_core::host_client::HostProcess;
    use abundio_core::host_protocol::{self, Frame, Message};
    use abundio_core::screen_snapshot::RESYNC_MARK;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");

    // The slow app: it shakes hands, then reads nothing for a while.
    let mut slow = connect_command(dir.path()).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut to_server = slow.stdin.take().unwrap();
    let mut from_server = std::io::BufReader::new(slow.stdout.take().unwrap());
    Frame::Message(host_protocol::hello()).write_to(&mut to_server).unwrap();
    assert!(matches!(Frame::read_from(&mut from_server).unwrap(), Some(Frame::Message(Message::Welcome { .. }))));

    // The quick app makes a pane that floods once told to.
    let (quick, _qp) = HostProcess::spawn(connect_command(dir.path()), std::sync::Arc::new(Quiet)).unwrap();
    let call = |command: &str, args: serde_json::Value| quick.request("w", command, args, Some(Duration::from_secs(10))).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let profile = "00000000-0000-0000-0000-000000000001";
    let ws = call("workspace_create", serde_json::json!({ "name": "R", "rootFolder": folder.path(), "profileId": profile }));
    let script = folder.path().join("flood.sh");
    std::fs::write(
        &script,
        // Far more than every buffer between the server and the slow app can
        // hold (socket buffers alone are ~200 KB each way on stock Linux), so
        // it surely falls behind: 40,000 lines once fit on a CI runner. Made
        // by seq and sed, not a shell loop, so it takes a fraction of a second
        // and leaves the CPU to the tests running beside it.
        "while [ ! -f go ]; do sleep 0.1; done\nseq 0 399999 | sed 's/^/flood line /'\necho FLOOD-DONE\nwhile :; do sleep 1; done\n",
    )
    .unwrap();
    let pty = call(
        "pty_spawn",
        serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24, "workspaceId": ws["id"],
            "command": format!("/bin/sh {}", script.display()),
        }),
    );
    let pty = pty.as_str().unwrap().to_string();
    std::fs::write(folder.path().join("go"), "").unwrap();
    // The PTY never waits for the slow app: the flood ends regardless.
    let start = Instant::now();
    loop {
        let screen = call("pty_read_screen", serde_json::json!({ "ptyId": pty, "visible": true }));
        if screen.to_string().contains("FLOOD-DONE") {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "the flood never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    wait_for(&mut log, "fell behind on");

    // Reading again: a snapshot of the screen arrives, with the flood's end.
    let (tx, rx) = std::sync::mpsc::channel();
    let pty2 = pty.clone();
    std::thread::spawn(move || {
        while let Ok(Some(frame)) = Frame::read_from(&mut from_server) {
            if let Frame::Pty { pty_id, bytes, .. } = frame {
                if pty_id == pty2 && bytes.starts_with(RESYNC_MARK) {
                    let _ = tx.send(bytes);
                    return;
                }
            }
        }
    });
    let snapshot = rx.recv_timeout(Duration::from_secs(20)).expect("no snapshot arrived");
    let text = String::from_utf8_lossy(&snapshot);
    assert!(text.contains("FLOOD-DONE"), "the snapshot is not the screen now");
    assert!(text.contains("flood line 399999"));
    wait_for(&mut log, "skipped ahead on");

    let _ = slow.kill();
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(server.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(server.wait().unwrap().success());
}

/// Phase 9 skip-ahead as the app lives it: the desktop's router, its
/// connection paused (SIGSTOP, as a stalled link) while a pane floods,
/// then resumed. The Window ends with the snapshot, then live output.
#[test]
fn a_paused_connection_brings_its_windows_the_screen() {
    use abundio_core::host_router::{ConnectMode, HostRouter, HostTarget};
    use abundio_core::screen_snapshot::RESYNC_MARK;
    let dir = tempfile::tempdir().unwrap();
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let windows = std::sync::Arc::new(Windows::default());
    let router = HostRouter::new(windows.clone());
    let target = HostTarget::Direct {
        server: env!("CARGO_BIN_EXE_abundio-server").into(),
        data_dir: Some(dir.path().to_string_lossy().into_owned()),
    };
    router.connect("box", &target, &ConnectMode::Batch).unwrap();
    router.bind("w1", Some("box"));
    let call = |command: &str, args: serde_json::Value| router.call("w1", command, args).unwrap().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let profile = "00000000-0000-0000-0000-000000000001";
    let ws = call("workspace_create", serde_json::json!({ "name": "R", "rootFolder": folder.path(), "profileId": profile }));
    let script = folder.path().join("flood.sh");
    std::fs::write(&script, "while [ ! -f go ]; do sleep 0.1; done\nseq 1 300000\necho FLOOD-DONE\nwhile :; do sleep 1; done\n").unwrap();
    let pty = call(
        "pty_spawn",
        serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24, "workspaceId": ws["id"],
            "command": format!("/bin/sh {}", script.display()),
        }),
    );
    let pty = pty.as_str().unwrap().to_string();
    // Pause the connection, as a stalled link would.
    let connect_pid = {
        let out = Command::new("pgrep").args(["-f", &format!("connect --data-dir {}", dir.path().display())]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert!(!connect_pid.is_empty(), "no connect process");
    Command::new("kill").args(["-STOP", &connect_pid]).status().unwrap();
    std::fs::write(folder.path().join("go"), "").unwrap();
    wait_for(&mut log, "fell behind on");
    std::thread::sleep(Duration::from_secs(3));
    Command::new("kill").args(["-CONT", &connect_pid]).status().unwrap();
    wait_for(&mut log, "skipped ahead on");
    // What reached the Window for this pane, in order.
    let start = Instant::now();
    loop {
        let frames = windows.frames.lock().unwrap().clone();
        let mine: Vec<Vec<u8>> = frames
            .iter()
            .filter(|(w, _)| w == "w1")
            .filter_map(|(_, f)| {
                let n = f[0] as usize;
                (f[1..1 + n] == *pty.as_bytes()).then(|| f[1 + n..].to_vec())
            })
            .collect();
        if let Some(i) = mine.iter().position(|d| d.starts_with(RESYNC_MARK)) {
            let after: Vec<u8> = mine[i..].concat();
            if String::from_utf8_lossy(&after).contains("FLOOD-DONE") {
                break;
            }
        }
        assert!(start.elapsed() < Duration::from_secs(20), "no snapshot reached the Window ({} frames)", mine.len());
        std::thread::sleep(Duration::from_millis(100));
    }
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(server.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(server.wait().unwrap().success());
}

/// Phase 10: an app back on a Host after being away asks for its panes'
/// screens, and gets each as a snapshot on its output.
#[test]
fn an_app_back_from_away_gets_its_panes_screens() {
    use abundio_core::host_client::HostProcess;
    use abundio_core::screen_snapshot::RESYNC_MARK;
    #[derive(Default)]
    struct Frames(std::sync::Mutex<Vec<(String, Vec<u8>)>>);
    impl abundio_core::host_client::HostListener for Frames {
        fn event(&self, _c: Option<&str>, _n: &str, _p: serde_json::Value) {}
        fn pty(&self, _c: &str, pty_id: &str, bytes: &[u8]) {
            self.0.lock().unwrap().push((pty_id.to_string(), bytes.to_vec()));
        }
        fn closed(&self, _why: &str) {}
    }
    let dir = tempfile::tempdir().unwrap();
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let frames = std::sync::Arc::new(Frames::default());
    let (app, _p) = HostProcess::spawn(connect_command(dir.path()), frames.clone()).unwrap();
    let call = |command: &str, args: serde_json::Value| app.request("w", command, args, Some(Duration::from_secs(10))).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let profile = "00000000-0000-0000-0000-000000000001";
    let ws = call("workspace_create", serde_json::json!({ "name": "R", "rootFolder": folder.path(), "profileId": profile }));
    // A script, as pty_spawn splits a command at whitespace and honours no
    // quotes: `sh -c 'echo …'` once passed on macOS only because its sh named
    // the broken script's error after the word "screen-before;".
    let script = folder.path().join("before.sh");
    std::fs::write(&script, "echo screen-before\nsleep 30\n").unwrap();
    let pty = call(
        "pty_spawn",
        serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24, "workspaceId": ws["id"],
            "command": format!("/bin/sh {}", script.display()),
        }),
    );
    let pty = pty.as_str().unwrap().to_string();
    until("the pane never printed", 30, || {
        call("pty_read_screen", serde_json::json!({ "ptyId": pty, "visible": true })).to_string().contains("screen-before")
    });
    call("pty_resync", serde_json::json!({ "ptyIds": [pty] }));
    until("no snapshot came", 30, || {
        frames
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|(id, b)| id == &pty && b.starts_with(RESYNC_MARK) && String::from_utf8_lossy(b).contains("screen-before"))
    });
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(server.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(server.wait().unwrap().success());
}

/// ADR-0011 amendment: the Host measures its machine and pushes the load to
/// a connected app on the local cadence.
#[test]
fn a_host_pushes_its_machine_load_to_a_connected_app() {
    use abundio_core::host_client::HostProcess;
    #[derive(Default)]
    struct LoadHeard(std::sync::Mutex<Vec<(Instant, serde_json::Value)>>);
    impl abundio_core::host_client::HostListener for LoadHeard {
        fn event(&self, client: Option<&str>, name: &str, payload: serde_json::Value) {
            if client.is_none() && name == "app-metrics" {
                self.0.lock().unwrap().push((Instant::now(), payload));
            }
        }
        fn pty(&self, _c: &str, _p: &str, _b: &[u8]) {}
        fn closed(&self, _why: &str) {}
    }
    let dir = tempfile::tempdir().unwrap();
    let mut server = server(dir.path());
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let heard = std::sync::Arc::new(LoadHeard::default());
    let (_app, _p) = HostProcess::spawn(connect_command(dir.path()), heard.clone()).unwrap();

    until("no machine load sample arrived", 10, || heard.0.lock().unwrap().len() >= 1);
    let first = heard.0.lock().unwrap()[0].clone();
    let p = &first.1;
    let cpu = p["cpuPercent"].as_f64().unwrap();
    assert!((0.0..=100.0).contains(&cpu), "{p}");
    let used = p["memoryUsedBytes"].as_u64().unwrap();
    let total = p["memoryTotalBytes"].as_u64().unwrap();
    assert!(total > 0 && used > 0 && used <= total, "{p}");

    // The next one follows at about the local cadence.
    until("no second machine load sample arrived", 10, || heard.0.lock().unwrap().len() >= 2);
    let samples = heard.0.lock().unwrap().clone();
    let gap = samples[1].0.duration_since(samples[0].0);
    assert!(gap >= Duration::from_millis(1000) && gap <= Duration::from_secs(5), "{gap:?}");
}

// ── A Host's GitHub account (ADR-0095): a stand-in `gh` first on the
//    server's login-shell PATH. Never the real GitHub.

/// A home folder the server uses (as `server(dir)` does) whose login shell has
/// `$HOME/bin/gh` first on its PATH, with a small stand-in `gh` and the
/// recorded answers in files. `mode` selects the answer:
/// `account`, `unauth`, `missing`, `slow` or `failure`.
fn gh_setup(dir: &std::path::Path, mode: &str) {
    use std::os::unix::fs::PermissionsExt;
    let home = dir.join("home");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let export = "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n";
    for name in [".profile", ".bash_profile", ".bashrc", ".zshenv", ".zshrc", ".zprofile"] {
        std::fs::write(home.join(name), export).unwrap();
    }
    std::fs::write(home.join("mode"), mode).unwrap();
    std::fs::write(home.join("notifications.json"), "[]").unwrap();
    // acme/lib is the repository asked for; acme/other must be filtered out.
    std::fs::write(
        home.join("prs.json"),
        r#"{"data":{"reviewRequested":{"nodes":[
            {"number":5,"title":"Host PR","url":"https://github.com/acme/lib/pull/5","createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-02T00:00:00Z","author":{"login":"buildbot"},"repository":{"nameWithOwner":"acme/lib"}},
            {"number":6,"title":"Other PR","url":"https://github.com/acme/other/pull/6","author":{"login":"buildbot"},"repository":{"nameWithOwner":"acme/other"}}
        ]},"mine":{"nodes":[]}}}"#,
    )
    .unwrap();
    std::fs::write(
        home.join("visibility.json"),
        r#"{"data":{"r0":{"nameWithOwner":"acme/lib"}}}"#,
    )
    .unwrap();
    let script = r#"#!/bin/sh
mode=$(cat "$HOME/mode")
case "$1" in
  --version)
    if [ "$mode" = missing ]; then exit 127; fi
    echo "gh version 2.0.0"; exit 0 ;;
  auth)
    if [ "$mode" = unauth ]; then exit 1; fi
    exit 0 ;;
esac
if [ "$1" = "api" ] && [ "$2" = "user" ]; then
  if [ "$mode" = slow ]; then sleep 2; fi
  echo buildbot; exit 0
fi
case "$*" in
  *"api -X PATCH"*) printf '%s\n' "$*" >> "$HOME/gh-args.log"; exit 0 ;;
  *notifications*) cat "$HOME/notifications.json"; exit 0 ;;
  *"review-requested:@me"*)
    if [ "$mode" = slow ]; then sleep 2; fi
    if [ "$mode" = failure ]; then
      echo "gh: Post https://api.github.com/graphql: dial tcp: lookup api.github.com: no such host" >&2
      exit 1
    fi
    cat "$HOME/prs.json"; exit 0 ;;
  *"repository(owner:"*)
    if [ "$mode" = slow ]; then sleep 2; fi
    cat "$HOME/visibility.json"; exit 0 ;;
esac
exit 0
"#;
    let gh = bin.join("gh");
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn gh_server(dir: &std::path::Path, mode: &str) -> Server {
    gh_setup(dir, mode);
    server(dir)
}

/// A connected app talking to a server with the stand-in `gh`.
fn gh_app(dir: &std::path::Path, mode: &str) -> (Server, LogLines, std::sync::Arc<abundio_core::host_client::HostClient>, abundio_core::host_client::HostProcess) {
    use abundio_core::host_client::HostProcess;
    let mut server = gh_server(dir, mode);
    let mut log = log_lines(server.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let (app, process) = HostProcess::spawn(connect_command(dir), std::sync::Arc::new(Quiet)).unwrap();
    (server, log, app, process)
}

#[test]
fn a_host_fetches_prs_with_its_own_account_for_the_repositories_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, _log, app, _p) = gh_app(dir.path(), "account");
    // One unread thread for the asked repository (read by the stand-in `gh`
    // on each call, so written after the setup).
    let home = dir.path().join("home");
    std::fs::write(
        home.join("notifications.json"),
        r#"[{"id":"99","subject":{"type":"PullRequest","url":"https://api.github.com/repos/acme/lib/pulls/5"}}]"#,
    )
    .unwrap();
    let answer = app
        .request(
            "w",
            "pr_host_fetch",
            serde_json::json!({ "repositories": ["acme/lib"] }),
            Some(Duration::from_secs(10)),
        )
        .unwrap();
    assert_eq!(answer["ghAvailable"], true);
    assert_eq!(answer["ghAuthenticated"], true);
    assert_eq!(answer["account"], "buildbot");
    // Filtered to the repository asked: the account's other PR is not sent.
    let review = answer["reviewRequested"].as_array().unwrap();
    assert_eq!(review.len(), 1, "{answer}");
    assert_eq!(review[0]["number"], 5);
    assert_eq!(review[0]["repository"], "acme/lib");
    assert_eq!(review[0]["unreadThreadId"], "99");
    assert_eq!(answer["visibleRepositories"], serde_json::json!(["acme/lib"]));
    assert!(answer["error"].is_null());

    // Marking a thread read uses the Host's account.
    app.request(
        "w",
        "pr_host_mark_read",
        serde_json::json!({ "threadId": "99" }),
        Some(Duration::from_secs(10)),
    )
    .unwrap();
    let args = std::fs::read_to_string(home.join("gh-args.log")).unwrap();
    assert!(args.contains("api -X PATCH notifications/threads/99"), "{args}");
}

#[test]
fn a_host_not_signed_in_says_so_and_returns_no_prs() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, _log, app, _p) = gh_app(dir.path(), "unauth");
    let answer = app
        .request(
            "w",
            "pr_host_fetch",
            serde_json::json!({ "repositories": ["acme/lib"] }),
            Some(Duration::from_secs(10)),
        )
        .unwrap();
    assert_eq!(answer["ghAvailable"], true);
    assert_eq!(answer["ghAuthenticated"], false);
    assert_eq!(answer["reviewRequested"].as_array().unwrap().len(), 0);
    assert_eq!(answer["visibleRepositories"].as_array().unwrap().len(), 0);
}

#[test]
fn a_host_without_gh_says_it_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, _log, app, _p) = gh_app(dir.path(), "missing");
    let answer = app
        .request(
            "w",
            "pr_host_fetch",
            serde_json::json!({ "repositories": ["acme/lib"] }),
            Some(Duration::from_secs(10)),
        )
        .unwrap();
    assert_eq!(answer["ghAvailable"], false);
    assert_eq!(answer["ghAuthenticated"], false);
}

#[test]
fn a_failed_host_fetch_carries_a_friendly_error() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, _log, app, _p) = gh_app(dir.path(), "failure");
    let answer = app
        .request(
            "w",
            "pr_host_fetch",
            serde_json::json!({ "repositories": ["acme/lib"] }),
            Some(Duration::from_secs(10)),
        )
        .unwrap();
    assert_eq!(answer["ghAvailable"], true);
    assert_eq!(answer["ghAuthenticated"], true);
    assert_eq!(
        answer["error"],
        "Can't reach GitHub — check your internet connection."
    );
    assert_eq!(answer["reviewRequested"].as_array().unwrap().len(), 0);
}

#[test]
fn a_slow_host_times_out_to_a_caller_with_a_limit_and_answers_again_after() {
    use abundio_core::host_client::RequestError;
    let dir = tempfile::tempdir().unwrap();
    let (_server, _log, app, _p) = gh_app(dir.path(), "slow");
    // The poller's own limit is 30 s; here a short one shows the client's
    // timeout fires and the connection survives for the next answer.
    let timed_out = app
        .request(
            "w",
            "pr_host_fetch",
            serde_json::json!({ "repositories": ["acme/lib"] }),
            Some(Duration::from_millis(100)),
        )
        .unwrap_err();
    assert_eq!(timed_out, RequestError::TimedOut);
    let answer = app
        .request(
            "w",
            "pr_host_fetch",
            serde_json::json!({ "repositories": ["acme/lib"] }),
            Some(Duration::from_secs(10)),
        )
        .unwrap();
    assert_eq!(answer["account"], "buildbot");
    assert_eq!(answer["reviewRequested"].as_array().unwrap().len(), 1);
}

/// ADR-0096: after the server restarts, every app showing the Profile starts
/// the same pane again by itself. One PTY runs, both apps get its id and can
/// read its screen; a deliberate restart (`replacesPtyId`) still replaces it,
/// and the other app restarting it too attaches to the new one.
#[test]
fn two_apps_starting_one_pane_after_a_server_restart_get_one_pty() {
    use abundio_core::host_client::HostProcess;
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let profile = "00000000-0000-0000-0000-000000000001";
    let script = folder.path().join("pane.sh");
    std::fs::write(&script, "echo pane-up-$$\nsleep 60\n").unwrap();
    let spawn_args = |pty_id: &str, replaces: Option<&str>, ws: &serde_json::Value| {
        let mut args = serde_json::json!({
            "cwd": folder.path(), "cols": 80, "rows": 24, "workspaceId": ws,
            "command": format!("/bin/sh {}", script.display()),
            "logId": "pane-1", "ptyId": pty_id,
        });
        if let Some(r) = replaces {
            args["replacesPtyId"] = serde_json::json!(r);
        }
        args
    };

    // Before: one app, one pane running.
    let mut first = server(dir.path());
    let mut log = log_lines(first.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let (a, pa) = HostProcess::spawn(connect_command(dir.path()), std::sync::Arc::new(Quiet)).unwrap();
    let call = |app: &abundio_core::host_client::HostClient, w: &str, command: &str, args: serde_json::Value| {
        app.request(w, command, args, Some(Duration::from_secs(10))).unwrap()
    };
    let ws = call(&a, "laptop", "workspace_create", serde_json::json!({ "name": "R", "rootFolder": folder.path(), "profileId": profile }));
    let ws = ws["id"].clone();
    let before = call(&a, "laptop", "pty_spawn", spawn_args("before", None, &ws));
    assert_eq!(before, "before");
    drop(pa);
    drop(a);

    // The server stops, and starts again on the same data folder.
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(first.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(first.wait().unwrap().success());
    let mut second = server(dir.path());
    let mut log = log_lines(second.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let (a, _pa) = HostProcess::spawn(connect_command(dir.path()), std::sync::Arc::new(Quiet)).unwrap();
    let (b, _pb) = HostProcess::spawn(connect_command(dir.path()), std::sync::Arc::new(Quiet)).unwrap();
    for (app, w) in [(&a, "laptop"), (&b, "desk")] {
        call(app, w, "client_profile_set", serde_json::json!({ "profileId": profile }));
        assert_eq!(call(app, w, "pty_alive", serde_json::json!({ "ptyIds": ["before"] })), serde_json::json!([]));
    }

    // Both apps start the pane at once, each with an id of its own.
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let starts: Vec<_> = [(a.clone(), "laptop", "from-laptop"), (b.clone(), "desk", "from-desk")]
        .into_iter()
        .map(|(app, w, id)| {
            let (gate, args) = (gate.clone(), spawn_args(id, None, &ws));
            std::thread::spawn(move || {
                gate.wait();
                app.request(w, "pty_spawn", args, Some(Duration::from_secs(10))).unwrap()
            })
        })
        .collect();
    let ids: Vec<String> = starts.into_iter().map(|t| t.join().unwrap().as_str().unwrap().to_string()).collect();
    assert_eq!(ids[0], ids[1], "two PTYs for one pane: {ids:?}");
    let pty = ids[0].clone();
    let alive = call(&a, "laptop", "pty_alive", serde_json::json!({ "ptyIds": ["from-laptop", "from-desk"] }));
    assert_eq!(alive, serde_json::json!([pty]), "exactly one PTY runs");
    let shows = |app: &abundio_core::host_client::HostClient, w: &str, id: &str| {
        call(app, w, "pty_read_screen", serde_json::json!({ "ptyId": id, "visible": true })).to_string().contains("pane-up-")
    };
    until("the laptop never saw the pane's screen", 30, || shows(&a, "laptop", &pty));
    until("the desk never saw the pane's screen", 30, || shows(&b, "desk", &pty));

    // A deliberate restart replaces it; the other app restarting it too,
    // naming the same old PTY, attaches to the new one.
    let restarted = call(&a, "laptop", "pty_spawn", spawn_args("restarted", Some(&pty), &ws));
    assert_eq!(restarted, "restarted");
    let late = call(&b, "desk", "pty_spawn", spawn_args("late", Some(&pty), &ws));
    assert_eq!(late, "restarted");
    let alive = call(&b, "desk", "pty_alive", serde_json::json!({ "ptyIds": [pty, "restarted", "late"] }));
    assert_eq!(alive, serde_json::json!(["restarted"]));

    nix::sys::signal::kill(nix::unistd::Pid::from_raw(second.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(second.wait().unwrap().success());
}

/// ABUNDIO-55 (ADR-0097): a test Host with a script that runs until it is
/// ended, and a way to start it in a Workspace's pane.
struct CloseSetup {
    _dir: tempfile::TempDir,
    folder: tempfile::TempDir,
    server: Server,
    log: LogLines,
    script: std::path::PathBuf,
}

const CLOSE_PROFILE: &str = "00000000-0000-0000-0000-000000000001";

impl CloseSetup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("pane.sh");
        std::fs::write(&script, "echo pane-up\nsleep 60\n").unwrap();
        let mut server = server(dir.path());
        let mut log = log_lines(server.stderr.take().unwrap());
        wait_for(&mut log, "waiting for a Client");
        CloseSetup { _dir: dir, folder, server, log, script }
    }

    /// A desktop app connected to the Host, its Window `w` showing the Profile.
    fn app(&self, w: &str) -> (std::sync::Arc<abundio_core::host_client::HostClient>, abundio_core::host_client::HostProcess) {
        let (app, process) =
            abundio_core::host_client::HostProcess::spawn(connect_command(self._dir.path()), std::sync::Arc::new(Quiet)).unwrap();
        close_call(&app, w, "client_profile_set", serde_json::json!({ "profileId": CLOSE_PROFILE }));
        (app, process)
    }

    fn workspace(&self, app: &abundio_core::host_client::HostClient, w: &str) -> serde_json::Value {
        let ws = close_call(
            app,
            w,
            "workspace_create",
            serde_json::json!({ "name": "R", "rootFolder": self.folder.path(), "profileId": CLOSE_PROFILE }),
        );
        ws["id"].clone()
    }

    fn spawn(&self, app: &abundio_core::host_client::HostClient, w: &str, ws: &serde_json::Value, pane: &str) -> String {
        close_call(
            app,
            w,
            "pty_spawn",
            serde_json::json!({
                "cwd": self.folder.path(), "cols": 80, "rows": 24, "workspaceId": ws,
                "command": format!("/bin/sh {}", self.script.display()), "logId": pane,
            }),
        )
        .as_str()
        .unwrap()
        .to_string()
    }

    fn stop(mut self) {
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.server.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
        assert!(self.server.wait().unwrap().success());
    }
}

fn close_call(app: &abundio_core::host_client::HostClient, w: &str, command: &str, args: serde_json::Value) -> serde_json::Value {
    app.request(w, command, args, Some(Duration::from_secs(10))).unwrap()
}

/// Which of `ids` still run on the Host.
fn running(app: &abundio_core::host_client::HostClient, w: &str, ids: &[&String]) -> Vec<String> {
    let alive = close_call(app, w, "pty_alive", serde_json::json!({ "ptyIds": ids }));
    alive.as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
}

/// ABUNDIO-64 (ADR-0099): Clear Terminal in one app clears the pane in every
/// app, and one that attaches later replays none of the old text.
#[test]
fn a_clear_reaches_every_app_and_stays_after_a_reattach() {
    use abundio_core::host_client::{HostListener, HostProcess};
    use abundio_core::screen_snapshot::RESYNC_MARK;
    use base64::Engine;
    #[derive(Default)]
    struct Output(std::sync::Mutex<Vec<Vec<u8>>>);
    impl HostListener for Output {
        fn event(&self, _c: Option<&str>, _n: &str, _p: serde_json::Value) {}
        fn pty(&self, _c: &str, _pty_id: &str, bytes: &[u8]) {
            self.0.lock().unwrap().push(bytes.to_vec());
        }
        fn closed(&self, _why: &str) {}
    }
    let host = CloseSetup::new();
    std::fs::write(&host.script, "echo secret-text\nprintf 'prompt> '\nread x\necho after-clear\nsleep 60\n").unwrap();
    let connect = |w: &str| {
        let heard = std::sync::Arc::new(Output::default());
        let (app, process) = HostProcess::spawn(connect_command(host._dir.path()), heard.clone()).unwrap();
        close_call(&app, w, "client_profile_set", serde_json::json!({ "profileId": CLOSE_PROFILE }));
        (app, process, heard)
    };
    let (a, _pa, heard_a) = connect("laptop");
    let (b, _pb, heard_b) = connect("desk");
    let ws = host.workspace(&a, "laptop");
    let pty = host.spawn(&a, "laptop", &ws, "pane-1");
    let screen = |app: &abundio_core::host_client::HostClient, w: &str| {
        close_call(app, w, "pty_read_screen", serde_json::json!({ "ptyId": pty, "visible": false })).to_string()
    };
    let log = |app: &abundio_core::host_client::HostClient, w: &str| {
        let log = close_call(app, w, "pty_read_log", serde_json::json!({ "logId": "pane-1" }));
        let bytes = base64::engine::general_purpose::STANDARD.decode(log.as_str().unwrap_or_default()).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    until("the pane never printed", 30, || screen(&b, "desk").contains("prompt>"));
    // What a reattach replayed before: the old text.
    assert!(log(&b, "desk").contains("secret-text"));

    let cleared = close_call(&a, "laptop", "pty_clear", serde_json::json!({ "paneId": "pane-1", "redraw": true }));
    assert_eq!(cleared, serde_json::json!(pty));
    for heard in [&heard_a, &heard_b] {
        until("an app was not told to clear", 30, || {
            let frames = heard.0.lock().unwrap();
            frames.iter().any(|f| {
                let text = String::from_utf8_lossy(f);
                f.starts_with(RESYNC_MARK) && text.contains("prompt>") && !text.contains("secret-text")
            })
        });
    }
    // The program runs on, and everyone goes on hearing it.
    close_call(&b, "desk", "pty_write", serde_json::json!({ "ptyId": pty, "data": "\n" }));
    until("nothing after the clear", 30, || screen(&a, "laptop").contains("after-clear"));

    let (c, _pc, _) = connect("later");
    for text in [log(&c, "later"), screen(&c, "later")] {
        assert!(text.contains("prompt>") && text.contains("after-clear") && !text.contains("secret-text"), "{text:?}");
    }
    host.stop();
}

/// ABUNDIO-55: closing a Workspace on a Host ends all its terminals, also
/// those in a Tab the closing app never showed (never attached to). Before
/// the fix the app closed with one `pty_kill` per terminal it had attached
/// to, and the other Tab's terminal ran on.
#[test]
fn closing_a_workspace_ends_every_terminal_of_it_on_the_host() {
    let mut t = CloseSetup::new();

    // An app starts a terminal in each of two Tabs, then goes away.
    let (a, pa) = t.app("laptop");
    let ws = t.workspace(&a, "laptop");
    close_call(&a, "laptop", "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    close_call(&a, "laptop", "tab_create", serde_json::json!({ "workspaceId": ws, "name": "Two" }));
    let shown = t.spawn(&a, "laptop", &ws, "pane-1");
    let hidden = t.spawn(&a, "laptop", &ws, "pane-2");
    drop(pa);
    drop(a);
    wait_for(&mut t.log, "a Client connection closed");

    // An app connects again and shows only the first Tab: it attaches to
    // that pane's terminal, never to the other one.
    let (b, _pb) = t.app("desk");
    assert_eq!(running(&b, "desk", &[&shown, &hidden]), vec![shown.clone(), hidden.clone()], "both ran on with no app");
    close_call(&b, "desk", "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    close_call(&b, "desk", "status_apply", serde_json::json!({ "ops": [{ "op": "init", "ptyId": shown, "mode": null }] }));

    // The warning's check sees both, and nobody else has it open.
    let check = close_call(&b, "desk", "workspace_close_check", serde_json::json!({ "id": ws }));
    assert_eq!(check["openElsewhere"], false);
    let checked: Vec<&str> = check["ptys"].as_array().unwrap().iter().map(|p| p["ptyId"].as_str().unwrap()).collect();
    assert!(checked.contains(&shown.as_str()) && checked.contains(&hidden.as_str()), "{check}");

    // It closes the Workspace: both end, and it leaves the restore list.
    let answer = close_call(&b, "desk", "workspace_close", serde_json::json!({ "id": ws, "forget": true }));
    assert_eq!(answer, "ended");
    assert!(running(&b, "desk", &[&shown, &hidden]).is_empty(), "terminals still run after the close");
    let restore = close_call(&b, "desk", "workspace_restore_set", serde_json::json!({ "profileId": CLOSE_PROFILE }));
    assert!(!restore["opened"].to_string().contains(ws.as_str().unwrap()), "{restore}");

    t.stop();
}

/// ADR-0097: with a second app's Window connected and holding the
/// Workspace, the first close keeps its terminals; the second ends them.
#[test]
fn a_workspace_open_in_another_connected_app_keeps_its_terminals_until_it_closes_there_too() {
    let t = CloseSetup::new();
    let (a, _pa) = t.app("laptop");
    let (b, _pb) = t.app("desk");
    let ws = t.workspace(&a, "laptop");
    for (app, w) in [(&a, "laptop"), (&b, "desk")] {
        close_call(app, w, "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    }
    let one = t.spawn(&a, "laptop", &ws, "pane-1");
    let two = t.spawn(&b, "desk", &ws, "pane-2");

    let check = close_call(&a, "laptop", "workspace_close_check", serde_json::json!({ "id": ws }));
    assert_eq!(check["openElsewhere"], true, "the desk has it open");
    let answer = close_call(&a, "laptop", "workspace_close", serde_json::json!({ "id": ws, "forget": true }));
    assert_eq!(answer, "kept");
    assert_eq!(running(&a, "laptop", &[&one, &two]).len(), 2, "terminals ended under the desk");
    // It stays on the restore list while the desk has it open.
    let restore = close_call(&a, "laptop", "workspace_restore_set", serde_json::json!({ "profileId": CLOSE_PROFILE }));
    assert!(restore["opened"].to_string().contains(ws.as_str().unwrap()), "{restore}");

    // The laptop opens it again: the same terminals run (no second set).
    close_call(&a, "laptop", "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    assert_eq!(running(&a, "laptop", &[&one, &two]).len(), 2);
    close_call(&a, "laptop", "workspace_close", serde_json::json!({ "id": ws, "forget": true }));

    // The last connected Window closes it: they end.
    let check = close_call(&b, "desk", "workspace_close_check", serde_json::json!({ "id": ws }));
    assert_eq!(check["openElsewhere"], false);
    let answer = close_call(&b, "desk", "workspace_close", serde_json::json!({ "id": ws, "forget": true }));
    assert_eq!(answer, "ended");
    assert!(running(&b, "desk", &[&one, &two]).is_empty());

    t.stop();
}

/// ADR-0097: two apps on one Host both have a `main` Window. Each is its
/// own Client: one's close keeps the other's terminals, and one's going
/// drops only its own hold.
#[test]
fn two_apps_each_with_a_main_window_are_two_clients() {
    let t = CloseSetup::new();
    let (a, pa) = t.app("main");
    let (b, _pb) = t.app("main");
    let ws = t.workspace(&a, "main");
    for app in [&a, &b] {
        close_call(app, "main", "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    }
    let pty = t.spawn(&b, "main", &ws, "pane-1");

    let check = close_call(&a, "main", "workspace_close_check", serde_json::json!({ "id": ws }));
    assert_eq!(check["openElsewhere"], true, "the other app's main has it open");
    let answer = close_call(&a, "main", "workspace_close", serde_json::json!({ "id": ws, "forget": true }));
    assert_eq!(answer, "kept", "the other app's terminals must keep running");
    assert_eq!(running(&b, "main", &[&pty]).len(), 1);

    // The first app opens it again, then goes away: the second app's hold
    // stays, so the first app's return and close still keeps them.
    close_call(&a, "main", "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    drop(pa);
    drop(a);
    let (c, _pc) = t.app("main");
    let check = close_call(&c, "main", "workspace_close_check", serde_json::json!({ "id": ws }));
    assert_eq!(check["openElsewhere"], true, "a going app dropped another app's hold");
    let answer = close_call(&c, "main", "workspace_close", serde_json::json!({ "id": ws, "forget": true }));
    assert_eq!(answer, "kept");
    assert_eq!(running(&b, "main", &[&pty]).len(), 1);

    // The last app closes it: they end.
    let answer = close_call(&b, "main", "workspace_close", serde_json::json!({ "id": ws, "forget": true }));
    assert_eq!(answer, "ended");
    assert!(running(&b, "main", &[&pty]).is_empty());

    t.stop();
}

/// ADR-0097: an app that went away (asleep, quit, connection lost) does not
/// keep terminals alive, and its going ends nothing.
#[test]
fn an_app_that_went_away_neither_ends_nor_keeps_terminals() {
    let mut t = CloseSetup::new();
    let (a, pa) = t.app("laptop");
    let (b, _pb) = t.app("desk");
    let ws = t.workspace(&a, "laptop");
    for (app, w) in [(&a, "laptop"), (&b, "desk")] {
        close_call(app, w, "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    }
    let pty = t.spawn(&a, "laptop", &ws, "pane-1");

    // The laptop app goes, though it was the one that started the terminal.
    drop(pa);
    drop(a);
    wait_for(&mut t.log, "a Client connection closed");
    assert_eq!(running(&b, "desk", &[&pty]), vec![pty.clone()], "going away ended a terminal");

    // The desk closes it: the laptop no longer counts.
    let check = close_call(&b, "desk", "workspace_close_check", serde_json::json!({ "id": ws }));
    assert_eq!(check["openElsewhere"], false);
    assert_eq!(close_call(&b, "desk", "workspace_close", serde_json::json!({ "id": ws, "forget": true })), "ended");
    assert!(running(&b, "desk", &[&pty]).is_empty());

    t.stop();
}

/// ABUNDIO-55 review: the check said the desk had it open, so the laptop
/// skipped its warning; the desk went before the close arrived. A close
/// asked `onlyIfKept` then changes nothing (`wouldEnd`): no terminal ends
/// unwarned, and the laptop still holds it.
#[test]
fn a_close_that_counted_on_another_app_changes_nothing_once_that_app_is_gone() {
    let mut t = CloseSetup::new();
    let (a, _pa) = t.app("laptop");
    let (b, pb) = t.app("desk");
    let ws = t.workspace(&a, "laptop");
    for (app, w) in [(&a, "laptop"), (&b, "desk")] {
        close_call(app, w, "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    }
    let pty = t.spawn(&a, "laptop", &ws, "pane-1");

    let check = close_call(&a, "laptop", "workspace_close_check", serde_json::json!({ "id": ws }));
    assert_eq!(check["openElsewhere"], true);
    drop(pb);
    drop(b);
    wait_for(&mut t.log, "a Client connection closed");

    let args = serde_json::json!({ "id": ws, "forget": true, "onlyIfKept": true });
    assert_eq!(close_call(&a, "laptop", "workspace_close", args), "wouldEnd");
    assert_eq!(running(&a, "laptop", &[&pty]), vec![pty.clone()], "a terminal ended without a warning");
    let check = close_call(&a, "laptop", "workspace_close_check", serde_json::json!({ "id": ws }));
    assert_eq!(check["openElsewhere"], false);
    let restore = close_call(&a, "laptop", "workspace_restore_set", serde_json::json!({ "profileId": CLOSE_PROFILE }));
    assert!(restore["opened"].to_string().contains(ws.as_str().unwrap()), "{restore}");

    // Warned again and confirmed, the plain close ends it.
    assert_eq!(close_call(&a, "laptop", "workspace_close", serde_json::json!({ "id": ws, "forget": true })), "ended");
    assert!(running(&a, "laptop", &[&pty]).is_empty());

    t.stop();
}

/// ADR-0097: removing a Workspace ends its terminals at once, whoever else
/// has it open.
#[test]
fn removing_a_workspace_ends_its_terminals() {
    let t = CloseSetup::new();
    let (a, _pa) = t.app("laptop");
    let (b, _pb) = t.app("desk");
    let ws = t.workspace(&a, "laptop");
    for (app, w) in [(&a, "laptop"), (&b, "desk")] {
        close_call(app, w, "workspace_set_restore_opened", serde_json::json!({ "id": ws, "opened": true }));
    }
    let pty = t.spawn(&b, "desk", &ws, "pane-1");
    close_call(&a, "laptop", "workspace_delete", serde_json::json!({ "id": ws }));
    until("the removed Workspace's terminal still runs", 10, || running(&b, "desk", &[&pty]).is_empty());
    t.stop();
}

/// ABUNDIO-63: the Host tells an app that connects which Agent a terminal
/// runs, saves what changes while none is connected, and a stop makes no
/// pane forget its Agent. The Agents are stand-ins, typed by their path.
#[test]
fn a_host_remembers_what_agents_did_with_no_app_connected() {
    use abundio_core::host_client::{HostClient, HostProcess};
    let (dir, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // Says which conversation it is in as a real one's hook does, then does
    // what the file `go` asks: move to another one, or quit.
    let script = format!(
        r#"#!/bin/sh
me=$(basename "$0")
say() {{ printf '{{"session_id":"%s"}}' "$1" | "{}/hooks/abundio-hook.sh" UserPromptSubmit "$me"; }}
say "first-$me"
while :; do
  if [ -f go ]; then
    next=$(cat go)
    rm go
    if [ "$next" = quit ]; then exit 0; fi
    say "$next"
  fi
  sleep 0.1
done
"#,
        dir.path().display()
    );
    for agent in ["claude", "codex"] {
        let path = folder.path().join(agent);
        std::fs::write(&path, &script).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let go = |what: &str| {
        std::fs::write(folder.path().join("go.new"), what).unwrap();
        std::fs::rename(folder.path().join("go.new"), folder.path().join("go")).unwrap();
        until("the stand-in did not take the order", 20, || !folder.path().join("go").exists());
    };
    let connect = || HostProcess::spawn(connect_command(dir.path()), std::sync::Arc::new(Quiet)).unwrap();
    // What an attaching Window is told.
    let told = |app: &HostClient, w: &str| {
        let ops = serde_json::json!({ "ops": [{ "op": "init", "ptyId": "pty-1", "mode": null }] });
        close_call(app, w, "status_apply", ops)[0]["agent"].clone()
    };
    let runs = |agent: &str, session: &str| serde_json::json!({ "state": "running", "agentId": agent, "sessionId": session });
    // What the pane's saved layout remembers.
    let saved = |app: &HostClient, w: &str| {
        let list = close_call(app, w, "workspace_list", serde_json::json!({ "profileId": CLOSE_PROFILE }));
        let pane: serde_json::Value = serde_json::from_str(list[0]["tabs"][0]["layoutJson"].as_str().unwrap()).unwrap();
        [pane["agentId"].as_str().map(String::from), pane["agentSessionId"].as_str().map(String::from)]
    };
    let both = |agent: &str, session: &str| [Some(agent.to_string()), Some(session.to_string())];

    let mut first = server(dir.path());
    let mut log = log_lines(first.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    {
        let (app, _connection) = connect();
        let mut settings = close_call(&app, "one", "host_settings_get", serde_json::json!({}));
        for agent in ["claude", "codex"] {
            settings["agentSwitches"][agent] = true.into();
        }
        close_call(&app, "one", "host_settings_set", serde_json::json!({ "settings": settings }));
        let ws = close_call(
            &app,
            "one",
            "workspace_create",
            serde_json::json!({ "name": "R", "rootFolder": folder.path(), "profileId": CLOSE_PROFILE }),
        );
        let pane: serde_json::Value = serde_json::from_str(ws["tabs"][0]["layoutJson"].as_str().unwrap()).unwrap();
        close_call(
            &app,
            "one",
            "pty_spawn",
            serde_json::json!({
                "cwd": folder.path(), "cols": 80, "rows": 24, "ptyId": "pty-1", "shell": "/bin/bash",
                "workspaceId": ws["id"], "logId": pane["id"],
            }),
        );
        told(&app, "one");
        // The second line waits in the terminal until the first one ends.
        close_call(&app, "one", "pty_write", serde_json::json!({ "ptyId": "pty-1", "data": "./claude\r./codex\r" }));
        until("the first Agent was never seen", 30, || told(&app, "one") == runs("claude", "first-claude"));
        until("the first Agent was not saved", 10, || saved(&app, "one") == both("claude", "first-claude"));
    }

    // A new conversation with no app connected.
    go("second");
    {
        let (app, _connection) = connect();
        until("the new conversation was not told", 20, || told(&app, "two") == runs("claude", "second"));
        until("the new conversation was not saved", 10, || saved(&app, "two") == both("claude", "second"));
    }

    // Another Agent.
    go("quit");
    {
        let (app, _connection) = connect();
        until("the other Agent was not told", 20, || told(&app, "three") == runs("codex", "first-codex"));
        until("the other Agent was not saved", 10, || saved(&app, "three") == both("codex", "first-codex"));
    }

    // An exit.
    go("quit");
    let (app, connection) = connect();
    until("the exit was not told", 20, || told(&app, "four") == serde_json::json!({ "state": "exited" }));
    until("the exit was not saved", 10, || saved(&app, "four") == [None, None]);

    // Its Agent ends as the server is told to stop: it is not forgotten.
    close_call(&app, "four", "pty_write", serde_json::json!({ "ptyId": "pty-1", "data": "./claude\r" }));
    until("the last Agent was not saved", 30, || saved(&app, "four") == both("claude", "first-claude"));
    go("quit");
    until("the last Agent did not end", 20, || told(&app, "four") == serde_json::json!({ "state": "exited" }));
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(first.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
    assert!(first.wait().unwrap().success());
    drop((app, connection));

    let mut second = server(dir.path());
    let mut log = log_lines(second.stderr.take().unwrap());
    wait_for(&mut log, "waiting for a Client");
    let (app, _connection) = connect();
    assert_eq!(saved(&app, "five"), both("claude", "first-claude"));
}
