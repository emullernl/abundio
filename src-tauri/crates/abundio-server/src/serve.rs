//! The server's end of Host connections (docs/plans/remote-hosts.md phase
//! 7): the `0600` socket in the data folder, one handler per connection
//! (each one desktop app, which speaks for any number of Windows, its
//! Clients), and the event sink that routes events to them.

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, BufWriter};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use abundio_core::app_metrics::{Sampler, SAMPLE_INTERVAL};
use abundio_core::event_sink::{ClientId, EventSink};
use abundio_core::events::AppMetrics;
use abundio_core::host_protocol::{self, Frame, Message};
use abundio_core::port_forward::{self, LinkStreams, PortStreamTarget};
use serde_json::Value;

/// Runs one command for one Client: what the server can do (phase 7b fills
/// it with the host commands). The `u64` is the Client's connection: Window
/// labels repeat across apps (each has a `main`), connections never do.
pub type Handler = Arc<dyn Fn(&ClientId, u64, &str, Value) -> Result<Value, Value> + Send + Sync>;

/// Told when a Client is gone (its Window closed, or its connection ended),
/// to forget what it held; with the connection it spoke on.
pub type ClientGone = Arc<dyn Fn(&ClientId, u64) + Send + Sync>;

/// PTY output frames a connection may have queued (each at most 16 KB, so
/// about 1 MB) before more are dropped: a slow Client never slows a PTY.
/// It skips ahead instead (phase 9): once its queue is half empty again it
/// gets the pane's screen as a snapshot, and live output from there.
const PTY_QUEUE: usize = 64;

/// How often connections that fell behind are looked at.
const CATCH_UP_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

struct Conn {
    control: crossbeam_channel::Sender<Frame>,
    pty: crossbeam_channel::Sender<Frame>,
    /// Port forward streams' frames, in order (their open answer before
    /// their bytes). Never dropped: each stream may have at most
    /// `STREAM_WINDOW` bytes unacknowledged, so the queue stays bounded.
    stream: crossbeam_channel::Sender<Frame>,
    /// The panes this connection fell behind on: their output is dropped for
    /// it until a snapshot is sent.
    behind: Mutex<HashSet<String>>,
}

/// See [`Screens::snapshot`].
pub type SnapshotFn = Box<dyn Fn(&str, &mut dyn FnMut(Vec<u8>)) -> bool + Send + Sync>;

/// What skip-ahead needs from the PTYs.
pub struct Screens {
    /// Hand the callback a pane's screen as bytes, with the pane's output
    /// held back meanwhile (`PtyManager::with_screen_snapshot`); `false`
    /// when there is no such pane.
    pub snapshot: SnapshotFn,
    /// Ask a pane's program to draw again.
    pub redraw: Box<dyn Fn(&str) + Send + Sync>,
}

/// A Client on an open connection, and the name its app calls it by.
struct Speaker {
    conn: u64,
    wire: String,
}

/// Every open connection and the Clients each speaks for.
#[derive(Default)]
pub struct Connections {
    conns: Mutex<HashMap<u64, Conn>>,
    /// Client → who it is, learnt from the Client's requests. Two apps may
    /// both call their Window `main`: here each has an id of its own.
    clients: Mutex<HashMap<String, Speaker>>,
    next: AtomicU64,
    screens: std::sync::OnceLock<Screens>,
    /// What opens a Port forward's stream into a container (the server's
    /// container code sets it; none: every `StreamOpen` is refused).
    port_streams: std::sync::OnceLock<Arc<dyn PortStreamTarget>>,
    /// See [`Connections::go_quiet`].
    quiet: Arc<AtomicBool>,
}

impl Connections {
    /// Send no event or output to any Client any more: the server is
    /// stopping. Programs in its PTYs may end before their shells do (systemd
    /// sends its SIGTERM to every process of the service), and a Window told
    /// so takes it for the user quitting the Agent, and forgets to start it
    /// again after the server is back.
    pub fn go_quiet(&self) {
        self.quiet.store(true, Ordering::SeqCst);
    }

    /// [`Connections::go_quiet`] from inside the handler of `signals`, so it
    /// does not wait for a thread to wake up while those programs end. Best
    /// effort: one signalled well before the server could still be told of.
    #[cfg(unix)]
    pub fn go_quiet_on(&self, signals: &[i32]) -> std::io::Result<()> {
        for signal in signals {
            signal_hook::flag::register(*signal, self.quiet.clone())?;
        }
        Ok(())
    }

