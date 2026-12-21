//! Lifecycle and state half of [`WorkspaceSidebar`]: construction, the
//! snapshot accessors, polling/refresh, and the panel reads (`workspaces`,
//! `tabs`) the app consumes.

use super::model::{
    ordered_pane_ids, pane_field, parse_status, TabEntry, ThreadEntry, WorkspaceEntry,
};
use super::WorkspaceSidebar;
use gpui_kit::base::VirtualListScrollHandle;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use gpui_kit::{App, Context, Entity, FocusHandle, Window};
use orion_core::protocol::AgentStatus;
use orion_core::runtime::Runtime;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

impl WorkspaceSidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let subscription = cx.subscribe(
            &search_input,
            |_this, _input: Entity<InputState>, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let rename_input = cx.new(|cx| InputState::new(window, cx));
        let rename_subscription = cx.subscribe(
            &rename_input,
            |_this, _input: Entity<InputState>, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let view = Self {
            engine: None,
            runtime_notice_online: true,
            runtime_online: true,
            snapshot: None,
            last_body: None,
            threads: None,
            last_threads_body: None,
            focus_handle: cx.focus_handle().tab_stop(true),
            search_input,
            _search_subscription: subscription,
            pulse_phase: 0,
            collapsed_workspaces: HashSet::new(),
            cursor: None,
            open_menu: None,
            inline_edit: None,
            hovered_row: None,
            rename_input,
            _rename_subscription: rename_subscription,
            scroll: VirtualListScrollHandle::new(),
        };
        view.start_poll(cx);
        view.start_pulse(cx);
        view
    }

    pub fn attach(&mut self, engine: Arc<dyn Runtime>) {
        self.engine = Some(engine);
        self.refresh();
    }

    /// The app declares the runtime's connectivity here (notice): both
    /// the declared notice and the effective state move together. A
    /// later failed poll can still force the effective state offline
    /// without rewriting this notice (see `apply_session`).
    pub fn set_runtime_online(&mut self, online: bool, cx: &mut Context<Self>) {
        self.runtime_notice_online = online;
        if self.runtime_online != online {
            self.runtime_online = online;
            cx.notify();
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        let handle = self.search_input.read(cx).focus_handle(cx);
        handle.focus(window, cx);
    }

    pub(super) fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// The snapshot body (`snapshot` object) backing the current render.
    pub fn snapshot(&self) -> Option<Value> {
        self.snapshot.clone()
    }

    /// Opaque token that changes only when the session body changes. The app
    /// compares it on sidebar notifies to skip cache rebuilds on pulse ticks.
    pub fn snapshot_fingerprint(&self) -> Option<&str> {
        self.last_body.as_deref()
    }

    /// How many distinct non-empty branches the current threads run on.
    /// The status bar shows the count only when there is at least one;
    /// empty or missing branch names never count.
    pub fn branch_count(&self) -> usize {
        let mut seen = HashSet::new();
        for thread in self.thread_entries() {
            if let Some(branch) = thread.branch.as_deref().filter(|branch| !branch.is_empty()) {
                seen.insert(branch.to_string());
            }
        }
        seen.len()
    }

    /// The thread rows from the last `GET /api/threads` answer. Parsing is tolerant, so one
    /// malformed record cannot blank the section.
    pub fn thread_entries(&self) -> Vec<ThreadEntry> {
        self.threads
            .as_ref()
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(ThreadEntry::parse).collect())
            .unwrap_or_default()
    }

    pub(super) fn http(&self, method: &str, path: &str, body: &Value) {
        if let Some(engine) = self.engine.clone() {
            let _ = engine.http(method, path, body);
        }
    }

    /// Workspaces of the current snapshot, in engine order. Each entry points
    /// at its active tab's remembered pane, so a click restores the selection
    /// the user left instead of an arbitrary pane.
    pub fn workspaces(&self) -> Vec<WorkspaceEntry> {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Vec::new();
        };
        let panes = snapshot.get("panes").and_then(Value::as_array);
        let snapshot_tabs = snapshot.get("tabs").and_then(Value::as_array);
        let focused_pane = snapshot.get("focused_pane_id");
        snapshot
            .get("workspaces")
            .and_then(Value::as_array)
            .map(|workspaces| {
                workspaces
                    .iter()
                    .map(|ws| {
                        let id = ws
                            .get("workspace_id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let ws_tabs: Vec<&Value> = snapshot_tabs
                            .map(|tabs| {
                                tabs.iter()
                                    .filter(|tab| {
                                        tab.get("workspace_id").and_then(Value::as_str)
                                            == Some(id.as_str())
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let active_tab = ws
                            .get("active_tab_id")
                            .and_then(Value::as_str)
                            .and_then(|active| {
                                ws_tabs.iter().copied().find(|tab| {
                                    tab.get("tab_id").and_then(Value::as_str) == Some(active)
                                })
                            })
                            .or_else(|| ws_tabs.first().copied());
                        let pane_ids = active_tab
                            .map(|tab| ordered_pane_ids(tab, panes))
                            .unwrap_or_default();
                        let focus_pane = active_tab
                            .and_then(|tab| {
                                tab.get("active_pane_id")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            })
                            .filter(|pane_id| pane_ids.iter().any(|id| id == pane_id))
                            .or_else(|| pane_ids.first().cloned())
                            .or_else(|| {
                                // Older snapshots only carried pane rows.
                                panes.and_then(|panes| {
                                    panes
                                        .iter()
                                        .filter(|pane| {
                                            pane.get("workspace_id").and_then(Value::as_str)
                                                == Some(id.as_str())
                                        })
                                        .find(|pane| {
                                            pane.get("focused").and_then(Value::as_bool)
                                                == Some(true)
                                        })
                                        .or_else(|| {
                                            panes.iter().find(|pane| {
                                                pane.get("workspace_id").and_then(Value::as_str)
                                                    == Some(id.as_str())
                                            })
                                        })
                                        .and_then(|pane| {
                                            pane.get("pane_id")
                                                .and_then(Value::as_str)
                                                .map(str::to_string)
                                        })
                                })
                            })
                            .or_else(|| focused_pane.and_then(Value::as_str).map(str::to_string));
                        let agent = focus_pane
                            .as_deref()
                            .and_then(|pane_id| pane_field(panes, pane_id, "agent"))
                            .unwrap_or("claude")
                            .to_string();
                        let cwd = focus_pane
                            .as_deref()
                            .and_then(|pane_id| pane_field(panes, pane_id, "cwd"))
                            .map(str::to_string);
                        WorkspaceEntry {
                            focused: ws.get("focused").and_then(Value::as_bool) == Some(true),
                            id,
                            label: ws
                                .get("label")
                                .and_then(Value::as_str)
                                .unwrap_or("Workspace")
                                .to_string(),
                            agent,
                            status: parse_status(ws.get("agent_status").and_then(Value::as_str)),
                            cwd,
                            focus_pane,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Tabs of one workspace, in engine order.
    pub fn tabs(&self, workspace_id: &str) -> Vec<TabEntry> {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Vec::new();
        };
        let panes = snapshot.get("panes").and_then(Value::as_array);
        snapshot
            .get("tabs")
            .and_then(Value::as_array)
            .map(|tabs| {
                tabs.iter()
                    .filter(|tab| {
                        tab.get("workspace_id").and_then(Value::as_str) == Some(workspace_id)
                    })
                    .map(|tab| {
                        let tab_id = tab
                            .get("tab_id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let pane_ids = ordered_pane_ids(tab, panes);
                        let active_pane = tab
                            .get("active_pane_id")
                            .and_then(Value::as_str)
                            .filter(|pane_id| pane_ids.iter().any(|id| id == pane_id))
                            .map(str::to_string)
                            .or_else(|| pane_ids.first().cloned());
                        TabEntry {
                            focused: tab.get("focused").and_then(Value::as_bool) == Some(true),
                            id: tab_id,
                            label: tab
                                .get("label")
                                .and_then(Value::as_str)
                                .unwrap_or("Tab")
                                .to_string(),
                            number: tab.get("number").and_then(Value::as_u64).unwrap_or(1) as u32,
                            status: parse_status(tab.get("agent_status").and_then(Value::as_str)),
                            pane_ids,
                            active_pane,
                            layout: tab
                                .get("layout")
                                .and_then(Value::as_str)
                                .unwrap_or("single")
                                .to_string(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Focus a pane off the UI thread: `POST /api/pane/focus`, then the
    /// `/api/session` fetch whose answer re-attaches the app's lens views.
    pub fn focus_pane_async(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let body = json!({ "pane_id": pane_id });
        let (tx, rx) = flume::bounded::<(u16, Value, u16, Value)>(1);
        std::thread::spawn(move || {
            let _ = engine.http("POST", "/api/pane/focus", &body);
            let (status, session) = engine.http("GET", "/api/session", &Value::Null);
            let (threads_status, threads) = engine.http("GET", "/api/threads", &Value::Null);
            let _ = tx.send((status, session, threads_status, threads));
        });
        Self::apply_poll(cx, rx);
    }

    /// Fetch `/api/session` and `/api/threads` on a dedicated thread so blocking wire I/O never
    /// runs on the UI thread. The caller awaits the returned channel.
    fn fetch_poll(engine: Arc<dyn Runtime>) -> flume::Receiver<(u16, Value, u16, Value)> {
        let (tx, rx) = flume::bounded(1);
        std::thread::spawn(move || {
            let (status, body) = engine.http("GET", "/api/session", &Value::Null);
            let (threads_status, threads) = engine.http("GET", "/api/threads", &Value::Null);
            let _ = tx.send((status, body, threads_status, threads));
        });
        rx
    }

    /// Apply one off-thread poll on the UI thread, notifying only on change.
    fn apply_poll(cx: &mut Context<Self>, rx: flume::Receiver<(u16, Value, u16, Value)>) {
        cx.spawn(async move |this, cx| {
            let Ok((status, body, threads_status, threads)) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                let session_changed = view.apply_session(status, body);
                let threads_changed = view.apply_threads(threads_status, threads);
                if session_changed || threads_changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Returns whether the session actually changed, so the poll can notify
    /// only on a real update instead of relying on the pulse to repaint.
    pub fn refresh(&mut self) -> bool {
        let session_changed = self.refresh_session();
        let threads_changed = self.refresh_threads();
        session_changed || threads_changed
    }

    fn refresh_session(&mut self) -> bool {
        let Some(engine) = self.engine.clone() else {
            return self.runtime_online;
        };
        let (status, body) = engine.http("GET", "/api/session", &Value::Null);
        self.apply_session(status, body)
    }

    /// `GET /api/threads` on the same poll as the session: thread rows are not part of the
    /// session snapshot.
    fn refresh_threads(&mut self) -> bool {
        let Some(engine) = self.engine.clone() else {
            return false;
        };
        let (status, body) = engine.http("GET", "/api/threads", &Value::Null);
        self.apply_threads(status, body)
    }

    /// Apply one `/api/threads` answer and report whether the list moved.
    fn apply_threads(&mut self, status: u16, body: Value) -> bool {
        if status != 200 {
            if self.threads.is_some() {
                self.threads = None;
                self.last_threads_body = None;
                return true;
            }
            return false;
        }
        let encoded = body.to_string();
        if self.last_threads_body.as_deref() == Some(encoded.as_str()) {
            return false;
        }
        self.last_threads_body = Some(encoded);
        self.threads = body.get("threads").cloned();
        true
    }

    /// Apply one `/api/session` answer and report whether the snapshot moved.
    ///
    /// Notice-vs-poll: a 200 restores the effective state to the
    /// app-declared notice (`runtime_notice_online`), so a good poll
    /// never resurrects an app-declared offline; a non-200 forces the
    /// effective state offline and leaves the declared notice
    /// untouched.
    fn apply_session(&mut self, status: u16, body: Value) -> bool {
        if status != 200 {
            self.runtime_online = false;
            return true;
        }
        self.runtime_online = self.runtime_notice_online;
        let encoded = body.to_string();
        if self.last_body.as_deref() == Some(encoded.as_str()) {
            return false;
        }
        self.last_body = Some(encoded);
        self.snapshot = body.get("snapshot").cloned();
        true
    }

    /// Refresh off the UI thread. The synchronous `refresh` is still used at
    /// startup and by attach; callbacks on a hot path use this one instead.
    pub fn refresh_async(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        Self::apply_poll(cx, Self::fetch_poll(engine));
    }

    fn start_poll(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |view, cx| loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let Some(engine) = view
                .update(cx, |view, _| view.engine.clone())
                .ok()
                .flatten()
            else {
                break;
            };
            let Ok((status, body, threads_status, threads)) =
                Self::fetch_poll(engine).recv_async().await
            else {
                break;
            };
            let _ = view.update(cx, |view, cx| {
                let session_changed = view.apply_session(status, body);
                let threads_changed = view.apply_threads(threads_status, threads);
                if session_changed || threads_changed {
                    cx.notify();
                }
            });
            if view.upgrade().is_none() {
                break;
            }
        })
        .detach();
    }

    fn start_pulse(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |view, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            let _ = view.update(cx, |view, cx| {
                // Only a live status breathes. When nothing is animating, do
                // no work and do not notify: an idle shell must not repaint
                // four times a second.
                if view.has_animating_status() {
                    view.pulse_phase = view.pulse_phase.wrapping_add(1);
                    cx.notify();
                }
            });
            if view.upgrade().is_none() {
                break;
            }
        })
        .detach();
    }

    /// Whether any status the sidebar paints is animating (RUN/INPUT). The
    /// pulse timer notifies only then. Reads the same fields `render` uses,
    /// without building the row vectors.
    fn has_animating_status(&self) -> bool {
        fn is_animating(status: AgentStatus) -> bool {
            matches!(status, AgentStatus::Working | AgentStatus::Blocked)
        }
        let wire_animating = |raw: Option<&str>| {
            raw.and_then(AgentStatus::from_wire)
                .is_some_and(is_animating)
        };
        if let Some(snapshot) = self.snapshot.as_ref() {
            // Workspace cards read `agent_status` off the workspace; agent
            // cards read it off the pane. Both are painted with the pulse.
            for key in ["workspaces", "panes"] {
                if let Some(rows) = snapshot.get(key).and_then(Value::as_array) {
                    if rows
                        .iter()
                        .any(|row| wire_animating(row.get("agent_status").and_then(Value::as_str)))
                    {
                        return true;
                    }
                }
            }
        }
        false
    }
}

pub fn focus_search(sidebar: &Entity<WorkspaceSidebar>, window: &mut Window, cx: &mut App) {
    sidebar.update(cx, |view, cx| view.focus_search(window, cx));
}
