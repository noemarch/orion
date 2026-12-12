use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Json, State};
use axum::http::{Method, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::{any, get};
use axum::Router;
use futures::{SinkExt, StreamExt};
use orion_core::engine::auth;
use orion_core::engine::store::Store;
use orion_core::engine::Engine;
use orion_core::protocol::AgentKind;
use orion_core::runtime::{current_session, serve};
use orion_core::service::{ServiceArgs, ServiceVerb};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeDir;
use tracing::{info, warn};

#[derive(Clone)]
struct AppState {
    engine: Engine,
    token: String,
}

struct ServeArgs {
    host: String,
    port: u16,
    state_dir: Option<PathBuf>,
    dist: PathBuf,
}

/// The runtime daemon's arguments.
struct DaemonArgs {
    state_dir: Option<PathBuf>,
    session: Option<String>,
}

/// What this process was asked to run.
enum Command {
    Serve(ServeArgs),
    Daemon(DaemonArgs),
    Service(ServiceArgs),
}

struct ConnectionGuard {
    engine: Engine,
    id: String,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.engine.disconnect(&self.id);
    }
}

/// Outbound frames per connection are bounded so a client that stops reading
/// cannot grow server memory without limit. 1024 frames at roughly 4 KiB each
/// is about 4 MiB per connection: enough to absorb a burst of PTY output,
/// small enough to bound a stalled client. A client whose queue stays full
/// for `OUTBOUND_SEND_TIMEOUT` is disconnected as a sustained overflow.
const OUTBOUND_CAPACITY: usize = 1024;

/// How long a push may wait for room in a connection's outbound queue before
/// the connection is declared a sustained overflow and disconnected.
const OUTBOUND_SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// The time source for a push's overflow window.
///
/// Production reads the wall clock and sleeps between attempts. Tests drive a
/// scripted clock, so the threshold is exact and no test sleeps.
trait OverflowClock {
    /// How long this push has been waiting for room.
    fn elapsed(&mut self) -> Duration;
    /// Waits between two attempts.
    fn pause(&mut self, wait: Duration);
}

/// The production clock: wall-clock time since the push started.
struct WallClock {
    started: Instant,
}

impl OverflowClock for WallClock {
    fn elapsed(&mut self) -> Duration {
        self.started.elapsed()
    }

    fn pause(&mut self, wait: Duration) {
        std::thread::sleep(wait);
    }
}

/// Pushes one frame into a connection's bounded outbound queue. On timeout
/// the connection is marked dead and the reaper is notified; the frame is
/// dropped because the connection is being disconnected. Once a connection is
/// marked dead its frames are undeliverable and are dropped here; the reaper
/// forgets the connection right after.
///
/// tokio's bounded `Sender` has no stable timed send, so a full queue is
/// retried against a deadline. The retry only runs while the queue is full
/// (a stalled client); a healthy client never reaches it.
fn push_outbound(
    out_tx: &mpsc::Sender<Value>,
    dead: &AtomicBool,
    dead_tx: &std::sync::mpsc::Sender<()>,
    frame: Value,
    timeout: Duration,
) {
    push_outbound_with(
        out_tx,
        dead,
        dead_tx,
        frame,
        timeout,
        &mut WallClock {
            started: Instant::now(),
        },
    );
}

/// [`push_outbound`] over a caller-supplied clock. The clock only decides when
/// the overflow window ends; production passes [`WallClock`], tests pass a
/// counter.
fn push_outbound_with(
    out_tx: &mpsc::Sender<Value>,
    dead: &AtomicBool,
    dead_tx: &std::sync::mpsc::Sender<()>,
    frame: Value,
    timeout: Duration,
    clock: &mut dyn OverflowClock,
) {
    if dead.load(Ordering::SeqCst) {
        return;
    }
    let mut frame = frame;
    loop {
        match out_tx.try_send(frame) {
            Ok(()) => return,
            Err(mpsc::error::TrySendError::Full(returned)) => {
                frame = returned;
                let waited = clock.elapsed();
                if waited >= timeout {
                    dead.store(true, Ordering::SeqCst);
                    let _ = dead_tx.send(());
                    return;
                }
                clock.pause((timeout - waited).min(Duration::from_millis(1)));
            }
            Err(mpsc::error::TrySendError::Closed(_)) => return,
        }
    }
}

/// Builds the per-connection sink. Frames go into a bounded queue; a client
/// that stays full for `timeout` is marked dead and the reaper disconnects it.
/// The sink never calls `engine.disconnect` itself: the connections lock is
/// not reentrant, so disconnecting from inside a sink would deadlock.
fn outbound_sink(
    out_tx: mpsc::Sender<Value>,
    dead: Arc<AtomicBool>,
    dead_tx: std::sync::mpsc::Sender<()>,
    timeout: Duration,
) -> orion_core::FrameSink {
    Arc::new(move |frame: Value| {
        push_outbound(&out_tx, &dead, &dead_tx, frame, timeout);
    })
}

/// Waits for the sink to report a sustained overflow, then forgets the
/// connection. Runs off the connections lock and after the sink returns, so
/// the disconnect cannot deadlock against an in-flight push. Exits silently
/// when every sink clone is dropped (the connection ended normally).
fn spawn_reaper(
    dead_rx: std::sync::mpsc::Receiver<()>,
    engine: Engine,
    conn_id: String,
    timeout: Duration,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if dead_rx.recv().is_err() {
            return;
        }
        warn!(
            conn_id = %conn_id,
            "disconnecting slow consumer: outbound queue stayed full for {:?}",
            timeout
        );
        engine.disconnect(&conn_id);
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();

    let args = match parse_args()? {
        // The service verbs run synchronously against schtasks and exit
        // before any Store/Engine exists: they must work (and refuse
        // cleanly) on a machine where the engine has never run.
        Command::Service(args) => {
            std::process::exit(orion_core::service::run_service(args));
        }
        Command::Daemon(args) => {
            // The daemon resolves its store and its socket from this variable.
            if let Some(dir) = args.state_dir {
                std::env::set_var("ORION_DATA_DIR", dir);
            }
            let session = args.session.unwrap_or_else(current_session);
            serve(&session).await?;
            return Ok(());
        }
        Command::Serve(args) => args,
    };
    let store = match args.state_dir {
        Some(dir) => Store::at(dir),
        None => Store::default(),
    };
    let engine = Engine::with_store(store);
    engine.restore();
    let token = std::env::var("ORION_TOKEN").unwrap_or_default();
    let state = AppState { engine, token };

    let mut app = Router::new()
        .route("/ws", get(ws_handler))
        .route("/mcp", get(mcp_get_handler).post(mcp_post_handler))
        .route("/api/machines/events", get(events_handler))
        .route("/api/auth", any(auth_handler))
        .route("/api/{*path}", any(api_handler))
        .layer(CorsLayer::permissive())
        .with_state(state);

    if args.dist.exists() {
        info!("Serving static web UI from {:?}", args.dist);
        app = app.fallback_service(ServeDir::new(args.dist));
    } else {
        info!("Static dist/ not found; API and WebSocket only.");
    }

    let listener = tokio::net::TcpListener::bind((args.host.as_str(), args.port)).await?;
    let local = listener.local_addr()?;
    let ready = json!({
        "event": "ready",
        "host": local.ip().to_string(),
        "port": local.port(),
        "url": format!("http://{}/", format_socket_addr(local)),
    });
    println!("{ready}");
    use std::io::Write;
    std::io::stdout().flush()?;
    info!("Orion server listening on {local}");

    axum::serve(listener, app).await?;
    Ok(())
}