    fn is_quiet(&self) -> bool {
        self.quiet.load(Ordering::SeqCst)
    }

    fn send_control(&self, conn: u64, frame: Frame) {
        if let Some(c) = self.conns.lock().unwrap().get(&conn) {
            let _ = c.control.send(frame);
        }
    }

    /// Open Port forward streams (`StreamOpen`) with `target`. Once.
    pub fn use_port_streams(&self, target: Arc<dyn PortStreamTarget>) {
        let _ = self.port_streams.set(target);
    }

    /// Whether connection `conn` is still open.
    pub fn is_open(&self, conn: u64) -> bool {
        self.conns.lock().unwrap().contains_key(&conn)
    }

    /// Whether `client` speaks on an open connection.
    pub fn has_client(&self, client: &str) -> bool {
        self.conn_of(client).is_some()
    }

    fn conn_of(&self, client: &str) -> Option<u64> {
        self.clients.lock().unwrap().get(client).map(|s| s.conn)
    }

    /// The Client a connection means by `wire`: that name, or with the
    /// connection added when another app's Window has it already. It stays
    /// the same for as long as the connection lasts.
    fn speaker(&self, conn: u64, wire: &str) -> ClientId {
        let mut clients = self.clients.lock().unwrap();
        if let Some(id) = clients.iter().find(|(_, s)| s.conn == conn && s.wire == wire).map(|(id, _)| id.clone()) {
            return ClientId(id);
        }
        let id = match clients.contains_key(wire) {
            true => abundio_core::control_host::second_client(wire, conn),
            false => wire.to_string(),
        };
        clients.insert(id.clone(), Speaker { conn, wire: wire.to_string() });
        ClientId(id)
    }

    /// A Client's connection, and what its app calls it.
    fn address(&self, client: &str) -> Option<(u64, String)> {
        self.clients.lock().unwrap().get(client).map(|s| (s.conn, s.wire.clone()))
    }

    /// The connection a Client speaks on.
    pub fn connection_of(&self, client: &str) -> Option<u64> {
        self.conn_of(client)
    }

    /// Queue PTY output for `client`, dropped when its connection is behind.
    /// Used once Clients subscribe to PTYs (phase 7c).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn pty_to_client(&self, client: &ClientId, pty_id: &str, bytes: &[u8]) {
        let Some((conn, wire)) = self.address(client.as_str()) else { return };
        if let Some(c) = self.conns.lock().unwrap().get(&conn) {
            let _ = c.pty.try_send(Frame::Pty {
                client: wire,
                pty_id: pty_id.to_string(),
                bytes: bytes.to_vec(),
            });
        }
    }

    /// Give skip-ahead the PTYs' screens, and start sending snapshots to
    /// connections that fell behind once they have room again.
    pub fn use_screens(self: &Arc<Self>, screens: Screens) {
        if self.screens.set(screens).is_err() {
            return;
        }
        let me = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("skip-ahead".into())
            .spawn(move || loop {
                std::thread::sleep(CATCH_UP_EVERY);
                let Some(me) = me.upgrade() else { return };
                me.catch_up();
            })
            .expect("skip-ahead thread");
    }

    /// Every connection behind on a pane with room again gets its screen.
    fn catch_up(&self) {
        if self.is_quiet() {
            return;
        }
        let Some(screens) = self.screens.get() else { return };
        let due: Vec<(u64, String)> = self
            .conns
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, c)| c.pty.len() <= PTY_QUEUE / 2)
            .flat_map(|(id, c)| c.behind.lock().unwrap().iter().map(|p| (*id, p.clone())).collect::<Vec<_>>())
            .collect();
        for (conn, pty) in due {
            let mut sent = false;
            // Under the pane's screen lock: no output of it is sent until
            // this returns, so the snapshot and what follows join exactly.
            let exists = (screens.snapshot)(&pty, &mut |bytes| {
                let conns = self.conns.lock().unwrap();
                let Some(c) = conns.get(&conn) else { return };
                let frame = Frame::Pty { client: String::new(), pty_id: pty.clone(), bytes };
                if c.pty.try_send(frame).is_ok() {
                    c.behind.lock().unwrap().remove(&pty);
                    sent = true;
                }
            });
            if !exists {
                if let Some(c) = self.conns.lock().unwrap().get(&conn) {
                    c.behind.lock().unwrap().remove(&pty);
                }
            } else if sent {
                log::info!("connection {conn} skipped ahead on {pty}");
                // What a snapshot cannot carry (a scroll region), a
                // full-screen program sets again as it redraws.
                (screens.redraw)(&pty);
            }
        }
    }

    /// `client` missed these panes' output (its app was away, phase 10):
    /// its connection gets their screens, in order with their output, as
    /// one that fell behind does.
    pub fn resync(&self, client: &str, pty_ids: &[String]) {
        let Some(conn) = self.conn_of(client) else { return };
        if let Some(c) = self.conns.lock().unwrap().get(&conn) {
            c.behind.lock().unwrap().extend(pty_ids.iter().cloned());
        }
    }

    /// The Clients a connection speaks for.
    fn clients_of(&self, conn: u64) -> Vec<String> {
        self.clients.lock().unwrap().iter().filter(|(_, s)| s.conn == conn).map(|(k, _)| k.clone()).collect()
    }

    /// Whether any app is connected right now.
    fn has_connections(&self) -> bool {
        !self.conns.lock().unwrap().is_empty()
    }

    /// Push a sample of this machine's load to every connection whose control
    /// queue is empty: an old sample has no value, so a connection that is
    /// behind skips it (at most one old sample waits). None after `go_quiet`.
    pub fn send_metrics(&self, metrics: &AppMetrics) {
        if self.is_quiet() {
            return;
        }
        let payload = match serde_json::to_value(metrics) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("[metrics] could not serialize app-metrics: {e}");
                return;
            }
        };
        for c in self.conns.lock().unwrap().values() {
            if !c.control.is_empty() {
                continue;
            }
            let _ = c.control.send(Frame::Message(Message::Event {
                client: None,
                name: "app-metrics".to_string(),
                payload: payload.clone(),
            }));
        }
    }
}

