//! Every Docker call a **Host** makes for its **Container workspaces**
//! (ADR-0071), behind the [`Docker`] trait so tests can use a fake.
//!
//! The real one, [`DockerCli`], runs the `docker` command found on the
//! Host's login-shell PATH against one **Docker context**: Docker Desktop,
//! Colima, OrbStack and Docker on Linux all speak through it. Only a context
//! whose engine runs on this Host qualifies ([`is_local_endpoint`]): a remote
//! engine cannot mount the Host's folders.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

/// What a finished Docker call printed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// The output, or why it failed.
    pub fn into_result(self) -> Result<String, String> {
        if self.ok {
            Ok(self.stdout)
        } else {
            let msg = self.stderr.trim();
            Err(if msg.is_empty() { "docker failed".into() } else { msg.to_string() })
        }
    }
}

/// One Docker context, as Settings ▸ Containers lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContext {
    pub name: String,
    pub endpoint: String,
    /// The engine runs on this Host (a unix socket or a named pipe).
    pub local: bool,
    /// `docker`'s own current context.
    pub current: bool,
    /// The **Automatic context**: the one used while none is chosen.
    #[serde(default)]
    pub automatic: bool,
}

/// An engine on this Host: a unix socket, or a Windows named pipe.
pub fn is_local_endpoint(endpoint: &str) -> bool {
    endpoint.starts_with("unix://") || endpoint.starts_with("npipe://")
}

/// Read `docker context ls --format '{{json .}}'` (one JSON object a line).
pub fn parse_contexts(text: &str) -> Vec<DockerContext> {
    #[derive(Deserialize)]
    struct Line {
        #[serde(rename = "Name")]
        name: String,
        #[serde(rename = "DockerEndpoint", default)]
        endpoint: String,
        #[serde(rename = "Current", default)]
        current: bool,
    }
    text.lines()
        .filter_map(|l| serde_json::from_str::<Line>(l.trim()).ok())
        .map(|l| DockerContext {
            local: is_local_endpoint(&l.endpoint),
            name: l.name,
            endpoint: l.endpoint,
            current: l.current,
            automatic: false,
        })
        .collect()
}

/// Which context to use: the one the Host setting names, else the
/// **Automatic context** (`automatic_context`). A named one is refused when
/// it is unknown or not on this Host.
pub fn pick_context(
    contexts: &[DockerContext],
    setting: Option<&str>,
    remembered: Option<&str>,
) -> Result<DockerContext, String> {
    let Some(name) = setting else {
        return automatic_context(contexts, remembered);
    };
    let chosen = contexts
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| format!("the Docker context \u{201c}{name}\u{201d} no longer exists. Pick another in Settings \u{25B8} Containers."))?;
    if !chosen.local {
        return Err(format!(
            "the Docker context \u{201c}{}\u{201d} runs on another machine ({}), which cannot mount this computer's folders. \
             Pick a local one in Settings \u{25B8} Containers.",
            chosen.name, chosen.endpoint
        ));
    }
    Ok(chosen.clone())
}

/// The **Automatic context**: a local one, kept once picked, so switching
/// `docker`'s current context outside Abundio never moves its containers to
/// another engine. The one picked before (`remembered`) while it is still
/// there and local; else the current context if local, else `default`, else
/// the first local one.
pub fn automatic_context(contexts: &[DockerContext], remembered: Option<&str>) -> Result<DockerContext, String> {
    let local = |c: &&DockerContext| c.local;
    remembered
        .and_then(|name| contexts.iter().filter(local).find(|c| c.name == name))
        .or_else(|| contexts.iter().filter(local).find(|c| c.current))
        .or_else(|| contexts.iter().filter(local).find(|c| c.name == "default"))
        .or_else(|| contexts.iter().find(local))
        .cloned()
        .ok_or_else(|| {
            "Docker has no context on this computer: every one runs on another machine, which cannot mount this computer's folders. \
             Add a local one (Docker Desktop, Colima or OrbStack)."
                .to_string()
        })
}