fn format_socket_addr(addr: SocketAddr) -> String {
    if addr.is_ipv6() {
        format!("[{}]:{}", addr.ip(), addr.port())
    } else {
        format!("{}:{}", addr.ip(), addr.port())
    }
}

fn parse_args() -> Result<Command, Box<dyn std::error::Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().cloned();
    if matches!(command.as_deref(), Some("serve" | "daemon" | "service")) {
        args.remove(0);
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        if command.as_deref() == Some("service") {
            eprintln!(
                "Usage: orion service <install|status|uninstall> [--state-dir DIR] [--session NAME] [--start]\n\
                 \x20 install    Register the per-user logon task for the daemon (hidden, least-privilege);\n\
                 \x20             --start also runs it once.\n\
                 \x20 status     Print installed, task_state, daemon_running, lock_pid, session, state_dir.\n\
                 \x20             Exit 0 iff the task is installed and the daemon lock is held, else 1.\n\
                 \x20 uninstall  Delete the task. A running daemon is reported and left alone.\n\
                 Exit codes: 0 success, 1 schtasks/runtime failure, 2 bad arguments or unsupported platform\n\
                 (Windows only)."
            );
        } else if command.as_deref() == Some("daemon") {
            eprintln!("Usage: orion daemon [--state-dir DIR] [--session NAME]");
        } else {
            eprintln!(
                "Usage: orion serve [--host 127.0.0.1] [--port 0] [--state-dir DIR] [--dist dist]"
            );
        }
        std::process::exit(0);
    }
    if command.as_deref() == Some("service") {
        return Ok(Command::Service(parse_service_args(&args)?));
    }
    if command.as_deref() == Some("daemon") {
        return Ok(Command::Daemon(parse_daemon_args(&args)?));
    }

    let mut parsed = ServeArgs {
        host: "127.0.0.1".to_string(),
        port: 7317,
        state_dir: None,
        dist: PathBuf::from("dist"),
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--host" => {
                index += 1;
                parsed.host = args.get(index).cloned().ok_or("--host needs a value")?;
            }
            "--port" => {
                index += 1;
                parsed.port = args
                    .get(index)
                    .ok_or("--port needs a value")?
                    .parse()
                    .map_err(|_| "--port must be a number")?;
            }
            "--state-dir" => {
                index += 1;
                parsed.state_dir = Some(PathBuf::from(
                    args.get(index).ok_or("--state-dir needs a value")?,
                ));
            }
            "--dist" => {
                index += 1;
                parsed.dist = PathBuf::from(args.get(index).ok_or("--dist needs a value")?);
            }
            other => {
                eprintln!("Unknown argument: {other}");
                eprintln!("Usage: orion serve [--host 127.0.0.1] [--port 0] [--state-dir DIR] [--dist dist]");
                std::process::exit(2);
            }
        }
        index += 1;
    }
    Ok(Command::Serve(parsed))
}

fn parse_daemon_args(args: &[String]) -> Result<DaemonArgs, Box<dyn std::error::Error>> {
    let mut parsed = DaemonArgs {
        state_dir: None,
        session: None,
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--state-dir" => {
                index += 1;
                parsed.state_dir = Some(PathBuf::from(
                    args.get(index).ok_or("--state-dir needs a value")?,
                ));
            }
            "--session" => {
                index += 1;
                parsed.session = Some(args.get(index).ok_or("--session needs a value")?.clone());
            }
            other => {
                eprintln!("Unknown argument: {other}");
                eprintln!("Usage: orion daemon [--state-dir DIR] [--session NAME]");
                std::process::exit(2);
            }
        }
        index += 1;
    }
    Ok(parsed)
}

/// Parses `orion service <verb> [flags]`, where `args` is everything after
/// the `service` word. Unknown verbs and flags print the usage and exit 2,
/// like the other verbs.
fn parse_service_args(args: &[String]) -> Result<ServiceArgs, Box<dyn std::error::Error>> {
    fn usage() -> ! {
        eprintln!("Unknown service verb or argument.");
        eprintln!(
            "Usage: orion service <install|status|uninstall> [--state-dir DIR] [--session NAME] [--start]"
        );
        std::process::exit(2);
    }
    let verb = match args.first().map(String::as_str) {
        Some("install") => ServiceVerb::Install,
        Some("status") => ServiceVerb::Status,
        Some("uninstall") => ServiceVerb::Uninstall,
        _ => usage(),
    };
    let mut parsed = ServiceArgs {
        verb,
        state_dir: None,
        session: None,
        start: false,
    };
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--state-dir" => {
                index += 1;
                parsed.state_dir = Some(PathBuf::from(
                    args.get(index).ok_or("--state-dir needs a value")?,
                ));
            }
            "--session" => {
                index += 1;
                parsed.session = Some(args.get(index).ok_or("--session needs a value")?.clone());
            }
            "--start" => {
                parsed.start = true;
            }
            _ => usage(),
        }
        index += 1;
    }
    Ok(parsed)
}

async fn api_handler(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: axum::http::HeaderMap,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let path = uri
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or(uri.path());
    if unauthorized(&state, &headers, path) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "code": "unauthorized", "message": "token required" } })),
        )
            .into_response();
    }
    let body = body.map(|value| value.0).unwrap_or(Value::Null);
    let (role, via) = resolve_caller(&state, &headers);
    let (status, body) = state
        .engine
        .http_as(method.as_str(), path, &body, &role, &via);
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    // A raw-text body lets `/api/fs/file` hand the file itself to the viewer instead of JSON.
    if let Some(text) = body.get("__raw_text__").and_then(Value::as_str) {
        return (
            status,
            [("content-type", "text/plain; charset=utf-8")],
            text.to_string(),
        )
            .into_response();
    }
    (status, Json(body)).into_response()
}

async fn auth_handler(
    State(state): State<AppState>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let provided = body
        .as_ref()
        .and_then(|body| body.get("token"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if state.token.is_empty() || auth::token_matches(&provided, &state.token) {
        (
            StatusCode::NO_CONTENT,
            [("set-cookie", auth::session_cookie(&provided, false))],
        )
            .into_response()
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "code": "unauthorized", "message": "token required" } })),
        )
            .into_response()
    }
}

fn presented_token(headers: &axum::http::HeaderMap) -> Option<String> {
    let header_map: std::collections::HashMap<String, String> = headers
        .iter()
        .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_string())))
        .collect();
    auth::presented_token(&header_map)
}

