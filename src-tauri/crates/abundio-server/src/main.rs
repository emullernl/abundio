//! **abundio-server**: Abundio on a Host with no window (ADR-0062,
//! docs/plans/remote-hosts.md phase 6). It keeps a Profile's Workspaces,
//! PTYs and Agents running, with their status, layouts and Agent control,
//! whether or not a desktop Client is connected.
//!
//! `run` starts the core services and waits: the database, the stores, the
//! PTY manager, the status scan, the hook server, and the socket desktop
//! apps connect to (`serve.rs`): `ssh <host> abundio-server connect` carries
//! one app's connection over SSH to it.
//!
//! Usage: `abundio-server run [--data-dir DIR]`, `abundio-server connect
//! [--data-dir DIR]`, `abundio-server version`. Inside a Container
//! workspace's container (where the static Linux build is mounted at
//! `/opt/abundio/bin/abundio-server`) also `abundio-server ports` and
//! `abundio-server forward <port>`, the two ends of Port forwards
//! (`abundio_core::port_forward`).

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod serve;

use abundio_core::event_sink::{ClientId, Events};
use abundio_core::events::AgentHookEvent;
use abundio_core::hook_server::{HookHost, HookServer};
use abundio_core::{
    agent_hooks, app_paths, bring_back, change_hub, db_open, env_crypto, env_vars, file_watcher, git_scheduler,
    interrupted, layout_store, migrations, pty_manager, search, status_machine, status_store,
    workspace_store, worktree_watcher,
};

/// What the command line asked for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Run { data_dir: Option<PathBuf> },
    Connect { data_dir: Option<PathBuf> },
    /// In a container: print its listening TCP ports as JSON lines.
    Ports,
    /// In a container: carry stdin and stdout to `127.0.0.1:<port>`.
    Forward { port: u16 },
    /// In a container: answer one question about a Turn's tokens, from
    /// stdin, out of the Agents' own files there.
    TurnTokens,
    /// Beside a Docker engine: the Container firewall's DNS resolver.
    Dns { dir: PathBuf, port: u16 },
    /// Print this login's groups, shell, limits and environment beside the
    /// running server's (`login_session`), for Host Check.
    Session { data_dir: Option<PathBuf> },
    Version,
    Help,
}

fn parse_args(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        None | Some("help" | "--help" | "-h") => Ok(Command::Help),
        Some("version" | "--version" | "-V") => Ok(Command::Version),
        Some("ports") if args.len() == 1 => Ok(Command::Ports),
        Some("ports") => Err("ports takes no options".into()),
        Some("turn-tokens") if args.len() == 1 => Ok(Command::TurnTokens),
        Some("turn-tokens") => Err("turn-tokens takes no options".into()),
        Some("forward") => match &args[1..] {
            [port] => match port.parse::<u16>() {
                Ok(p) if p != 0 => Ok(Command::Forward { port: p }),
                _ => Err(format!("{port:?} is not a port")),
            },
            _ => Err("forward needs one port: abundio-server forward <port>".into()),
        },
        Some("dns") => {
            let mut dir = None;
            let mut port = abundio_core::fence_resolver::RESOLVER_PORT;
            let mut rest = args[1..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--dir" => dir = Some(PathBuf::from(rest.next().ok_or("--dir needs a folder")?)),
                    "--port" => {
                        let p = rest.next().ok_or("--port needs a port")?;
                        port = p.parse::<u16>().ok().filter(|p| *p != 0).ok_or(format!("{p:?} is not a port"))?;
                    }
                    other => return Err(format!("unknown option {other:?}")),
                }
            }
            Ok(Command::Dns { dir: dir.ok_or("dns needs --dir DIR")?, port })
        }
        Some(cmd @ ("run" | "connect" | "session")) => {
            let mut data_dir = None;
            let mut rest = args[1..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--data-dir" => {
                        let dir = rest.next().ok_or("--data-dir needs a folder")?;
                        data_dir = Some(PathBuf::from(dir));
                    }
                    other => return Err(format!("unknown option {other:?}")),
                }
            }
            Ok(match cmd {
                "run" => Command::Run { data_dir },
                "connect" => Command::Connect { data_dir },
                _ => Command::Session { data_dir },
            })
        }
        Some(other) => Err(format!("unknown command {other:?}; try `abundio-server help`")),
    }
}

