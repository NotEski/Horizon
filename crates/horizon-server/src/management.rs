//! Vanilla's server management protocol (docs/server.md, section 8): JSON-RPC 2.0 over a WebSocket, which
//! `management-server-*` in server.properties (`[properties]` in server.toml) turns on, as vanilla 26.3's
//! `net.minecraft.server.jsonrpc` serves it: the same authentication (`AuthenticationHandler`), the same
//! errors and parameter checks (`Connection`, `IncomingRpcMethod`, `JsonRPCErrors`). The supervisor serves it,
//! so it answers while the game restarts. TLS, on by default as in vanilla, is `management_tls.rs`. What
//! `rpc.discover` lists is in `management_schema.rs`, the methods that answer in `management_methods.rs`.

use crate::{
    api::{Phase, Shared},
    http::{self, Request, Response},
    management_schema as schema, management_tls,
    websocket::{Link, Socket},
};
use horizon_platform::server_files::properties::{
    OsEntropy, ServerProperties, SystemEntropy, generate_secret_key,
};
use horizon_server_launch::config;
use serde_json::{Value, json};
use std::{
    net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// The connections that have upgraded, and the queue that carries notifications to them, which
/// `JsonRpcNotificationService.broadcastNotification` does to every `Connection` of the `ManagementServer`.
/// A queue and a thread, so that a caller (the game's output pump, the supervisor) never waits on a slow client.
#[derive(Default)]
pub struct Clients {
    sockets: Mutex<Vec<(u32, Arc<Socket>)>>,
    outbox: Mutex<Option<mpsc::Sender<String>>>,
    /// `server/stopping` went out for this run of the game: a stop comes from the supervisor and from the
    /// game's own `stop`, and one run says it once.
    stopping_told: AtomicBool,
    /// When `server/activity` last went out.
    activity_told: Mutex<Option<Instant>>,
    /// `status-heartbeat-interval` as the server reports it, in seconds: no heartbeat at 0 or less.
    heartbeat_seconds: AtomicI32,
    /// How many times it was set. Each set restarts the countdown, as vanilla cancels the heartbeat and
    /// schedules a new one (`ManagementServer.scheduleHeartbeat`).
    heartbeat_set: AtomicU64,
    /// A set to 0 or less cancelled a running heartbeat and scheduled none: vanilla's
    /// `ManagementServer.heartbeat` keeps the cancelled future, and `cancel(true)` on it returns false, so
    /// every later set is refused until the server restarts.
    heartbeat_cancelled: Mutex<bool>,
}

/// `DedicatedServer.statusHeartbeatInterval`: the seconds between the status notifications, 0 or less for
/// none.
pub fn heartbeat_seconds(shared: &Shared) -> i32 {
    shared.management.heartbeat_seconds.load(Ordering::Relaxed)
}

/// `DedicatedServer.setStatusHeartbeatInterval`: from now on, a status notification every `seconds`, the first
/// after as many; none for 0 or less. The countdown starts again even when the value is the one it had.
/// False, with nothing changed, once a set to 0 or less stopped a running heartbeat
/// (`ManagementServer.scheduleHeartbeat` cannot cancel the cancelled one again).
pub fn set_heartbeat_seconds(shared: &Shared, seconds: i32) -> bool {
    let m = &shared.management;
    let mut cancelled = m.heartbeat_cancelled.lock().unwrap();
    if *cancelled {
        return false;
    }
    let was_running = m.heartbeat_seconds.load(Ordering::Relaxed) > 0;
    *cancelled = was_running && seconds <= 0;
    m.heartbeat_seconds.store(seconds, Ordering::Relaxed);
    m.heartbeat_set.fetch_add(1, Ordering::Relaxed);
    true
}

/// `MinecraftServer.SERVER_ACTIVITY_MONITOR_SECONDS_BETWEEN_NOTIFICATIONS`.
const ACTIVITY_EVERY: Duration = Duration::from_secs(30);

/// A connection in `Clients` for as long as this lives.
struct Registered<'a>(&'a Shared, u32);

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let id = self.1;
        self.0
            .management
            .sockets
            .lock()
            .unwrap()
            .retain(|(client, _)| *client != id);
    }
}