/// Resolves the caller's device role from its credential and records the
/// authentication on the device (`last_seen_at`). The shared owner token
/// keeps full drive access exactly as before; a paired device token carries
/// its stored role; with no credential configured the caller is the local
/// drive caller. Called once per HTTP request / WS connect / SSE connect —
/// never per WS frame.
fn resolve_caller(state: &AppState, headers: &axum::http::HeaderMap) -> (String, String) {
    if let Some(presented) = presented_token(headers) {
        if !state.token.is_empty() && auth::token_matches(&presented, &state.token) {
            return ("drive".to_string(), "owner".to_string());
        }
        if let Some(role) = state.engine.touch_device(&presented) {
            return (role, "device".to_string());
        }
    }
    if state.token.is_empty() {
        return ("drive".to_string(), "local".to_string());
    }
    // Unauthenticated callers only reach exempt routes (health, auth, pair);
    // they keep the historical local/drive health answer.
    ("drive".to_string(), "local".to_string())
}

fn unauthorized(state: &AppState, headers: &axum::http::HeaderMap, path: &str) -> bool {
    if state.token.is_empty() {
        return false;
    }
    let route = path.split('?').next().unwrap_or(path);
    if !auth::requires_auth(route) {
        return false;
    }
    match presented_token(headers) {
        Some(presented) => {
            !auth::token_matches(&presented, &state.token)
                && !state.engine.device_authenticated(&presented)
        }
        None => true,
    }
}

/// MCP protocol versions this MVP answers, newest first. Negotiation echoes
/// the client's version when it is in this list, otherwise the newest entry.
const MCP_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const MCP_LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
/// Transcript tool: default and maximum turns kept from the tail.
const MCP_DEFAULT_TAIL: u64 = 20;
const MCP_MAX_TAIL: u64 = 100;
/// Transcript tool: serialized payload cap; oldest turns drop until it fits.
const MCP_MAX_TRANSCRIPT_BYTES: usize = 64 * 1024;

fn mcp_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn mcp_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

fn mcp_readonly_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

/// Annotations for a write tool: never read-only, never idempotent (a second
/// send/start/stop does not mean the same thing), and destructive only where
/// the tool really ends something (`orion_stop_agent`).
fn mcp_write_annotations(destructive: bool) -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": destructive,
        "idempotentHint": false,
        "openWorldHint": false,
    })
}

/// The tool list for `tools/list`: the Item 10b reads (GET routes, every
/// caller) plus the Item 10c core agent-control writes (`orion_send_prompt`,
/// `orion_start_agent`, `orion_stop_agent`), which are drive/owner only —
/// a `watch` caller is refused at the MCP layer before the engine is called
/// (and the engine's own watch enforcement would 403 the POST besides).
fn mcp_tools_list() -> Vec<Value> {
    let pane_id_schema = json!({
        "type": "string",
        "description": "Id of an open Orion pane (from orion_list_agents). agent_id/session_id are accepted as aliases.",
    });
    vec![
        json!({
            "name": "orion_health",
            "description": "Orion health and the caller's resolved auth role/via (owner, device, or local).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": mcp_readonly_annotations(),
        }),
        json!({
            "name": "orion_list_workspaces",
            "description": "Open workspaces (id, label, focused, pane/tab counts, aggregate agent status).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": mcp_readonly_annotations(),
        }),
        json!({
            "name": "orion_list_agents",
            "description": "Running agent panes (pane id, workspace, agent kind, status, focused). No prompts or secrets.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": mcp_readonly_annotations(),
        }),
        json!({
            "name": "orion_get_transcript",
            "description": "The tail of a pane's transcript (structured turns, capped).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pane_id": pane_id_schema.clone(),
                    "agent_id": { "type": "string", "description": "Alias for pane_id." },
                    "session_id": { "type": "string", "description": "Alias for pane_id." },
                    "tail": { "type": "integer", "minimum": 1, "maximum": MCP_MAX_TAIL, "default": MCP_DEFAULT_TAIL, "description": "How many of the newest turns to return." },
                },
                "required": ["pane_id"],
                "additionalProperties": false,
            },
            "annotations": mcp_readonly_annotations(),
        }),
        json!({
            "name": "orion_list_devices",
            "description": "Paired devices (label, role, paired and last-seen times only; never token hashes).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": mcp_readonly_annotations(),
        }),
        json!({
            "name": "orion_get_pane_usage",
            "description": "Local provider usage for one pane, from GET /api/pane/usage.",
            "inputSchema": {
                "type": "object",
                "properties": { "pane_id": pane_id_schema },
                "required": ["pane_id"],
                "additionalProperties": false,
            },
            "annotations": mcp_readonly_annotations(),
        }),
        json!({
            "name": "orion_send_prompt",
            "description": "Send a prompt to a running agent pane (drive/owner only; a watch caller is refused).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pane_id": pane_id_schema.clone(),
                    "agent_id": { "type": "string", "description": "Alias for pane_id." },
                    "session_id": { "type": "string", "description": "Alias for pane_id." },
                    "text": { "type": "string", "minLength": 1, "description": "The prompt text to send (non-empty)." },
                    "prompt": { "type": "string", "description": "Alias for text." },
                },
                "required": ["pane_id", "text"],
                "additionalProperties": false,
            },
            "annotations": mcp_write_annotations(false),
        }),
        json!({
            "name": "orion_start_agent",
            "description": "Start an agent pane in an existing workspace (drive/owner only; a watch caller is refused). There is no create-workspace tool.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string", "description": "Id of an open workspace (from orion_list_workspaces)." },
                    "agent": {
                        "type": "string",
                        "enum": ["claude", "codex", "agy", "opencode", "cursor", "grok", "omp", "omo", "pi", "hermes", "devin"],
                        "description": "Agent kind to start, as named by GET /api/agents. agent_kind/kind are accepted as aliases.",
                    },
                    "agent_kind": { "type": "string", "description": "Alias for agent." },
                    "kind": { "type": "string", "description": "Alias for agent." },
                    "name": { "type": "string", "description": "Optional pane label, forwarded as agent.name to the engine start route." },
                },
                "required": ["workspace_id", "agent"],
                "additionalProperties": false,
            },
            "annotations": mcp_write_annotations(false),
        }),
        json!({
            "name": "orion_stop_agent",
            "description": "Stop a running agent pane by closing it (drive/owner only; a watch caller is refused). Destructive: the pane and its process tree end. Refused unless confirm is true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pane_id": pane_id_schema.clone(),
                    "agent_id": { "type": "string", "description": "Alias for pane_id." },
                    "session_id": { "type": "string", "description": "Alias for pane_id." },
                    "confirm": { "type": "boolean", "description": "Must be true to stop the agent; missing or false is refused before the engine is called." },
                },
                "required": ["pane_id", "confirm"],
                "additionalProperties": false,
            },
            "annotations": mcp_write_annotations(true),
        }),
    ]
}

fn mcp_initialize_result(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .filter(|version| MCP_PROTOCOL_VERSIONS.contains(version))
        .unwrap_or(MCP_LATEST_PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "orion", "version": env!("CARGO_PKG_VERSION") },
        "instructions": "Orion tools: read-only tools for every caller, plus drive-only write tools (orion_send_prompt, orion_start_agent, orion_stop_agent with confirm:true). A watch caller is refused for every write.",
    })
}

fn mcp_tool_result(payload: Value, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": payload.to_string() }],
        "isError": is_error,
    })
}

fn mcp_pick_fields(value: &Value, fields: &[&str]) -> Value {
    let mut picked = serde_json::Map::new();
    for field in fields {
        if let Some(entry) = value.get(*field) {
            picked.insert((*field).to_string(), entry.clone());
        }
    }
    Value::Object(picked)
}