/// How long the metrics thread waits before looking again while no app is
/// connected. It measures nothing meanwhile.
const METRICS_IDLE_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// What the sampling loop measures: [`Sampler`] in production, a counter in
/// tests.
trait Load: Send {
    fn sample(&mut self) -> AppMetrics;
}

impl Load for Sampler {
    fn sample(&mut self) -> AppMetrics {
        Sampler::sample(self)
    }
}

/// Start the server's one metrics thread, for all connections. With no app
/// connected it does not measure; when the first one comes it takes a fresh
/// CPU baseline, waits one interval, then pushes the sample to every
/// connection that is not behind. Ends when the server goes quiet.
pub fn start_metrics_sampler(connections: Arc<Connections>) {
    std::thread::Builder::new()
        .name("metrics".into())
        .spawn(move || metrics_loop(&connections, SAMPLE_INTERVAL, METRICS_IDLE_WAIT, Sampler::new))
        .expect("metrics thread");
}

fn metrics_loop<L: Load>(
    connections: &Connections,
    interval: std::time::Duration,
    idle_wait: std::time::Duration,
    mut new_load: impl FnMut() -> L,
) {
    loop {
        if connections.is_quiet() {
            return;
        }
        if !connections.has_connections() {
            std::thread::sleep(idle_wait);
            continue;
        }
        // A fresh CPU baseline: the first reading after a pause is not sent.
        let mut load = new_load();
        loop {
            std::thread::sleep(interval);
            if connections.is_quiet() {
                return;
            }
            if !connections.has_connections() {
                break;
            }
            connections.send_metrics(&load.sample());
        }
    }
}

impl EventSink for Connections {
    fn broadcast_value(&self, event: &str, payload: Value) {
        if self.is_quiet() {
            return;
        }
        for c in self.conns.lock().unwrap().values() {
            let _ = c.control.send(Frame::Message(Message::Event {
                client: None,
                name: event.to_string(),
                payload: payload.clone(),
            }));
        }
    }

    fn to_client_value(&self, client: &ClientId, event: &str, payload: Value) {
        if self.is_quiet() {
            return;
        }
        if let Some((conn, wire)) = self.address(client.as_str()) {
            self.send_control(
                conn,
                Frame::Message(Message::Event {
                    client: Some(wire),
                    name: event.to_string(),
                    payload,
                }),
            );
        }
    }