/// What a Host does with Docker. `args` never include `--context`: the
/// implementation adds its own.
pub trait Docker: Send + Sync {
    /// Run one call. `env` is added to the `docker` process's environment
    /// (`exec -e NAME` reads values from there, so they never sit on argv).
    fn run(&self, args: &[String], env: &[(String, String)], stdin: Option<&[u8]>) -> Output;
    /// Run one call, handing each line of its output (stdout and stderr) to
    /// `line` as it comes: image builds. `env` as for `run`.
    fn stream(&self, args: &[String], env: &[(String, String)], line: &mut dyn FnMut(&str)) -> Output;
    /// The argv that starts `docker` with these arguments, for a PTY child
    /// or a long-lived pipe.
    fn argv(&self, args: &[String]) -> Vec<String>;
    /// The environment every `docker` process gets (its PATH, so credential
    /// helpers resolve from a GUI app).
    fn base_env(&self) -> Vec<(String, String)>;
    /// The Docker context its calls go to, for messages; `None`: not known.
    fn context_name(&self) -> Option<String> {
        None
    }
}

/// The `docker` command, on one context.
pub struct DockerCli {
    pub bin: PathBuf,
    pub context: String,
}

/// The `docker` command on this Host: its login-shell PATH, then where
/// Docker Desktop, OrbStack and Rancher keep it.
pub fn find_docker() -> Option<PathBuf> {
    let name = if cfg!(windows) { "docker.exe" } else { "docker" };
    if let Some(p) = crate::shell_env::find_in_path(name) {
        return Some(p);
    }
    let home = dirs::home_dir()?;
    let extra = [
        home.join(".docker/bin").join(name),
        home.join(".orbstack/bin").join(name),
        home.join(".rd/bin").join(name),
        PathBuf::from("/Applications/Docker.app/Contents/Resources/bin").join(name),
        PathBuf::from("/opt/local/bin").join(name),
        PathBuf::from(r"C:\Program Files\Docker\Docker\resources\bin").join(name),
    ];
    extra.into_iter().find(|p| p.is_file())
}

/// Every context the `docker` at `bin` knows.
pub fn list_contexts(bin: &std::path::Path) -> Result<Vec<DockerContext>, String> {
    let out = Command::new(bin)
        .args(["context", "ls", "--format", "{{json .}}"])
        .env("PATH", crate::shell_env::shell_path())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run docker: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse_contexts(&String::from_utf8_lossy(&out.stdout)))
}

impl DockerCli {
    fn full_args(&self, args: &[String]) -> Vec<String> {
        let mut all = vec!["--context".to_string(), self.context.clone()];
        all.extend(args.iter().cloned());
        all
    }

    fn command(&self, args: &[String], env: &[(String, String)]) -> Command {
        let mut cmd = Command::new(&self.bin);
        cmd.args(self.full_args(args));
        for (k, v) in self.base_env() {
            cmd.env(k, v);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        cmd
    }
}

impl DockerCli {
    /// Run a quick question (`inspect`) that must not hang: an engine that
    /// is stopped or stuck can keep `docker` waiting for minutes. `None`
    /// when it gave no answer within `limit` (it is killed then).
    pub fn run_within(&self, args: &[String], limit: std::time::Duration) -> Option<Output> {
        let mut cmd = self.command(args, &[]);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = cmd.spawn().ok()?;
        // Read on its own thread, so a full pipe never stalls the child.
        let mut err = child.stderr.take()?;
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut err, &mut text);
            text
        });
        let deadline = std::time::Instant::now() + limit;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(50)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        let stderr = reader.join().unwrap_or_default();
        Some(Output { ok: status.success(), stdout: String::new(), stderr })
    }
}

impl Docker for DockerCli {
    fn context_name(&self) -> Option<String> {
        Some(self.context.clone())
    }