const HELP: &str = "abundio-server: Abundio on a Host with no window.

  abundio-server run [--data-dir DIR]   Run in the foreground (systemd, a LaunchAgent).
                                        Data goes in DIR, by default ~/.abundio-server/data.
  abundio-server connect [--data-dir DIR]
                                        Carry stdin and stdout to the running server: what the
                                        desktop app runs over `ssh <host>`.
  abundio-server session [--data-dir DIR]
                                        Print this login's groups, shell, limits and login
                                        environment, and those the server started with, as JSON.
  abundio-server version                Print the version.
  abundio-server ports                  In a container: print the listening TCP ports as a JSON
                                        line, {\"ports\":[3000]}, at start and on every change.
  abundio-server forward <port>         In a container: carry stdin and stdout to 127.0.0.1:<port>.
  abundio-server turn-tokens            In a container: what an Agent used in one Turn, as JSON.

Logs go to stderr; set ABUNDIO_LOG=debug for more.";

/// Where the server keeps its data unless told otherwise. Never the desktop
/// app's folder: on a Mac that runs both, they must not share a database.
fn default_data_dir(home: &Path) -> PathBuf {
    home.join(".abundio-server").join("data")
}

// ── Logging ──

struct StderrLog {
    level: log::LevelFilter,
}

impl log::Log for StderrLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= self.level
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            let ts = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z");
            eprintln!("[{ts}] {} {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn init_log() {
    let level = match std::env::var("ABUNDIO_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        Ok("trace") => log::LevelFilter::Trace,
        Ok("warn") => log::LevelFilter::Warn,
        _ => log::LevelFilter::Info,
    };
    let _ = log::set_logger(Box::leak(Box::new(StderrLog { level })));
    log::set_max_level(level);
}

/// The hook server's view of the server.
struct ServerHookHost {
    ptys: Arc<pty_manager::PtyManager>,
    env: Arc<env_vars::EnvVarStore>,
    status: Arc<status_store::StatusStore>,
    /// The host commands' view, set once it exists (it needs the hook
    /// server's port first); Agent control answers from it.
    host: std::sync::OnceLock<Arc<ServerHost>>,
}

impl HookHost for ServerHookHost {
    /// The status is kept here, Window or not (phase 6d); the owning Window,
    /// if one is connected, hears what the desktop app's would.
    fn hook_event(&self, pty_id: &str, event: AgentHookEvent) {
        use abundio_core::event_sink::EventsExt;
        log::debug!("hook {} from {} in {pty_id}", event.event, event.agent);
        let applied = abundio_core::hook_apply::apply(
            &self.status,
            pty_id,
            &event.agent,
            &event.event,
            &event.payload,
            abundio_core::hook_apply::now_ms(),
            &status_machine::StatusConfig::default(),
        );
        let Some(host) = self.host.get() else { return };
        // Every Window that shows the pane (phase 9: several apps).
        let mut watchers = self.status.watchers(pty_id);
        if watchers.is_empty() {
            watchers.extend(self.ptys.owner_window(pty_id).map(ClientId));
        }
        for watcher in watchers {
            host.events.to_client(&watcher, "agent-hook-applied", &applied.notice);
            if !applied.updates.is_empty() {
                host.events.to_client(&watcher, "status-updates", &applied.updates);
            }
        }
    }
    fn ptys(&self) -> Option<&pty_manager::PtyManager> {
        Some(&self.ptys)
    }
    fn env_store(&self) -> Option<&env_vars::EnvVarStore> {
        Some(&self.env)
    }
    fn control_refuse_unknown(&self, request: tiny_http::Request) -> Option<tiny_http::Request> {
        match self.host.get() {
            Some(h) => h.with_host(|host| abundio_core::control_host::refuse_unknown(host, request)),
            None => {
                let body = r#"{"error":{"code":"unavailable","message":"the Abundio server is still starting"}}"#;
                let _ = request.respond(tiny_http::Response::from_string(body).with_status_code(503));
                None
            }
        }
    }
    fn control_serve(&self, request: tiny_http::Request) {
        if let Some(h) = self.host.get() {
            h.with_host(|host| abundio_core::control_host::serve(host, request));
        }
    }
}

// ── The host commands ──

/// What the server's Clients are: the Windows of the desktop apps connected
/// to it, each showing one of its Profiles.
struct ServerClients {
    connections: Arc<serve::Connections>,
    /// Client → the Profile it shows (phase 7d: set when a Window opens one).
    profiles: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl abundio_core::host_api::HostClients for ServerClients {
    fn profiles(&self) -> std::collections::HashMap<String, String> {
        self.profiles.lock().unwrap().clone()
    }
    fn is_alive(&self, client: &ClientId) -> bool {
        self.connections.has_client(client.as_str())
    }
    fn set_profile(&self, client: &ClientId, profile_id: &str) {
        self.profiles.lock().unwrap().insert(client.as_str().to_string(), profile_id.to_string());
    }
    fn holder_key(&self, client: &ClientId) -> String {
        holder_key(self.connections.connection_of(client.as_str()).unwrap_or(u64::MAX), client)
    }
    /// A Host's terminals go on with no app connected.
    fn ptys_outlive_clients(&self) -> bool {
        true
    }
    fn holder_alive(&self, key: &str) -> bool {
        holder_conn(key).is_some_and(|conn| self.connections.is_open(conn))
    }
}

/// Who holds a Workspace open (ADR-0097): a Window of one connection. Two
/// apps both have a `main` Window, so the label alone would make them one
/// Client: one's close would end the other's terminals, one's disconnect
/// drop the other's hold.
fn holder_key(conn: u64, client: &ClientId) -> String {
    format!("{conn}/{}", client.as_str())
}

fn holder_conn(key: &str) -> Option<u64> {
    key.split_once('/').and_then(|(conn, _)| conn.parse().ok())
}

/// The server's Clients as one request sees them: holds are its
/// connection's (`holder_key`).
struct RequestClients<'a> {
    clients: &'a ServerClients,
    conn: u64,
}

impl abundio_core::host_api::HostClients for RequestClients<'_> {
    fn profiles(&self) -> std::collections::HashMap<String, String> {
        self.clients.profiles()
    }
    fn is_alive(&self, client: &ClientId) -> bool {
        self.clients.is_alive(client)
    }
    fn set_profile(&self, client: &ClientId, profile_id: &str) {
        self.clients.set_profile(client, profile_id)
    }
    fn holder_key(&self, client: &ClientId) -> String {
        // An Agent's call opens a Workspace for every Client, not only this
        // request's own (ADR-0100).
        let conn = self.clients.connections.connection_of(client.as_str()).unwrap_or(self.conn);
        holder_key(conn, client)
    }
    fn ptys_outlive_clients(&self) -> bool {
        self.clients.ptys_outlive_clients()
    }
    fn holder_alive(&self, key: &str) -> bool {
        self.clients.holder_alive(key)
    }
}