/// A notification to every connected client: `short` is the method without `minecraft:` and `params` its one
/// parameter, as `JsonRPCUtils.createRequest` writes a request without an `id`.
pub fn notify(shared: &Shared, short: &str, params: Option<Value>) {
    let mut message = json!({ "jsonrpc": "2.0", "method": format!("minecraft:{short}") });
    if let Some(params) = params {
        message["params"] = json!([params]);
    }
    if let Some(outbox) = shared.management.outbox.lock().unwrap().as_ref() {
        let _ = outbox.send(message.to_string());
    }
}

/// `NotificationService.serverStarted`, after the game's `Done`: a new run of the game.
pub fn started(shared: &Shared) {
    shared
        .management
        .stopping_told
        .store(false, Ordering::SeqCst);
    notify(shared, "notification/server/started", None);
}

/// The notification a typed event of the game is, if vanilla sends one for it: a player who joined or left
/// (`playerJoined`, `playerLeft`, with the player as a `PlayerDto`), a world save that began or ended
/// (`serverSaveStarted`, `serverSaveCompleted`), world upgrades, and a change of the operators, the allowlist,
/// the bans or the IP bans.
pub fn game_event(shared: &Shared, kind: &str, event: &Value) {
    let player = || Some(json!({ "id": event["uuid"], "name": event["name"] }));
    let (method, params) = match kind {
        "join" => ("notification/players/joined", player()),
        "leave" => ("notification/players/left", player()),
        "saving" => ("notification/server/saving", None),
        "saved" => ("notification/server/saved", None),
        "world_upgrade_started" => ("notification/world/upgrade_started", None),
        "world_upgrade_progress" => (
            "notification/world/upgrade_progress",
            event.get("progress").cloned(),
        ),
        "world_upgrade_finished" => ("notification/world/upgrade_finished", None),
        "world_upgrade_failed" => (
            "notification/world/upgrade_failed",
            event.get("reason").cloned(),
        ),
        // `ServerActivityMonitor.reportLoginActivity`: a login attempt, told at most once in thirty seconds.
        "login_activity" => {
            if activity_due(shared, Instant::now()) {
                notify(shared, "notification/server/activity", None);
            }
            return;
        }
        // A change of a list, whoever made it: the console, a command in the game, the protocol's own methods.
        _ => match crate::management_methods::list_notification(kind, event) {
            Some((method, params)) => (method, Some(params)),
            None => return,
        },
    };
    notify(shared, method, params);
}

/// `ServerActivityMonitor.processWithRateLimit`: an activity is told when thirty seconds have gone by since the
/// last one told, and is lost otherwise (the monitor clears its flag whatever it did).
fn activity_due(shared: &Shared, now: Instant) -> bool {
    let mut told = shared.management.activity_told.lock().unwrap();
    let due = told.is_none_or(|last| now.saturating_duration_since(last) >= ACTIVITY_EVERY);
    if due {
        *told = Some(now);
    }
    due
}

/// `ManagementServer.scheduleHeartbeat`: `NotificationService.statusHeartbeat` every `heartbeat_seconds` (the
/// first after as many), with the server's status as `server/status` answers it, up or not. The interval can
/// change while the server runs (`serversettings/status_heartbeat_interval/set`), so the thread is always
/// there and counts the seconds itself, from the start again at each set. Nothing is computed while no client
/// is connected.
fn heartbeat(shared: Arc<Shared>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("management-heartbeat".into())
        .spawn(move || {
            let mut generation = shared.management.heartbeat_set.load(Ordering::Relaxed);
            let mut waited = 0i64;
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let set = shared.management.heartbeat_set.load(Ordering::Relaxed);
                if set != generation {
                    generation = set;
                    waited = 0;
                }
                let seconds = i64::from(heartbeat_seconds(&shared));
                if seconds <= 0 {
                    waited = 0;
                    continue;
                }
                waited += 1;
                if waited >= seconds {
                    waited = 0;
                    if !shared.management.sockets.lock().unwrap().is_empty() {
                        let status = crate::management_methods::status(&shared);
                        notify(&shared, "notification/server/status", Some(status));
                    }
                }
            }
        })
        .map(drop)
}