fn mcp_url_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn mcp_pane_id(arguments: &Value) -> Option<String> {
    ["pane_id", "agent_id", "session_id"]
        .iter()
        .filter_map(|key| arguments.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|id| !id.is_empty())
        .map(str::to_string)
}

/// The drive-only gate every MCP write shares, checked at the MCP layer
/// before argument validation or any engine call, so a `watch` caller gets
/// one clear refusal and nothing runs. The payload mirrors the engine's own
/// 403 `forbidden` shape; `Engine::http_as` would refuse the POST besides.
fn mcp_write_refusal(caller_role: &str) -> Option<Value> {
    if caller_role == "drive" {
        return None;
    }
    Some(mcp_tool_result(
        json!({
            "error": {
                "code": "forbidden",
                "message": "This watch device is read-only; MCP write tools require a drive device or the owner token.",
            },
        }),
        true,
    ))
}

/// The agent kind a start request names: `agent` (a wire string, or an
/// `{ "kind": … }` object like the engine routes take), with `agent_kind`
/// and `kind` as aliases. Only a known non-shell agent kind passes — the
/// same vocabulary `agent_request` accepts on the engine routes.
fn mcp_agent_kind(arguments: &Value) -> Option<AgentKind> {
    let raw = arguments
        .get("agent")
        .and_then(|agent| {
            agent
                .as_str()
                .map(str::trim)
                .filter(|kind| !kind.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    agent
                        .get("kind")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|kind| !kind.is_empty())
                        .map(str::to_string)
                })
        })
        .or_else(|| {
            arguments
                .get("agent_kind")
                .or_else(|| arguments.get("kind"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|kind| !kind.is_empty())
                .map(str::to_string)
        })?;
    AgentKind::from_wire(&raw).filter(|kind| !kind.is_shell())
}