/// Everything the host commands reach on this server.
struct ServerHost {
    workspaces: Arc<workspace_store::WorkspaceStore>,
    profiles: abundio_core::profile_store::ProfileStore,
    env: Arc<env_vars::EnvVarStore>,
    ptys: Arc<pty_manager::PtyManager>,
    status: Arc<status_store::StatusStore>,
    layouts: layout_store::LayoutStore,
    agents: Arc<abundio_core::shell_integration::AgentCommands>,
    events: Events,
    hook_env: pty_manager::HookEnv,
    clients: ServerClients,
    files: file_watcher::FileWatcher,
    git: git_scheduler::GitScheduler,
    worktrees: worktree_watcher::WorktreeWatcher,
    removals: abundio_core::worktree_removals::WorktreeRemovals,
    search: search::SearchManager,
    prompt_actions: abundio_core::prompt_actions::PromptActionStore,
    handles: abundio_core::agent_names::HandleReservations,
    hooks_guard: agent_hooks::StartupProvisionGuard,
    skill_guard: abundio_core::agent_skills::SkillStartupGuard,
    pending: abundio_core::control_protocol::PendingRequests,
    waits: abundio_core::control_protocol::WaitGraph,
    containers: abundio_core::container::Containers,
    holders: abundio_core::workspace_holders::WorkspaceHolders,
    control: abundio_core::control_state::ControlState,
    bring_back: Arc<bring_back::BringBack>,
    repeating: Arc<abundio_core::repeating_runs::Repeating>,
}

impl ServerHost {
    /// Each request runs the same host command a local Profile's Window
    /// runs (`host_api`), or one of the server's own (`serve.rs`).
    fn with_host<R>(&self, f: impl FnOnce(&abundio_core::host_api::Host) -> R) -> R {
        self.with_host_as(&self.clients, f)
    }

    /// `with_host`, the Clients seen as `clients` (one request's).
    fn with_host_as<R>(
        &self,
        clients: &dyn abundio_core::host_api::HostClients,
        f: impl FnOnce(&abundio_core::host_api::Host) -> R,
    ) -> R {
        f(&abundio_core::host_api::Host {
                workspaces: &self.workspaces,
                profiles: &self.profiles,
                ptys: &self.ptys,
                status: &self.status,
                layouts: &self.layouts,
                agents: &self.agents,
                env: Some(&self.env),
                hook_env: Some(self.hook_env.clone()),
                containers: &self.containers,
                holders: &self.holders,
                control: &self.control,
                bring_back: Some(&self.bring_back),
                repeating: &self.repeating,
                events: &self.events,
                clients,
                files: &self.files,
                git: &self.git,
                worktrees: &self.worktrees,
                removals: &self.removals,
                search: &self.search,
                prompt_actions: &self.prompt_actions,
                handles: &self.handles,
                hooks_guard: &self.hooks_guard,
                skill_guard: &self.skill_guard,
                pending: &self.pending,
                waits: &self.waits,
        })
    }

