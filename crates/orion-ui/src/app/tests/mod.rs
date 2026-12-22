//! The shell's tests, split by concern. The shared fixtures live here and each
//! suite reaches them with `use super::*;`.

use super::*;

use orion_core::runtime::{PaneHandle, PROTOCOL_VERSION};
use orion_core::FrameSink;
use serde_json::{json, Value};
use std::sync::Mutex;

mod columns;
mod keybindings;
mod runtime_discovery;
mod status_bar;
mod tabs;
mod terminal;
mod usage_format;

/// A runtime that answers the shell's local reads and the transcript poll.
pub(crate) struct ShellFixture {
    snapshot: Value,
    machines: Value,
    machines_status: u16,
    conversation: Value,
    git_status: Value,
    calls: Arc<Mutex<Vec<(String, String)>>>,
    /// The `settings` object `GET /api/preferences` answers with, so a shell
    /// opened around the fixture reads chosen preferences rather than disk.
    settings: Value,
    /// The one live pane handle this fixture exposes, when a caller asks one
    /// to attach. Default `None` keeps the shell's placeholder views.
    pane: Option<Arc<dyn PaneHandle>>,
    /// Optional answers for the richer surfaces (Review, Source Control and
    /// Changes). Left `Null` they answer exactly as before, so a test that
    /// never asks for them sees no change.
    diff_files: Value,
    diff_file_patch: Value,
    directories: Value,
    git_history: Value,
    git_compare: Value,
    git_pr: Value,
}

impl ShellFixture {
    pub(crate) fn new() -> Self {
        Self {
            snapshot: shell_snapshot(),
            machines: one_host(),
            machines_status: 200,
            conversation: tool_conversation(),
            git_status: git_status_payload(json!([])),
            calls: Arc::new(Mutex::new(Vec::new())),
            settings: json!({}),
            pane: None,
            diff_files: Value::Null,
            diff_file_patch: Value::Null,
            directories: Value::Null,
            git_history: Value::Null,
            git_compare: Value::Null,
            git_pr: Value::Null,
        }
    }

    /// Answer `GET /api/preferences` with `settings` as the saved document's
    /// `settings` object.
    pub(crate) fn with_settings(mut self, settings: Value) -> Self {
        self.settings = settings;
        self
    }

    /// Answer `GET /api/session` with `snapshot`.
    pub(crate) fn with_snapshot(mut self, snapshot: Value) -> Self {
        self.snapshot = snapshot;
        self
    }

    /// Answer `GET /api/pane/conversation` with `conversation`.
    pub(crate) fn with_conversation(mut self, conversation: Value) -> Self {
        self.conversation = conversation;
        self
    }

    /// Expose a live pane handle for `pane_id`, so the shell attaches it.
    pub(crate) fn with_attached_pane(mut self, pane_id: &str) -> Self {
        self.pane = Some(Arc::new(FixturePane::new(pane_id)));
        self
    }

    /// Expose a live pane handle that also pushes `output` through the attach
    /// sink, as a real PTY reader would. Each entry is one `pty-data` chunk.
    pub(crate) fn with_attached_pane_output(mut self, pane_id: &str, output: Vec<String>) -> Self {
        self.pane = Some(Arc::new(FixturePane::with_output(pane_id, output)));
        self
    }

    /// Answer `GET /api/workspace/diff/files` with `files`.
    pub(crate) fn with_diff_files(mut self, files: Value) -> Self {
        self.diff_files = files;
        self
    }

    /// Answer `GET /api/workspace/diff/file` with `patch`.
    pub(crate) fn with_diff_file_patch(mut self, patch: Value) -> Self {
        self.diff_file_patch = patch;
        self
    }

    /// Answer `GET /api/workspace/directories` with `listing`.
    pub(crate) fn with_directories(mut self, listing: Value) -> Self {
        self.directories = listing;
        self
    }

    /// Answer `GET /api/git/status` with `status`.
    pub(crate) fn with_git_status(mut self, status: Value) -> Self {
        self.git_status = status;
        self
    }

    /// Answer `GET /api/git/history` with `history`.
    pub(crate) fn with_git_history(mut self, history: Value) -> Self {
        self.git_history = history;
        self
    }