    /// Once to every connection: the desktop app puts it in the output
    /// channel of each Window it has on this Host, as local output goes to
    /// every Window. A connection whose queue is full falls behind on this
    /// pane: its output is dropped for it until [`Connections::catch_up`]
    /// sends it the pane's screen. Called with the pane's screen locked.
    fn pty_output(&self, pty_id: &str, data: &[u8]) {
        if self.is_quiet() {
            return;
        }
        for (id, c) in self.conns.lock().unwrap().iter() {
            let mut behind = c.behind.lock().unwrap();
            if behind.contains(pty_id) {
                continue;
            }
            let frame = Frame::Pty { client: String::new(), pty_id: pty_id.to_string(), bytes: data.to_vec() };
            if c.pty.try_send(frame).is_err() {
                behind.insert(pty_id.to_string());
                log::info!("connection {id} fell behind on {pty_id}");
            }
        }
    }
}

/// Serve one connection until it ends: the handshake, then each request on
/// a thread of its own (an Agent control wait can take hours), answers and
/// events through one writer.
pub fn serve(
    reader: impl std::io::Read + Send + 'static,
    writer: impl std::io::Write + Send + 'static,
    connections: Arc<Connections>,
    handler: Handler,
    gone: ClientGone,
) {
    let mut reader = BufReader::new(reader);
    let mut writer = BufWriter::new(writer);
    let hello = match Frame::read_from(&mut reader) {
        Ok(Some(Frame::Message(m))) => m,
        _ => return,
    };
    let answer = host_protocol::answer_hello(&hello);
    let refused = matches!(answer, Message::Refused { .. });
    if Frame::Message(answer).write_to(&mut writer).is_err() || refused {
        if refused {
            log::warn!("refused a connection: {hello:?}");
        }
        return;
    }

    let id = connections.next.fetch_add(1, Ordering::SeqCst);
    let (control_tx, control_rx) = crossbeam_channel::unbounded::<Frame>();
    let (pty_tx, pty_rx) = crossbeam_channel::bounded::<Frame>(PTY_QUEUE);
    let (stream_tx, stream_rx) = crossbeam_channel::unbounded::<Frame>();
    let streams = {
        let tx = stream_tx.clone();
        LinkStreams::new(Arc::new(move |f: Frame| tx.send(f).is_ok()))
    };
    connections
        .conns
        .lock()
        .unwrap()
        .insert(id, Conn { control: control_tx, pty: pty_tx, stream: stream_tx, behind: Mutex::default() });
    log::info!("a Client connection opened ({id})");

    // One writer: answers and events first, then PTY output and Port forward
    // streams, taking turns, so neither starves the other.
    let writer_thread = std::thread::spawn(move || loop {
        let frame = match control_rx.try_recv() {
            Ok(f) => Ok(f),
            Err(_) => crossbeam_channel::select! {
                recv(control_rx) -> f => f,
                recv(pty_rx) -> f => f,
                recv(stream_rx) -> f => f,
            },
        };
        let Ok(frame) = frame else { break };
        if frame.write_to(&mut writer).is_err() {
            break;
        }
    });

    loop {
        match Frame::read_from(&mut reader) {
            Ok(Some(Frame::Message(Message::Request { id: req, client, command, args }))) => {
                let client = connections.speaker(id, &client);
                let (connections, handler) = (connections.clone(), handler.clone());
                std::thread::spawn(move || {
                    let (ok, err) = match handler(&client, id, &command, args) {
                        Ok(v) => (Some(v), None),
                        Err(e) => (None, Some(e)),
                    };
                    connections.send_control(id, Frame::Message(Message::Response { id: req, ok, err }));
                });
            }
            Ok(Some(Frame::Message(Message::ClientClosed { client }))) => {
                let client = connections.speaker(id, &client);
                connections.clients.lock().unwrap().remove(client.as_str());
                gone(&client, id);
            }
            Ok(Some(Frame::Message(Message::StreamOpen { stream, workspace_id, port }))) => {
                open_stream(&connections, id, &streams, stream, workspace_id, port);
            }
            Ok(Some(Frame::Stream { stream, bytes })) => streams.deliver(stream, bytes),
            Ok(Some(Frame::Message(Message::StreamCredit { stream, bytes }))) => streams.credit(stream, bytes),
            Ok(Some(Frame::Message(Message::StreamClose { stream, .. }))) => streams.closed_by_peer(stream),
            Ok(Some(other)) => log::warn!("unexpected frame from a Client: {other:?}"),
            Ok(None) => break,
            Err(e) => {
                log::warn!("a Client connection broke: {e}");
                break;
            }
        }
    }

    // The desktop app went away: every Window it spoke for is gone.
    for client in connections.clients_of(id) {
        connections.clients.lock().unwrap().remove(&client);
        gone(&ClientId(client), id);
    }
    connections.conns.lock().unwrap().remove(&id);
    // Its Port forward streams end with it (after the removal: a stream
    // still opening then sees the connection gone).
    streams.close_all();
    let _ = writer_thread.join();
    log::info!("a Client connection closed ({id})");
}