    fn run(&self, args: &[String], env: &[(String, String)], stdin: Option<&[u8]>) -> Output {
        let mut cmd = self.command(args, env);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return Output { ok: false, stdout: String::new(), stderr: format!("cannot run docker: {e}") },
        };
        if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let input = input.to_vec();
            // On its own thread: a large input must not deadlock against a
            // full stdout pipe.
            std::thread::spawn(move || {
                let _ = pipe.write_all(&input);
            });
        }
        match child.wait_with_output() {
            Ok(out) => Output {
                ok: out.status.success(),
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            },
            Err(e) => Output { ok: false, stdout: String::new(), stderr: e.to_string() },
        }
    }

    fn stream(&self, args: &[String], env: &[(String, String)], line: &mut dyn FnMut(&str)) -> Output {
        let mut cmd = self.command(args, env);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return Output { ok: false, stdout: String::new(), stderr: format!("cannot run docker: {e}") },
        };
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let mut readers = Vec::new();
        if let Some(out) = child.stdout.take() {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                for l in BufReader::new(out).lines().map_while(Result::ok) {
                    let _ = tx.send(l);
                }
            }));
        }
        if let Some(err) = child.stderr.take() {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                for l in BufReader::new(err).lines().map_while(Result::ok) {
                    let _ = tx.send(l);
                }
            }));
        }
        drop(tx);
        let mut tail: Vec<String> = Vec::new();
        for l in rx {
            line(&l);
            tail.push(l);
            if tail.len() > 20 {
                tail.remove(0);
            }
        }
        for r in readers {
            let _ = r.join();
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        Output { ok, stdout: String::new(), stderr: tail.join("\n") }
    }

    fn argv(&self, args: &[String]) -> Vec<String> {
        let mut v = vec![self.bin.to_string_lossy().into_owned()];
        v.extend(self.full_args(args));
        v
    }

    fn base_env(&self) -> Vec<(String, String)> {
        vec![("PATH".into(), crate::shell_env::shell_path())]
    }
}

