//! **Port forwards** (docs/plans/container-workspaces.md, ADR-0074): a port a
//! program inside a Workspace's container listens on, made reachable on
//! `localhost` of the user's own computer, under the same number when it is
//! free.
//!
//! Three parts, each runnable on its own:
//!
//! - Inside the container, `abundio-server ports` ([`run_ports`]) prints the
//!   listening TCP ports as JSON lines whenever they change, read from
//!   `/proc/net/tcp{,6}` ([`parse_proc_net_tcp`]); `abundio-server forward
//!   <port>` ([`forward_stdio`]) carries its stdin and stdout to
//!   `127.0.0.1:<port>`.
//! - On the computer that owns the user's localhost, [`watch_ports`] runs the
//!   watcher (through `docker exec`) and [`PortForwards`] keeps one listener
//!   per container port on `127.0.0.1`, opening a stream per connection with
//!   a [`StreamOpener`]: locally [`DockerExecOpener`] (`docker exec -i …
//!   abundio-server forward <port>`), for a remote Host a stream on the Host
//!   connection.
//! - The Host connection's streams ([`LinkStreams`]): multiplexed on the one
//!   `ssh … abundio-server connect` byte stream (`host_protocol`, frame kind
//!   2), with credit-based flow control so no stream can fill the connection
//!   or block its reader.
//!
//! Which listening sockets count: those a connection to `127.0.0.1` or `::1`
//! inside the container reaches, which is what `forward` connects to:
//! bound to `0.0.0.0`, `::`, `127.0.0.1`, `::1`, `::ffff:127.0.0.1` or
//! `::ffff:0.0.0.0`. A socket bound only to the container's own network
//! address (`172.x`) is not forwarded: loopback does not reach it, and a
//! program that binds that way means "not on localhost".

use std::collections::{BTreeSet, HashMap};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::host_protocol::{Frame, Message};

/// Where the static Linux server binary is mounted in every container.
pub const SERVER_IN_CONTAINER: &str = "/opt/abundio/bin/abundio-server";

/// The most bytes read or sent at once.
const CHUNK: usize = 16 * 1024;

/// How many bytes of one stream may be on their way, unacknowledged, in each
/// direction of a Host connection.
pub const STREAM_WINDOW: usize = 256 * 1024;

// ── Inside the container: `ports` ──

/// The TCP state `/proc/net/tcp` writes for a listening socket.
pub const TCP_LISTEN: u8 = 0x0A;

/// The sockets in a `/proc/net/tcp` (`v6`: `/proc/net/tcp6`) text: each one's
/// local address, port and state. Lines that cannot be read are skipped.
///
/// The kernel prints each address as 32-bit words in the machine's own byte
/// order (`%08X` of the in-memory value), so the words are turned back into
/// bytes the same way; the port is printed as a plain number.
pub fn parse_proc_net_tcp(text: &str, v6: bool) -> Vec<(IpAddr, u16, u8)> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let mut cols = line.split_whitespace();
        let (Some(_sl), Some(local), Some(_remote), Some(state)) = (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let Some((addr, port)) = local.split_once(':') else { continue };
        let (Ok(port), Ok(state)) = (u16::from_str_radix(port, 16), u8::from_str_radix(state, 16)) else {
            continue;
        };
        let Some(ip) = parse_proc_addr(addr, v6) else { continue };
        out.push((ip, port, state));
    }
    out
}

fn parse_proc_addr(hex: &str, v6: bool) -> Option<IpAddr> {
    let words = if v6 { 4 } else { 1 };
    if hex.len() != words * 8 {
        return None;
    }
    let mut bytes = Vec::with_capacity(words * 4);
    for i in 0..words {
        let w = u32::from_str_radix(&hex[i * 8..i * 8 + 8], 16).ok()?;
        bytes.extend_from_slice(&w.to_ne_bytes());
    }
    Some(if v6 {
        let b: [u8; 16] = bytes.try_into().ok()?;
        IpAddr::V6(Ipv6Addr::from(b))
    } else {
        let b: [u8; 4] = bytes.try_into().ok()?;
        IpAddr::V4(Ipv4Addr::from(b))
    })
}

/// Whether a socket listening on `addr` is reached by `forward` (which
/// connects to `127.0.0.1`, then `::1`). See the module notes.
pub fn reachable_from_loopback(addr: &IpAddr) -> bool {
    match addr {
        IpAddr::V4(a) => a.is_unspecified() || *a == Ipv4Addr::LOCALHOST,
        IpAddr::V6(a) => {
            a.is_unspecified()
                || a.is_loopback()
                || a.to_ipv4_mapped().is_some_and(|m| m.is_unspecified() || m == Ipv4Addr::LOCALHOST)
        }
    }
}

