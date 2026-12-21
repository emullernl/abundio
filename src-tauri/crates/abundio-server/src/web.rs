//! Optional, password-protected browser access to this Host.
//!
//! The gateway is enabled only when `ABUNDIO_WEB_PASSWORD_FILE` is set. Each
//! WebSocket becomes a normal HostClient, so commands, events and PTY output
//! continue through the server's existing protocol and routing.

use std::collections::HashMap;
use std::net::{IpAddr, Shutdown, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Json, State};
use axum::http::header::{CACHE_CONTROL, COOKIE, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Semaphore};
use tower_http::services::{ServeDir, ServeFile};

use abundio_core::host_client::{HostClient, HostListener, RequestError};

const SESSION_COOKIE: &str = "abundio_web_session";
const SESSION_LIFETIME: Duration = Duration::from_secs(8 * 60 * 60);
const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);
const LOGIN_ATTEMPTS: u8 = 5;
const MAX_WEBSOCKET_MESSAGE: usize = 1024 * 1024;
const OUTGOING_QUEUE: usize = 128;
const MAX_IN_FLIGHT_REQUESTS: usize = 32;

static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct WebState {
    auth: Arc<Auth>,
    socket_path: PathBuf,
}

struct Auth {
    password: String,
    sessions: Mutex<HashMap<String, Instant>>,
    attempts: Mutex<HashMap<IpAddr, LoginAttempt>>,
}

struct LoginAttempt {
    since: Instant,
    count: u8,
}

impl Auth {
    fn new(password: String) -> Result<Self, String> {
        if password.chars().count() < 16 {
            return Err("ABUNDIO_WEB_PASSWORD must be at least 16 characters".into());
        }
        Ok(Self {
            password,
            sessions: Mutex::new(HashMap::new()),
            attempts: Mutex::new(HashMap::new()),
        })
    }

    fn allow_login(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut attempts = self.attempts.lock().unwrap();
        attempts.retain(|_, attempt| now.duration_since(attempt.since) < LOGIN_WINDOW);
        let attempt = attempts.entry(ip).or_insert(LoginAttempt {
            since: now,
            count: 0,
        });
        if now.duration_since(attempt.since) >= LOGIN_WINDOW {
            *attempt = LoginAttempt {
                since: now,
                count: 0,
            };
        }
        if attempt.count >= LOGIN_ATTEMPTS {
            return false;
        }
        attempt.count += 1;
        true
    }

    fn clear_login_attempts(&self, ip: IpAddr) {
        self.attempts.lock().unwrap().remove(&ip);
    }

    fn check_password(&self, candidate: &str) -> bool {
        constant_time_eq(self.password.as_bytes(), candidate.as_bytes())
    }

    fn create_session(&self) -> String {
        let token = uuid::Uuid::new_v4().simple().to_string();
        let expires = Instant::now() + SESSION_LIFETIME;
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, expiry| *expiry > Instant::now());
        sessions.insert(token.clone(), expires);
        token
    }

    fn is_authenticated(&self, headers: &HeaderMap) -> bool {
        let Some(token) = cookie_value(headers, SESSION_COOKIE) else {
            return false;
        };
        let now = Instant::now();
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, expiry| *expiry > now);
        sessions.contains_key(token)
    }

    fn revoke_session(&self, headers: &HeaderMap) {
        if let Some(token) = cookie_value(headers, SESSION_COOKIE) {
            self.sessions.lock().unwrap().remove(token);
        }
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (a, b)| difference | (*a ^ *b))
        == 0
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

fn same_origin(headers: &HeaderMap) -> bool {
    let (Some(origin), Some(host)) = (
        headers.get(ORIGIN).and_then(|value| value.to_str().ok()),
        headers
            .get(axum::http::header::HOST)
            .and_then(|value| value.to_str().ok()),
    ) else {
        return false;
    };
    origin == format!("http://{host}") || origin == format!("https://{host}")
}