/// `NotificationService.serverShuttingDown`, which `DedicatedServer.stopServer` sends first of all.
pub fn stopping(shared: &Shared) {
    if !shared.management.stopping_told.swap(true, Ordering::SeqCst) {
        notify(shared, "notification/server/stopping", None);
    }
}

/// The management server's settings, read from server.properties as vanilla's `JsonRpc.create` reads them.
struct Settings {
    host: String,
    port: i32,
    secret: String,
    allowed_origins: Vec<String>,
    /// TLS, unless `management-server-tls-enabled=false`.
    tls: Option<management_tls::Tls>,
    /// `status-heartbeat-interval`: seconds between the status notifications, none when 0 or less.
    heartbeat: i32,
}

/// `SecurityConfig.isValid`: 40 letters and digits.
fn valid_secret(secret: &str) -> bool {
    secret.len() == 40 && secret.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The settings when the server is on. Vanilla writes the secret it generates into server.properties; here
/// it goes into server.toml's `[properties]` too, which writes server.properties.
fn settings(dir: &Path) -> Result<Option<Settings>, String> {
    let config = config::Config::load(dir)?;
    config
        .write_properties(dir)
        .map_err(|e| format!("server.properties: {e}"))?;
    let file = config::read_properties(&dir.join(config::PROPERTIES))?;
    let generated = file.get("management-server-secret").is_none();
    let p = ServerProperties::new(file, &mut SystemEntropy::default())?;
    if !p.management_server_enabled {
        return Ok(None);
    }
    let heartbeat = p.status_heartbeat_interval;
    let mut secret = p.management_server_secret;
    if generated {
        secret = generate_secret_key(&mut OsEntropy);
        config::update_all(
            dir,
            &[(
                "properties".into(),
                "management-server-secret".into(),
                toml::Value::String(secret.clone()),
            )],
        )?;
    }
    if !valid_secret(&secret) {
        return Err("Invalid management server secret, must be 40 alphanumeric characters".into());
    }
    let tls = if p.management_server_tls_enabled {
        let (keystore, password) = if p.management_server_tls_keystore.is_empty() {
            // Where vanilla stops, Horizon makes a keystore and writes where it is, as it writes the secret.
            let password = management_tls::generate(dir, &p.management_server_host)?;
            let key = |name: &str, value: &str| {
                (
                    "properties".into(),
                    name.into(),
                    toml::Value::String(value.into()),
                )
            };
            config::update_all(
                dir,
                &[
                    key("management-server-tls-keystore", management_tls::GENERATED),
                    key("management-server-tls-keystore-password", &password),
                ],
            )?;
            (management_tls::GENERATED.to_owned(), password)
        } else {
            (
                p.management_server_tls_keystore,
                management_tls::password(&p.management_server_tls_keystore_password),
            )
        };
        Some(
            management_tls::load(dir, &keystore, &password)
                .map_err(|e| format!("{TLS_FAILED}: {e}"))?,
        )
    } else {
        None
    };
    Ok(Some(Settings {
        host: p.management_server_host,
        port: p.management_server_port,
        secret,
        allowed_origins: p
            .management_server_allowed_origins
            .split(',')
            .map(str::to_owned)
            .collect(),
        tls,
        heartbeat,
    }))
}

const TLS_FAILED: &str = "Failed to configure TLS for the server management protocol";

/// Starts the management server if server.properties turns it on. A wrong secret or TLS setting stops the
/// server from starting, as it stops vanilla's.
pub fn start(shared: Arc<Shared>) -> Result<Option<SocketAddr>, String> {
    let note = |line: &str| crate::supervisor::note(&shared, "INFO", line);
    let settings = match settings(&shared.dir) {
        Ok(Some(settings)) => settings,
        Ok(None) => return Ok(None),
        Err(e) => {
            if e.starts_with(TLS_FAILED) {
                management_tls::INSTRUCTIONS
                    .iter()
                    .for_each(|line| note(line));
            }
            return Err(e);
        }
    };
    if let Some(tls) = &settings.tls {
        note(&format!(
            "Management server TLS certificate SHA-256: {}",
            tls.fingerprint
        ));
    }
    let address = (settings.host.as_str(), settings.port as u16)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .ok_or_else(|| format!("management-server-host: can't resolve {}", settings.host))?;
    let listener = TcpListener::bind(address)
        .map_err(|e| format!("the management server can't listen on {address}: {e}"))?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    serve(shared, Arc::new(settings), listener).map_err(|e| e.to_string())?;
    Ok(Some(address))
}

/// A thread per connection: the HTTP upgrade (over TLS when it's on), then the WebSocket's messages.
fn serve(
    shared: Arc<Shared>,
    settings: Arc<Settings>,
    listener: TcpListener,
) -> std::io::Result<()> {
    let (outbox, queue) = mpsc::channel::<String>();
    *shared.management.outbox.lock().unwrap() = Some(outbox);
    shared
        .management
        .heartbeat_seconds
        .store(settings.heartbeat, Ordering::Relaxed);
    heartbeat(shared.clone())?;
    let carrier = shared.clone();
    std::thread::Builder::new()
        .name("management-notify".into())
        .spawn(move || {
            for text in queue {
                let sockets: Vec<_> = carrier
                    .management
                    .sockets
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(_, socket)| socket.clone())
                    .collect();
                for socket in sockets {
                    // A write that timed out: that client is closed, its reader ends and
                    // unregisters it.
                    if socket.send_text(&text).is_err() {
                        socket.close(1008);
                    }
                }
            }
        })?;
    std::thread::Builder::new()
        .name("management".into())
        .spawn(move || {
            // Reachable by remote tools before they authenticate: at most `MAX_OPEN` at once.
            let open = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            for stream in listener.incoming().flatten() {
                let Some(slot) = http::Slot::take(&open, http::MAX_OPEN) else {
                    continue;
                };
                let (shared, settings) = (shared.clone(), settings.clone());
                let _ = std::thread::Builder::new()
                    .name("management-client".into())
                    .spawn(move || {
                        let _slot = slot;
                        connection(&shared, &settings, &stream)
                    });
            }
        })?;
    Ok(())
}