/// The ports worth forwarding among `sockets`: listening, reachable from
/// loopback, sorted, each once.
pub fn listening_ports(sockets: &[(IpAddr, u16, u8)]) -> Vec<u16> {
    sockets
        .iter()
        .filter(|(addr, port, state)| *state == TCP_LISTEN && *port != 0 && reachable_from_loopback(addr))
        .map(|(_, port, _)| *port)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The ports this machine (the container) listens on now, from `/proc`.
pub fn read_listening_ports() -> Vec<u16> {
    let mut sockets = Vec::new();
    for (path, v6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
        if let Ok(text) = std::fs::read_to_string(path) {
            sockets.extend(parse_proc_net_tcp(&text, v6));
        }
    }
    listening_ports(&sockets)
}

/// One line of `ports`' output.
pub fn ports_line(ports: &[u16]) -> String {
    serde_json::json!({ "ports": ports }).to_string()
}

/// Read one line of `ports`' output; `None` for anything else (the blank
/// keep-alive lines among them).
pub fn parse_ports_line(line: &str) -> Option<Vec<u16>> {
    #[derive(Deserialize)]
    struct Line {
        ports: Vec<u16>,
    }
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let mut ports = serde_json::from_str::<Line>(line).ok()?.ports;
    ports.sort_unstable();
    ports.dedup();
    Some(ports)
}

/// `abundio-server ports`: print the ports `read` returns at start and
/// whenever they change, checking every `every`, and a blank line every
/// `keep_alive` so a closed stdout is noticed even when nothing changes.
/// Returns when `out` cannot be written (the reader went away).
pub fn run_ports(
    mut read: impl FnMut() -> Vec<u16>,
    out: &mut impl Write,
    every: Duration,
    keep_alive: Duration,
) -> io::Result<()> {
    let mut last: Option<Vec<u16>> = None;
    let mut quiet = Duration::ZERO;
    loop {
        let now = read();
        if last.as_ref() != Some(&now) {
            // One write per line: a line is never split.
            out.write_all(format!("{}\n", ports_line(&now)).as_bytes())?;
            out.flush()?;
            last = Some(now);
            quiet = Duration::ZERO;
        } else if quiet >= keep_alive {
            out.write_all(b"\n")?;
            out.flush()?;
            quiet = Duration::ZERO;
        }
        std::thread::sleep(every);
        quiet += every;
    }
}

// ── Inside the container: `forward` ──

/// `abundio-server forward <port>`: connect to `127.0.0.1:<port>` (else
/// `[::1]:<port>`), then carry `input` to the socket and the socket to
/// `output` until the socket ends. `input`'s end half-closes the socket, so
/// the program still answers what it was sent. Returns at the socket's end
/// without waiting for `input`, which may never end.
pub fn forward_stdio(port: u16, input: impl Read + Send + 'static, mut output: impl Write) -> Result<(), String> {
    let sock = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .or_else(|_| TcpStream::connect((Ipv6Addr::LOCALHOST, port)))
        .map_err(|e| format!("nothing listens on port {port} here: {e}"))?;
    let _ = sock.set_nodelay(true);
    let mut to_sock = sock.try_clone().map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let mut input = input;
        let _ = copy_chunks(&mut input, &mut to_sock);
        let _ = to_sock.shutdown(Shutdown::Write);
    });
    let mut from_sock = sock;
    let result = copy_chunks(&mut from_sock, &mut output);
    let _ = from_sock.shutdown(Shutdown::Both);
    result.map_err(|e| e.to_string())
}

/// Copy until `from` ends, flushing after every chunk (a request must not
/// wait in a buffer for more).
fn copy_chunks(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(&buf[..n])?;
        to.flush()?;
    }
}

// ── Streams ──

/// A two-way byte stream, split for the copying. Dropping `writer` must
/// half-close the stream's write direction (the other end reads its end);
/// `abort` ends the stream both ways at once and unblocks any read or write
/// on it.
pub struct Halves {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub abort: Arc<dyn Fn() + Send + Sync>,
}

/// Something that can be split into [`Halves`]: a child process's stdout and
/// stdin, a TCP connection, a Host-connection stream.
pub trait Duplex: Send {
    fn split(self: Box<Self>) -> Halves;
}

impl Duplex for Halves {
    fn split(self: Box<Self>) -> Halves {
        *self
    }
}

/// The write half of a TCP connection: dropping it half-closes.
struct TcpWriteHalf(TcpStream);

impl Write for TcpWriteHalf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for TcpWriteHalf {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Write);
    }
}

impl Duplex for TcpStream {
    fn split(self: Box<Self>) -> Halves {
        let reader = self.try_clone();
        let writer = self.try_clone();
        match (reader, writer) {
            (Ok(reader), Ok(writer)) => {
                let me = *self;
                Halves {
                    reader: Box::new(reader),
                    writer: Box::new(TcpWriteHalf(writer)),
                    abort: Arc::new(move || {
                        let _ = me.shutdown(Shutdown::Both);
                    }),
                }
            }
            _ => {
                let _ = self.shutdown(Shutdown::Both);
                Halves { reader: Box::new(io::empty()), writer: Box::new(io::sink()), abort: Arc::new(|| {}) }
            }
        }
    }
}

/// Carry `a` to `b` and `b` to `a` until both directions ended, each end
/// passed on as a half-close. A failure either way ends both at once.
/// Blocks; the two directions run on this thread and one more.
pub fn pump(a: Halves, b: Halves) {
    let (abort_a, abort_b) = (a.abort.clone(), b.abort.clone());
    let abort_both = {
        let (abort_a, abort_b) = (abort_a.clone(), abort_b.clone());
        move || {
            abort_a();
            abort_b();
        }
    };
    let there = {
        let (mut from, mut to, abort_both) = (a.reader, b.writer, abort_both.clone());
        std::thread::spawn(move || {
            if copy_chunks(&mut from, &mut to).is_err() {
                abort_both();
            }
            // Dropping `to` half-closes it.
        })
    };
    let (mut from, mut to) = (b.reader, a.writer);
    if copy_chunks(&mut from, &mut to).is_err() {
        abort_both();
    }
    drop(to);
    let _ = there.join();
    abort_a();
    abort_b();
}

// ── Opening streams to a container port ──

/// Opens a stream to a port inside a Workspace's container: what a Port
/// forward's connection is carried over.
pub trait StreamOpener: Send + Sync {
    fn open(&self, workspace_id: &str, container_port: u16) -> Result<Box<dyn Duplex>, String>;
}

/// The server's side of a Host-connection stream (`StreamOpen`): the same
/// shape, set by the server's container code
/// (`serve::Connections::use_port_streams`).
pub use self::StreamOpener as PortStreamTarget;

/// A [`StreamOpener`] from a function: `Arc::new(OpenWith(move |ws, port|
/// containers.open_port_stream(ws, port)))`.
pub struct OpenWith<F>(pub F);

impl<F> StreamOpener for OpenWith<F>
where
    F: Fn(&str, u16) -> Result<Box<dyn Duplex>, String> + Send + Sync,
{
    fn open(&self, workspace_id: &str, container_port: u16) -> Result<Box<dyn Duplex>, String> {
        (self.0)(workspace_id, container_port)
    }
}