fn api_json(status: StatusCode, body: Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn session(State(state): State<WebState>, headers: HeaderMap) -> Response {
    if state.auth.is_authenticated(&headers) {
        api_json(StatusCode::OK, json!({ "authenticated": true }))
    } else {
        api_json(StatusCode::UNAUTHORIZED, json!({ "authenticated": false }))
    }
}

async fn login(
    State(state): State<WebState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !same_origin(&headers) {
        return api_json(
            StatusCode::FORBIDDEN,
            json!({ "message": "Sign-in must come from this Web UI origin." }),
        );
    }
    if !state.auth.allow_login(peer.ip()) {
        return api_json(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "message": "Too many sign-in attempts. Try again later." }),
        );
    }
    let Some(password) = body.get("password").and_then(Value::as_str) else {
        return api_json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "A password is required." }),
        );
    };
    if !state.auth.check_password(password) {
        return api_json(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "The password was not accepted." }),
        );
    }

    state.auth.clear_login_attempts(peer.ip());
    let token = state.auth.create_session();
    let secure = headers
        .get(ORIGIN)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|origin| origin.starts_with("https://"));
    let secure_attribute = if secure { "; Secure" } else { "" };
    let cookie = format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{}",
        SESSION_LIFETIME.as_secs(),
        secure_attribute
    );
    let mut response = api_json(StatusCode::OK, json!({ "authenticated": true }));
    match HeaderValue::from_str(&cookie) {
        Ok(value) => {
            response.headers_mut().insert(SET_COOKIE, value);
            response
        }
        Err(error) => {
            log::error!("could not set Web UI session cookie: {error}");
            api_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "message": "Could not create a Web UI session." }),
            )
        }
    }
}

async fn logout(State(state): State<WebState>, headers: HeaderMap) -> Response {
    state.auth.revoke_session(&headers);
    let mut response = api_json(StatusCode::OK, json!({ "authenticated": false }));
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_static(
            "abundio_web_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        ),
    );
    response
}

async fn health(State(state): State<WebState>, headers: HeaderMap) -> Response {
    if !state.auth.is_authenticated(&headers) {
        return api_json(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "Sign in to continue." }),
        );
    }
    let socket_path = state.socket_path.clone();
    let ready = tokio::task::spawn_blocking(move || {
        std::os::unix::net::UnixStream::connect(socket_path).is_ok()
    })
    .await
    .unwrap_or(false);
    if ready {
        api_json(StatusCode::OK, json!({ "ready": true }))
    } else {
        api_json(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "message": "Abundio Host is not running. Start it from the desktop app in Settings ▸ Hosts."
            }),
        )
    }
}