    fn handler(self: Arc<Self>) -> serve::Handler {
        let builtin = serve::builtin_handler();
        Arc::new(move |client, conn, command, args| {
            // A Window that was away from this Host asks for its panes'
            // screens (phase 10, a Joined profile reconnecting).
            if command == "pty_resync" {
                let ids: Vec<String> = args
                    .get("ptyIds")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                self.clients.connections.resync(client.as_str(), &ids);
                return Ok(serde_json::Value::Null);
            }
            let clients = RequestClients { clients: &self.clients, conn };
            match self.with_host_as(&clients, |host| abundio_core::host_api::dispatch(host, client, command, args.clone())) {
                Some(result) => result
                    .map_err(|e| serde_json::to_value(&e).unwrap_or_else(|_| serde_json::Value::String(e.to_string()))),
                None => builtin(client, conn, command, args),
            }
        })
    }
}

/// This Host's own settings (ADR-0064), no app needed: written from what
/// is installed here on the first start, then the scrollback, and the hooks
/// and skill provisioned for its Agents. The startup guards are claimed, so
/// an app's own startup push cannot provision another computer's choices.
fn apply_host_settings(host: &ServerHost) {
    let installed = |cmd: &str| abundio_core::shell_env::find_in_path(cmd).is_some();
    let settings = match abundio_core::host_settings::ensure_seeded(&host.workspaces, installed) {
        Ok(s) => s,
        Err(e) => {
            log::warn!("Host settings: {e}");
            return;
        }
    };
    if let Some(n) = settings.scrollback {
        host.ptys.set_scrollback(n);
    }
    // A typed line starts its own Agents, whatever an app sends.
    settings.apply_to(&host.agents);
    let agents = settings.enabled_builtins();
    if host.hooks_guard.claim() {
        log::info!("hook provisioning from Host settings: enabled={}, agents={agents:?}", settings.agent_hooks_enabled);
        if let Err(e) = abundio_core::agent_hooks::provision(settings.agent_hooks_enabled, &agents) {
            log::warn!("hook provisioning failed: {e}");
        }
    }
    if host.skill_guard.claim() {
        match abundio_core::agent_skills::SkillPaths::for_user() {
            Ok(paths) => {
                if let Err(e) = abundio_core::agent_skills::provision_at(&paths, settings.agent_skill_enabled, &agents) {
                    log::warn!("skill provisioning failed: {e}");
                }
            }
            Err(e) => log::warn!("skill provisioning: {e}"),
        }
    }
}

// ── Running ──

/// Holds the data folder for this process: a second server on the same
/// folder would fight over its database and its PTYs.
fn take_lock(root: &Path) -> Result<File, String> {
    std::fs::create_dir_all(root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    // The server's own: its socket, key and database are nobody else's.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
    }
    let path = root.join("server.lock");
    let mut file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(format!(
                "another abundio-server is already running with {}",
                root.display()
            ))
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(format!("cannot lock {}: {e}", path.display())),
    }
    let _ = file.set_len(0);
    let _ = writeln!(file, "{}", std::process::id());
    Ok(file)
}

/// The socket desktop apps connect to (through `connect`).
fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join("server.sock")
}

/// The environment-variable master key: a file in the data folder, never
/// the OS credential store (see `env_crypto::use_key_file`).
fn key_file(data_dir: &Path) -> PathBuf {
    data_dir.join("env-master.key")
}

/// Everything a pane on this Host runs with, written into the data folder
/// now: the hook relay scripts, the shell-integration wrappers with the
/// `abundio` and `abundio-env` helpers, and the env key. None of it stops the
/// server: a pane still opens without hooks or environment variables.
fn prepare_data_folder(data_dir: &Path) {
    match agent_hooks::refresh_relay_scripts() {
        Ok(()) => log::info!("hook relay scripts in {}", app_paths::hooks_dir().display()),
        Err(e) => log::warn!("cannot write the hook relay scripts: {e}"),
    }
    let integration = pty_manager::prepare_shell_integration();
    log::info!("shell integration and the abundio command in {}", integration.display());
    match env_crypto::master_key() {
        Ok(_) => log::info!("environment variable key in {}", key_file(data_dir).display()),
        Err(e) => log::warn!("environment variables are unavailable: {e}"),
    }
}