/// Runs one tool over an existing engine route as the resolved caller, so
/// Item 10a watch enforcement applies unchanged. Reads are GETs; the Item
/// 10c writes are POSTs behind the drive-only MCP-layer check above (the
/// engine would 403 a watch POST besides). `Err` is a JSON-RPC error
/// (code, message); `Ok` is the tool result (engine failures ride `isError`).
fn mcp_call_tool(
    engine: &Engine,
    caller_role: &str,
    via: &str,
    name: &str,
    arguments: &Value,
) -> Result<Value, (i64, String)> {
    let get = |path: &str| engine.http_as("GET", path, &Value::Null, caller_role, via);
    let post = |path: &str, body: &Value| engine.http_as("POST", path, body, caller_role, via);
    match name {
        "orion_health" => {
            let (status, body) = get("/api/health");
            Ok(mcp_tool_result(body, status != 200))
        }
        "orion_list_workspaces" => {
            let (status, body) = get("/api/session");
            if status != 200 {
                return Ok(mcp_tool_result(body, true));
            }
            let workspaces = body
                .get("snapshot")
                .and_then(|snapshot| snapshot.get("workspaces"))
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            Ok(mcp_tool_result(json!({ "workspaces": workspaces }), false))
        }
        "orion_list_agents" => {
            let (status, body) = get("/api/session");
            if status != 200 {
                return Ok(mcp_tool_result(body, true));
            }
            let agents = body
                .get("snapshot")
                .and_then(|snapshot| snapshot.get("agents"))
                .and_then(Value::as_array)
                .map(|agents| {
                    agents
                        .iter()
                        .map(|agent| {
                            mcp_pick_fields(
                                agent,
                                &[
                                    "pane_id",
                                    "workspace_id",
                                    "tab_id",
                                    "agent",
                                    "agent_kind",
                                    "agent_status",
                                    "focused",
                                    "model",
                                ],
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Ok(mcp_tool_result(json!({ "agents": agents }), false))
        }
        "orion_get_transcript" => {
            let Some(pane_id) = mcp_pane_id(arguments) else {
                return Err((
                    -32602,
                    "Invalid Params: orion_get_transcript requires pane_id (or agent_id/session_id).".to_string(),
                ));
            };
            let tail = arguments
                .get("tail")
                .or_else(|| arguments.get("tail_limit"))
                .or_else(|| arguments.get("limit"))
                .and_then(Value::as_u64)
                .unwrap_or(MCP_DEFAULT_TAIL)
                .clamp(1, MCP_MAX_TAIL) as usize;
            let path = format!(
                "/api/pane/conversation?pane_id={}",
                mcp_url_component(&pane_id)
            );
            let (status, body) = get(&path);
            if status != 200 {
                return Ok(mcp_tool_result(body, true));
            }
            let mut payload = if body.is_object() { body } else { json!({}) };
            let turns = payload
                .get("turns")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let total = turns.len();
            let kept: Vec<Value> = if total > tail {
                turns[total - tail..].to_vec()
            } else {
                turns
            };
            payload["turns"] = json!(kept);
            payload["pane_id"] = json!(pane_id);
            payload["tail_limit"] = json!(tail);
            payload["total_turns"] = json!(total);
            payload["truncated"] = json!(total > tail);
            // Cap the serialized payload: oldest turns (then the sent ledger)
            // drop first, and the answer says it was truncated.
            while serde_json::to_string(&payload)
                .map(|text| text.len())
                .unwrap_or(0)
                > MCP_MAX_TRANSCRIPT_BYTES
            {
                let dropped_turn = payload
                    .get_mut("turns")
                    .and_then(Value::as_array_mut)
                    .is_some_and(|turns| {
                        if turns.is_empty() {
                            false
                        } else {
                            turns.remove(0);
                            true
                        }
                    });
                if dropped_turn {
                    payload["truncated"] = json!(true);
                    continue;
                }
                if let Some(sent) = payload.get_mut("sent").and_then(Value::as_array_mut) {
                    if !sent.is_empty() {
                        sent.clear();
                        payload["truncated"] = json!(true);
                        continue;
                    }
                }
                break;
            }
            Ok(mcp_tool_result(payload, false))
        }
        "orion_list_devices" => {
            let (status, body) = get("/api/devices");
            if status != 200 {
                return Ok(mcp_tool_result(body, true));
            }
            // Defensive projection: label/role/paired/last-seen only, so no
            // token/hash material can ride along even if the route changes.
            let devices = body
                .get("devices")
                .and_then(Value::as_array)
                .map(|devices| {
                    devices
                        .iter()
                        .map(|device| {
                            let mut projected =
                                mcp_pick_fields(device, &["id", "label", "role", "last_seen_at"]);
                            if let Some(paired) = device.get("created_at") {
                                projected["paired_at"] = paired.clone();
                            } else if let Some(paired) = device.get("paired_at") {
                                projected["paired_at"] = paired.clone();
                            }
                            projected
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Ok(mcp_tool_result(json!({ "devices": devices }), false))
        }
        "orion_get_pane_usage" => {
            let Some(pane_id) = mcp_pane_id(arguments) else {
                return Err((
                    -32602,
                    "Invalid Params: orion_get_pane_usage requires pane_id (or agent_id/session_id).".to_string(),
                ));
            };
            let path = format!("/api/pane/usage?pane_id={}", mcp_url_component(&pane_id));
            let (status, body) = get(&path);
            Ok(mcp_tool_result(body, status != 200))
        }
        "orion_send_prompt" => {
            if let Some(refusal) = mcp_write_refusal(caller_role) {
                return Ok(refusal);
            }
            let Some(pane_id) = mcp_pane_id(arguments) else {
                return Err((
                    -32602,
                    "Invalid Params: orion_send_prompt requires pane_id (or agent_id/session_id)."
                        .to_string(),
                ));
            };
            let text = arguments
                .get("text")
                .or_else(|| arguments.get("prompt"))
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty());
            let Some(text) = text else {
                return Err((
                    -32602,
                    "Invalid Params: orion_send_prompt requires a non-empty text (or prompt)."
                        .to_string(),
                ));
            };
            let (status, body) = post(
                "/api/pane/message",
                &json!({ "pane_id": pane_id, "text": text }),
            );
            Ok(mcp_tool_result(body, status != 200))
        }
        "orion_start_agent" => {
            if let Some(refusal) = mcp_write_refusal(caller_role) {
                return Ok(refusal);
            }
            let workspace_id = arguments
                .get("workspace_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty());
            let Some(workspace_id) = workspace_id else {
                return Err((
                    -32602,
                    "Invalid Params: orion_start_agent requires workspace_id.".to_string(),
                ));
            };
            let Some(kind) = mcp_agent_kind(arguments) else {
                return Err((
                    -32602,
                    "Invalid Params: orion_start_agent requires a known agent kind in agent (or agent_kind/kind).".to_string(),
                ));
            };
            let mut agent = json!({ "kind": kind.wire_kind() });
            if let Some(label) = arguments
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|label| !label.is_empty())
            {
                agent["name"] = json!(label);
            }
            // Starts the agent in the existing workspace: the tab-create
            // route, not workspace-create (there is no such MCP tool).
            let (status, body) = post(
                "/api/tab/create",
                &json!({ "workspace_id": workspace_id, "agent": agent }),
            );
            Ok(mcp_tool_result(body, status != 200))
        }
        "orion_stop_agent" => {
            if let Some(refusal) = mcp_write_refusal(caller_role) {
                return Ok(refusal);
            }
            let Some(pane_id) = mcp_pane_id(arguments) else {
                return Err((
                    -32602,
                    "Invalid Params: orion_stop_agent requires pane_id (or agent_id/session_id)."
                        .to_string(),
                ));
            };
            // The destructive confirmation is an MCP-layer rule: without
            // confirm:true (-32602, like every other invalid-params refusal
            // here) the engine is never called.
            if arguments.get("confirm").and_then(Value::as_bool) != Some(true) {
                return Err((
                    -32602,
                    "Invalid Params: orion_stop_agent requires \"confirm\": true; the agent was not stopped.".to_string(),
                ));
            };
            // There is no interrupt-only engine route; pane/close is the
            // existing kill route (dropping the pane ends its process tree).
            let (status, body) = post("/api/pane/close", &json!({ "pane_id": pane_id }));
            if status != 200 {
                return Ok(mcp_tool_result(body, true));
            }
            Ok(mcp_tool_result(
                json!({ "ok": true, "pane_id": pane_id, "stopped": true }),
                false,
            ))
        }
        // Unknown tool: a JSON-RPC -32602 (invalid params), not a tool result.
        other => Err((-32602, format!("Invalid Params: unknown tool '{other}'."))),
    }
}

/// Dispatches one JSON-RPC object. A request without `id` is a notification
/// (for example `notifications/initialized`) and answers `None`.
fn mcp_dispatch_one(
    engine: &Engine,
    caller_role: &str,
    via: &str,
    request: &Value,
) -> Option<Value> {
    let Some(object) = request.as_object() else {
        return Some(mcp_error(
            Value::Null,
            -32600,
            "Invalid Request: expected a JSON-RPC object.",
        ));
    };
    let id = object.get("id")?.clone();
    let method = match object.get("method").and_then(Value::as_str) {
        Some(method) => method.to_string(),
        None => {
            return Some(mcp_error(
                id,
                -32600,
                "Invalid Request: method is required.",
            ))
        }
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    match method.as_str() {
        "initialize" => Some(mcp_result(id, mcp_initialize_result(&params))),
        "ping" => Some(mcp_result(id, json!({}))),
        "tools/list" => Some(mcp_result(id, json!({ "tools": mcp_tools_list() }))),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(mcp_error(
                    id,
                    -32602,
                    "Invalid Params: tools/call requires a tool name.",
                ));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if arguments != Value::Null && !arguments.is_object() {
                return Some(mcp_error(
                    id,
                    -32602,
                    "Invalid Params: tools/call arguments must be an object.",
                ));
            }
            let arguments = if arguments.is_null() {
                json!({})
            } else {
                arguments
            };
            match mcp_call_tool(engine, caller_role, via, name, &arguments) {
                Ok(result) => Some(mcp_result(id, result)),
                Err((code, message)) => Some(mcp_error(id, code, &message)),
            }
        }
        other => Some(mcp_error(
            id,
            -32601,
            &format!("Method not found: {other}."),
        )),
    }
}

/// Dispatches a single request or a JSON-RPC batch. The caller passes role/via
/// resolved once per HTTP request, so a batch never re-touches a device.
fn mcp_dispatch(engine: &Engine, caller_role: &str, via: &str, request: &Value) -> Option<Value> {
    if let Some(items) = request.as_array() {
        if items.is_empty() {
            return Some(mcp_error(
                Value::Null,
                -32600,
                "Invalid Request: empty batch.",
            ));
        }
        let responses: Vec<Value> = items
            .iter()
            .filter_map(|item| mcp_dispatch_one(engine, caller_role, via, item))
            .collect();
        if responses.is_empty() {
            None
        } else {
            Some(Value::Array(responses))
        }
    } else {
        mcp_dispatch_one(engine, caller_role, via, request)
    }
}

async fn mcp_get_handler(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    if unauthorized(&state, &headers, "/mcp") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "code": "unauthorized", "message": "token required" } })),
        )
            .into_response();
    }
    // MVP limitation: Streamable HTTP GET (server-initiated streams) is not
    // served; notifications ride POST responses and this endpoint is stateless.
    (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(mcp_error(
            Value::Null,
            -32601,
            "Method Not Allowed: GET /mcp is not supported in this POST-only MVP; send JSON-RPC requests with POST.",
        )),
    )
        .into_response()
}

async fn mcp_post_handler(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    if unauthorized(&state, &headers, "/mcp") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "code": "unauthorized", "message": "token required" } })),
        )
            .into_response();
    }
    // Resolve the caller (and its device touch) once per HTTP request, never
    // per JSON-RPC message in a batch.
    let (role, via) = resolve_caller(&state, &headers);
    let request: Value = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(mcp_error(Value::Null, -32700, "Parse error.")),
            )
                .into_response()
        }
    };
    match mcp_dispatch(&state.engine, &role, &via, &request) {
        // Single (or all-notification) request: 202 with no body, as for
        // `notifications/initialized`.
        None => StatusCode::ACCEPTED.into_response(),
        Some(answer) => (StatusCode::OK, Json(answer)).into_response(),
    }
}