/// A desktop asked for a Port forward stream: open it into the container on
/// a thread of its own (a `docker exec` takes a moment), answer, and carry
/// its bytes until either end closes.
fn open_stream(
    connections: &Arc<Connections>,
    conn: u64,
    streams: &Arc<LinkStreams>,
    stream: u64,
    workspace_id: String,
    port: u16,
) {
    let send = |frame: Frame| {
        if let Some(c) = connections.conns.lock().unwrap().get(&conn) {
            let _ = c.stream.send(frame);
        }
    };
    if streams.contains(stream) {
        send(Frame::Message(Message::StreamClose { stream, reason: Some("that stream is already open".into()) }));
        return;
    }
    let Some(target) = connections.port_streams.get().cloned() else {
        send(Frame::Message(Message::StreamClose {
            stream,
            reason: Some("this Host does not run containers".into()),
        }));
        return;
    };
    let (connections, streams) = (connections.clone(), streams.clone());
    std::thread::spawn(move || {
        let send = |frame: Frame| {
            if let Some(c) = connections.conns.lock().unwrap().get(&conn) {
                let _ = c.stream.send(frame);
            }
        };
        match target.open(&workspace_id, port) {
            Ok(duplex) => {
                let link = streams.open(stream);
                if !connections.conns.lock().unwrap().contains_key(&conn) {
                    // The connection ended while the stream opened.
                    (link.abort)();
                    (duplex.split().abort)();
                    return;
                }
                send(Frame::Message(Message::StreamOpened { stream }));
                port_forward::pump(link, duplex.split());
            }
            Err(reason) => {
                log::info!("Port forward to {workspace_id}:{port} refused: {reason}");
                send(Frame::Message(Message::StreamClose { stream, reason: Some(reason) }));
            }
        }
    });
}

/// The commands every server answers before phase 7b brings the rest.
pub fn builtin_handler() -> Handler {
    Arc::new(|_client, _conn, command, _args| match command {
        "server_ping" => Ok(serde_json::json!({ "version": host_protocol::VERSION })),
        other => Err(Value::String(format!("{other} is not available on this Host yet"))),
    })
}