static CONNECTIONS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn connection(shared: &Arc<Shared>, settings: &Settings, stream: &TcpStream) {
    // A client that stops reading must not block the notification thread every client shares.
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let link = match &settings.tls {
        Some(tls) => Link::tls(stream, tls.config.clone()),
        None => Link::plain(stream),
    };
    let Ok(link) = link else {
        return;
    };
    // The upgrade request (and the TLS handshake before it) must come within 10 s.
    if link
        .set_read_timeout(Some(Duration::from_secs(10)))
        .is_err()
    {
        return;
    }
    let response = http::read_request(&link).and_then(|request| handshake(settings, &request));
    let upgraded = response.is_ok();
    let response = response.unwrap_or_else(|refused| refused);
    if http::write_head(&link, &response).is_err() || !upgraded {
        link.shutdown();
        return;
    }
    let Ok(socket) = Socket::new(link) else {
        return;
    };
    // `Connection`'s `ClientInfo`: the connections are numbered from 1, as the log lines show them.
    let client = CONNECTIONS.fetch_add(1, Ordering::Relaxed) + 1;
    let socket = Arc::new(socket);
    shared
        .management
        .sockets
        .lock()
        .unwrap()
        .push((client, socket.clone()));
    let _registered = Registered(shared, client);
    while let Ok(Some(text)) = socket.read_text() {
        match receive(shared, client, &text) {
            Some(Ok(reply)) => {
                if socket.send_text(&reply.to_string()).is_err() {
                    return;
                }
            }
            Some(Err(())) => break,
            None => {}
        }
    }
    socket.close(1000);
}