async fn events_handler(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    if unauthorized(&state, &headers, "/api/machines/events") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "code": "unauthorized", "message": "token required" } })),
        )
            .into_response();
    }
    // The SSE stream is read-only; resolving the caller records last_seen.
    let _ = resolve_caller(&state, &headers);
    let (tx, rx) = mpsc::channel::<Value>(OUTBOUND_CAPACITY);
    let dead = Arc::new(AtomicBool::new(false));
    let (dead_tx, dead_rx) = std::sync::mpsc::channel::<()>();
    let sink = outbound_sink(tx, dead, dead_tx, OUTBOUND_SEND_TIMEOUT);
    let id = state.engine.connect(sink);
    let _reaper = spawn_reaper(
        dead_rx,
        state.engine.clone(),
        id.clone(),
        OUTBOUND_SEND_TIMEOUT,
    );
    let guard = ConnectionGuard {
        engine: state.engine.clone(),
        id,
    };
    let (status, machines) = state.engine.http("GET", "/api/machines", &Value::Null);
    debug_assert_eq!(status, 200);
    let initial = json!({
        "type": "machines",
        "machines": machines.get("machines").cloned().unwrap_or(Value::Array(Vec::new())),
    });

    // The guard stays in the stream state, so dropping the stream drops the connection.
    let stream = futures::stream::unfold(
        (guard, rx, true, Some(initial)),
        |(guard, mut rx, mut first, mut initial)| async move {
            if first {
                first = false;
                if let Some(frame) = initial.take() {
                    return Some((
                        Ok::<Event, Infallible>(Event::default().data(frame.to_string())),
                        (guard, rx, first, initial),
                    ));
                }
            }
            match rx.recv().await {
                Some(frame) => {
                    let event = json!({
                        "type": "machine-message",
                        "machine_id": "local",
                        "message": frame,
                    });
                    Some((
                        Ok::<Event, Infallible>(Event::default().data(event.to_string())),
                        (guard, rx, first, initial),
                    ))
                }
                None => None,
            }
        },
    );

    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    if unauthorized(&state, &headers, "/ws") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "code": "unauthorized", "message": "token required" } })),
        )
            .into_response();
    }
    // Resolving the caller touches the device (last_seen) once, at connect.
    // A watch device's connection is pinned to Observe below, so it can
    // subscribe and read but cannot drive input or mutating http frames.
    let (role, _) = resolve_caller(&state, &headers);
    let watch = role == "watch";
    ws.on_upgrade(move |socket| handle_socket(socket, state, watch))
        .into_response()
}