/// The static Linux server to mount into a container of this CPU
/// (`amd64` / `arm64`): this very binary on a Linux Host of that CPU, else
/// one the app placed in the data folder.
fn container_server_binary(cpu: &str) -> Option<PathBuf> {
    let own = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => "",
    };
    if cfg!(target_os = "linux") && own == cpu {
        return std::env::current_exe().ok();
    }
    let platform = if cpu == "arm64" { "linux-aarch64" } else { "linux-x86_64" };
    let p = app_paths::versioned_root().join("containers").join("bin").join(format!("abundio-server-{platform}"));
    p.is_file().then_some(p)
}

fn open_db() -> Result<rusqlite::Connection, String> {
    db_open::open_with_retries(
        5,
        migrations::open_db,
        || std::thread::sleep(std::time::Duration::from_secs(1)),
        db_open::is_quietly_retryable,
    )
    .map_err(|e| {
        let (title, body) = db_open::failure_message(&e);
        format!("{title}: {body}")
    })
}

#[cfg(unix)]
const STOP_SIGNALS: [i32; 2] = [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM];

/// Catch SIGINT and SIGTERM from here on, kept until `run` waits for one, so
/// they stop the server neatly instead of killing it. Never block them
/// instead: every program the server starts inherits a blocked signal, so
/// Ctrl+C and `kill` would do nothing in its terminals. A caught signal is
/// back at its default in a program started.
#[cfg(unix)]
fn catch_stop_signals() -> Result<signal_hook::iterator::Signals, String> {
    signal_hook::iterator::Signals::new(STOP_SIGNALS).map_err(|e| format!("catching the stop signals: {e}"))
}