/// `AuthenticationHandler.performSecurityChecks`: the secret as a bearer token, or in the WebSocket
/// subprotocol from an allowed origin. `Ok(true)` when it came in the subprotocol.
fn authenticate(settings: &Settings, request: &Request) -> Result<bool, &'static str> {
    let valid = |key: &str| !key.is_empty() && crate::api::same_token(key, &settings.secret);
    if let Some(token) = request
        .header("authorization")
        .and_then(|h| h.strip_prefix("Bearer "))
    {
        return if valid(token.trim()) {
            Ok(false)
        } else {
            Err("Invalid API key")
        };
    }
    let Some(token) = request
        .header("sec-websocket-protocol")
        .and_then(|h| h.strip_prefix("minecraft-v1,"))
    else {
        return Err("Missing API key");
    };
    let origin = request.header("origin").unwrap_or_default();
    if origin.is_empty() || !settings.allowed_origins.iter().any(|o| o == origin) {
        return Err("Origin Not Allowed");
    }
    if valid(token.trim()) {
        Ok(true)
    } else {
        Err("Invalid API key")
    }
}

/// The upgrade's 101, or the answer that refuses it.
fn handshake(settings: &Settings, request: &Request) -> Result<Response, Response> {
    let in_protocol = match authenticate(settings, request) {
        Ok(in_protocol) => in_protocol,
        Err(reason) => {
            let body = format!("{{\"error\":\"Unauthorized\",\"message\":\"{reason}\"}}");
            return Err(Response::text(401, "application/json", body));
        }
    };
    if request.path != "/" {
        return Err(Response::error(
            404,
            "the management protocol is served on /",
        ));
    }
    let upgrade = request
        .header("upgrade")
        .is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    let (true, Some(key)) = (upgrade, request.header("sec-websocket-key")) else {
        return Err(Response::error(400, "not a WebSocket upgrade"));
    };
    let mut response = Response::text(101, "", "")
        .with("Upgrade", "websocket")
        .with("Connection", "Upgrade")
        .with("Sec-WebSocket-Accept", crate::websocket::accept_key(key));
    if in_protocol {
        response = response.with("Sec-WebSocket-Protocol", "minecraft-v1");
    }
    Ok(response)
}

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
pub(crate) const INVALID_PARAMS: i32 = -32602;
pub(crate) const INTERNAL_ERROR: i32 = -32603;

