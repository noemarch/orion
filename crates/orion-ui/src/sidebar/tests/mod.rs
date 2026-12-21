//! Sidebar tests. Fixtures and shared helpers live here; the tests are
//! grouped by concern in the child modules.

use super::model::*;
use super::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::test::{TestQueryExt, TestSupportExt, TestWindowExt};
use orion_core::runtime::PaneHandle;
use orion_core::FrameSink;
use serde_json::json;
use std::sync::Mutex;

mod events;
mod keyboard;
mod menus;
mod render;
mod search;

struct TreeFixture {
    state: Mutex<FixtureState>,
}

struct FixtureState {
    snapshot: Value,
    threads: Value,
    calls: Vec<(String, String, Value)>,
    session_status: u16,
}

impl TreeFixture {
    fn new(snapshot: Value) -> Self {
        Self {
            state: Mutex::new(FixtureState {
                snapshot,
                threads: json!({ "threads": [] }),
                calls: Vec::new(),
                session_status: 200,
            }),
        }
    }

    fn answer_threads(&self, threads: Value) {
        self.state.lock().expect("fixture state").threads = threads;
    }

    fn fail_session(&self) {
        self.state.lock().expect("fixture state").session_status = 503;
    }

    fn calls(&self) -> Vec<(String, String, Value)> {
        self.state.lock().expect("fixture state").calls.clone()
    }