/// Listen on `path` (made `0600`) and serve each connection on a thread.
#[cfg(unix)]
pub fn listen(
    path: &std::path::Path,
    connections: Arc<Connections>,
    handler: Handler,
    gone: ClientGone,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    // A socket left by a server that died: ours now (we hold the lock).
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).map_err(|e| format!("cannot listen on {}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("cannot make {} private: {e}", path.display()))?;
    std::thread::Builder::new()
        .name("socket".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let Ok(reader) = stream.try_clone() else { continue };
                let (connections, handler, gone) = (connections.clone(), handler.clone(), gone.clone());
                std::thread::spawn(move || serve(reader, stream, connections, handler, gone));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// `abundio-server connect`: carry stdin to the socket and the socket to
/// stdout until either ends. What `ssh <host> abundio-server connect` runs.
#[cfg(unix)]
pub fn connect(path: &std::path::Path) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    let stream = UnixStream::connect(path).map_err(|e| format!("no Abundio server is running here ({}: {e})", path.display()))?;
    let mut to_server = stream.try_clone().map_err(|e| e.to_string())?;
    let upstream = std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if to_server.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = to_server.shutdown(std::net::Shutdown::Write);
    });
    let mut from_server = stream;
    let mut stdout = std::io::stdout().lock();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match from_server.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if stdout.write_all(&buf[..n]).and_then(|_| stdout.flush()).is_err() {
                    break;
                }
            }
        }
    }
    drop(upstream);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use abundio_core::host_client::{HostClient, HostListener, RequestError};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    #[derive(Default)]
    struct Heard {
        events: Mutex<Vec<(Option<String>, String)>>,
        ptys: Mutex<Vec<(String, String, Vec<u8>)>>,
        closed: Mutex<Option<String>>,
    }

    impl HostListener for Heard {
        fn event(&self, client: Option<&str>, name: &str, _payload: Value) {
            self.events.lock().unwrap().push((client.map(String::from), name.to_string()));
        }
        fn pty(&self, client: &str, pty_id: &str, bytes: &[u8]) {
            self.ptys.lock().unwrap().push((client.into(), pty_id.into(), bytes.to_vec()));
        }
        fn closed(&self, why: &str) {
            *self.closed.lock().unwrap() = Some(why.to_string());
        }
    }

    fn wait_until(mut f: impl FnMut() -> bool) {
        let start = std::time::Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(5), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn pair(handler: Handler, gone: ClientGone) -> (Arc<Connections>, Arc<HostClient>, Arc<Heard>) {
        let (a, b) = UnixStream::pair().unwrap();
        let connections = Arc::new(Connections::default());
        {
            let connections = connections.clone();
            let reader = a.try_clone().unwrap();
            std::thread::spawn(move || serve(reader, a, connections, handler, gone));
        }
        let heard = Arc::new(Heard::default());
        let client = HostClient::start(b.try_clone().unwrap(), b, heard.clone()).unwrap();
        (connections, client, heard)
    }

    #[test]
    fn answers_requests_and_routes_events_and_output_to_their_client() {
        let gone_list = Arc::new(Mutex::new(Vec::new()));
        let gone: ClientGone = {
            let g = gone_list.clone();
            Arc::new(move |c: &ClientId, _conn: u64| g.lock().unwrap().push(c.as_str().to_string()))
        };
        let (connections, client, heard) = pair(builtin_handler(), gone);
        assert_eq!(client.server_version, host_protocol::VERSION);

        let pong = client.request("w1", "server_ping", Value::Null, Some(Duration::from_secs(5))).unwrap();
        assert_eq!(pong["version"], host_protocol::VERSION);
        let err = client.request("w2", "pty_spawn", Value::Null, Some(Duration::from_secs(5))).unwrap_err();
        assert!(matches!(err, RequestError::Failed(Value::String(ref s)) if s.contains("not available")));

        connections.to_client_value(&ClientId::from("w1"), "status-updates", Value::Null);
        connections.to_client_value(&ClientId::from("nobody"), "lost", Value::Null);
        connections.broadcast_value("tabs-changed", Value::Null);
        connections.pty_to_client(&ClientId::from("w2"), "p", b"out");
        wait_until(|| heard.events.lock().unwrap().len() == 2 && heard.ptys.lock().unwrap().len() == 1);
        assert_eq!(
            *heard.events.lock().unwrap(),
            vec![(Some("w1".into()), "status-updates".into()), (None, "tabs-changed".into())]
        );
        assert_eq!(heard.ptys.lock().unwrap()[0], ("w2".into(), "p".into(), b"out".to_vec()));

        // A Window closes; then the whole app goes.
        client.client_closed("w1");
        wait_until(|| gone_list.lock().unwrap().len() == 1);
        drop(client);
    }

    #[test]
    fn a_stopping_server_tells_its_clients_nothing_more() {
        let (connections, client, heard) = pair(builtin_handler(), Arc::new(|_, _| {}));
        let ping = || client.request("w1", "server_ping", Value::Null, Some(Duration::from_secs(5))).unwrap();
        ping();
        connections.broadcast_value("before", Value::Null);
        connections.pty_output("p", b"before");
        wait_until(|| heard.events.lock().unwrap().len() == 1 && heard.ptys.lock().unwrap().len() == 1);

        connections.go_quiet();
        connections.to_client_value(&ClientId::from("w1"), "status-updates", Value::Null);
        connections.broadcast_value("tabs-changed", Value::Null);
        connections.pty_output("p", b"after");
        // Requests are still answered, after anything queued before them.
        ping();
        // Output has a queue of its own, which the answer does not wait for.
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(heard.events.lock().unwrap().len(), 1);
        assert_eq!(heard.ptys.lock().unwrap().len(), 1);
    }

    /// Opens a TCP connection to `port` on this computer, for every
    /// Workspace: the container's port, as far as the protocol can tell.
    struct EchoTarget(u16);
    impl PortStreamTarget for EchoTarget {
        fn open(&self, ws: &str, port: u16) -> Result<Box<dyn port_forward::Duplex>, String> {
            if ws != "ws-1" || port != 5173 {
                return Err(format!("no container port {ws}:{port}"));
            }
            Ok(Box::new(std::net::TcpStream::connect(("127.0.0.1", self.0)).map_err(|e| e.to_string())?))
        }
    }

    fn echo_server() -> u16 {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                std::thread::spawn(move || {
                    let mut r = c.try_clone().unwrap();
                    let _ = std::io::copy(&mut r, &mut c);
                    let _ = c.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        port
    }

    #[test]
    fn port_forward_streams_cross_the_connection_beside_pty_output() {
        use std::io::{Read, Write};
        let (connections, client, heard) = pair(builtin_handler(), Arc::new(|_, _| {}));
        // No target yet: refused, with the reason.
        let err = client.open_stream("ws-1", 5173, Duration::from_secs(5)).err().unwrap();
        assert!(err.contains("does not run containers"), "{err}");

        connections.use_port_streams(Arc::new(EchoTarget(echo_server())));
        let err = client.open_stream("ws-1", 9, Duration::from_secs(5)).err().unwrap();
        assert!(err.contains("no container port"), "{err}");

        // Two streams at once, with PTY output going on meanwhile.
        let big: Vec<u8> = (0..2_000_000u32).map(|i| (i % 249) as u8).collect();
        let mut joins = Vec::new();
        for _ in 0..2 {
            let halves = client.open_stream("ws-1", 5173, Duration::from_secs(5)).unwrap().split();
            let big = big.clone();
            joins.push(std::thread::spawn(move || {
                let (mut r, mut w) = (halves.reader, halves.writer);
                let writer = std::thread::spawn(move || {
                    w.write_all(&big).unwrap();
                    // Dropped: the half-close reaches the echo server.
                });
                let mut back = Vec::new();
                r.read_to_end(&mut back).unwrap();
                writer.join().unwrap();
                back
            }));
        }
        for _ in 0..20 {
            connections.pty_output("p", b"tick");
        }
        for j in joins {
            assert!(j.join().unwrap() == big);
        }
        wait_until(|| heard.ptys.lock().unwrap().len() == 20);
    }

    #[test]
    fn a_slow_request_does_not_hold_up_the_others() {
        let handler: Handler = Arc::new(|_c, _conn, command, _a| {
            if command == "slow" {
                std::thread::sleep(Duration::from_millis(500));
            }
            Ok(Value::String(command.to_string()))
        });
        let (_connections, client, _heard) = pair(handler, Arc::new(|_, _| {}));
        let slow = {
            let client = client.clone();
            std::thread::spawn(move || client.request("w", "slow", Value::Null, None))
        };
        std::thread::sleep(Duration::from_millis(50));
        let start = std::time::Instant::now();
        assert_eq!(client.request("w", "fast", Value::Null, None).unwrap(), "fast");
        assert!(start.elapsed() < Duration::from_millis(300));
        assert_eq!(slow.join().unwrap().unwrap(), "slow");
    }

    #[test]
    fn a_lost_connection_fails_the_waiting_requests_and_forgets_its_clients() {
        let gone_list = Arc::new(Mutex::new(Vec::new()));
        let gone: ClientGone = {
            let g = gone_list.clone();
            Arc::new(move |c: &ClientId, _conn: u64| g.lock().unwrap().push(c.as_str().to_string()))
        };
        let (a, b) = UnixStream::pair().unwrap();
        let connections = Arc::new(Connections::default());
        let handler: Handler = Arc::new(|_c, _conn, _cmd, _a| {
            std::thread::sleep(Duration::from_secs(60));
            Ok(Value::Null)
        });
        let server_side = a.try_clone().unwrap();
        {
            let connections = connections.clone();
            std::thread::spawn(move || serve(server_side, a, connections, handler, gone));
        }
        let heard = Arc::new(Heard::default());
        let client = HostClient::start(b.try_clone().unwrap(), b.try_clone().unwrap(), heard.clone()).unwrap();
        let waiting = {
            let client = client.clone();
            std::thread::spawn(move || client.request("w", "wait", Value::Null, None))
        };
        wait_until(|| connections.conn_of("w").is_some());
        b.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(waiting.join().unwrap(), Err(RequestError::ConnectionLost));
        wait_until(|| heard.closed.lock().unwrap().is_some());
        wait_until(|| gone_list.lock().unwrap().as_slice() == ["w"]);
        assert_eq!(client.request("w", "x", Value::Null, None), Err(RequestError::ConnectionLost));
    }

    /// A connection with nobody writing to its queues; its control frames go
    /// to the returned receiver.
    fn control_channel(connections: &Connections, id: u64) -> crossbeam_channel::Receiver<Frame> {
        let (control_tx, control_rx) = crossbeam_channel::unbounded();
        let (pty_tx, _pty_rx) = crossbeam_channel::unbounded();
        let (stream_tx, _stream_rx) = crossbeam_channel::unbounded();
        connections.conns.lock().unwrap().insert(
            id,
            Conn { control: control_tx, pty: pty_tx, stream: stream_tx, behind: Mutex::default() },
        );
        control_rx
    }

    fn event_payload(frame: Frame) -> Value {
        match frame {
            Frame::Message(Message::Event { client, name, payload }) => {
                assert_eq!(client, None);
                assert_eq!(name, "app-metrics");
                payload
            }
            other => panic!("expected an event, got {other:?}"),
        }
    }

    #[test]
    fn a_sample_skips_a_connection_that_is_behind_and_stops_after_quiet() {
        let connections = Connections::default();
        let rx = control_channel(&connections, 1);
        let m = |cpu: f32| AppMetrics { cpu_percent: cpu, memory_used_bytes: 4, memory_total_bytes: 8 };
        connections.send_metrics(&m(10.0));
        // Its queue still holds the first sample: the second is skipped.
        connections.send_metrics(&m(20.0));
        assert_eq!(event_payload(rx.try_recv().unwrap())["cpuPercent"], 10.0);
        assert!(rx.try_recv().is_err());
        // Drained: it gets the next one.
        connections.send_metrics(&m(30.0));
        assert_eq!(event_payload(rx.try_recv().unwrap())["cpuPercent"], 30.0);
        // A stopping server sends nothing.
        connections.go_quiet();
        connections.send_metrics(&m(40.0));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn the_server_measures_only_while_an_app_is_connected() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Counted(Arc<AtomicUsize>);
        impl Load for Counted {
            fn sample(&mut self) -> AppMetrics {
                self.0.fetch_add(1, Ordering::SeqCst);
                AppMetrics { cpu_percent: 12.5, memory_used_bytes: 4, memory_total_bytes: 8 }
            }
        }

        let connections = Arc::new(Connections::default());
        let baselines = Arc::new(AtomicUsize::new(0));
        let samples = Arc::new(AtomicUsize::new(0));
        let handle = {
            let connections = connections.clone();
            let baselines = baselines.clone();
            let counted = samples.clone();
            std::thread::spawn(move || {
                metrics_loop(&connections, Duration::from_millis(20), Duration::from_millis(5), || {
                    baselines.fetch_add(1, Ordering::SeqCst);
                    Counted(counted.clone())
                });
            })
        };

        // No app connected: nothing is measured, not even a baseline.
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(baselines.load(Ordering::SeqCst), 0);
        assert_eq!(samples.load(Ordering::SeqCst), 0);

        // An app connects: a baseline, then a sample after an interval.
        let rx = control_channel(&connections, 1);
        wait_until(|| samples.load(Ordering::SeqCst) >= 1);
        assert_eq!(baselines.load(Ordering::SeqCst), 1);
        let payload = event_payload(rx.recv_timeout(Duration::from_secs(5)).unwrap());
        assert_eq!(payload["cpuPercent"], 12.5);
        assert_eq!(payload["memoryUsedBytes"], 4);
        assert_eq!(payload["memoryTotalBytes"], 8);

        // It goes away: measuring stops.
        connections.conns.lock().unwrap().remove(&1);
        std::thread::sleep(Duration::from_millis(100));
        let stopped = samples.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(samples.load(Ordering::SeqCst), stopped);

        // It comes back: measuring resumes with a fresh baseline.
        let rx = control_channel(&connections, 2);
        wait_until(|| samples.load(Ordering::SeqCst) > stopped);
        assert_eq!(baselines.load(Ordering::SeqCst), 2);
        let _ = event_payload(rx.recv_timeout(Duration::from_secs(5)).unwrap());

        // The server goes quiet: the thread ends.
        connections.go_quiet();
        handle.join().unwrap();
    }
}