async fn websocket(
    State(state): State<WebState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !same_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !state.auth.is_authenticated(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    upgrade
        .max_message_size(MAX_WEBSOCKET_MESSAGE)
        .max_frame_size(MAX_WEBSOCKET_MESSAGE)
        .on_upgrade(move |socket| handle_socket(socket, state))
}

struct WebHostListener {
    client_id: String,
    outgoing: mpsc::Sender<String>,
    close: mpsc::Sender<String>,
}

impl WebHostListener {
    fn queue(&self, message: Value) {
        let Ok(text) = serde_json::to_string(&message) else {
            log::error!("could not serialize a Web UI message");
            return;
        };
        if let Err(error) = self.outgoing.try_send(text) {
            let reason = match error {
                mpsc::error::TrySendError::Full(_) => {
                    "The Web UI could not keep up with Host output.".to_string()
                }
                mpsc::error::TrySendError::Closed(_) => "The Web UI connection ended.".to_string(),
            };
            let _ = self.close.try_send(reason);
        }
    }
}

impl HostListener for WebHostListener {
    fn event(&self, client: Option<&str>, name: &str, payload: Value) {
        if client.map_or(true, |client| client == self.client_id) {
            self.queue(json!({ "t": "event", "name": name, "payload": payload }));
        }
    }

    fn pty(&self, client: &str, pty_id: &str, bytes: &[u8]) {
        if client.is_empty() || client == self.client_id {
            let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
            self.queue(json!({ "t": "pty", "ptyId": pty_id, "bytes": encoded }));
        }
    }

    fn closed(&self, why: &str) {
        let _ = self.close.try_send(why.to_string());
    }
}

struct HostConnection {
    client_id: String,
    client: Arc<HostClient>,
    keepalive: std::os::unix::net::UnixStream,
}

fn connect_host(
    socket_path: &Path,
    client_id: String,
    listener: Arc<dyn HostListener>,
) -> Result<HostConnection, String> {
    use std::os::unix::net::UnixStream;

    let stream = UnixStream::connect(socket_path)
        .map_err(|error| format!("cannot connect to the Abundio Host: {error}"))?;
    let reader = stream
        .try_clone()
        .map_err(|error| format!("cannot read from the Abundio Host: {error}"))?;
    let writer = stream
        .try_clone()
        .map_err(|error| format!("cannot write to the Abundio Host: {error}"))?;
    let client = HostClient::start(reader, writer, listener)?;
    Ok(HostConnection {
        client_id,
        client,
        keepalive: stream,
    })
}

fn parse_request(text: &str) -> Result<(u64, String, Value), String> {
    let message: Value =
        serde_json::from_str(text).map_err(|error| format!("invalid request: {error}"))?;
    if message.get("t").and_then(Value::as_str) != Some("invoke") {
        return Err("unsupported WebSocket message".into());
    }
    let id = message
        .get("id")
        .and_then(Value::as_u64)
        .ok_or("request id is invalid")?;
    let command = message
        .get("command")
        .and_then(Value::as_str)
        .filter(|command| !command.is_empty() && command.len() <= 128)
        .ok_or("command is invalid")?
        .to_string();
    let args = message.get("args").cloned().unwrap_or(Value::Null);
    Ok((id, command, args))
}

fn response_text(id: u64, result: Result<Value, RequestError>) -> String {
    let response = match result {
        Ok(value) => json!({ "t": "response", "id": id, "ok": value }),
        Err(RequestError::Failed(error)) => {
            json!({ "t": "response", "id": id, "err": error })
        }
        Err(RequestError::ConnectionLost) => json!({
            "t": "response",
            "id": id,
            "err": "The connection to the Abundio Host was lost."
        }),
        Err(RequestError::TimedOut) => {
            json!({ "t": "response", "id": id, "err": "The Host request timed out." })
        }
    };
    response.to_string()
}

async fn handle_socket(socket: WebSocket, state: WebState) {
    let (mut sender, mut receiver) = socket.split();
    let (outgoing_tx, mut outgoing_rx) = mpsc::channel::<String>(OUTGOING_QUEUE);
    let (close_tx, mut close_rx) = mpsc::channel::<String>(1);
    let client_id = format!(
        "web-{}-{}",
        std::process::id(),
        NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed)
    );
    let listener = Arc::new(WebHostListener {
        client_id: client_id.clone(),
        outgoing: outgoing_tx.clone(),
        close: close_tx.clone(),
    });
    let socket_path = state.socket_path.clone();
    let connect_id = client_id.clone();
    let host =
        match tokio::task::spawn_blocking(move || connect_host(&socket_path, connect_id, listener))
            .await
        {
            Ok(Ok(host)) => host,
            Ok(Err(error)) => {
                log::warn!("Web UI could not connect to the Host: {error}");
                let _ = sender
                    .send(Message::Text(
                        json!({
                            "t": "closed",
                            "reason": error
                        })
                        .to_string()
                        .into(),
                    ))
                    .await;
                let _ = sender.send(Message::Close(None)).await;
                return;
            }
            Err(error) => {
                log::error!("Web UI Host connection task failed: {error}");
                let _ = sender.send(Message::Close(None)).await;
                return;
            }
        };
    let in_flight = Arc::new(Semaphore::new(MAX_IN_FLIGHT_REQUESTS));

    loop {
        tokio::select! {
            Some(text) = outgoing_rx.recv() => {
                if sender.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
            Some(reason) = close_rx.recv() => {
                let message = json!({ "t": "closed", "reason": reason });
                let _ = sender.send(Message::Text(message.to_string().into())).await;
                let _ = sender.send(Message::Close(None)).await;
                break;
            }
            incoming = receiver.next() => {
                let Some(Ok(message)) = incoming else { break };
                match message {
                    Message::Text(text) => {
                        let text = text.to_string();
                        let (id, command, args) = match parse_request(&text) {
                            Ok(request) => request,
                            Err(error) => {
                                log::warn!("invalid Web UI request: {error}");
                                let _ = sender.send(Message::Close(None)).await;
                                break;
                            }
                        };
                        let permit = match in_flight.clone().try_acquire_owned() {
                            Ok(permit) => permit,
                            Err(_) => {
                                let response = json!({
                                    "t": "response",
                                    "id": id,
                                    "err": "Too many requests are already running."
                                });
                                if sender.send(Message::Text(response.to_string().into())).await.is_err() {
                                    break;
                                }
                                continue;
                            }
                        };
                        let (client, client_id, outgoing, close) = (
                            host.client.clone(),
                            host.client_id.clone(),
                            outgoing_tx.clone(),
                            close_tx.clone(),
                        );
                        tokio::task::spawn_blocking(move || {
                            let result = client.request(&client_id, &command, args, None);
                            let text = response_text(id, result);
                            if let Err(error) = outgoing.try_send(text) {
                                let reason = match error {
                                    mpsc::error::TrySendError::Full(_) => {
                                        "The Web UI could not keep up with Host responses."
                                    }
                                    mpsc::error::TrySendError::Closed(_) => {
                                        "The Web UI connection ended."
                                    }
                                };
                                let _ = close.try_send(reason.to_string());
                            }
                            drop(permit);
                        });
                    }
                    Message::Ping(bytes) => {
                        if sender.send(Message::Pong(bytes)).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    Message::Binary(_) => {
                        let _ = sender.send(Message::Close(None)).await;
                        break;
                    }
                    Message::Pong(_) => {}
                }
            }
        }
    }

    host.client.client_closed(&host.client_id);
    let _ = host.keepalive.shutdown(Shutdown::Both);
}

fn router(state: WebState, web_root: PathBuf) -> Router {
    let index = ServeFile::new(web_root.join("index.html"));
    Router::new()
        .route("/api/session", get(session))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/health", get(health))
        .route("/ws", get(websocket))
        .fallback_service(
            ServeDir::new(web_root)
                .append_index_html_on_directories(true)
                .not_found_service(index),
        )
        .with_state(state)
}

pub fn start_from_environment(socket_path: PathBuf) -> Result<bool, String> {
    let Some(password_file) = std::env::var_os("ABUNDIO_WEB_PASSWORD_FILE") else {
        return Ok(false);
    };
    let password_file = PathBuf::from(password_file);
    let password = std::fs::read_to_string(&password_file)
        .map_err(|error| format!("cannot read {}: {error}", password_file.display()))?;
    let password = password.trim_end_matches(['\r', '\n']).to_string();
    let auth = Arc::new(Auth::new(password)?);
    let web_root = std::env::var_os("ABUNDIO_WEB_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/opt/abundio/web"));
    if !web_root.join("index.html").is_file() {
        return Err(format!(
            "Web UI files are missing from {}",
            web_root.display()
        ));
    }
    let address = std::env::var("ABUNDIO_WEB_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse::<SocketAddr>()
        .map_err(|error| format!("invalid ABUNDIO_WEB_LISTEN: {error}"))?;

    let state = WebState { auth, socket_path };
    let app = router(state, web_root);
    start(address, app)?;
    Ok(true)
}

fn start(address: SocketAddr, app: Router) -> Result<(), String> {
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
    std::thread::Builder::new()
        .name("abundio-web".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = ready_tx.send(Err(format!("cannot start Web UI runtime: {error}")));
                    return;
                }
            };
            let listener = match runtime.block_on(TcpListener::bind(address)) {
                Ok(listener) => listener,
                Err(error) => {
                    let _ = ready_tx.send(Err(format!(
                        "cannot listen for the Web UI on {address}: {error}"
                    )));
                    return;
                }
            };
            if ready_tx.send(Ok(())).is_err() {
                return;
            }
            log::info!("Web UI listening on {address}");
            let result = runtime.block_on(async {
                axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
            });
            if let Err(error) = result {
                log::error!("Web UI server stopped: {error}");
            }
        })
        .map_err(|error| format!("cannot start Web UI thread: {error}"))?;

    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(result) => result,
        Err(error) => Err(format!("Web UI did not start: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_matching_origin_and_host() {
        let mut headers = HeaderMap::new();
        headers.insert(ORIGIN, HeaderValue::from_static("http://localhost:8080"));
        headers.insert(
            axum::http::header::HOST,
            HeaderValue::from_static("localhost:8080"),
        );
        assert!(same_origin(&headers));

        headers.insert(ORIGIN, HeaderValue::from_static("http://evil.example"));
        assert!(!same_origin(&headers));
        headers.remove(ORIGIN);
        assert!(!same_origin(&headers));
    }

    #[test]
    fn password_and_session_are_required() {
        let auth = Auth::new("a long test password".into()).unwrap();
        assert!(auth.check_password("a long test password"));
        assert!(!auth.check_password("wrong password"));

        let mut headers = HeaderMap::new();
        assert!(!auth.is_authenticated(&headers));
        let token = auth.create_session();
        headers.insert(
            COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE}={token}")).unwrap(),
        );
        assert!(auth.is_authenticated(&headers));
        auth.revoke_session(&headers);
        assert!(!auth.is_authenticated(&headers));
    }

    #[test]
    fn refuses_short_passwords_and_limits_failed_logins() {
        assert!(Auth::new("too short".into()).is_err());
        let auth = Auth::new("a sufficiently long password".into()).unwrap();
        let ip = "127.0.0.1".parse().unwrap();
        for _ in 0..LOGIN_ATTEMPTS {
            assert!(auth.allow_login(ip));
        }
        assert!(!auth.allow_login(ip));
    }

    #[test]
    fn parses_only_invoke_messages_with_bounded_command_names() {
        assert_eq!(
            parse_request(r#"{"t":"invoke","id":7,"command":"pty_write","args":{}}"#).unwrap(),
            (7, "pty_write".into(), json!({}))
        );
        assert!(parse_request(r#"{"t":"event","name":"x"}"#).is_err());
        assert!(parse_request(&format!(
            r#"{{"t":"invoke","id":7,"command":"{}"}}"#,
            "x".repeat(129)
        ))
        .is_err());
    }
}