    /// Answer `GET /api/git/compare` with `compare`.
    pub(crate) fn with_git_compare(mut self, compare: Value) -> Self {
        self.git_compare = compare;
        self
    }

    /// Answer `GET /api/git/pr` with `pr`.
    pub(crate) fn with_git_pr(mut self, pr: Value) -> Self {
        self.git_pr = pr;
        self
    }
}

impl Runtime for ShellFixture {
    fn identity(&self) -> Value {
        json!({ "version": "fixture", "protocol": PROTOCOL_VERSION })
    }

    fn http(&self, method: &str, path: &str, _body: &Value) -> (u16, Value) {
        self.calls
            .lock()
            .expect("calls lock")
            .push((method.to_string(), path.to_string()));
        if method == "GET" && path == "/api/session" {
            return (200, json!({ "snapshot": self.snapshot }));
        }
        if method == "GET" && path == "/api/machines" {
            return (self.machines_status, self.machines.clone());
        }
        if method == "GET" && path == "/api/preferences" {
            return (200, json!({ "settings": self.settings.clone() }));
        }
        if method == "GET" && path.starts_with("/api/pane/conversation") {
            return (200, self.conversation.clone());
        }
        if method == "GET" && path.starts_with("/api/git/status") {
            return (200, self.git_status.clone());
        }
        if method == "GET" && path.starts_with("/api/git/history") {
            return (200, self.git_history.clone());
        }
        if method == "GET" && path.starts_with("/api/git/compare") {
            return (200, self.git_compare.clone());
        }
        if method == "GET" && path.starts_with("/api/git/pr") {
            return (200, self.git_pr.clone());
        }
        // `/files` is a prefix of `/file`, so the longer route is matched first.
        if method == "GET" && path.starts_with("/api/workspace/diff/files") {
            return (200, self.diff_files.clone());
        }
        if method == "GET" && path.starts_with("/api/workspace/diff/file") {
            return (200, self.diff_file_patch.clone());
        }
        if method == "GET" && path.starts_with("/api/workspace/directories") {
            return (200, self.directories.clone());
        }
        (200, Value::Null)
    }

    fn pane_by_id(&self, pane_id: &str) -> Option<Arc<dyn PaneHandle>> {
        self.pane
            .as_ref()
            .filter(|pane| pane.id() == pane_id)
            .map(Arc::clone)
    }

    fn connect(&self, _sink: FrameSink) -> String {
        "fixture".to_string()
    }

    fn send_to(&self, _connection: &str, _frame: Value) {}

    fn disconnect(&self, _connection: &str) {}

    fn dispatch_from(
        &self,
        _connection: Option<&str>,
        _request: &Value,
    ) -> std::result::Result<Option<Value>, String> {
        Ok(None)
    }

    fn snapshot_value(&self) -> Value {
        self.snapshot.clone()
    }

    fn restore(&self) {}
}

/// A fixture that reports which thread dispatched a tab close, so a test
/// can prove the route never runs on the UI thread.
struct CloseThreadFixture {
    inner: Arc<ShellFixture>,
    close_threads: flume::Sender<std::thread::ThreadId>,
}

impl Runtime for CloseThreadFixture {
    fn identity(&self) -> Value {
        self.inner.identity()
    }

    fn http(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let answer = self.inner.http(method, path, body);
        if method == "POST" && path == "/api/tab/close" {
            let _ = self.close_threads.send(std::thread::current().id());
        }
        answer
    }

    fn pane_by_id(&self, pane_id: &str) -> Option<Arc<dyn PaneHandle>> {
        self.inner.pane_by_id(pane_id)
    }

    fn connect(&self, sink: FrameSink) -> String {
        self.inner.connect(sink)
    }

    fn send_to(&self, connection: &str, frame: Value) {
        self.inner.send_to(connection, frame);
    }

    fn disconnect(&self, connection: &str) {
        self.inner.disconnect(connection);
    }

    fn dispatch_from(
        &self,
        connection: Option<&str>,
        request: &Value,
    ) -> std::result::Result<Option<Value>, String> {
        self.inner.dispatch_from(connection, request)
    }