async fn handle_socket(socket: WebSocket, state: AppState, watch: bool) {
    let (tx, mut rx) = mpsc::channel::<Value>(OUTBOUND_CAPACITY);
    let dead = Arc::new(AtomicBool::new(false));
    let (dead_tx, dead_rx) = std::sync::mpsc::channel::<()>();
    let sink = outbound_sink(tx, dead, dead_tx, OUTBOUND_SEND_TIMEOUT);
    let connection = state.engine.connect(sink);
    if watch {
        state.engine.lock_connection_observe(&connection);
    }
    let _reaper = spawn_reaper(
        dead_rx,
        state.engine.clone(),
        connection.clone(),
        OUTBOUND_SEND_TIMEOUT,
    );
    state
        .engine
        .send_to(&connection, state.engine.snapshot_frame());

    let (mut sender, mut receiver) = socket.split();
    loop {
        tokio::select! {
            incoming = receiver.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(request) = serde_json::from_str::<Value>(&text) else {
                            continue;
                        };
                        match state.engine.dispatch_from(Some(&connection), &request) {
                            Ok(Some(answer)) => state.engine.send_to(&connection, answer),
                            Ok(None) => {}
                            Err(message) => state.engine.send_to(
                                &connection,
                                json!({ "type": "error", "code": "bad_request", "message": message }),
                            ),
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            frame = rx.recv() => {
                match frame {
                    Some(frame) => {
                        if sender.send(Message::Text(frame.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        }
    }

    state.engine.disconnect(&connection);
}

fn _unused(_: Infallible) {}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    fn scratch_store(tag: &str) -> Store {
        let dir = std::env::temp_dir().join(format!(
            "orion-serve-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        Store::at(dir)
    }

    fn pair_device(engine: &Engine, role: &str) -> String {
        let (_, issued) = engine.http("POST", "/api/devices/pair/start", &Value::Null);
        let code = issued["code"].as_str().expect("code");
        let (_, paired) = engine.http(
            "POST",
            "/api/devices/pair",
            &json!({ "code": code, "label": "Phone", "role": role }),
        );
        paired["token"].as_str().expect("token").to_string()
    }

    fn mcp_call(engine: &Engine, role: &str, via: &str, name: &str, arguments: Value) -> Value {
        let request = json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        });
        mcp_dispatch_one(engine, role, via, &request).expect("a tools/call answers")
    }

    fn mcp_call_text(answer: &Value) -> Value {
        let text = answer["result"]["content"][0]["text"]
            .as_str()
            .expect("text content");
        serde_json::from_str(text).expect("tool payload is JSON text")
    }

    #[test]
    fn mcp_initialize_negotiates_and_names_the_server() {
        let engine = Engine::with_store(scratch_store("mcp-init"));
        let mut request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } },
        });
        let answer = mcp_dispatch_one(&engine, "watch", "device", &request).expect("answers");
        assert_eq!(answer["id"], 1);
        assert_eq!(
            answer["result"]["protocolVersion"], "2025-03-26",
            "supported version echoes"
        );
        assert_eq!(answer["result"]["serverInfo"]["name"], "orion");
        assert!(answer["result"]["serverInfo"]["version"]
            .as_str()
            .is_some_and(|v| !v.is_empty()));
        assert!(answer["result"]["capabilities"]["tools"].is_object());

        request["params"]["protocolVersion"] = json!("1999-01-01");
        let answer = mcp_dispatch_one(&engine, "watch", "device", &request).expect("answers");
        assert_eq!(
            answer["result"]["protocolVersion"], MCP_LATEST_PROTOCOL_VERSION,
            "an unsupported version gets the newest supported one"
        );
    }

    #[test]
    fn mcp_tools_list_marks_reads_readonly_and_writes_explicitly() {
        let engine = Engine::with_store(scratch_store("mcp-tools"));
        let request = json!({ "jsonrpc": "2.0", "id": "list-1", "method": "tools/list" });
        let answer = mcp_dispatch_one(&engine, "drive", "owner", &request).expect("answers");
        assert_eq!(answer["id"], "list-1");
        let tools = answer["result"]["tools"].as_array().expect("tools");
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert_eq!(
            names,
            [
                "orion_health",
                "orion_list_workspaces",
                "orion_list_agents",
                "orion_get_transcript",
                "orion_list_devices",
                "orion_get_pane_usage",
                "orion_send_prompt",
                "orion_start_agent",
                "orion_stop_agent"
            ]
        );
        // No create-workspace/close-pane tool rides along with the writes.
        assert!(!names.contains(&"orion_create_workspace"), "{names:?}");
        assert!(!names.contains(&"orion_close_pane"), "{names:?}");
        for tool in tools {
            let annotations = &tool["annotations"];
            let name = tool["name"].as_str().expect("tool name");
            if matches!(name, "orion_send_prompt" | "orion_start_agent") {
                assert_eq!(annotations["readOnlyHint"], false, "{tool}");
                assert_eq!(annotations["destructiveHint"], false, "{tool}");
                assert_eq!(annotations["idempotentHint"], false, "{tool}");
            } else if name == "orion_stop_agent" {
                assert_eq!(annotations["readOnlyHint"], false, "{tool}");
                assert_eq!(annotations["destructiveHint"], true, "{tool}");
                assert_eq!(annotations["idempotentHint"], false, "{tool}");
                // The confirmation rule is visible in the schema a client reads.
                let required = tool["inputSchema"]["required"]
                    .as_array()
                    .expect("required fields");
                assert!(
                    required.iter().any(|field| field == "confirm"),
                    "stop requires confirm: {tool}"
                );
                assert_eq!(
                    tool["inputSchema"]["properties"]["confirm"]["type"],
                    "boolean"
                );
            } else {
                assert_eq!(annotations["readOnlyHint"], true, "{tool}");
                assert_eq!(annotations["destructiveHint"], false, "{tool}");
                assert_eq!(annotations["idempotentHint"], true, "{tool}");
            }
            assert!(tool["inputSchema"].is_object(), "{tool}");
        }
    }

    #[test]
    fn mcp_write_tools_refuse_watch_callers_before_engine() {
        let engine = Engine::with_store(scratch_store("mcp-write-watch"));
        for (name, arguments) in [
            (
                "orion_send_prompt",
                json!({ "pane_id": "missing", "text": "hi" }),
            ),
            (
                "orion_start_agent",
                json!({ "workspace_id": "missing", "agent": "claude" }),
            ),
            (
                "orion_stop_agent",
                json!({ "pane_id": "missing", "confirm": true }),
            ),
        ] {
            let answer = mcp_call(&engine, "watch", "device", name, arguments);
            assert_eq!(answer["result"]["isError"], true, "{name}: {answer}");
            let payload = mcp_call_text(&answer);
            assert_eq!(payload["error"]["code"], "forbidden", "{name}: {payload}");
            assert!(
                payload["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("watch")),
                "{name}: {payload}"
            );
            assert!(answer.get("error").is_none(), "{name}: {answer}");
        }
    }

    #[test]
    fn mcp_write_tools_validate_arguments_before_engine() {
        let engine = Engine::with_store(scratch_store("mcp-write-params"));
        // Unknown and shell agent kinds are -32602 before any engine call
        // (an engine call would answer a 404 workspace tool error instead).
        for arguments in [
            json!({ "workspace_id": "missing", "agent": "bogus-kind" }),
            json!({ "workspace_id": "missing", "agent": "pwsh" }),
            json!({ "agent": "claude" }),
        ] {
            let answer = mcp_call(&engine, "drive", "owner", "orion_start_agent", arguments);
            assert_eq!(answer["error"]["code"], -32602, "{answer}");
        }
        // Empty/missing prompt text and a missing pane are -32602 too.
        for arguments in [
            json!({ "pane_id": "missing", "text": "   " }),
            json!({ "pane_id": "missing" }),
            json!({ "text": "hi" }),
        ] {
            let answer = mcp_call(&engine, "drive", "owner", "orion_send_prompt", arguments);
            assert_eq!(answer["error"]["code"], -32602, "{answer}");
        }
    }

    #[test]
    fn mcp_stop_agent_requires_confirm_true_before_engine() {
        let engine = Engine::with_store(scratch_store("mcp-stop-confirm"));
        // Missing/false confirm is a JSON-RPC -32602 (the documented choice);
        // had the engine run, an unknown pane would be a tool-error 404.
        for arguments in [
            json!({ "pane_id": "missing" }),
            json!({ "pane_id": "missing", "confirm": false }),
        ] {
            let answer = mcp_call(&engine, "drive", "owner", "orion_stop_agent", arguments);
            assert_eq!(answer["error"]["code"], -32602, "{answer}");
        }
        // With confirm:true the stop reaches the engine, which answers its
        // own 404 pane-not-found as a tool-result error for this fake pane.
        let answer = mcp_call(
            &engine,
            "drive",
            "owner",
            "orion_stop_agent",
            json!({ "pane_id": "missing", "confirm": true }),
        );
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        assert!(answer.get("error").is_none(), "{answer}");
        let payload = mcp_call_text(&answer);
        assert_eq!(payload["error"]["code"], "pane_not_found", "{payload}");
    }

    #[test]
    fn mcp_unknown_tool_and_method_are_json_rpc_errors() {
        let engine = Engine::with_store(scratch_store("mcp-unknown"));
        // Unknown tool: JSON-RPC -32602 (documented choice, not a tool result).
        let answer = mcp_call(
            &engine,
            "watch",
            "device",
            "orion_kill_everything",
            json!({}),
        );
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
        // Missing required tool argument is also -32602.
        let answer = mcp_call(
            &engine,
            "watch",
            "device",
            "orion_get_transcript",
            json!({}),
        );
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
        // Unknown method: -32601.
        let request = json!({ "jsonrpc": "2.0", "id": 9, "method": "resources/list" });
        let answer = mcp_dispatch_one(&engine, "watch", "device", &request).expect("answers");
        assert_eq!(answer["error"]["code"], -32601, "{answer}");
        // Ping answers an empty result.
        let request = json!({ "jsonrpc": "2.0", "id": 10, "method": "ping" });
        let answer = mcp_dispatch_one(&engine, "watch", "device", &request).expect("answers");
        assert_eq!(answer["result"], json!({}));
    }

    #[test]
    fn mcp_notifications_answer_nothing_and_batches_skip_them() {
        let engine = Engine::with_store(scratch_store("mcp-notify"));
        let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(
            mcp_dispatch_one(&engine, "watch", "device", &notification).is_none(),
            "a notification has no response (the HTTP layer answers 202)"
        );
        let batch = json!([
            { "jsonrpc": "2.0", "method": "notifications/initialized" },
            { "jsonrpc": "2.0", "id": 3, "method": "ping" },
        ]);
        let answer = mcp_dispatch(&engine, "watch", "device", &batch).expect("batch answers");
        let items = answer.as_array().expect("batch array");
        assert_eq!(items.len(), 1, "the notification rides no response");
        assert_eq!(items[0]["id"], 3);
        // An all-notification batch is still just a 202 at the HTTP layer.
        let batch = json!([{ "jsonrpc": "2.0", "method": "notifications/initialized" }]);
        assert!(mcp_dispatch(&engine, "watch", "device", &batch).is_none());
    }

    #[test]
    fn mcp_tools_report_the_resolved_caller_and_hide_device_secrets() {
        let engine = Engine::with_store(scratch_store("mcp-caller"));
        let watch_token = pair_device(&engine, "watch");

        let health = mcp_call_text(&mcp_call(
            &engine,
            "watch",
            "device",
            "orion_health",
            json!({}),
        ));
        assert_eq!(
            health["auth"]["role"], "watch",
            "health names the caller: {health}"
        );
        assert_eq!(health["auth"]["via"], "device");

        let owner_health = mcp_call_text(&mcp_call(
            &engine,
            "drive",
            "owner",
            "orion_health",
            json!({}),
        ));
        assert_eq!(owner_health["auth"]["role"], "drive");
        assert_eq!(owner_health["auth"]["via"], "owner");

        let devices = mcp_call_text(&mcp_call(
            &engine,
            "watch",
            "device",
            "orion_list_devices",
            json!({}),
        ));
        let listed = devices["devices"].as_array().expect("devices");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["label"], "Phone");
        assert_eq!(listed[0]["role"], "watch");
        assert!(
            listed[0]["paired_at"].as_str().is_some(),
            "paired time rides along"
        );
        assert!(listed[0]["last_seen_at"].is_string());
        let rendered = devices.to_string();
        assert!(!rendered.contains(&watch_token), "no token material leaks");
        assert!(!rendered.contains("token_hash"), "no hash material leaks");

        // An unknown pane is a tool-result error, not a JSON-RPC failure.
        let answer = mcp_call(
            &engine,
            "watch",
            "device",
            "orion_get_transcript",
            json!({ "pane_id": "missing-pane" }),
        );
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        assert!(answer.get("error").is_none(), "{answer}");

        for name in ["orion_list_workspaces", "orion_list_agents"] {
            let answer = mcp_call(&engine, "watch", "device", name, json!({}));
            assert_eq!(answer["result"]["isError"], false, "{name}: {answer}");
        }
    }

    #[test]
    fn resolve_caller_classifies_owner_devices_and_local() {
        use axum::http::{HeaderMap, HeaderValue};
        let engine = Engine::with_store(scratch_store("caller-role"));
        let pair = |role: &str| {
            let (_, issued) = engine.http("POST", "/api/devices/pair/start", &Value::Null);
            let code = issued["code"].as_str().expect("code");
            let (_, paired) = engine.http(
                "POST",
                "/api/devices/pair",
                &json!({ "code": code, "label": "Phone", "role": role }),
            );
            paired["token"].as_str().expect("token").to_string()
        };
        let watch = pair("watch");
        let drive = pair("drive");
        let bearer = |token: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(
                "authorization",
                HeaderValue::from_str(&format!("Bearer {token}")).expect("header"),
            );
            headers
        };

        let state = AppState {
            engine: engine.clone(),
            token: "owner-secret".to_string(),
        };
        assert_eq!(
            resolve_caller(&state, &bearer("owner-secret")),
            ("drive".to_string(), "owner".to_string()),
            "the shared owner token keeps drive access"
        );
        assert_eq!(
            resolve_caller(&state, &bearer(&watch)),
            ("watch".to_string(), "device".to_string())
        );
        assert_eq!(
            resolve_caller(&state, &bearer(&drive)),
            ("drive".to_string(), "device".to_string())
        );
        assert_eq!(
            resolve_caller(&state, &HeaderMap::new()),
            ("drive".to_string(), "local".to_string()),
            "no credential falls back to the historical local answer"
        );

        let open = AppState {
            engine,
            token: String::new(),
        };
        assert_eq!(
            resolve_caller(&open, &HeaderMap::new()),
            ("drive".to_string(), "local".to_string())
        );
    }

    #[test]
    fn daemon_args_accept_a_session_and_default_to_none() {
        let parsed = parse_daemon_args(&[
            "--state-dir".to_string(),
            r"C:\Data Dir".to_string(),
            "--session".to_string(),
            "work".to_string(),
        ])
        .expect("the daemon flags parse");
        assert_eq!(parsed.state_dir, Some(PathBuf::from(r"C:\Data Dir")));
        assert_eq!(parsed.session.as_deref(), Some("work"));

        let parsed = parse_daemon_args(&[]).expect("no flags parse");
        assert_eq!(parsed.session, None);
    }

    #[test]
    fn service_args_parse_the_three_verbs_and_flags() {
        let parsed = parse_service_args(&[
            "install".to_string(),
            "--state-dir".to_string(),
            r"C:\Data Dir".to_string(),
            "--session".to_string(),
            "work".to_string(),
            "--start".to_string(),
        ])
        .expect("the install flags parse");
        assert_eq!(parsed.verb, ServiceVerb::Install);
        assert_eq!(parsed.state_dir, Some(PathBuf::from(r"C:\Data Dir")));
        assert_eq!(parsed.session.as_deref(), Some("work"));
        assert!(parsed.start);

        let parsed = parse_service_args(&["status".to_string()]).expect("a bare verb parses");
        assert_eq!(parsed.verb, ServiceVerb::Status);
        assert_eq!(parsed.state_dir, None);
        assert_eq!(parsed.session, None);
        assert!(!parsed.start);

        let parsed = parse_service_args(&["uninstall".to_string()]).expect("a bare verb parses");
        assert_eq!(parsed.verb, ServiceVerb::Uninstall);
    }

    #[test]
    fn a_stalled_remote_client_is_disconnected_after_the_threshold() {
        let engine = Engine::with_store(scratch_store("slow-remote"));
        let (out_tx, mut out_rx) = mpsc::channel::<Value>(1);
        let dead = Arc::new(AtomicBool::new(false));
        let (dead_tx, dead_rx) = std::sync::mpsc::channel::<()>();
        let timeout = Duration::from_millis(50);
        let sink = outbound_sink(out_tx, Arc::clone(&dead), dead_tx, timeout);
        let conn_id = engine.connect(sink);
        let reaper = spawn_reaper(dead_rx, engine.clone(), conn_id.clone(), timeout);

        // A second connection that keeps up must be unaffected.
        let received = Arc::new(Mutex::new(Vec::new()));
        let sink_received = Arc::clone(&received);
        let other_id = engine.connect(Arc::new(move |frame| {
            sink_received.lock().push(frame);
        }));

        // Fill the queue (capacity 1), then overflow it: the second push
        // blocks for `timeout`, marks the connection dead, and notifies the reaper.
        engine.send_to(&conn_id, json!({ "type": "pty-data", "data": "a" }));
        engine.send_to(&conn_id, json!({ "type": "pty-data", "data": "b" }));
        assert!(
            dead.load(Ordering::SeqCst),
            "the stalled sink must be marked dead"
        );

        // The reaper disconnects the stalled connection.
        reaper.join().expect("the reaper finishes");

        // The engine keeps serving after the stalled client is dropped.
        let (status, _) = engine.http("GET", "/api/health", &Value::Null);
        assert_eq!(
            status, 200,
            "the engine keeps serving after a stalled client is dropped"
        );

        // The other connection is unaffected.
        engine.send_to(&other_id, json!({ "type": "pty-data", "data": "c" }));
        assert_eq!(received.lock().len(), 1);

        // The stalled connection is forgotten: send_to is a no-op and no
        // further frames reach its queue.
        engine.send_to(&conn_id, json!({ "type": "pty-data", "data": "d" }));
        let mut queued = Vec::new();
        while let Ok(frame) = out_rx.try_recv() {
            queued.push(frame);
        }
        assert_eq!(
            queued.len(),
            1,
            "no further frames reach the stalled connection"
        );
        assert_eq!(queued[0]["data"], "a");
    }
}
