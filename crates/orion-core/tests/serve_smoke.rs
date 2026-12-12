//! `orion serve` must start an Engine-backed server on an ephemeral port without seeding a
//! workspace. This is the hook the conformance harness spawns.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::Value;

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_server() -> Server {
    start_server_with_env(&[])
}

fn start_server_with_env(extra_env: &[(&str, &str)]) -> Server {
    let dir = std::env::temp_dir().join(format!("orion-serve-{}", uuid::Uuid::new_v4()));
    let state = dir.join("state");
    std::fs::create_dir_all(&state).expect("state dir");

    let mut command = Command::new(env!("CARGO_BIN_EXE_orion"));
    command
        .args(["serve", "--host", "127.0.0.1", "--port", "0", "--state-dir"])
        .arg(&state)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    for (key, value) in extra_env {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("orion starts");

    let stdout = child.stdout.take().expect("stdout is piped");
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if sender.send(line).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    let ready: Value = loop {
        let timeout = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(timeout) {
            Ok(Ok(line)) => {
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    if value.get("event").and_then(Value::as_str) == Some("ready") {
                        break value;
                    }
                }
            }
            Ok(Err(error)) => panic!("server stdout: {error}"),
            Err(RecvTimeoutError::Timeout) => {
                let _ = child.kill();
                panic!("orion serve did not print a ready line within 30s");
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = child.kill();
                panic!("orion serve exited before becoming ready");
            }
        }
    };

    Server {
        child,
        port: ready["port"].as_u64().expect("port") as u16,
    }
}

fn get(path: &str, port: u16) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects to the server");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .expect("writes the request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("reads the response");
    response
}

fn request_with_token(
    method: &str,
    path: &str,
    port: u16,
    token: Option<&str>,
    body: &str,
) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects to the server");
    let auth = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    // An empty body with a JSON content type is a 400 before the handler;
    // bodyless requests (GETs) omit the body headers entirely.
    let body_headers = if body.is_empty() {
        String::new()
    } else {
        format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )
    };
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{body_headers}{auth}\r\n{body}"
    )
    .expect("writes the request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("reads the response");
    response
}

fn json_body(response: &str) -> Value {
    let (_, body) = response
        .split_once("\r\n\r\n")
        .expect("http head/body split");
    serde_json::from_str(body.trim()).unwrap_or(Value::Null)
}

fn status_line(response: &str) -> u16 {
    response
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .unwrap_or(0)
}

fn ws_handshake(path: &str, port: u16, extra_headers: &str) -> String {
    use std::io::Read;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects to the server");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{extra_headers}\r\n"
    )
    .expect("writes the request");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut buf = [0u8; 4096];
    let mut response = String::new();
    while Instant::now() < deadline {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                response.push_str(&String::from_utf8_lossy(&buf[..n]));
                // Once the upgrade head (or an error status) arrives there is
                // nothing more to wait for: the socket stays open by design.
                if response.contains("101") || response.contains("401") {
                    return response;
                }
            }
            Err(_) => break,
        }
    }
    response
}

#[test]
fn serve_answers_bridge_health_on_port_zero() {
    let server = start_server();
    let response = get("/api/health?scope=bridge", server.port);
    assert!(
        response.contains("\"authenticated\":true") && response.contains("bridge_protocol"),
        "unexpected health response: {response}"
    );

    let response = get("/api/machines", server.port);
    assert!(
        response.contains("\"id\":\"local\""),
        "unexpected machines response: {response}"
    );

    // Without a token the gateway is open on loopback, like the desktop shell.
    let response = ws_handshake("/ws", server.port, "");
    assert!(
        response.contains("101") || response.contains("Switching Protocols"),
        "ws should upgrade without a token when no token is set: {response}"
    );
}