fn run(data_dir: PathBuf) -> Result<(), String> {
    #[cfg(unix)]
    let mut stop = catch_stop_signals()?;

    app_paths::set_shared_root(data_dir.clone());
    env_crypto::use_key_file(key_file(&data_dir));
    let _lock = take_lock(&data_dir)?;
    log::info!("abundio-server {} with data in {}", env!("CARGO_PKG_VERSION"), data_dir.display());
    #[cfg(unix)]
    {
        abundio_core::shell_env::use_account_shell();
        if let Err(e) = abundio_core::login_session::save_snapshot(&data_dir) {
            log::warn!("the login session cannot be saved, so Host Check cannot compare it: {e}");
        }
    }
    prepare_data_folder(&data_dir);
    // The Pasted image cache is a cache, swept by age at every start.
    abundio_core::pasted_images::sweep();

    let workspaces = Arc::new(workspace_store::WorkspaceStore::new(open_db()?));
    // Early: a start that crashes counts too (ADR-0101).
    let changed = std::env::var("ABUNDIO_TEST_BRING_BACK").unwrap_or_default();
    if !changed.is_empty() {
        log::warn!("ABUNDIO_TEST_BRING_BACK is set, which is only for tests: {changed}");
    }
    let timing = bring_back::Timing::changed_by(&changed);
    let changed = std::env::var("ABUNDIO_TEST_REPEATING").unwrap_or_default();
    if !changed.is_empty() {
        log::warn!("ABUNDIO_TEST_REPEATING is set, which is only for tests: {changed}");
    }
    let repeating_timing = abundio_core::repeating_runs::Timing::changed_by(&changed);
    let start = interrupted::begin_run(&workspaces, abundio_core::hook_apply::now_ms(), timing.crash_window)
        .unwrap_or_else(|e| {
            log::warn!("this start cannot be recorded: {e}");
            interrupted::ServerStart { id: 0, at: abundio_core::hook_apply::now_ms(), after_crash: false, away_ms: 0, crashes: 0 }
        });
    let env = Arc::new(env_vars::EnvVarStore::new(open_db()?));
    let ptys = Arc::new(pty_manager::PtyManager::new());
    let status = Arc::new(status_store::StatusStore::new());
    let agents = Arc::new(abundio_core::shell_integration::AgentCommands::default());
    let connections = Arc::new(serve::Connections::default());
    #[cfg(unix)]
    connections.go_quiet_on(&STOP_SIGNALS).map_err(|e| format!("catching the stop signals: {e}"))?;
    // Set in the signal's handler too: no pane forgets its Agent from then on
    // (`pane_agent_saver`), since the Agents end with the server.
    let stopping = Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(unix)]
    for signal in STOP_SIGNALS {
        signal_hook::flag::register(signal, stopping.clone()).map_err(|e| format!("catching the stop signals: {e}"))?;
    }
    serve::start_metrics_sampler(connections.clone());
    {
        // Skip-ahead (phase 9): a Client that fell behind gets the screen.
        let (shot, draw) = (Arc::downgrade(&ptys), Arc::downgrade(&ptys));
        connections.use_screens(serve::Screens {
            snapshot: Box::new(move |pty, send| shot.upgrade().is_some_and(|p| p.with_screen_snapshot(pty, send))),
            redraw: Box::new(move |pty| {
                if let Some(ptys) = draw.upgrade() {
                    let _ = ptys.redraw(pty, abundio_core::pty_redraw::Redraw::Gentle);
                }
            }),
        });
    }
    let events: Events = connections.clone();
    {
        // A PTY's exit reaches its status here, Window or not (phase 6d).
        let (status, events) = (status.clone(), events.clone());
        ptys.on_exit(Arc::new(move |pty, code| {
            use abundio_core::event_sink::EventsExt;
            for (watcher, update) in status.exit_update(pty, code, &status_machine::StatusConfig::default()) {
                events.to_client(&watcher, "status-updates", vec![update]);
            }
        }));
    }
    status_store::listen_activity(&ptys, status.clone(), events.clone());
    abundio_core::shell_integration::listen(&ptys, status.clone(), agents.clone(), events.clone());
    abundio_core::title_status::listen(&ptys, status.clone(), events.clone());
    abundio_core::program_status::listen(&ptys, status.clone(), events.clone());
    abundio_core::progress_status::listen(&ptys, status.clone(), events.clone());
    {
        let ptys = ptys.clone();
        abundio_core::screen_status::listen(
            status.clone(),
            Arc::new(move |pty: &str| ptys.read_screen(pty, true, None).ok()),
            events.clone(),
        );
    }
    abundio_core::copilot_log::start(status.clone(), events.clone());
    status_store::start_ticker(status.clone(), events.clone());

    // File changes reach the git scheduler inside the server, as in the app.
    let change_hub = Arc::new(change_hub::ChangeHub::new());
    let hook_host = Arc::new(ServerHookHost {
        ptys: ptys.clone(),
        env: env.clone(),
        status: status.clone(),
        host: Default::default(),
    });
    let hooks = HookServer::start(hook_host.clone())?;
    log::info!("hook server on 127.0.0.1:{}", hooks.port);
    // Container workspaces (ADR-0071): this Host's own Docker. Port forwards
    // are bound by the Client's computer, not here.
    let containers = {
        let (bridge_host, bridge_token) = (hook_host.clone(), hooks.token.clone());
        abundio_core::container::Containers::new(
            workspace_store::WorkspaceStore::new(open_db()?),
            events.clone(),
            abundio_core::container::ContainersConfig {
                local_forwards: false,
                server_binary: Box::new(container_server_binary),
                bridge_listener: Box::new(move |ip| {
                    HookServer::listen_extra(bridge_host.clone(), bridge_token.clone(), ip)
                }),
                docker: None,
                contexts: None,
                agents_asked_file: None,
                dns_dir: None,
            },
        )
    };
    containers.set_hook_port(hooks.port);
    containers.remove_orphans();
    {
        let (ptys, containers) = (ptys.clone(), containers.clone());
        abundio_core::turn_tokens::start_marking(status.turns().clone(), move |pty| abundio_core::turn_tokens::Place {
            containers: containers.clone(),
            workspace_id: ptys.workspace_of(pty),
        });
    }
    connections.use_port_streams(Arc::new(containers.clone()));
    let host = Arc::new(ServerHost {
        workspaces: workspaces.clone(),
        profiles: abundio_core::profile_store::ProfileStore::new(open_db()?),
        env,
        ptys: ptys.clone(),
        status: status.clone(),
        layouts: layout_store::LayoutStore::new(),
        agents,
        events,
        hook_env: pty_manager::HookEnv { port: hooks.port, token: hooks.token.clone() },
        clients: ServerClients { connections: connections.clone(), profiles: Default::default() },
        files: file_watcher::FileWatcher::new(change_hub.clone()),
        git: git_scheduler::GitScheduler::new(change_hub),
        worktrees: worktree_watcher::WorktreeWatcher::new(),
        removals: Default::default(),
        search: search::SearchManager::new(),
        prompt_actions: abundio_core::prompt_actions::PromptActionStore::new(open_db()?),
        handles: Default::default(),
        hooks_guard: Default::default(),
        skill_guard: Default::default(),
        pending: Default::default(),
        waits: Default::default(),
        containers,
        holders: Default::default(),
        control: Default::default(),
        bring_back: Arc::new(bring_back::BringBack::new(timing, stopping.clone())),
        repeating: Arc::new(abundio_core::repeating_runs::Repeating::new(repeating_timing, stopping.clone())),
    });
    {
        // Before any terminal can start: which Agent each pane runs is saved
        // here, Window or not.
        let host = host.clone();
        abundio_core::pane_agent_saver::start(
            status.clone(),
            abundio_core::pane_agent_saver::FORGET_DELAY,
            stopping.clone(),
            Box::new(move |f| host.with_host(|h| f(h))),
        );
    }
    let any_host: bring_back::AnyHost = {
        let host = host.clone();
        Arc::new(move |f| host.with_host(|h| f(h)))
    };
    {
        // What each Agent is at, for the next start (ADR-0101).
        let any_host = any_host.clone();
        interrupted::start(
            status.clone(),
            host.bring_back.held.clone(),
            abundio_core::pane_agent_saver::FORGET_DELAY,
            stopping.clone(),
            Box::new(move |f| any_host(f)),
        );
    }
    bring_back::keep_alive_times(start.id, host.bring_back.timing.alive_every, stopping.clone(), any_host.clone());
    let _ = hook_host.host.set(host.clone());
    apply_host_settings(&host);
    // The Runs that went on when the last server ended (the data folder's lock
    // says that it did): their Agents are brought back as any other.
    host.with_host(|h| abundio_core::repeating_runs::recover(h, true));
    // Planned before a Client can ask for a pane, so none starts one its own
    // way.
    host.with_host(|h| host.bring_back.plan(h, &start));
    #[cfg(unix)]
    {
        // A Client going away never stops its PTYs: their status is kept,
        // no longer sent to it.
        let (status, gone_host) = (status.clone(), host.clone());
        let gone: serve::ClientGone = Arc::new(move |c: &ClientId, conn: u64| {
            status.release_client(c.as_str());
            // Going away is not closing (ADR-0097): it no longer has its
            // Workspaces open, and nothing stops, its containers included.
            // Only this connection's Window: another app's `main` keeps its.
            gone_host.holders.drop_client(&holder_key(conn, c));
            gone_host.ptys.sizes.forget_client(c.as_str());
            gone_host.control.forget_client(c.as_str());
            gone_host.clients.profiles.lock().unwrap().remove(c.as_str());
        });
        serve::listen(&socket_path(&data_dir), connections.clone(), host.clone().handler(), gone)?;
        log::info!("listening on {}", socket_path(&data_dir).display());
    }
    bring_back::run(host.bring_back.clone(), any_host.clone());
    abundio_core::repeating_runs::start(&host.repeating, &status, any_host);
    log::info!(
        "{} Workspace(s) in this data folder; waiting for a Client",
        workspaces.count().unwrap_or(0)
    );

    #[cfg(unix)]
    {
        let signal = stop.forever().next().ok_or("waiting for a stop signal: none can come any more")?;
        log::info!("{}: stopping", signal_hook::low_level::signal_name(signal).unwrap_or("a stop signal"));
        // The signal's handler did so, unless it came before there were any.
        connections.go_quiet();
        if let Err(e) = interrupted::stopped(&workspaces, start.id, abundio_core::hook_apply::now_ms()) {
            log::warn!("this stop cannot be recorded: {e}");
        }
        stopping.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    #[cfg(not(unix))]
    loop {
        std::thread::park();
    }

    host.containers.stop_all();
    ptys.kill_all();
    log::info!("stopped");
    Ok(())
}