/// `JsonRPCUtils.createError`.
fn error(id: Value, code: i32, data: Option<&str>) -> Value {
    let message = match code {
        PARSE_ERROR => "Parse error",
        INVALID_REQUEST => "Invalid Request",
        METHOD_NOT_FOUND => "Method not found",
        INVALID_PARAMS => "Invalid params",
        _ => "Internal error",
    };
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data.filter(|d| !d.trim().is_empty()) {
        error["data"] = json!(data);
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

/// `Connection.channelRead0`: the reply to one message, if any. `Err` closes the connection, as vanilla's
/// does when a batch holds something other than an object.
pub fn receive(shared: &Shared, client: u32, text: &str) -> Option<Result<Value, ()>> {
    let message: Value = match serde_json::from_str(text) {
        Ok(message) => message,
        Err(e) => return Some(Ok(error(Value::Null, PARSE_ERROR, Some(&e.to_string())))),
    };
    Some(Ok(match message {
        Value::Object(object) => return handle(shared, client, &object).map(Ok),
        Value::Array(batch) => {
            let mut replies = Vec::new();
            for request in batch {
                let Value::Object(object) = request else {
                    return Some(Err(()));
                };
                replies.extend(handle(shared, client, &object));
            }
            Value::Array(replies)
        }
        _ => error(Value::Null, INVALID_REQUEST, None),
    }))
}

type Object = serde_json::Map<String, Value>;

/// `Connection.handleJsonObject`.
fn handle(shared: &Shared, client: u32, object: &Object) -> Option<Value> {
    let id = object.get("id");
    let method = match object.get("method") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(n @ (Value::Number(_) | Value::Bool(_))) => Some(n.to_string()),
        Some(_) => {
            let data = "Unknown error handling request - check server logs for stack trace";
            return Some(error(Value::Null, INTERNAL_ERROR, Some(data)));
        }
    };
    let result = object.get("result");
    let failed = object.get("error").filter(|e| e.is_object());
    match (method, result, failed) {
        (Some(method), None, None) => {
            if id.is_some_and(|id| !(id.is_null() || id.is_number() || id.is_string())) {
                let data = "Invalid request id - only String, Number and NULL supported";
                return Some(error(Value::Null, INVALID_REQUEST, Some(data)));
            }
            let reply = dispatch(shared, client, &method, object.get("params"));
            let id = id?.clone();
            Some(match reply {
                Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                Err((code, data)) => error(id, code, data.as_deref()),
            })
        }
        // Answers to requests: the server sends none yet.
        (None, Some(_), None) if id.is_some() => None,
        (None, None, Some(_)) => None,
        _ => Some(error(
            id.cloned().unwrap_or(Value::Null),
            INVALID_REQUEST,
            None,
        )),
    }
}

pub(crate) type Failure = (i32, Option<String>);

pub(crate) fn invalid_params(data: impl Into<String>) -> Failure {
    (INVALID_PARAMS, Some(data.into()))
}

/// `Identifier.tryParse`: `namespace:path`, `minecraft` when there is no namespace.
fn identifier(name: &str) -> Option<String> {
    let (namespace, path) = name.split_once(':').unwrap_or(("minecraft", name));
    let ok = |s: &str, extra: &[u8]| {
        s.bytes().all(|b| {
            matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.') || extra.contains(&b)
        })
    };
    (ok(namespace, b"") && ok(path, b"/")).then(|| format!("{namespace}:{path}"))
}

/// `Connection.dispatchIncomingRequest` and `IncomingRpcMethod.apply`.
fn dispatch(
    shared: &Shared,
    client: u32,
    method: &str,
    params: Option<&Value>,
) -> Result<Value, Failure> {
    let Some(name) = identifier(method) else {
        return Err((
            INVALID_REQUEST,
            Some(format!("Failed to parse method value: {method}")),
        ));
    };
    let not_found = || {
        (
            METHOD_NOT_FOUND,
            Some(format!("Method not found: {method}")),
        )
    };
    let (short, param) = if name == "minecraft:rpc.discover" {
        ("rpc.discover", None)
    } else {
        let found = name
            .strip_prefix("minecraft:")
            .and_then(schema::incoming)
            .ok_or_else(not_found)?;
        (found.0, found.2)
    };
    // Only `rpc.discover` answers before vanilla's server is up. The game restarts under this server, so
    // `server/status` answers then too: `started` false, as vanilla's heartbeat says before it is up.
    if !matches!(short, "rpc.discover" | "server/status")
        && shared.state.lock().unwrap().phase != Phase::Running
    {
        return Err((
            INVALID_REQUEST,
            Some(format!(
                "Method cannot be dispatched pre server initialization: {method}"
            )),
        ));
    }
    let argument = match (param, params) {
        (None, None) => Value::Null,
        (None, Some(Value::Array(a))) if a.is_empty() => Value::Null,
        (None, Some(_)) => return Err(invalid_params("Expected no params, or an empty array")),
        (Some((name, _)), Some(Value::Object(by_name))) => {
            by_name.get(name).cloned().ok_or_else(|| {
                invalid_params(format!(
                    "Params passed by-name, but expected param [{name}] does not exist"
                ))
            })?
        }
        (Some(_), Some(Value::Array(a))) if a.len() == 1 => a[0].clone(),
        (Some(_), Some(Value::Array(_))) => {
            return Err(invalid_params(
                "Expected exactly one element in the params array",
            ));
        }
        (Some(_), _) => return Err(invalid_params("Expected params as array or named")),
    };
    if short == "rpc.discover" {
        return Ok(schema::discover());
    }
    crate::management_methods::call(shared, client, short, &argument)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "abcdefghijABCDEFGHIJ0123456789abcdefghij";

    fn settings() -> Settings {
        Settings {
            host: "127.0.0.1".into(),
            port: 0,
            secret: SECRET.into(),
            allowed_origins: vec!["http://localhost:3000".into()],
            tls: None,
            heartbeat: 0,
        }
    }

    fn request(headers: &[(&str, &str)]) -> Request {
        Request {
            method: "GET".into(),
            path: "/".into(),
            query: String::new(),
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body: Vec::new(),
        }
    }

    #[test]
    fn the_secret_comes_as_vanillas_authentication_handler_takes_it() {
        let s = settings();
        let bearer = format!("Bearer {SECRET}");
        let protocol = format!("minecraft-v1, {SECRET}");
        let cases: [(&[(&str, &str)], Result<bool, &str>); 6] = [
            (&[], Err("Missing API key")),
            (&[("Authorization", "Bearer nope")], Err("Invalid API key")),
            (&[("authorization", &bearer)], Ok(false)),
            (
                &[("Sec-WebSocket-Protocol", &protocol)],
                Err("Origin Not Allowed"),
            ),
            (
                &[
                    ("Sec-WebSocket-Protocol", &protocol),
                    ("Origin", "http://evil"),
                ],
                Err("Origin Not Allowed"),
            ),
            (
                &[
                    ("Sec-WebSocket-Protocol", &protocol),
                    ("Origin", "http://localhost:3000"),
                ],
                Ok(true),
            ),
        ];
        for (headers, expected) in cases {
            assert_eq!(authenticate(&s, &request(headers)), expected, "{headers:?}");
        }
        assert!(valid_secret(SECRET) && !valid_secret("short") && !valid_secret(&"é".repeat(20)));
    }

    #[test]
    fn rpc_discover_lists_what_vanilla_registers() {
        let d = schema::discover();
        let methods = d["methods"].as_array().unwrap();
        assert_eq!(methods.len(), 89);
        assert_eq!(methods[0]["name"], "minecraft:allowlist");
        assert_eq!(
            methods[1]["params"],
            json!([{ "name": "players", "required": true,
                     "schema": { "type": "array", "items": { "$ref": "#/components/schemas/player" } } }])
        );
        assert!(
            methods
                .iter()
                .all(|m| m["name"] != "minecraft:rpc.discover")
        );
        assert!(schema::incoming("minecraft:server/status").is_some());
        assert!(schema::incoming("notification/server/started").is_none());
        assert_eq!(d["components"]["schemas"].as_object().unwrap().len(), 14);
    }

    fn shared() -> Arc<Shared> {
        let dir = std::env::temp_dir().join(format!(
            "horizon-management-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Shared::with_install(&dir, None)
    }

    #[test]
    fn every_notification_sent_is_one_discover_lists() {
        let listed = schema::discover();
        let names: Vec<&str> = listed["methods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        for sent in [
            "notification/server/started",
            "notification/server/stopping",
            "notification/server/saving",
            "notification/server/saved",
            "notification/world/upgrade_started",
            "notification/world/upgrade_progress",
            "notification/world/upgrade_finished",
            "notification/world/upgrade_failed",
            "notification/players/joined",
            "notification/players/left",
            "notification/operators/added",
            "notification/operators/removed",
            "notification/allowlist/added",
            "notification/allowlist/removed",
            "notification/bans/added",
            "notification/bans/removed",
            "notification/ip_bans/added",
            "notification/ip_bans/removed",
            "notification/gamerules/updated",
            "notification/server/activity",
            "notification/server/status",
        ] {
            assert!(
                names.contains(&format!("minecraft:{sent}").as_str()),
                "{sent}"
            );
        }
    }

    #[test]
    fn without_a_management_server_a_notification_goes_nowhere() {
        let shared = shared();
        started(&shared);
        stopping(&shared);
        assert!(shared.management.outbox.lock().unwrap().is_none());
    }
}