    fn snapshot_value(&self) -> Value {
        self.inner.snapshot_value()
    }

    fn restore(&self) {
        self.inner.restore();
    }
}

fn shell_snapshot() -> Value {
    json!({
        "workspaces": [{
            "workspace_id": "ws-1", "label": "Orion", "active_tab_id": "tab-1",
            "focused": true, "agent_status": "working",
        }],
        "tabs": [{
            "tab_id": "tab-1", "workspace_id": "ws-1", "label": "main",
            "layout": "single", "pane_ids": ["p1"], "active_pane_id": "p1",
            "focused": true, "agent_status": "working",
        }],
        "panes": [
            { "pane_id": "p1", "workspace_id": "ws-1", "tab_id": "tab-1",
              "label": "Build", "display_agent": "claude", "agent_status": "working",
              "started_at": "2026-11-27T00:00:00Z", "focused": true },
            { "pane_id": "p2", "workspace_id": "ws-1", "tab_id": "tab-1",
              "label": "Review", "display_agent": "codex", "agent_status": "working",
              "started_at": "2026-11-27T00:00:00Z" },
            { "pane_id": "p3", "workspace_id": "ws-1", "tab_id": "tab-1",
              "label": "Idle", "display_agent": "claude", "agent_status": "idle" },
        ],
        "focused_pane_id": "p1",
    })
}

/// The shell snapshot with every pane settled: closing its tab must not
/// ask for confirmation.
fn idle_shell_snapshot() -> Value {
    let mut snapshot = shell_snapshot();
    snapshot["workspaces"][0]["agent_status"] = json!("idle");
    snapshot["tabs"][0]["agent_status"] = json!("idle");
    for pane in snapshot["panes"].as_array_mut().expect("panes") {
        pane["agent_status"] = json!("idle");
    }
    snapshot
}

fn one_host() -> Value {
    json!({ "machines": [{
            "id": "local", "name": "This PC", "kind": "local",
            "enabled": true, "state": "connected",
        }] })
}

fn tool_conversation() -> Value {
    json!({
        "source": "claude-transcript",
        "turns": [{
            "role": "assistant", "ts": "2026-11-27T00:00:00Z",
            "parts": [{
                "kind": "tool", "name": "Read", "summary": "Read: C:/work/src/main.rs",
                "input": "{\"file_path\":\"C:/work/src/main.rs\"}",
                "output": "fn main() {}", "error": false,
            }],
        }],
    })
}

/// A transcript with the three shapes a populated chat shows: the reader's
/// prompt, the agent's prose answer, and a tool call. Text and stamps are
/// fixed, so the capture repeats exactly.
pub(crate) fn populated_conversation() -> Value {
    json!({
        "source": "claude-transcript",
        "history_id": "fixture-history",
        "turns": [
            {
                "role": "user", "ts": "2026-11-27T00:00:00Z",
                "parts": [{
                    "kind": "text",
                    "text": "Add a regression test for the session restore path.",
                }],
            },
            {
                "role": "assistant", "ts": "2026-11-27T00:00:04Z",
                "end_ts": "2026-11-27T00:00:12Z",
                "parts": [
                    {
                        "kind": "text",
                        "text": "Restore is covered already; I added the missing focused-pane assertion.",
                    },
                    {
                        "kind": "tool", "name": "Read",
                        "summary": "Read: C:/work/orion/crates/orion-ui/src/app/lifecycle.rs",
                        "input": "{\"file_path\":\"C:/work/orion/crates/orion-ui/src/app/lifecycle.rs\"}",
                        "output": "    let snapshot = engine.snapshot_value();\n",
                        "error": false,
                    },
                ],
            },
        ],
        "sent": [],
    })
}

/// The shell snapshot with no pane start times: the sidebar and the chat both
/// print an elapsed label from `started_at` against the wall clock, and a
/// capture that changed every hour would not be comparable with the last one.
/// A pane that never reported a start is a real state the views already say
/// plainly ("Work time unavailable", no session suffix).
pub(crate) fn timeless_shell_snapshot() -> Value {
    let mut snapshot = shell_snapshot();
    for pane in snapshot["panes"].as_array_mut().expect("panes") {
        if let Some(pane) = pane.as_object_mut() {
            pane.remove("started_at");
        }
    }
    snapshot
}