/// A child process kept until both halves of its stream are gone, then
/// killed and reaped.
struct ChildGuard(Mutex<Child>);

impl ChildGuard {
    fn kill(&self) {
        if let Ok(mut c) = self.0.lock() {
            let _ = c.kill();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Ok(c) = self.0.get_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

struct Held<T> {
    inner: T,
    _child: Arc<ChildGuard>,
}

impl<T: Read> Read for Held<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<T: Write> Write for Held<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Runs `argv` with the port appended, and streams over its stdin and
/// stdout: locally `docker --context <ctx> exec -i <container>
/// /opt/abundio/bin/abundio-server forward`, on a Host server the same.
/// Knows nothing of Docker beyond running that.
pub struct DockerExecOpener {
    pub argv: Vec<String>,
    /// Extra environment for the program (`PATH`, `DOCKER_HOST`, …).
    pub env: Vec<(String, String)>,
}

impl DockerExecOpener {
    pub fn new(argv: Vec<String>, env: Vec<(String, String)>) -> Self {
        Self { argv, env }
    }

    /// Start the program for `port`, as a stream.
    pub fn spawn(&self, port: u16) -> Result<Halves, String> {
        let (program, args) = self.argv.split_first().ok_or("no program to run")?;
        let mut child = crate::shell_env::no_window(&mut Command::new(program))
            .args(args)
            .arg(port.to_string())
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let guard = Arc::new(ChildGuard(Mutex::new(child)));
        let killer = Arc::downgrade(&guard);
        Ok(Halves {
            reader: Box::new(Held { inner: stdout, _child: guard.clone() }),
            writer: Box::new(Held { inner: stdin, _child: guard }),
            abort: Arc::new(move || {
                if let Some(g) = killer.upgrade() {
                    g.kill();
                }
            }),
        })
    }
}

impl StreamOpener for DockerExecOpener {
    fn open(&self, _workspace_id: &str, container_port: u16) -> Result<Box<dyn Duplex>, String> {
        Ok(Box::new(self.spawn(container_port)?))
    }
}

// ── Watching a container's ports ──

/// A running `ports` watcher; dropping it stops it.
pub struct PortWatch {
    /// `None` when the program could not be started.
    child: Option<Arc<Mutex<Child>>>,
    stopped: Arc<AtomicBool>,
}

impl PortWatch {
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(Ok(mut c)) = self.child.as_ref().map(|c| c.lock()) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Whether the watcher program started.
    pub fn is_running(&self) -> bool {
        self.child.is_some() && !self.stopped.load(Ordering::SeqCst)
    }
}

impl Drop for PortWatch {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Run `argv` (e.g. `docker --context <ctx> exec -i <container>
/// /opt/abundio/bin/abundio-server ports`) and call `on_ports` with each set
/// of ports it prints. When the program ends by itself (the container
/// stopped), `on_ports` hears an empty set once, if the last one was not.
/// Its stdin is a pipe kept open, so `ports` also sees this side go away.
/// `env` is extra environment for the program. A program that cannot be
/// started is logged, and the watch hears nothing.
pub fn watch_ports(
    argv: Vec<String>,
    env: Vec<(String, String)>,
    on_ports: impl Fn(Vec<u16>) + Send + 'static,
) -> PortWatch {
    let stopped = Arc::new(AtomicBool::new(false));
    match start_watch(&argv, &env, on_ports, stopped.clone()) {
        Ok(child) => PortWatch { child: Some(child), stopped },
        Err(e) => {
            log::warn!("[ports] cannot watch ports with {argv:?}: {e}");
            PortWatch { child: None, stopped }
        }
    }
}

fn start_watch(
    argv: &[String],
    env: &[(String, String)],
    on_ports: impl Fn(Vec<u16>) + Send + 'static,
    stopped: Arc<AtomicBool>,
) -> Result<Arc<Mutex<Child>>, String> {
    let (program, args) = argv.split_first().ok_or("no program to run")?;
    let mut child = crate::shell_env::no_window(&mut Command::new(program))
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start {program}: {e}"))?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let child = Arc::new(Mutex::new(child));
    {
        std::thread::Builder::new()
            .name("port-watch".into())
            .spawn(move || {
                let mut last: Vec<u16> = Vec::new();
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    if let Some(ports) = parse_ports_line(&line) {
                        last = ports.clone();
                        on_ports(ports);
                    }
                }
                if !stopped.load(Ordering::SeqCst) && !last.is_empty() {
                    on_ports(Vec::new());
                }
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(child)
}

// ── The local listeners ──

/// One forwarded port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Forward {
    pub container_port: u16,
    /// On the user's own computer's `127.0.0.1`; `0` when no listener
    /// could be made (or, in a Host's own `ContainerInfo`, not made yet:
    /// the desktop app fills it in).
    pub local_port: u16,
}

/// The local port for container port `wanted`: the same number when
/// `is_free` says it can be had, else `0` (any free port, the system's
/// choice). Privileged ports (< 1024) a normal user cannot bind fall back
/// the same way.
pub fn choose_local_port(wanted: u16, is_free: impl FnOnce(u16) -> bool) -> u16 {
    if wanted != 0 && is_free(wanted) {
        wanted
    } else {
        0
    }
}

/// Listen on `127.0.0.1:port` only if nothing here answers there. On macOS
/// (and other BSDs) a bind to 127.0.0.1 succeeds even while another program
/// listens on the wildcard address (`*:5432`), and would then take its local
/// connections: a forward must never hide the user's own server. A server
/// on `[::1]` only (Node and Vite for `localhost`) counts too: a client that
/// tries `127.0.0.1` first would reach the container instead.
fn bind_if_unused(port: u16) -> io::Result<TcpListener> {
    if port != 0 {
        let taken = [IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)].into_iter().any(|ip| {
            std::net::TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(200)).is_ok()
        });
        if taken {
            return Err(io::Error::new(io::ErrorKind::AddrInUse, "another program listens there"));
        }
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, port))
}

/// Listen on `127.0.0.1` for container port `wanted`.
fn bind_local(wanted: u16) -> io::Result<TcpListener> {
    let mut held = None;
    let port = choose_local_port(wanted, |p| match bind_if_unused(p) {
        Ok(l) => {
            held = Some(l);
            true
        }
        Err(_) => false,
    });
    match held {
        Some(l) => Ok(l),
        None => TcpListener::bind((Ipv4Addr::LOCALHOST, port)),
    }
}

type ChangeFn = Arc<dyn Fn(&str, Vec<Forward>) + Send + Sync>;

struct PortListener {
    local: SocketAddr,
    stop: Arc<AtomicBool>,
    opener: Arc<Mutex<Arc<dyn StreamOpener>>>,
    /// The connections it accepted, closed with it.
    conns: Arc<Mutex<Vec<TcpStream>>>,
}

impl PortListener {
    /// Stop accepting and close every connection it accepted (a port the
    /// user switched off is unreachable at once); the listener closes once
    /// its thread sees it (at once: it is woken by a connection of our own).
    fn close(&self) {
        self.stop.store(true, Ordering::SeqCst);
        for c in self.conns.lock().unwrap().drain(..) {
            let _ = c.shutdown(Shutdown::Both);
        }
        let _ = TcpStream::connect_timeout(&self.local, Duration::from_millis(500));
    }
}

#[derive(Default)]
struct Inner {
    workspaces: Mutex<HashMap<String, HashMap<u16, PortListener>>>,
    on_change: Mutex<Option<ChangeFn>>,
}

/// Every Port forward on this computer, per Workspace (a key the caller
/// picks: the desktop app keys a remote Host's Workspaces by Host too).
/// Cheap to clone; clones share.
#[derive(Clone, Default)]
pub struct PortForwards {
    inner: Arc<Inner>,
}

impl PortForwards {
    pub fn new() -> Self {
        Self::default()
    }

    /// Told after every change, with the Workspace's forwards as they are
    /// now.
    pub fn on_change(&self, f: Box<dyn Fn(&str, Vec<Forward>) + Send + Sync>) {
        *self.inner.on_change.lock().unwrap() = Some(Arc::from(f));
    }

    /// The container ports `workspace_id` listens on now: a listener for
    /// each new one, the removed ones' closed. Connections open their
    /// stream with `opener` (the newest one given, also for ports kept).
    pub fn set_ports(&self, workspace_id: &str, ports: Vec<u16>, opener: Arc<dyn StreamOpener>) {
        let wanted: BTreeSet<u16> = ports.into_iter().filter(|p| *p != 0).collect();
        let changed = {
            let mut all = self.inner.workspaces.lock().unwrap();
            let current = all.entry(workspace_id.to_string()).or_default();
            let mut changed = false;
            current.retain(|port, l| {
                let keep = wanted.contains(port);
                if !keep {
                    l.close();
                    changed = true;
                }
                keep
            });
            for port in &wanted {
                if let Some(l) = current.get(port) {
                    *l.opener.lock().unwrap() = opener.clone();
                    continue;
                }
                match self.listen(workspace_id, *port, opener.clone()) {
                    Ok(l) => {
                        log::info!("[ports] {workspace_id}: container port {port} on 127.0.0.1:{}", l.local.port());
                        current.insert(*port, l);
                        changed = true;
                    }
                    Err(e) => log::warn!("[ports] {workspace_id}: cannot forward port {port}: {e}"),
                }
            }
            if current.is_empty() {
                all.remove(workspace_id);
            }
            changed
        };
        if changed {
            self.changed(workspace_id);
        }
    }

    fn listen(&self, workspace_id: &str, port: u16, opener: Arc<dyn StreamOpener>) -> io::Result<PortListener> {
        let listener = bind_local(port)?;
        let local = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let opener = Arc::new(Mutex::new(opener));
        let conns: Arc<Mutex<Vec<TcpStream>>> = Arc::new(Mutex::new(Vec::new()));
        {
            let (stop, opener, ws, conns) = (stop.clone(), opener.clone(), workspace_id.to_string(), conns.clone());
            std::thread::Builder::new().name(format!("forward-{port}")).spawn(move || {
                for conn in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(conn) = conn else { continue };
                    let _ = conn.set_nodelay(true);
                    {
                        let mut open = conns.lock().unwrap();
                        // Forget connections that have ended.
                        open.retain(|c| c.peer_addr().is_ok());
                        if let Ok(c) = conn.try_clone() {
                            open.push(c);
                        }
                    }
                    let opener = opener.lock().unwrap().clone();
                    let ws = ws.clone();
                    std::thread::spawn(move || match opener.open(&ws, port) {
                        Ok(stream) => pump(Box::new(conn).split(), stream.split()),
                        Err(e) => {
                            log::warn!("[ports] {ws}: cannot reach container port {port}: {e}");
                            let _ = conn.shutdown(Shutdown::Both);
                        }
                    });
                }
            })?;
        }
        Ok(PortListener { local, stop, opener, conns })
    }

    fn changed(&self, workspace_id: &str) {
        let f = self.inner.on_change.lock().unwrap().clone();
        if let Some(f) = f {
            f(workspace_id, self.forwards(workspace_id));
        }
    }

    /// `workspace_id`'s forwards, by container port.
    pub fn forwards(&self, workspace_id: &str) -> Vec<Forward> {
        let all = self.inner.workspaces.lock().unwrap();
        let mut out: Vec<Forward> = all
            .get(workspace_id)
            .map(|m| {
                m.iter()
                    .map(|(port, l)| Forward { container_port: *port, local_port: l.local.port() })
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by_key(|f| f.container_port);
        out
    }

    /// Close every listener of `workspace_id` (connections already open
    /// run on until they end).
    pub fn stop(&self, workspace_id: &str) {
        let removed = self.inner.workspaces.lock().unwrap().remove(workspace_id);
        if let Some(listeners) = removed {
            for l in listeners.values() {
                l.close();
            }
            self.changed(workspace_id);
        }
    }

    /// Close every listener (the app quits).
    pub fn stop_all(&self) {
        let ids: Vec<String> = self.inner.workspaces.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.stop(&id);
        }
    }
}

// ── Streams on a Host connection ──

/// How a [`LinkStreams`] sends a frame on its connection; `false` when the
/// connection is gone.
pub type LinkSend = Arc<dyn Fn(Frame) -> bool + Send + Sync>;

struct LinkState {
    /// Bytes we may still send.
    credit: usize,
    /// Ended both ways (a reset, either side's).
    closed: bool,
    sent_eof: bool,
    got_eof: bool,
}

struct LinkStream {
    id: u64,
    state: Mutex<LinkState>,
    wake: Condvar,
    /// Inbound bytes, in order; empty: the peer's half-close. Taken (so the
    /// reader sees the end) when the stream closes.
    inbound: Mutex<Option<crossbeam_channel::Sender<Vec<u8>>>>,
}

/// One connection's streams, on either end: the desktop's
/// (`HostClient::open_stream`) and the server's (`serve.rs`). The connection's
/// reader hands it what arrives ([`deliver`](Self::deliver),
/// [`credit`](Self::credit), [`closed_by_peer`](Self::closed_by_peer)),
/// never blocking: a stream's inbound bytes are queued, at most
/// [`STREAM_WINDOW`] of them, because the peer sends no more until credit
/// comes back, which happens only as they are read.
pub struct LinkStreams {
    streams: Mutex<HashMap<u64, Arc<LinkStream>>>,
    send: LinkSend,
    me: Weak<LinkStreams>,
}

impl LinkStreams {
    pub fn new(send: LinkSend) -> Arc<Self> {
        Arc::new_cyclic(|me| Self { streams: Mutex::default(), send, me: me.clone() })
    }

    /// Start stream `id` on this side: its halves (reading what the peer
    /// sends, writing to the peer).
    pub fn open(&self, id: u64) -> Halves {
        let (tx, rx) = crossbeam_channel::unbounded();
        let stream = Arc::new(LinkStream {
            id,
            state: Mutex::new(LinkState { credit: STREAM_WINDOW, closed: false, sent_eof: false, got_eof: false }),
            wake: Condvar::new(),
            inbound: Mutex::new(Some(tx)),
        });
        self.streams.lock().unwrap().insert(id, stream.clone());
        let abort = {
            let (links, stream) = (self.me.clone(), stream.clone());
            Arc::new(move || {
                if let Some(links) = links.upgrade() {
                    links.abort(&stream);
                }
            })
        };
        Halves {
            reader: Box::new(LinkReader {
                rx,
                buf: Vec::new(),
                at: 0,
                owed: 0,
                stream: stream.clone(),
                links: self.me.clone(),
            }),
            writer: Box::new(LinkWriter { stream, links: self.me.clone() }),
            abort,
        }
    }

    /// Whether stream `id` is open here.
    pub fn contains(&self, id: u64) -> bool {
        self.streams.lock().unwrap().contains_key(&id)
    }

    fn get(&self, id: u64) -> Option<Arc<LinkStream>> {
        self.streams.lock().unwrap().get(&id).cloned()
    }

    /// Forget stream `id` without telling the peer (it never opened).
    pub fn forget(&self, id: u64) {
        if let Some(s) = self.streams.lock().unwrap().remove(&id) {
            Self::end(&s);
        }
    }

    /// Tell the peer to end stream `id`, which is not open here (it opened
    /// after this side gave up on it, or never asked for it).
    pub fn refuse(&self, id: u64) {
        (self.send)(Frame::Message(Message::StreamClose { stream: id, reason: None }));
    }

    /// Bytes of stream `id` arrived (empty: the peer's half-close).
    pub fn deliver(&self, id: u64, bytes: Vec<u8>) {
        let Some(s) = self.get(id) else { return };
        if bytes.is_empty() {
            s.state.lock().unwrap().got_eof = true;
        }
        if let Some(tx) = s.inbound.lock().unwrap().as_ref() {
            let _ = tx.send(bytes);
        }
        self.remove_if_done(&s);
    }

    /// The peer read `bytes` more of what stream `id` sent.
    pub fn credit(&self, id: u64, bytes: u32) {
        let Some(s) = self.get(id) else { return };
        let mut st = s.state.lock().unwrap();
        st.credit = st.credit.saturating_add(bytes as usize);
        s.wake.notify_all();
    }

    /// The peer ended stream `id` both ways.
    pub fn closed_by_peer(&self, id: u64) {
        if let Some(s) = self.streams.lock().unwrap().remove(&id) {
            Self::end(&s);
        }
    }

    /// The connection ended: every stream with it.
    pub fn close_all(&self) {
        let all: Vec<Arc<LinkStream>> = self.streams.lock().unwrap().drain().map(|(_, s)| s).collect();
        for s in all {
            Self::end(&s);
        }
    }

    /// Mark `s` over locally: blocked writers fail, the reader drains what
    /// came and then ends.
    fn end(s: &LinkStream) {
        s.state.lock().unwrap().closed = true;
        s.wake.notify_all();
        s.inbound.lock().unwrap().take();
    }

    /// This side ends `s` both ways; the peer is told unless both sides had
    /// already said "no more" (then it is a plain end, not a reset).
    fn abort(&self, s: &Arc<LinkStream>) {
        let (was_closed, graceful) = {
            let st = s.state.lock().unwrap();
            (st.closed, st.sent_eof && st.got_eof)
        };
        self.streams.lock().unwrap().remove(&s.id);
        Self::end(s);
        if !was_closed && !graceful {
            (self.send)(Frame::Message(Message::StreamClose { stream: s.id, reason: None }));
        }
    }

    fn remove_if_done(&self, s: &Arc<LinkStream>) {
        let st = s.state.lock().unwrap();
        if st.sent_eof && st.got_eof {
            drop(st);
            self.streams.lock().unwrap().remove(&s.id);
        }
    }

    /// How many streams are open (tests, logs).
    pub fn len(&self) -> usize {
        self.streams.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

struct LinkReader {
    rx: crossbeam_channel::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    at: usize,
    /// Bytes handed out and not yet given back as credit: given back at the
    /// next read, once the caller has passed them on.
    owed: usize,
    stream: Arc<LinkStream>,
    links: Weak<LinkStreams>,
}

impl LinkReader {
    fn give_credit(&mut self) {
        if self.owed == 0 {
            return;
        }
        let closed = self.stream.state.lock().unwrap().closed;
        if !closed {
            if let Some(links) = self.links.upgrade() {
                (links.send)(Frame::Message(Message::StreamCredit { stream: self.stream.id, bytes: self.owed as u32 }));
            }
        }
        self.owed = 0;
    }
}

impl Read for LinkReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.give_credit();
        while self.at >= self.buf.len() {
            match self.rx.recv() {
                Ok(bytes) if bytes.is_empty() => return Ok(0),
                Ok(bytes) => {
                    self.buf = bytes;
                    self.at = 0;
                }
                Err(_) => {
                    let st = self.stream.state.lock().unwrap();
                    return if st.got_eof {
                        Ok(0)
                    } else {
                        Err(io::Error::new(io::ErrorKind::ConnectionReset, "the stream was reset"))
                    };
                }
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        self.owed += n;
        Ok(n)
    }
}

struct LinkWriter {
    stream: Arc<LinkStream>,
    links: Weak<LinkStreams>,
}

impl Write for LinkWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = {
            let mut st = self.stream.state.lock().unwrap();
            while st.credit == 0 && !st.closed {
                st = self.stream.wake.wait(st).unwrap();
            }
            if st.closed {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the stream was closed"));
            }
            let n = buf.len().min(st.credit).min(CHUNK);
            st.credit -= n;
            n
        };
        let links = self.links.upgrade().ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "connection gone"))?;
        if !(links.send)(Frame::Stream { stream: self.stream.id, bytes: buf[..n].to_vec() }) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the connection ended"));
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for LinkWriter {
    /// "No more from me".
    fn drop(&mut self) {
        {
            let mut st = self.stream.state.lock().unwrap();
            if st.closed || st.sent_eof {
                return;
            }
            st.sent_eof = true;
        }
        if let Some(links) = self.links.upgrade() {
            (links.send)(Frame::Stream { stream: self.stream.id, bytes: Vec::new() });
            links.remove_if_done(&self.stream);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1001 1 0000000000000000 100 0 0 10 0
   1: 0100007F:1435 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1002 1 0000000000000000 100 0 0 10 0
   2: 0200A8C0:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1003 1 0000000000000000 100 0 0 10 0
   3: 0100007F:0BB8 0100007F:D2F0 01 00000000:00000000 00:00000000 00000000  1000        0 1004 1 0000000000000000 20 4 30 10 -1
   garbage line
";

    const TCP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000000000000:1F40 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 2001 1 0000000000000000 100 0 0 10 0
   1: 00000000000000000000000001000000:2328 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 2002 1 0000000000000000 100 0 0 10 0
   2: 0000000000000000FFFF00000100007F:1435 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 2003 1 0000000000000000 100 0 0 10 0
   3: 000080FE00000000FF0000000100A8C0:2710 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 2004 1 0000000000000000 100 0 0 10 0
";

    #[test]
    fn a_port_a_server_here_listens_on_is_never_taken() {
        // A server of the user's on every address, as Postgres does.
        let theirs = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = theirs.local_addr().unwrap().port();
        assert!(bind_if_unused(port).is_err());
        let l = bind_local(port).unwrap();
        assert_ne!(l.local_addr().unwrap().port(), port, "another port instead");
    }

    #[test]
    fn a_server_on_ipv6_loopback_only_is_never_hidden() {
        // Node and Vite listen on [::1] for `localhost`. No IPv6 here: skip.
        let Ok(theirs) = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)) else { return };
        let port = theirs.local_addr().unwrap().port();
        assert!(bind_if_unused(port).is_err());
    }

    #[test]
    #[cfg(target_endian = "little")]
    fn reads_proc_net_tcp() {
        let v4 = parse_proc_net_tcp(TCP, false);
        assert_eq!(
            v4,
            vec![
                (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 3000, 0x0A),
                (IpAddr::V4(Ipv4Addr::LOCALHOST), 5173, 0x0A),
                (IpAddr::V4(Ipv4Addr::new(192, 168, 0, 2)), 8080, 0x0A),
                (IpAddr::V4(Ipv4Addr::LOCALHOST), 3000, 0x01),
            ]
        );
        let v6 = parse_proc_net_tcp(TCP6, true);
        assert_eq!(v6[0], (IpAddr::V6(Ipv6Addr::UNSPECIFIED), 8000, 0x0A));
        assert_eq!(v6[1], (IpAddr::V6(Ipv6Addr::LOCALHOST), 9000, 0x0A));
        assert_eq!(v6[2].0, IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()));
        assert!(matches!(v6[3].0, IpAddr::V6(a) if a.segments()[0] == 0xfe80));
    }

    #[test]
    #[cfg(target_endian = "little")]
    fn forwards_what_loopback_reaches_listening() {
        let mut all = parse_proc_net_tcp(TCP, false);
        all.extend(parse_proc_net_tcp(TCP6, true));
        // 8080 on 192.168.0.2 and 10000 on a link-local address are not
        // reached through loopback; the established 3000 is not listening
        // but 3000 listens anyway; 5173 twice is once.
        assert_eq!(listening_ports(&all), vec![3000, 5173, 8000, 9000]);
        assert!(listening_ports(&[]).is_empty());
    }

    #[test]
    fn ports_lines_both_ways() {
        assert_eq!(ports_line(&[3000, 5173]), r#"{"ports":[3000,5173]}"#);
        assert_eq!(parse_ports_line(r#"{"ports":[5173,3000,3000]}"#), Some(vec![3000, 5173]));
        assert_eq!(parse_ports_line(r#"{"ports":[]}"#), Some(vec![]));
        assert_eq!(parse_ports_line(""), None);
        assert_eq!(parse_ports_line("   "), None);
        assert_eq!(parse_ports_line("hello"), None);
    }

    #[test]
    fn run_ports_prints_on_change_and_ends_when_its_reader_goes() {
        struct Out {
            lines: Arc<Mutex<Vec<u8>>>,
            left: usize,
        }
        impl Write for Out {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                if self.left == 0 {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                self.left -= 1;
                self.lines.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let seq = [vec![], vec![3000], vec![3000], vec![3000, 5173], vec![5173]];
        let mut i = 0;
        let lines = Arc::new(Mutex::new(Vec::new()));
        let mut out = Out { lines: lines.clone(), left: 4 };
        let r = run_ports(
            || {
                let v = seq[i.min(seq.len() - 1)].clone();
                i += 1;
                v
            },
            &mut out,
            Duration::from_millis(1),
            // Soon after the last change a keep-alive finds the reader gone.
            Duration::from_millis(5),
        );
        assert!(r.is_err());
        let text = String::from_utf8(lines.lock().unwrap().clone()).unwrap();
        assert_eq!(text, "{\"ports\":[]}\n{\"ports\":[3000]}\n{\"ports\":[3000,5173]}\n{\"ports\":[5173]}\n");
    }

    #[test]
    fn keeps_the_same_port_when_free() {
        assert_eq!(choose_local_port(5173, |_| true), 5173);
        assert_eq!(choose_local_port(5173, |_| false), 0);
        assert_eq!(choose_local_port(80, |p| p >= 1024), 0);
        assert_eq!(choose_local_port(0, |_| panic!("never asked")), 0);
    }

    /// A TCP echo server on a free port; it echoes until its peer ends,
    /// then ends too.
    fn echo_server() -> u16 {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                std::thread::spawn(move || {
                    let mut r = c.try_clone().unwrap();
                    let _ = io::copy(&mut r, &mut c);
                    let _ = c.shutdown(Shutdown::Write);
                });
            }
        });
        port
    }

    #[test]
    fn forward_carries_stdin_to_the_port_and_back() {
        let port = echo_server();
        let input = io::Cursor::new(b"hello through the container".to_vec());
        let mut output = Vec::new();
        forward_stdio(port, input, &mut output).unwrap();
        assert_eq!(output, b"hello through the container");
        // Nothing there.
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        assert!(forward_stdio(free, io::empty(), Vec::new()).is_err());
    }

    /// Opens a plain TCP connection to the echo server: a container port
    /// stand-in.
    struct TcpOpener {
        port: u16,
        opened: Mutex<Vec<(String, u16)>>,
    }
    impl StreamOpener for TcpOpener {
        fn open(&self, ws: &str, container_port: u16) -> Result<Box<dyn Duplex>, String> {
            self.opened.lock().unwrap().push((ws.to_string(), container_port));
            Ok(Box::new(TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).map_err(|e| e.to_string())?))
        }
    }

    fn echo_through(local_port: u16, msg: &[u8]) -> Vec<u8> {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, local_port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(msg).unwrap();
        c.shutdown(Shutdown::Write).unwrap();
        let mut back = Vec::new();
        c.read_to_end(&mut back).unwrap();
        back
    }

    fn free_port() -> u16 {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port()
    }

    fn wait_until(mut f: impl FnMut() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(5), "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn forwards_a_port_and_closes_it_when_it_goes() {
        let echo = echo_server();
        let opener = Arc::new(TcpOpener { port: echo, opened: Mutex::default() });
        let forwards = PortForwards::new();
        let heard = Arc::new(Mutex::new(Vec::new()));
        {
            let heard = heard.clone();
            forwards.on_change(Box::new(move |ws, f| heard.lock().unwrap().push((ws.to_string(), f))));
        }
        // A port that is free here keeps its number; one taken gets another.
        let wanted = free_port();
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let taken_port = taken.local_addr().unwrap().port();
        forwards.set_ports("ws", vec![wanted, taken_port], opener.clone());
        let f = forwards.forwards("ws");
        assert_eq!(f.len(), 2);
        let same = f.iter().find(|f| f.container_port == wanted).unwrap();
        assert_eq!(same.local_port, wanted);
        let moved = f.iter().find(|f| f.container_port == taken_port).unwrap();
        assert_ne!(moved.local_port, taken_port);
        assert_ne!(moved.local_port, 0);
        assert_eq!(heard.lock().unwrap().len(), 1);

        assert_eq!(echo_through(wanted, b"ping"), b"ping");
        let big: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(echo_through(moved.local_port, &big), big);
        assert_eq!(opener.opened.lock().unwrap()[0], ("ws".to_string(), wanted));

        // The same set again changes nothing.
        forwards.set_ports("ws", vec![wanted, taken_port], opener.clone());
        assert_eq!(heard.lock().unwrap().len(), 1);

        // One goes: its listener closes.
        forwards.set_ports("ws", vec![taken_port], opener.clone());
        assert_eq!(forwards.forwards("ws").len(), 1);
        wait_until(|| TcpStream::connect((Ipv4Addr::LOCALHOST, wanted)).is_err());
        assert_eq!(heard.lock().unwrap().len(), 2);

        forwards.stop_all();
        assert!(forwards.forwards("ws").is_empty());
        wait_until(|| TcpStream::connect((Ipv4Addr::LOCALHOST, moved.local_port)).is_err());
        assert_eq!(heard.lock().unwrap().last().unwrap(), &("ws".to_string(), vec![]));
        drop(taken);
    }

    #[test]
    fn switching_a_port_off_closes_its_open_connections() {
        let echo = echo_server();
        let opener = Arc::new(TcpOpener { port: echo, opened: Mutex::default() });
        let forwards = PortForwards::new();
        let port = free_port();
        forwards.set_ports("ws", vec![port], opener.clone());
        let local = forwards.forwards("ws")[0].local_port;
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, local)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(b"hi").unwrap();
        let mut two = [0u8; 2];
        c.read_exact(&mut two).unwrap();
        forwards.set_ports("ws", vec![], opener);
        // The open connection ends too, not only the listener.
        let mut rest = Vec::new();
        assert!(c.read_to_end(&mut rest).map(|n| n == 0).unwrap_or(true));
    }

    #[test]
    fn a_failed_open_closes_the_connection() {
        struct Never;
        impl StreamOpener for Never {
            fn open(&self, _: &str, _: u16) -> Result<Box<dyn Duplex>, String> {
                Err("no container".into())
            }
        }
        let forwards = PortForwards::new();
        let port = free_port();
        forwards.set_ports("ws", vec![port], Arc::new(Never));
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut buf = Vec::new();
        assert!(c.read_to_end(&mut buf).map(|n| n == 0).unwrap_or(true));
        forwards.stop("ws");
    }

    #[test]
    fn docker_exec_opener_streams_over_a_program() {
        // `cat` stands in for `docker exec -i … forward`: it echoes; the
        // port is appended as an argument `cat` reads as a file, so run it
        // through `sh -c` which ignores it.
        let opener = DockerExecOpener::new(vec!["sh".into(), "-c".into(), "cat".into(), "sh".into()], vec![]);
        let echo = Box::new(opener.open("ws", 4000).unwrap());
        let (a, b) = {
            let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
            (c, l.accept().unwrap().0)
        };
        let t = std::thread::spawn(move || pump(Box::new(b).split(), echo.split()));
        let mut a = a;
        a.write_all(b"over a program").unwrap();
        a.shutdown(Shutdown::Write).unwrap();
        let mut back = Vec::new();
        a.read_to_end(&mut back).unwrap();
        assert_eq!(back, b"over a program");
        t.join().unwrap();
    }

    #[test]
    fn watch_ports_hears_each_set_and_the_end() {
        let script = r#"printf '{"ports":[3000]}\n\n{"ports":[5173,3000]}\n'; [ "$X" = y ] && echo '{"ports":[1]}'"#;
        let heard = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        let _w = watch_ports(
            vec!["sh".into(), "-c".into(), script.into()],
            vec![("X".into(), "y".into())],
            move |p| h.lock().unwrap().push(p),
        );
        wait_until(|| heard.lock().unwrap().len() == 4);
        assert_eq!(*heard.lock().unwrap(), vec![vec![3000], vec![3000, 5173], vec![1], vec![]]);
        let none = watch_ports(vec!["/no/such/program".into()], vec![], |_| {});
        assert!(!none.is_running());
    }

    /// Two LinkStreams joined back to back, as the desktop and the server
    /// are by a Host connection.
    fn linked() -> (Arc<LinkStreams>, Arc<LinkStreams>, Arc<Mutex<usize>>) {
        let left: Arc<Mutex<Weak<LinkStreams>>> = Arc::default();
        let right: Arc<Mutex<Weak<LinkStreams>>> = Arc::default();
        let credits = Arc::new(Mutex::new(0usize));
        let wire = |to: Arc<Mutex<Weak<LinkStreams>>>, credits: Arc<Mutex<usize>>| -> LinkSend {
            // Each side's frames go through a channel and a thread, in
            // order, as on a real connection.
            let (tx, rx) = crossbeam_channel::unbounded::<Frame>();
            std::thread::spawn(move || {
                for f in rx {
                    let Some(to) = to.lock().unwrap().upgrade() else { return };
                    match f {
                        Frame::Stream { stream, bytes } => to.deliver(stream, bytes),
                        Frame::Message(Message::StreamCredit { stream, bytes }) => {
                            *credits.lock().unwrap() += bytes as usize;
                            to.credit(stream, bytes)
                        }
                        Frame::Message(Message::StreamClose { stream, .. }) => to.closed_by_peer(stream),
                        _ => {}
                    }
                }
            });
            Arc::new(move |f| tx.send(f).is_ok())
        };
        let a = LinkStreams::new(wire(right.clone(), credits.clone()));
        let b = LinkStreams::new(wire(left.clone(), credits.clone()));
        *left.lock().unwrap() = Arc::downgrade(&a);
        *right.lock().unwrap() = Arc::downgrade(&b);
        (a, b, credits)
    }

    #[test]
    fn link_streams_carry_bytes_both_ways_with_credit_and_half_close() {
        let (desk, server, credits) = linked();
        let mut d = desk.open(7);
        let s = server.open(7);
        // The server's end echoes.
        let echo = std::thread::spawn(move || {
            let (mut r, mut w) = (s.reader, s.writer);
            copy_chunks(&mut r, &mut w).unwrap();
        });
        // More than the window: the sender must wait for credit.
        let big: Vec<u8> = (0..(3 * STREAM_WINDOW + 123) as u32).map(|i| (i % 253) as u8).collect();
        let writer = {
            let (big, mut w) = (big.clone(), d.writer);
            std::thread::spawn(move || {
                w.write_all(&big).unwrap();
                // Dropped: the half-close.
            })
        };
        let mut back = Vec::new();
        d.reader.read_to_end(&mut back).unwrap();
        assert_eq!(back.len(), big.len());
        assert!(back == big);
        writer.join().unwrap();
        echo.join().unwrap();
        assert!(*credits.lock().unwrap() > 0);
        // Both sides said "no more": both forget the stream.
        wait_until(|| desk.is_empty() && server.is_empty());
        (d.abort)();
    }

    #[test]
    fn a_reset_reaches_the_other_side_and_a_lost_connection_ends_every_stream() {
        let (desk, server, _) = linked();
        let d = desk.open(1);
        let mut s = server.open(1);
        (d.abort)();
        let mut buf = [0u8; 4];
        assert!(s.reader.read(&mut buf).is_err());
        wait_until(|| server.is_empty());
        assert!(s.writer.write(b"x").is_err());

        let mut d2 = desk.open(2);
        let _s2 = server.open(2);
        desk.close_all();
        assert!(d2.reader.read(&mut buf).is_err());
        assert!(d2.writer.write(b"x").is_err());
    }
}