    fn focus_pane(&self, pane_id: &str) {
        let mut state = self.state.lock().expect("fixture state");
        let mut workspace_id = None;
        if let Some(panes) = state
            .snapshot
            .get_mut("panes")
            .and_then(Value::as_array_mut)
        {
            for pane in panes {
                let selected = pane.get("pane_id").and_then(Value::as_str) == Some(pane_id);
                if selected {
                    workspace_id = pane
                        .get("workspace_id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                pane["focused"] = json!(selected);
            }
        }
        if let Some(workspaces) = state
            .snapshot
            .get_mut("workspaces")
            .and_then(Value::as_array_mut)
        {
            for workspace in workspaces {
                let selected = workspace_id.as_deref()
                    == workspace.get("workspace_id").and_then(Value::as_str);
                workspace["focused"] = json!(selected);
            }
        }
        state.snapshot["focused_pane_id"] = json!(pane_id);
    }
}

impl Runtime for TreeFixture {
    fn identity(&self) -> Value {
        json!({ "version": "fixture", "protocol": 1 })
    }

    fn http(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let mut state = self.state.lock().expect("fixture state");
        state
            .calls
            .push((method.to_string(), path.to_string(), body.clone()));
        if method == "GET" && path == "/api/session" {
            if state.session_status != 200 {
                return (state.session_status, Value::Null);
            }
            return (200, json!({ "snapshot": state.snapshot }));
        }
        if method == "GET" && path == "/api/threads" {
            return (200, state.threads.clone());
        }
        if method == "POST" && path == "/api/pane/focus" {
            if let Some(pane_id) = body.get("pane_id").and_then(Value::as_str) {
                drop(state);
                self.focus_pane(pane_id);
            }
            return (200, Value::Null);
        }
        (200, Value::Null)
    }

    fn pane_by_id(&self, _pane_id: &str) -> Option<Arc<dyn PaneHandle>> {
        None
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
        self.state.lock().expect("fixture state").snapshot.clone()
    }

    fn restore(&self) {}
}

fn tree_snapshot() -> Value {
    json!({
        "workspaces": [
            { "workspace_id": "ws-1", "label": "Orion", "active_tab_id": "tab-1",
              "focused": true, "agent_status": "idle" },
            { "workspace_id": "ws-2", "label": "Side project", "active_tab_id": "tab-2",
              "focused": false, "agent_status": "idle" },
        ],
        "tabs": [
            { "tab_id": "tab-1", "workspace_id": "ws-1", "label": "main",
              "pane_ids": ["p1", "p2"], "active_pane_id": "p1", "focused": true,
              "agent_status": "working" },
            { "tab_id": "tab-2", "workspace_id": "ws-2", "label": "side",
              "pane_ids": ["p3"], "active_pane_id": "p3", "focused": false,
              "agent_status": "done" },
        ],
        "panes": [
            { "pane_id": "p1", "workspace_id": "ws-1", "tab_id": "tab-1",
              "label": "Build", "display_agent": "claude", "cwd": "/work/orion",
              "agent_status": "working", "focused": true },
            { "pane_id": "p2", "workspace_id": "ws-1", "tab_id": "tab-1",
              "label": "Review", "display_agent": "codex", "cwd": "/work/orion/docs",
              "agent_status": "blocked", "focused": false },
            { "pane_id": "p3", "workspace_id": "ws-2", "tab_id": "tab-2",
              "label": "Deploy", "display_agent": "opencode", "shell_path": "/bin/bash",
              "agent_status": "done", "focused": false },
        ],
        "focused_pane_id": "p1",
    })
}

fn status_snapshot() -> Value {
    let panes = [
        ("p1", "idle"),
        ("p2", "working"),
        ("p3", "blocked"),
        ("p4", "done"),
        ("p5", "error"),
        ("p6", "unknown"),
    ];
    json!({
        "workspaces": [{
            "workspace_id": "ws-1", "label": "Statuses", "active_tab_id": "tab-1",
        }],
        "tabs": [{
            "tab_id": "tab-1", "workspace_id": "ws-1",
            "pane_ids": panes.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        }],
        "panes": panes.iter().map(|(id, status)| json!({
            "pane_id": id, "workspace_id": "ws-1", "tab_id": "tab-1",
            "label": id, "agent_status": status,
        })).collect::<Vec<_>>(),
        "focused_pane_id": "p1",
    })
}

fn open_tree_fixture(
    cx: &mut gpui_kit::TestAppContext,
) -> (
    Entity<WorkspaceSidebar>,
    &mut gpui_kit::VisualTestContext,
    Arc<TreeFixture>,
) {
    let fixture = Arc::new(TreeFixture::new(tree_snapshot()));
    let runtime: Arc<dyn Runtime> = fixture.clone();
    let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
    cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
    (root, cx, fixture)
}

/// Focus now runs its `POST` and follow-up `GET` off the UI thread. Wait
/// until the sidebar applies the new session, then re-render so the caller
/// reads the updated tree.
fn settle_focus(root: &Entity<WorkspaceSidebar>, cx: &mut gpui_kit::VisualTestContext) {
    let before = cx.update(|_, app| root.read(app).last_body.clone());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if cx.update(|_, app| root.read(app).last_body.clone()) != before {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the sidebar never applied the focus round trip"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    cx.update(|window, cx| window.render_frame(cx));
}

struct MountHarness {
    sidebar: Entity<WorkspaceSidebar>,
    mounted: bool,
}

impl Render for MountHarness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("mount-harness")
            .when(self.mounted, |el| el.child(self.sidebar.clone()))
    }
}

fn project_first_snapshot() -> Value {
    json!({
        "workspaces": [
            { "workspace_id": "ws-1", "label": "Orion", "active_tab_id": "tab-1",
              "focused": true, "agent_status": "working" },
            { "workspace_id": "ws-2", "label": "Side project", "active_tab_id": "tab-2",
              "focused": false, "agent_status": "idle" },
        ],
        "tabs": [
            { "tab_id": "tab-1", "workspace_id": "ws-1", "label": "main",
              "pane_ids": ["p1", "p2"], "active_pane_id": "p1", "focused": true,
              "agent_status": "working" },
            { "tab_id": "tab-2", "workspace_id": "ws-2", "label": "side",
              "pane_ids": ["p3", "p4"], "active_pane_id": "p3", "focused": false,
              "agent_status": "idle" },
        ],
        "panes": [
            { "pane_id": "p1", "workspace_id": "ws-1", "tab_id": "tab-1",
              "label": "Build", "display_agent": "claude", "cwd": "/work/orion",
              "agent_status": "working", "focused": true },
            { "pane_id": "p2", "workspace_id": "ws-1", "tab_id": "tab-1",
              "label": "Review", "display_agent": "codex", "cwd": "/work/orion/docs",
              "agent_status": "working", "focused": false },
            { "pane_id": "p3", "workspace_id": "ws-2", "tab_id": "tab-2",
              "label": "Deploy", "display_agent": "opencode", "cwd": "/work/side",
              "agent_status": "idle", "focused": false },
            { "pane_id": "p4", "workspace_id": "ws-2", "tab_id": "tab-2",
              "label": "Docs", "display_agent": "claude", "cwd": "/work/side/docs",
              "agent_status": "working", "focused": false },
        ],
        "focused_pane_id": "p1",
    })
}

fn type_query(cx: &mut gpui_kit::VisualTestContext, text: &str) {
    cx.update(|window, cx| {
        window.click("sidebar-search-input", cx);
        window.input(text, cx);
    });
}

fn focus_tree(root: &Entity<WorkspaceSidebar>, cx: &mut gpui_kit::VisualTestContext) {
    let handle = cx.update(|_, app| root.read(app).focus_handle().clone());
    cx.update(|window, app| handle.focus(window, app));
    cx.update(|window, cx| window.render_frame(cx));
}

fn focus_calls(fixture: &TreeFixture) -> Vec<(String, String, Value)> {
    fixture
        .calls()
        .into_iter()
        .filter(|(method, path, _)| method == "POST" && path == "/api/pane/focus")
        .collect()
}

fn collect_events(
    root: &Entity<WorkspaceSidebar>,
    cx: &mut gpui_kit::VisualTestContext,
) -> (
    std::rc::Rc<std::cell::RefCell<Vec<SidebarEvent>>>,
    Subscription,
) {
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let collected = events.clone();
    let subscription = cx.update(|_window, app| {
        app.subscribe(root, move |_entity, event: &SidebarEvent, _cx| {
            collected.borrow_mut().push(event.clone());
        })
    });
    (events, subscription)
}

fn tree_ring_present(cx: &mut gpui_kit::VisualTestContext, id: &'static str) -> bool {
    cx.update(|window, _| window.try_find(id).is_some())
}

fn sidebar_cursor(
    root: &Entity<WorkspaceSidebar>,
    cx: &mut gpui_kit::VisualTestContext,
) -> Option<TreeCursor> {
    cx.update(|_, app| root.read(app).cursor.clone())
}

/// The framework row menu is a popup overlay: it is open exactly while
/// its `popup-menu` surface is in the last frame.
fn row_menu_open(window: &Window) -> bool {
    window.try_find("popup-menu").is_some()
}

/// Menu items carry the menu's own integer element ids, not per-row ids,
/// so reach one through its accessible label and click its id.
fn click_menu_item(window: &mut Window, label: &str, cx: &mut gpui_kit::App) {
    let id = window
        .within("popup-menu")
        .find_by_label(label)
        .path()
        .last()
        .cloned()
        .expect("a menu item carries an element id");
    window.within("popup-menu").click(id, cx);
}

fn many_panes_snapshot() -> Value {
    let pane_ids: Vec<String> = (1..=30).map(|i| format!("p{i}")).collect();
    json!({
        "workspaces": [{
            "workspace_id": "ws-1", "label": "Many", "active_tab_id": "tab-1",
            "focused": true, "agent_status": "idle"
        }],
        "tabs": [{
            "tab_id": "tab-1", "workspace_id": "ws-1", "label": "main",
            "pane_ids": pane_ids, "active_pane_id": "p1", "focused": true,
            "agent_status": "idle"
        }],
        "panes": (1..=30).map(|i| json!({
            "pane_id": format!("p{i}"), "workspace_id": "ws-1", "tab_id": "tab-1",
            "label": format!("Pane {i}"), "display_agent": "claude",
            "cwd": format!("/work/{i}"), "agent_status": "idle", "focused": false,
        })).collect::<Vec<_>>(),
        "focused_pane_id": "p1",
    })
}

fn route_calls(fixture: &TreeFixture, path: &str) -> Vec<(String, String, Value)> {
    fixture
        .calls()
        .into_iter()
        .filter(|(_, call_path, _)| call_path == path)
        .collect()
}

struct ShortcutHarness {
    sidebar: Entity<WorkspaceSidebar>,
    other: FocusHandle,
}

impl Render for ShortcutHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("shortcut-harness")
            .on_action(cx.listener(|this, _: &FocusSidebarSearch, window, cx| {
                crate::sidebar::focus_search(&this.sidebar, window, cx);
            }))
            .child(
                div()
                    .id("other-view")
                    .test_support()
                    .track_focus(&self.other),
            )
            .child(self.sidebar.clone())
    }
}