/// The fixture's live pane handle: a pane with no process behind it that
/// accepts an attach and never delivers output.
///
/// The shell's own tests each keep a private fake (the split's pane in
/// `app/tests/terminal.rs`, the diff's in `source_control.rs`), so this one
/// stays minimal: the id the runtime looks it up by, a cwd for the file tree,
/// and a status. A populated capture needs the attach to succeed and nothing
/// more; a sink that never sends keeps the PTY pump waiting quietly instead of
/// feeding the grid frames a headless capture could not reproduce.
struct FixturePane {
    id: String,
    cwd: std::path::PathBuf,
    /// Chunks the attach sink pushes as `pty-data`, in order. Empty by default:
    /// the plain fixture never delivers output.
    output: Vec<String>,
}

impl FixturePane {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            cwd: std::path::PathBuf::from("C:/work/orion"),
            output: Vec::new(),
        }
    }

    fn with_output(id: &str, output: Vec<String>) -> Self {
        Self {
            output,
            ..Self::new(id)
        }
    }
}

impl PaneHandle for FixturePane {
    fn id(&self) -> &str {
        &self.id
    }

    fn cwd(&self) -> &std::path::Path {
        &self.cwd
    }

    fn write(&self, _data: &str) -> orion_core::Result<()> {
        Ok(())
    }

    fn keys(&self, _keys: &[String]) -> orion_core::Result<()> {
        Ok(())
    }

    fn interrupt(&self) -> orion_core::Result<()> {
        Ok(())
    }

    fn resize(&self, _cols: u16, _rows: u16) -> orion_core::Result<()> {
        Ok(())
    }

    fn clear(&self) {}

    fn status(&self) -> orion_core::protocol::AgentStatus {
        orion_core::protocol::AgentStatus::Working
    }

    fn prompt(&self) -> Option<orion_core::prompt::DetectedPrompt> {
        None
    }

    fn attach(
        &self,
        _connection: &str,
        sink: FrameSink,
        _role: orion_core::engine::pane::Role,
        _cols: u16,
        _rows: u16,
        _keep_size: bool,
    ) -> orion_core::Result<()> {
        for chunk in &self.output {
            sink(json!({ "type": "pty-data", "pane_id": self.id, "data": chunk }));
        }
        Ok(())
    }

    fn detach(&self, _connection: &str) {}

    fn detach_all(&self, _connection: &str) {}
}

fn git_status_payload(entries: Value) -> Value {
    json!({
        "repository": {
            "root": "/repo", "branch": "main", "head": "abc123",
            "detached": false, "unborn": false,
        },
        "entries": entries,
        "upstream": "origin/main",
        "ahead": 0,
        "behind": 0,
        "total": entries.as_array().map_or(0, Vec::len),
        "truncated": false,
        "unavailable": null,
        "limits": {
            "max_files": 2000, "max_list_bytes": 1048576, "max_patch_bytes": 262144,
        },
    })
}

fn git_entry(path: &str, area: &str, letter: &str) -> Value {
    json!({
        "path": path, "old_path": null, "status": letter, "area": area,
        "added": 3, "deleted": 1, "binary": null,
    })
}

fn posts(fixture: &ShellFixture) -> Vec<String> {
    fixture
        .calls
        .lock()
        .expect("calls lock")
        .iter()
        .filter(|(method, _)| method == "POST")
        .map(|(_, path)| path.clone())
        .collect()
}

fn open_shell(
    cx: &mut gpui_kit::TestAppContext,
    runtime: Arc<dyn Runtime>,
) -> (gpui_kit::AnyWindowHandle, Entity<OrionApp>) {
    let window = cx.open_window(size(px(1280.0), px(800.0)), |window, cx| {
        OrionApp::with_runtime(window, cx, runtime, None)
    });
    let root = window.root(cx).expect("the shell window");
    (window.into(), root)
}