/// `ports` runs as long as whoever reads it: when its stdin is a pipe or a
/// socket (`docker exec -i`), its end means the reader went away, which a
/// stdout no one writes to would not show until the next change. A stdin
/// that is not one (`/dev/null`, without `-i`) is ignored.
fn exit_when_stdin_ends() {
    #[cfg(unix)]
    {
        use std::io::Read;
        use std::os::fd::AsFd;
        use std::os::unix::fs::FileTypeExt;
        let Ok(fd) = std::io::stdin().as_fd().try_clone_to_owned() else { return };
        let Ok(kind) = std::fs::File::from(fd).metadata().map(|m| m.file_type()) else { return };
        if !(kind.is_fifo() || kind.is_socket()) {
            return;
        }
        std::thread::spawn(|| {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 256];
            while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}
            std::process::exit(0);
        });
    }
}

fn main() {
    // nosemgrep: rust.lang.security.args.args -- only parses options; skips argv[0]
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("abundio-server: {e}");
            std::process::exit(2);
        }
    };
    match command {
        Command::Help => println!("{HELP}"),
        Command::Version => println!("abundio-server {}", env!("CARGO_PKG_VERSION")),
        Command::Dns { dir, port } => {
            if let Err(e) = abundio_core::fence_resolver::run(dir, port) {
                eprintln!("abundio-server dns: {e}");
                std::process::exit(1);
            }
        }
        Command::TurnTokens => {
            if let Err(e) = abundio_core::turn_tokens::answer_stdin() {
                eprintln!("abundio-server turn-tokens: {e}");
                std::process::exit(6);
            }
        }
        Command::Ports => {
            exit_when_stdin_ends();
            let mut out = std::io::stdout().lock();
            // Returns only when stdout is gone.
            let _ = abundio_core::port_forward::run_ports(
                abundio_core::port_forward::read_listening_ports,
                &mut out,
                std::time::Duration::from_secs(1),
                std::time::Duration::from_secs(10),
            );
        }
        Command::Forward { port } => {
            if let Err(e) = abundio_core::port_forward::forward_stdio(port, std::io::stdin(), std::io::stdout().lock()) {
                eprintln!("abundio-server: {e}");
                std::process::exit(5);
            }
        }
        Command::Session { data_dir } => {
            #[cfg(unix)]
            {
                let dir = data_dir.unwrap_or_else(|| {
                    default_data_dir(&std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default())
                });
                match serde_json::to_string(&abundio_core::login_session::report(&dir)) {
                    Ok(json) => println!("{json}"),
                    Err(e) => {
                        eprintln!("abundio-server session: {e}");
                        std::process::exit(1);
                    }
                }
            }
            #[cfg(not(unix))]
            {
                let _ = data_dir;
                eprintln!("abundio-server session: not on this system");
                std::process::exit(1);
            }
        }
        Command::Connect { data_dir } => {
            let dir = data_dir.unwrap_or_else(|| {
                default_data_dir(&std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default())
            });
            #[cfg(unix)]
            if let Err(e) = serve::connect(&socket_path(&dir)) {
                eprintln!("abundio-server: {e}");
                std::process::exit(4);
            }
            #[cfg(not(unix))]
            {
                let _ = dir;
                eprintln!("abundio-server: connect is not available on this platform yet");
                std::process::exit(4);
            }
        }
        Command::Run { data_dir } => {
            init_log();
            let dir = data_dir.unwrap_or_else(|| {
                default_data_dir(&std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default())
            });
            if let Err(e) = run(dir) {
                log::error!("{e}");
                std::process::exit(3);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn reads_its_command_line() {
        assert_eq!(parse_args(&args(&[])), Ok(Command::Help));
        assert_eq!(parse_args(&args(&["version"])), Ok(Command::Version));
        assert_eq!(parse_args(&args(&["run"])), Ok(Command::Run { data_dir: None }));
        assert_eq!(
            parse_args(&args(&["dns", "--dir", "/d", "--port", "5353"])),
            Ok(Command::Dns { dir: PathBuf::from("/d"), port: 5353 })
        );
        assert!(parse_args(&args(&["dns"])).is_err());
        assert_eq!(parse_args(&args(&["connect"])), Ok(Command::Connect { data_dir: None }));
        assert_eq!(
            parse_args(&args(&["connect", "--data-dir", "/d"])),
            Ok(Command::Connect { data_dir: Some(PathBuf::from("/d")) })
        );
        assert_eq!(
            parse_args(&args(&["session", "--data-dir", "/d"])),
            Ok(Command::Session { data_dir: Some(PathBuf::from("/d")) })
        );
        assert_eq!(
            parse_args(&args(&["run", "--data-dir", "/srv/a"])),
            Ok(Command::Run { data_dir: Some(PathBuf::from("/srv/a")) })
        );
        assert!(parse_args(&args(&["run", "--data-dir"])).is_err());
        assert!(parse_args(&args(&["run", "--port", "1"])).is_err());
        assert!(parse_args(&args(&["serve"])).is_err());
        assert_eq!(parse_args(&args(&["ports"])), Ok(Command::Ports));
        assert!(parse_args(&args(&["ports", "x"])).is_err());
        assert_eq!(parse_args(&args(&["turn-tokens"])), Ok(Command::TurnTokens));
        assert!(parse_args(&args(&["turn-tokens", "x"])).is_err());
        assert_eq!(parse_args(&args(&["forward", "5173"])), Ok(Command::Forward { port: 5173 }));
        for bad in [&["forward"][..], &["forward", "0"], &["forward", "70000"], &["forward", "x"], &["forward", "1", "2"]] {
            assert!(parse_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn is_the_apps_own_build() {
        // The release script bumps every crate: the handshake compares these.
        assert_eq!(env!("CARGO_PKG_VERSION"), abundio_core::host_protocol::VERSION);
    }

    #[test]
    fn keeps_its_data_apart_from_the_desktop_app() {
        assert_eq!(default_data_dir(Path::new("/home/u")), PathBuf::from("/home/u/.abundio-server/data"));
    }

    #[test]
    fn one_server_per_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let first = take_lock(dir.path()).unwrap();
        let second = take_lock(dir.path()).unwrap_err();
        assert!(second.contains("already running"), "{second}");
        drop(first);
        assert!(take_lock(dir.path()).is_ok());
    }
}