#[test]
fn serve_rejects_unauthenticated_ws_and_api_when_token_is_set() {
    let server = start_server_with_env(&[("ORION_TOKEN", "secret-token")]);

    // The public health route stays open; everything else needs the token.
    let response = get("/api/health?scope=bridge", server.port);
    assert!(
        response.contains("200") || response.contains("\"ok\":true"),
        "health should stay open: {response}"
    );

    let response = get("/api/pane/read?pane_id=x", server.port);
    assert!(
        response.contains("401"),
        "api without a token must be 401: {response}"
    );

    // The WebSocket upgrade must not be granted without credentials.
    let response = ws_handshake("/ws", server.port, "");
    assert!(
        response.contains("401"),
        "ws without a token must be 401: {response}"
    );

    // With the bearer token the upgrade is granted.
    let response = ws_handshake("/ws", server.port, "Authorization: Bearer secret-token\r\n");
    assert!(
        response.contains("101") || response.contains("Switching Protocols"),
        "ws with a token should upgrade: {response}"
    );
}

#[test]
fn serve_enforces_watch_read_only_and_owner_drive_access() {
    let server = start_server_with_env(&[("ORION_TOKEN", "owner-secret")]);
    let owner = Some("owner-secret");

    // The owner starts a pairing and the (unauthenticated) device exchanges
    // the code for a watch token, exactly like the real pairing flow.
    let response = request_with_token(
        "POST",
        "/api/devices/pair/start",
        server.port,
        owner,
        "null",
    );
    assert_eq!(status_line(&response), 200, "pair/start: {response}");
    let code = json_body(&response)["code"]
        .as_str()
        .expect("pairing code")
        .to_string();
    let exchange = format!(r#"{{"code":"{code}","label":"Phone","role":"watch"}}"#);
    let response = request_with_token("POST", "/api/devices/pair", server.port, None, &exchange);
    assert_eq!(status_line(&response), 200, "pair exchange: {response}");
    let watch_token = json_body(&response)["token"]
        .as_str()
        .expect("watch token")
        .to_string();

    // Watch reads and health names its role.
    let response = request_with_token("GET", "/api/session", server.port, Some(&watch_token), "");
    assert_eq!(status_line(&response), 200, "watch may read: {response}");
    let response = request_with_token("GET", "/api/health", server.port, Some(&watch_token), "");
    let health = json_body(&response);
    assert_eq!(health["auth"]["role"], "watch", "health: {health}");
    assert_eq!(health["auth"]["via"], "device");

    // Watch mutations are 403; the owner token still drives.
    let response = request_with_token(
        "POST",
        "/api/pane/message",
        server.port,
        Some(&watch_token),
        r#"{"pane_id":"missing","text":"hi"}"#,
    );
    assert_eq!(
        status_line(&response),
        403,
        "watch mutation refused: {response}"
    );
    let response = request_with_token(
        "PUT",
        "/api/preferences",
        server.port,
        owner,
        r#"{"settings":{"theme":"dark"}}"#,
    );
    assert_eq!(
        status_line(&response),
        200,
        "owner still writes: {response}"
    );

    // A watch token may still open the read-only WebSocket subscription.
    let response = ws_handshake(
        "/ws",
        server.port,
        &format!("Authorization: Bearer {watch_token}\r\n"),
    );
    assert!(
        response.contains("101") || response.contains("Switching Protocols"),
        "watch ws subscribes: {response}"
    );
}

#[test]
fn serve_mcp_readonly_tools_behind_the_device_token_gate() {
    let server = start_server_with_env(&[("ORION_TOKEN", "owner-secret")]);
    let owner = Some("owner-secret");

    // Pair a watch device as the owner, exactly like the real pairing flow.
    let response = request_with_token(
        "POST",
        "/api/devices/pair/start",
        server.port,
        owner,
        "null",
    );
    assert_eq!(status_line(&response), 200, "pair/start: {response}");
    let code = json_body(&response)["code"]
        .as_str()
        .expect("pairing code")
        .to_string();
    let exchange = format!(r#"{{"code":"{code}","label":"Phone","role":"watch"}}"#);
    let response = request_with_token("POST", "/api/devices/pair", server.port, None, &exchange);
    assert_eq!(status_line(&response), 200, "pair exchange: {response}");
    let watch_token = json_body(&response)["token"]
        .as_str()
        .expect("watch token")
        .to_string();
    let watch = Some(watch_token.as_str());

    let rpc = |token: Option<&str>, request: &Value| -> String {
        request_with_token("POST", "/mcp", server.port, token, &request.to_string())
    };

    // initialize negotiates the protocol version and names the server.
    let initialize = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "serve-smoke", "version": "0" }
        }
    });
    let response = rpc(watch, &initialize);
    assert_eq!(status_line(&response), 200, "initialize: {response}");
    let answer = json_body(&response);
    assert_eq!(
        answer["result"]["protocolVersion"], "2025-06-18",
        "{answer}"
    );
    assert_eq!(answer["result"]["serverInfo"]["name"], "orion", "{answer}");

    // notifications/initialized is a 202 with no body.
    let notification =
        serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let response = rpc(watch, &notification);
    assert_eq!(
        status_line(&response),
        202,
        "initialized notification: {response}"
    );
    let (_, body) = response.split_once("\r\n\r\n").expect("http split");
    assert!(
        body.trim().is_empty(),
        "a notification answers no body: {response}"
    );

    // tools/list offers only read-only tools, even to a watch device.
    let list = serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    let response = rpc(watch, &list);
    assert_eq!(status_line(&response), 200, "tools/list: {response}");
    let answer = json_body(&response);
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
            "orion_get_pane_usage"
        ]
    );
    for tool in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{tool}");
        assert_eq!(tool["annotations"]["destructiveHint"], false, "{tool}");
        assert_eq!(tool["annotations"]["idempotentHint"], true, "{tool}");
    }

    // orion_health reports the resolved caller: watch via device.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": { "name": "orion_health", "arguments": {} }
    });
    let response = rpc(watch, &call);
    assert_eq!(status_line(&response), 200, "orion_health: {response}");
    let answer = json_body(&response);
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    let health: Value = serde_json::from_str(text).expect("health payload");
    assert_eq!(health["auth"]["role"], "watch", "{health}");
    assert_eq!(health["auth"]["via"], "device", "{health}");

    // orion_list_devices works and carries no token/hash material.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": { "name": "orion_list_devices", "arguments": {} }
    });
    let response = rpc(watch, &call);
    assert_eq!(
        status_line(&response),
        200,
        "orion_list_devices: {response}"
    );
    let answer = json_body(&response);
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    let devices: Value = serde_json::from_str(text).expect("devices payload");
    assert_eq!(devices["devices"][0]["label"], "Phone", "{devices}");
    assert_eq!(devices["devices"][0]["role"], "watch", "{devices}");
    assert!(
        !text.contains(&watch_token),
        "no token material leaks: {devices}"
    );
    assert!(
        !text.contains("token_hash"),
        "no hash material leaks: {devices}"
    );

    // GET /mcp is the documented POST-only MVP limitation: 405 + JSON-RPC error.
    let response = request_with_token("GET", "/mcp", server.port, watch, "");
    assert_eq!(status_line(&response), 405, "GET /mcp: {response}");
    let answer = json_body(&response);
    assert!(
        answer["error"]["code"].is_number(),
        "JSON-RPC error rides the 405: {answer}"
    );

    // With the gate on, no credential is 401 — exactly like the /api routes.
    let response = rpc(None, &initialize);
    assert_eq!(
        status_line(&response),
        401,
        "no credential on /mcp: {response}"
    );
    let response = rpc(Some("not-a-real-token"), &initialize);
    assert_eq!(
        status_line(&response),
        401,
        "bad credential on /mcp: {response}"
    );
}