/// `args` as owned strings.
pub fn s(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// A streamed call's arguments and environment (`FakeDocker`).
pub type StreamedCall = (Vec<String>, Vec<(String, String)>);

/// A Docker for tests: answers each call from a script, and records every
/// call it was given.
#[derive(Default)]
pub struct FakeDocker {
    pub calls: std::sync::Mutex<Vec<Vec<String>>>,
    /// `(argv prefix, answer)`: the first whose prefix matches answers.
    pub answers: std::sync::Mutex<Vec<(Vec<String>, Output)>>,
    /// Each streamed call with the environment it was given.
    pub streamed: std::sync::Mutex<Vec<StreamedCall>>,
}

impl FakeDocker {
    pub fn answer(&self, prefix: &[&str], ok: bool, stdout: &str) {
        self.answers.lock().unwrap().push((
            s(prefix),
            Output { ok, stdout: stdout.to_string(), stderr: if ok { String::new() } else { stdout.to_string() } },
        ));
    }
    pub fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
    /// Whether some call started with `prefix`.
    pub fn called(&self, prefix: &[&str]) -> bool {
        self.calls().iter().any(|c| c.len() >= prefix.len() && c.iter().zip(prefix).all(|(a, b)| a == b))
    }
    fn respond(&self, args: &[String]) -> Output {
        self.calls.lock().unwrap().push(args.to_vec());
        self.answers
            .lock()
            .unwrap()
            .iter()
            .find(|(p, _)| args.len() >= p.len() && args.iter().zip(p).all(|(a, b)| a == b))
            .map(|(_, o)| o.clone())
            .unwrap_or(Output { ok: true, stdout: String::new(), stderr: String::new() })
    }
}

impl Docker for FakeDocker {
    fn run(&self, args: &[String], _env: &[(String, String)], _stdin: Option<&[u8]>) -> Output {
        self.respond(args)
    }
    fn stream(&self, args: &[String], env: &[(String, String)], line: &mut dyn FnMut(&str)) -> Output {
        self.streamed.lock().unwrap().push((args.to_vec(), env.to_vec()));
        let out = self.respond(args);
        for l in out.stdout.lines() {
            line(l);
        }
        out
    }
    fn argv(&self, args: &[String]) -> Vec<String> {
        let mut v = vec!["docker".to_string()];
        v.extend(args.iter().cloned());
        v
    }
    fn base_env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LS: &str = r#"{"Current":true,"Description":"","DockerEndpoint":"ssh://me@72.61.182.244","Error":"","Name":"abundia-cloud"}
{"Current":false,"Description":"colima","DockerEndpoint":"unix:///Users/me/.colima/default/docker.sock","Error":"","Name":"colima"}
{"Current":false,"Description":"Docker Desktop","DockerEndpoint":"npipe:////./pipe/dockerDesktopLinuxEngine","Error":"","Name":"desktop-linux"}
not json
"#;

    #[test]
    fn contexts_are_read_and_only_local_engines_count_as_local() {
        let c = parse_contexts(LS);
        assert_eq!(c.len(), 3);
        assert!(!c[0].local && c[0].current);
        assert!(c[1].local && !c[1].current);
        assert!(c[2].local);
    }

    #[test]
    fn automatic_skips_a_remote_current_context_for_a_local_one() {
        assert_eq!(pick_context(&parse_contexts(LS), None, None).unwrap().name, "colima");
    }

    #[test]
    fn automatic_keeps_the_one_it_picked_when_the_current_context_changes() {
        let mut c = parse_contexts(LS);
        for x in c.iter_mut() {
            x.current = x.name == "desktop-linux";
        }
        assert_eq!(pick_context(&c, None, Some("colima")).unwrap().name, "colima");
        // Without one remembered, it takes the (local) current one.
        assert_eq!(pick_context(&c, None, None).unwrap().name, "desktop-linux");
    }

    #[test]
    fn automatic_picks_again_when_the_remembered_one_is_gone() {
        assert_eq!(pick_context(&parse_contexts(LS), None, Some("gone")).unwrap().name, "colima");
    }

    #[test]
    fn automatic_refuses_when_no_context_is_local() {
        let ctx = vec![DockerContext { name: "box".into(), endpoint: "ssh://box".into(), local: false, current: true, automatic: false }];
        assert!(pick_context(&ctx, None, None).unwrap_err().contains("no context on this computer"));
    }

    #[test]
    fn the_setting_picks_a_local_context() {
        assert_eq!(pick_context(&parse_contexts(LS), Some("colima"), None).unwrap().name, "colima");
    }

    #[test]
    fn the_setting_refuses_a_remote_context() {
        let err = pick_context(&parse_contexts(LS), Some("abundia-cloud"), None).unwrap_err();
        assert!(err.contains("another machine"), "{err}");
    }

    #[test]
    fn an_unknown_context_in_the_setting_is_refused() {
        assert!(pick_context(&parse_contexts(LS), Some("gone"), None).unwrap_err().contains("no longer exists"));
    }

    #[test]
    fn without_a_current_one_default_is_used() {
        let ctx = vec![
            DockerContext { name: "other".into(), endpoint: "unix:///o.sock".into(), local: true, current: false, automatic: false },
            DockerContext { name: "default".into(), endpoint: "unix:///var/run/docker.sock".into(), local: true, current: false, automatic: false },
        ];
        assert_eq!(pick_context(&ctx, None, None).unwrap().name, "default");
    }

    #[test]
    fn the_cli_puts_its_context_first() {
        let cli = DockerCli { bin: "/usr/bin/docker".into(), context: "colima".into() };
        assert_eq!(cli.argv(&s(&["ps"])), s(&["/usr/bin/docker", "--context", "colima", "ps"]));
    }

    #[test]
    fn the_fake_answers_by_prefix_and_records() {
        let d = FakeDocker::default();
        d.answer(&["info"], true, "x86_64");
        assert_eq!(d.run(&s(&["info", "--format", "x"]), &[], None).stdout, "x86_64");
        assert!(d.run(&s(&["ps"]), &[], None).ok);
        assert!(d.called(&["info"]));
    }

    #[cfg(unix)]
    #[test]
    fn a_question_docker_does_not_answer_in_time_gives_none() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = |name: &str, body: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            DockerCli { bin: p, context: "colima".into() }
        };
        let args = vec!["volume".to_string(), "inspect".into(), "x".into()];
        let started = std::time::Instant::now();
        let stuck = fake("stuck", "sleep 30");
        assert!(stuck.run_within(&args, std::time::Duration::from_millis(300)).is_none());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        let missing = fake("missing", "echo 'Error: No such volume: x' >&2; exit 1");
        let out = missing.run_within(&args, std::time::Duration::from_secs(5)).unwrap();
        assert!(!out.ok && out.stderr.contains("No such volume"));
    }
}
