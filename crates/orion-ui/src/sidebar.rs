//! Real-data sidebar (P4): replaces the old static `workspace.rs` entries
//! ("w1"/"t1"/"p1") with the live engine snapshot.
//!
//! `GET /api/session` returns `{snapshot: {workspaces, tabs, panes,
//! focused_pane_id, ...}}` (see `crates/orion-core/src/engine/session.rs`
//! `snapshot_value`): workspaces carry `workspace_id`/`label`/
//! `active_tab_id`/`agent_status`, tabs carry `tab_id`/`workspace_id`/
//! `label`/`agent_status`, panes carry `pane_id`/`workspace_id`/`tab_id`/
//! `label`/`display_agent`/`agent_status`/`focused`. This view polls that
//! seam on a 5s timer (the `ChatView` pattern) and renders one row per
//! workspace — leading agent mark, title, trailing status dot (DESIGN.md
//! §1's single-row sidebar, Quiet Slate theme tokens).
//!
//! Click-to-focus: a workspace focuses its focused/active pane, a tab
//! focuses its first pane, a pane focuses itself — all via
//! `POST /api/pane/focus` with `{pane_id}`. Rose marks the live edge
//! alone: selection uses the neutral `--bg-hover` fill, never a rose wash
//! (DESIGN.md §1); agent states carry the remaining saturated colors and
//! none of them is rose.
//!
//! `workspace.rs` now re-exports this module's `WorkspaceSidebar` so
//! existing imports keep working.

use crate::agents::{agent_rows, AgentRow};
use crate::session_status;
use crate::shell_model::ShellLayout;
use crate::theme::{Theme, DOT_SIZE_PX, ICON_SIZE_PX, MARK_SIZE_PX, TOUCH_TARGET_PX};
use gpui_kit::assets::IconName;
use gpui_kit::base::{v_virtual_list, VirtualListScrollHandle};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{
    button::Button, button::ButtonVariants, Icon, Sizable, ThemeStyled, WindowExt,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::test::TestSupportExt;
use gpui_kit::*;
use gpui_kit::{div, px, Context, FocusHandle, Render, Styled, Window};
use orion_core::protocol::AgentStatus;
use orion_core::runtime::Runtime;
use orion_core::session_state::SessionState;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

gpui_kit::actions!(sidebar, [FocusSidebarSearch]);

// Spacing scale from DESIGN.md §4 (4px base). The Rust theme exposes density
// scaling but no spacing tokens, so keep the scale named and local instead of
// repeating bare literals across the view. Radii are the §4 chip/control tokens.
const SPACE_1: f32 = 4.0; // --space-1: tight icon and control gaps
const SPACE_2: f32 = 8.0; // --space-2: row and menu gaps
const SPACE_3: f32 = 12.0; // --space-3: control padding
const SPACE_4: f32 = 16.0; // --space-4: section padding
const RADIUS_SM: f32 = 6.0; // --radius-sm: chips and inner controls
const HEADER_ROW_PX: f32 = 30.0;
const PANE_ROW_PX: f32 = 48.0;
/// Character budget for worktree/cwd paths in location lines. Wide enough
/// that sibling worktrees stay discriminable ("C:\rust-project…\orion"
/// territory) instead of collapsing to a stub like "C:\r…\orion"; the
/// row layout still truncates downstream.
const LOCATION_PATH_CHARS: usize = 24;
/// Rows travelled by PageUp/PageDown in the tree.
const TREE_PAGE_ROWS: usize = 10;

fn truncate_middle(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return "…".chars().take(max_chars).collect();
    }
    let inner = max_chars - 1;
    if let Some(last_sep) = chars.iter().rposition(|c| *c == '\\' || *c == '/') {
        let tail_len = chars.len() - last_sep;
        if tail_len < inner {
            let head_len = inner - tail_len;
            let mut out: String = chars[..head_len].iter().collect();
            out.push('…');
            out.extend(chars[last_sep..].iter());
            return out;
        }
    }
    let head = inner / 2;
    let tail = inner - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(chars[chars.len() - tail..].iter());
    out
}

/// One workspace row of the sidebar: mark + title + status on a single row.
#[derive(Debug, Clone)]
pub struct WorkspaceEntry {
    pub id: String,
    pub label: String,
    pub agent: String,
    pub status: AgentStatus,
    pub focused: bool,
    /// Pane to focus on click (the workspace's focused pane, else its first).
    pub focus_pane: Option<String>,
    /// The workspace's first pane cwd, used to seed the New Workspace picker.
    pub cwd: Option<String>,
}

/// Lifecycle requests the sidebar raises for the app to run through the
/// Engine Route Table. Emitted as typed events so the app root re-renders
/// immediately; the sidebar never owns the modal or a second copy of state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarEvent {
    NewWorkspace,
    CloseWorkspace(String),
    /// A click focused this pane; the app re-attaches its lens views.
    PaneFocused(String),
    OpenSettings(Option<FocusHandle>),
    TerminalLens,
    ChatLens,
    PaneRenamed(String),
    WorkspaceRenamed(String),
    PaneClosed(String),
    PaneCreated(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RowTarget {
    Pane(String),
    Workspace(String),
}

impl gpui_kit::EventEmitter<SidebarEvent> for WorkspaceSidebar {}

/// One tab row (shown under its workspace; also what the app's tab strip
/// reads from the snapshot).
#[derive(Debug, Clone)]
pub struct TabEntry {
    pub id: String,
    pub label: String,
    pub number: u32,
    pub status: AgentStatus,
    pub focused: bool,
    /// Pane ids in the engine's tab order (not HashMap order).
    pub pane_ids: Vec<String>,
    /// The pane the tab last had selected, when it is still open.
    pub active_pane: Option<String>,
    pub layout: String,
}

/// One thread row parsed from `GET /api/threads`. The route is the only source of truth for
/// which projects and threads exist; the session snapshot supplies the pane under them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadEntry {
    pub id: String,
    pub project_id: String,
    pub project_label: String,
    pub label: String,
    pub pane_id: Option<String>,
    pub status: AgentStatus,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
}

impl ThreadEntry {
    /// Projects one `/api/threads` row, tolerating a missing optional field.
    pub fn parse(row: &Value) -> Option<Self> {
        let id = row.get("id").and_then(Value::as_str)?.to_string();
        let project_id = row.get("project_id").and_then(Value::as_str)?.to_string();
        let pane = row.get("pane");
        let pane_id = pane
            .and_then(|pane| pane.get("pane_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let status = pane
            .and_then(|pane| pane.get("status"))
            .and_then(Value::as_str)
            .and_then(AgentStatus::from_wire)
            .unwrap_or(AgentStatus::Idle);
        Some(Self {
            id,
            project_id,
            project_label: row
                .get("project_label")
                .and_then(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .unwrap_or("Project")
                .to_string(),
            label: row
                .get("label")
                .and_then(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .unwrap_or("Thread")
                .to_string(),
            pane_id,
            status,
            model: pane
                .and_then(|pane| pane.get("model"))
                .and_then(Value::as_str)
                .map(str::to_string),
            agent: pane
                .and_then(|pane| pane.get("agent_label"))
                .and_then(Value::as_str)
                .map(str::to_string),
            worktree_path: row
                .get("worktree_path")
                .and_then(Value::as_str)
                .map(str::to_string),
            branch: row
                .get("branch")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }

    /// The location line: `branch · worktree`, branch first so the worktree's
    /// branch reads at a glance and the long path truncates last. Empty when
    /// the thread runs in the project with no branch.
    pub fn location_line(&self) -> String {
        let worktree = self
            .worktree_path
            .as_deref()
            .filter(|path| !path.is_empty());
        let branch = self.branch.as_deref().filter(|branch| !branch.is_empty());
        if worktree.is_none() && branch.is_none() {
            return String::new();
        }
        let path = truncate_middle(worktree.unwrap_or_default(), LOCATION_PATH_CHARS);
        match branch {
            Some(branch) if path.is_empty() => branch.to_string(),
            Some(branch) => format!("{branch} · {path}"),
            None => path,
        }
    }
}

fn thread_matches(thread: &ThreadEntry, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    [
        Some(thread.label.as_str()),
        Some(thread.project_label.as_str()),
        thread.branch.as_deref(),
        thread.worktree_path.as_deref(),
        thread.agent.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|value| value.to_lowercase().contains(needle))
}

enum TreeRow {
    ProjectHeader {
        project_id: String,
        label: String,
        collapsed: bool,
        thread_count: usize,
    },
    Thread {
        thread: ThreadEntry,
        brand: IconName,
        state: session_status::RowState,
        status_line: String,
        model_line: String,
    },
    Header {
        workspace: WorkspaceEntry,
        collapsed: bool,
        state: session_status::RowState,
        working: usize,
        agent_count: usize,
    },
    Pane {
        agent: AgentRow,
        brand: IconName,
        state: session_status::RowState,
        status_line: String,
        model_line: String,
        display_name: String,
    },
}

fn header_count(working: usize, agent_count: usize) -> String {
    if agent_count <= 1 {
        String::new()
    } else {
        working.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TreeCursor {
    Project(String),
    Thread(String),
    Header(String),
    Pane(String),
}

/// The sidebar view. State is the last session snapshot; `refresh()` swaps
/// it in when the wire body changes (stale rows are swept with it).
pub struct WorkspaceSidebar {
    engine: Option<Arc<dyn Runtime>>,
    /// The app-declared runtime notice (`set_runtime_online`): what the
    /// app last told the sidebar about connectivity. A good poll must
    /// never resurrect an app-declared offline — see `apply_session`.
    runtime_notice_online: bool,
    /// The EFFECTIVE runtime state the sidebar paints from. A failed or
    /// non-200 poll forces this offline without touching the declared
    /// notice; a 200 poll restores it to the declared state.
    runtime_online: bool,
    snapshot: Option<Value>,
    last_body: Option<String>,
    /// `GET /api/threads` body: the project/thread section, polled with the session.
    threads: Option<Value>,
    last_threads_body: Option<String>,
    focus_handle: FocusHandle,
    search_input: Entity<InputState>,
    _search_subscription: Subscription,
    pulse_phase: u32,
    collapsed_workspaces: HashSet<String>,
    cursor: Option<TreeCursor>,
    open_menu: Option<RowTarget>,
    inline_edit: Option<RowTarget>,
    hovered_row: Option<RowTarget>,
    rename_input: Entity<InputState>,
    _rename_subscription: Subscription,
    scroll: VirtualListScrollHandle,
}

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

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn visible_rows(&self, query: &str) -> Vec<TreeRow> {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Vec::new();
        };
        let agents = agent_rows(snapshot);
        let panes = snapshot.get("panes").and_then(Value::as_array);
        let needle = query.trim().to_lowercase();
        let searching = !needle.is_empty();
        let mut rows = Vec::new();

        // Threads come first, grouped by project. A thread owns one pane, and that pane's
        // workspace carries the thread's id, so the workspace tree skips those ids: the thread
        // section is the one place a thread-facing row is painted.
        let threads = self.thread_entries();
        let thread_workspaces: HashSet<String> =
            threads.iter().map(|thread| thread.id.clone()).collect();
        let mut project_order: Vec<(String, String)> = Vec::new();
        for thread in &threads {
            if !project_order.iter().any(|(id, _)| id == &thread.project_id) {
                project_order.push((thread.project_id.clone(), thread.project_label.clone()));
            }
        }
        for (project_id, label) in project_order {
            let group: Vec<&ThreadEntry> = threads
                .iter()
                .filter(|thread| thread.project_id == project_id && thread_matches(thread, &needle))
                .collect();
            if searching && group.is_empty() {
                continue;
            }
            let collapsed = !searching && self.collapsed_workspaces.contains(&project_id);
            rows.push(TreeRow::ProjectHeader {
                project_id: project_id.clone(),
                label,
                collapsed,
                thread_count: group.len(),
            });
            if collapsed {
                continue;
            }
            for thread in group {
                let state = session_status::row_state(
                    Some(thread.status.as_wire()),
                    false,
                    self.runtime_online,
                );
                let base = match state {
                    session_status::RowState::Working => "working",
                    session_status::RowState::Idle => "idle",
                    session_status::RowState::Offline => "offline",
                    session_status::RowState::None => "",
                };
                let location = thread.location_line();
                let status_line = if location.is_empty() {
                    base.to_string()
                } else if base.is_empty() {
                    location
                } else {
                    format!("{base} · {location}")
                };
                // The threads route carries no start time, but the session
                // snapshot's pane for this thread does: join on pane_id and
                // reuse the pane rows' age label, model-only when unknown.
                let age = thread.pane_id.as_deref().and_then(|pane_id| {
                    session_status::elapsed_label(
                        pane_field(panes, pane_id, "started_at"),
                        chrono::Utc::now(),
                    )
                });
                let model = thread
                    .model
                    .clone()
                    .unwrap_or_else(|| "model unavailable".to_string());
                let model_line = match age {
                    Some(age) => format!("{model} · {age}"),
                    None => model,
                };
                rows.push(TreeRow::Thread {
                    thread: thread.clone(),
                    brand: IconName::Bot,
                    state,
                    status_line,
                    model_line,
                });
            }
        }

        for ws in self.workspaces() {
            if thread_workspaces.contains(&ws.id) {
                continue;
            }
            let mut pane_ids: Vec<String> = self
                .tabs(&ws.id)
                .into_iter()
                .flat_map(|tab| tab.pane_ids)
                .collect();
            let mut seen = HashSet::new();
            pane_ids.retain(|id| seen.insert(id.clone()));
            let group: Vec<&AgentRow> = pane_ids
                .iter()
                .filter_map(|id| agents.iter().find(|agent| &agent.pane_id == id))
                .filter(|agent| matches_query(agent, panes, &needle))
                .collect();
            if searching && group.is_empty() {
                continue;
            }
            let collapsed = !searching && self.collapsed_workspaces.contains(&ws.id);
            let is_shell = |pane_id: &str| {
                pane_field(panes, pane_id, "pane_kind") == Some("shell")
                    || pane_field(panes, pane_id, "shell_path").is_some()
                    || matches!(
                        pane_field(panes, pane_id, "agent"),
                        Some("powershell" | "pwsh" | "bash" | "cmd" | "zsh")
                    )
            };
            let states: Vec<session_status::RowState> = group
                .iter()
                .map(|agent| {
                    session_status::row_state(
                        pane_field(panes, &agent.pane_id, "agent_status"),
                        is_shell(&agent.pane_id),
                        self.runtime_online,
                    )
                })
                .collect();
            let agent_count = group
                .iter()
                .filter(|agent| !is_shell(&agent.pane_id))
                .count();
            let header_state = session_status::aggregate(&states);
            let working = session_status::working_count(&states);
            let workspace_label = ws.label.clone();
            rows.push(TreeRow::Header {
                workspace: ws,
                collapsed,
                state: header_state,
                working,
                agent_count,
            });
            if collapsed {
                continue;
            }
            for (agent, state) in group.iter().zip(states.iter()) {
                let subtitle = pane_field(panes, &agent.pane_id, "cwd")
                    .or_else(|| pane_field(panes, &agent.pane_id, "shell_path"))
                    .or_else(|| pane_field(panes, &agent.pane_id, "shell"))
                    .unwrap_or_default()
                    .to_string();
                let brand = if is_shell(&agent.pane_id) {
                    IconName::SquareTerminal
                } else {
                    IconName::Bot
                };
                let elapsed = session_status::elapsed_label(
                    pane_field(panes, &agent.pane_id, "started_at"),
                    chrono::Utc::now(),
                );
                let suffix = elapsed
                    .map(|value| format!(" · session {value}"))
                    .unwrap_or_default();
                let location = pane_location_line(panes, &agent.pane_id, &workspace_label);
                let status_line = match state {
                    session_status::RowState::Working => format!("working{suffix}"),
                    session_status::RowState::Idle => format!("idle{suffix}"),
                    session_status::RowState::None => {
                        truncate_middle(&subtitle, LOCATION_PATH_CHARS)
                    }
                    session_status::RowState::Offline => "offline".to_string(),
                };
                let status_line =
                    if location.is_empty() || matches!(state, session_status::RowState::None) {
                        status_line
                    } else {
                        format!("{status_line} · {location}")
                    };
                let model_line = agent
                    .model_label
                    .clone()
                    .unwrap_or_else(|| "model unavailable".to_string());
                let display_name = if agent.title == workspace_label {
                    let fallback = agent.agent_name.trim();
                    if fallback.is_empty() {
                        "Session".to_string()
                    } else {
                        fallback.to_string()
                    }
                } else {
                    agent.title.clone()
                };
                rows.push(TreeRow::Pane {
                    agent: (*agent).clone(),
                    brand,
                    state: *state,
                    status_line,
                    model_line,
                    display_name,
                });
            }
        }
        rows
    }

    fn row_target(row: &TreeRow) -> (TreeCursor, &str) {
        match row {
            TreeRow::ProjectHeader { project_id, .. } => {
                (TreeCursor::Project(project_id.clone()), project_id.as_str())
            }
            TreeRow::Thread { thread, .. } => (
                TreeCursor::Thread(thread.id.clone()),
                thread.project_id.as_str(),
            ),
            TreeRow::Header { workspace, .. } => (
                TreeCursor::Header(workspace.id.clone()),
                workspace.id.as_str(),
            ),
            TreeRow::Pane { agent, .. } => (
                TreeCursor::Pane(agent.pane_id.clone()),
                agent.workspace_id.as_str(),
            ),
        }
    }

    /// The row-menu target a tree row owns, if it paints one. Only
    /// workspace headers and pane rows carry row controls; project
    /// headers and thread rows never open a menu.
    fn row_menu_target(row: &TreeRow) -> Option<RowTarget> {
        match row {
            TreeRow::Header { workspace, .. } => Some(RowTarget::Workspace(workspace.id.clone())),
            TreeRow::Pane { agent, .. } => Some(RowTarget::Pane(agent.pane_id.clone())),
            TreeRow::ProjectHeader { .. } | TreeRow::Thread { .. } => None,
        }
    }

    /// Whether `target` is still present in the visible rows. Used to
    /// prune stale menu/hover mirrors whose row left the tree
    /// (collapse, filter, snapshot removal): the framework popover
    /// then unmounts silently and `on_open_change` never fires, so
    /// without the prune the mirror would resurrect the next time
    /// the row reappears.
    fn target_in_rows(rows: &[TreeRow], target: &RowTarget) -> bool {
        rows.iter()
            .any(|row| Self::row_menu_target(row).as_ref() == Some(target))
    }

    fn cursor_index(&self, rows: &[TreeRow]) -> Option<usize> {
        let cursor = self.cursor.as_ref()?;
        rows.iter()
            .position(|row| Self::row_target(row).0 == *cursor)
    }

    fn apply_workspace_collapsed(&mut self, id: &str, collapsed: bool) -> bool {
        if self.collapsed_workspaces.contains(id) == collapsed {
            return false;
        }
        if collapsed {
            self.collapsed_workspaces.insert(id.to_string());
        } else {
            self.collapsed_workspaces.remove(id);
        }
        true
    }

    fn toggle_workspace(&mut self, id: &str, cx: &mut Context<Self>) {
        let collapsed = !self.collapsed_workspaces.contains(id);
        if self.apply_workspace_collapsed(id, collapsed) {
            cx.notify();
        }
    }

    fn http(&self, method: &str, path: &str, body: &Value) {
        if let Some(engine) = self.engine.clone() {
            let _ = engine.http(method, path, body);
        }
    }

    fn row_info(&self, target: &RowTarget, query: &str) -> Option<(String, AgentStatus)> {
        let rows = self.visible_rows(query);
        rows.iter().find_map(|row| match (target, row) {
            (RowTarget::Pane(id), TreeRow::Pane { agent, .. }) if id == &agent.pane_id => {
                Some((agent.title.clone(), agent.status))
            }
            (RowTarget::Workspace(id), TreeRow::Header { workspace, .. })
                if id == &workspace.id =>
            {
                Some((workspace.label.clone(), workspace.status))
            }
            _ => None,
        })
    }

    fn set_hovered(&mut self, target: &RowTarget, hovered: bool, cx: &mut Context<Self>) {
        let next = hovered.then(|| target.clone());
        if self.hovered_row != next {
            self.hovered_row = next;
            cx.notify();
        }
    }

    fn open_rename(&mut self, target: RowTarget, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        let title = self
            .row_info(&target, &query)
            .map(|(title, _)| title)
            .unwrap_or_default();
        self.rename_input.update(cx, |input, cx| {
            input.set_value(title, window, cx);
            input.select_all(window, cx);
        });
        self.inline_edit = Some(target);
        self.open_menu = None;
        self.rename_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.inline_edit = None;
        self.open_menu = None;
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.inline_edit.take() else {
            return;
        };
        let label = self.rename_input.read(cx).value().trim().to_string();
        if !label.is_empty() {
            match &target {
                RowTarget::Pane(id) => {
                    self.http(
                        "POST",
                        "/api/pane/rename",
                        &json!({ "pane_id": id, "label": label }),
                    );
                    cx.emit(SidebarEvent::PaneRenamed(id.clone()));
                }
                RowTarget::Workspace(id) => {
                    self.http(
                        "POST",
                        "/api/workspace/rename",
                        &json!({ "workspace_id": id, "label": label }),
                    );
                    cx.emit(SidebarEvent::WorkspaceRenamed(id.clone()));
                }
            }
            self.refresh();
        }
        self.open_menu = None;
        cx.notify();
    }

    fn perform_close(&mut self, target: &RowTarget, cx: &mut Context<Self>) {
        match target {
            RowTarget::Pane(id) => {
                self.http("POST", "/api/pane/close", &json!({ "pane_id": id }));
                self.refresh();
                cx.emit(SidebarEvent::PaneClosed(id.clone()));
            }
            RowTarget::Workspace(id) => {
                self.http(
                    "POST",
                    "/api/workspace/close",
                    &json!({ "workspace_id": id }),
                );
                self.refresh();
                cx.emit(SidebarEvent::CloseWorkspace(id.clone()));
            }
        }
        cx.notify();
    }

    fn request_close(&mut self, target: RowTarget, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        let (label, status) = self
            .row_info(&target, &query)
            .unwrap_or((String::new(), AgentStatus::Unknown));
        let running = session_status::state_of(status).is_working();
        self.open_menu = None;
        if !running {
            self.perform_close(&target, cx);
            return;
        }
        let entity = cx.entity();
        let pane = matches!(target, RowTarget::Pane(_));
        let title = if pane {
            "Close running agent?".to_string()
        } else {
            "Close running session?".to_string()
        };
        let description = if pane {
            "The agent is still running. Closing it will terminate it.".to_string()
        } else {
            format!("{label} is still running. Closing it will terminate the agent.")
        };
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let target = target.clone();
            let title = title.clone();
            let description = description.clone();
            alert
                .title(title)
                .description(description)
                .confirm()
                .ok_text("Close")
                .on_ok(move |_, _, app| {
                    entity.update(app, |this, cx| this.perform_close(&target, cx));
                    true
                })
        });
        cx.notify();
    }

    fn create_pane(&mut self, workspace_id: &str, cx: &mut Context<Self>) {
        let workspaces = self.workspaces();
        let workspace = if workspace_id.is_empty() {
            workspaces
                .iter()
                .find(|workspace| workspace.focused)
                .or_else(|| workspaces.first())
        } else {
            workspaces
                .iter()
                .find(|workspace| workspace.id == workspace_id)
        };
        let Some(workspace) = workspace.cloned() else {
            return;
        };
        let next = self
            .tabs(&workspace.id)
            .iter()
            .map(|tab| tab.number)
            .max()
            .unwrap_or(0)
            + 1;
        self.http(
            "POST",
            "/api/tab/create",
            &json!({
                "workspace_id": workspace.id,
                "agent": { "kind": workspace.agent },
                "label": format!("Tab {next}"),
            }),
        );
        self.refresh();
        cx.emit(SidebarEvent::PaneCreated(workspace.id.clone()));
        cx.notify();
    }

    fn move_cursor(&mut self, rows: &[TreeRow], index: usize) {
        let (cursor, _) = Self::row_target(&rows[index]);
        self.cursor = Some(cursor);
        // Keyboard navigation moves away from any row the framework
        // popover may be anchoring; drop the mirror so it cannot
        // resurrect when its row scrolls back into view.
        self.open_menu = None;
        self.scroll.scroll_to_item(index, ScrollStrategy::Top);
    }

    fn handle_tree_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.search_input.read(cx).value().to_string();
        let rows = self.visible_rows(&query);
        if rows.is_empty() {
            return;
        }
        let searching = !query.trim().is_empty();
        match event.keystroke.key.as_str() {
            "down" => {
                let index = match self.cursor_index(&rows) {
                    Some(current) => (current + 1).min(rows.len() - 1),
                    None => 0,
                };
                self.move_cursor(&rows, index);
                cx.notify();
            }
            "up" => {
                let index = match self.cursor_index(&rows) {
                    Some(current) => current.saturating_sub(1),
                    None => rows.len() - 1,
                };
                self.move_cursor(&rows, index);
                cx.notify();
            }
            "home" => {
                self.move_cursor(&rows, 0);
                cx.notify();
            }
            "end" => {
                self.move_cursor(&rows, rows.len() - 1);
                cx.notify();
            }
            "pageup" => {
                let index = match self.cursor_index(&rows) {
                    Some(current) => current.saturating_sub(TREE_PAGE_ROWS),
                    None => 0,
                };
                self.move_cursor(&rows, index);
                cx.notify();
            }
            "pagedown" => {
                let index = match self.cursor_index(&rows) {
                    Some(current) => (current + TREE_PAGE_ROWS).min(rows.len() - 1),
                    None => rows.len() - 1,
                };
                self.move_cursor(&rows, index);
                cx.notify();
            }
            "escape" => {
                // An open row menu holds focus (the framework popup owns
                // Escape there), so reaching the tree means no menu is up.
                self.clear_search(window, cx);
            }
            "enter" => {
                let Some(index) = self.cursor_index(&rows) else {
                    return;
                };
                match &rows[index] {
                    TreeRow::ProjectHeader { project_id, .. } if !searching => {
                        self.toggle_workspace(project_id, cx);
                    }
                    TreeRow::ProjectHeader { .. } => {}
                    TreeRow::Thread { thread, .. } => {
                        if let Some(pane_id) = thread.pane_id.clone() {
                            self.focus_pane_async(&pane_id, cx);
                            cx.emit(SidebarEvent::PaneFocused(pane_id));
                        }
                        cx.notify();
                    }
                    TreeRow::Header { workspace, .. } if !searching => {
                        self.toggle_workspace(&workspace.id, cx);
                    }
                    TreeRow::Header { .. } => {}
                    TreeRow::Pane { agent, .. } => {
                        let pane_id = agent.pane_id.clone();
                        self.focus_pane_async(&pane_id, cx);
                        cx.emit(SidebarEvent::PaneFocused(pane_id));
                        cx.notify();
                    }
                }
            }
            "left" | "right" => {
                let Some(index) = self.cursor_index(&rows) else {
                    return;
                };
                if searching {
                    return;
                }
                let (_, workspace_id) = Self::row_target(&rows[index]);
                let workspace_id = workspace_id.to_string();
                let collapse = event.keystroke.key == "left";
                if !self.apply_workspace_collapsed(&workspace_id, collapse) {
                    return;
                }
                if collapse {
                    match &rows[index] {
                        TreeRow::Pane { .. } => {
                            self.cursor = Some(TreeCursor::Header(workspace_id));
                        }
                        TreeRow::Thread { .. } => {
                            self.cursor = Some(TreeCursor::Project(workspace_id));
                        }
                        _ => {}
                    }
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn status_indicator(
        &self,
        pane_id: &str,
        status: AgentStatus,
        theme: &Theme,
    ) -> gpui_kit::AnyElement {
        let base = div()
            .id(format!("sidebar-pane-{pane_id}-status"))
            .test_support()
            .role(gpui_kit::Role::Image)
            .aria_label(session_status::badge_word(session_status::state_of(status)))
            .size(px(MARK_SIZE_PX))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        match session_status::state_of(status) {
            SessionState::Starting | SessionState::Running | SessionState::NeedsInput => base
                .child(
                    div()
                        .size(px(DOT_SIZE_PX))
                        .rounded_full()
                        .bg(Self::status_color(status, theme, self.pulse_phase)),
                )
                .into_any_element(),
            _ => base
                .child(
                    div()
                        .size(px(DOT_SIZE_PX))
                        .rounded_full()
                        .bg(theme.status_idle),
                )
                .into_any_element(),
        }
    }

    fn aggregate_indicator(
        &self,
        workspace_id: &str,
        state: session_status::RowState,
        theme: &Theme,
    ) -> gpui_kit::AnyElement {
        match state {
            session_status::RowState::Working => div()
                .id(format!("sidebar-workspace-{workspace_id}-state-status"))
                .test_support()
                .role(gpui_kit::Role::Image)
                .aria_label("Project working")
                .size(px(DOT_SIZE_PX))
                .rounded_full()
                .bg(Self::status_color(
                    AgentStatus::Working,
                    theme,
                    self.pulse_phase,
                ))
                .into_any_element(),
            session_status::RowState::Idle => div()
                .id(format!("sidebar-workspace-{workspace_id}-state-status"))
                .test_support()
                .role(gpui_kit::Role::Image)
                .aria_label("Project idle")
                .size(px(DOT_SIZE_PX))
                .rounded_full()
                .bg(theme.status_idle)
                .into_any_element(),
            session_status::RowState::None => div().into_any_element(),
            session_status::RowState::Offline => Icon::new(IconName::TriangleAlert)
                .size(px(ICON_SIZE_PX))
                .text_color(theme.warning_amber)
                .into_any_element(),
        }
    }

    fn rename_field(&self, id: &str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(format!("{id}-rename-input"))
            .test_support()
            .flex_1()
            .min_w(px(0.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    this.cancel_rename(cx);
                } else if ev.keystroke.key == "enter" {
                    this.commit_rename(cx);
                }
            }))
            .child(Input::new(&self.rename_input).w_full())
    }

    fn render_row_controls(
        &self,
        target: &RowTarget,
        row_height: f32,
        scale: f32,
        reveal: bool,
        status: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let prefix = match target {
            RowTarget::Pane(id) => format!("sidebar-pane-{id}"),
            RowTarget::Workspace(id) => format!("sidebar-workspace-{id}"),
        };
        let hovered = self.hovered_row.as_ref() == Some(target);
        let menu_open = self.open_menu.as_ref() == Some(target);
        let revealed = hovered || menu_open || reveal;
        let workspace_id_for_menu = match target {
            RowTarget::Workspace(id) => Some(id.clone()),
            RowTarget::Pane(_) => None,
        };
        let entity = cx.entity();
        // The framework popover owns the menu's open state; the row mirrors it
        // so an open menu keeps the row controls revealed.
        let mirror_target = target.clone();
        div()
            .absolute()
            .right_0()
            .top_0()
            .h(px(row_height))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0 * scale))
            .child(
                div().when(!revealed, |el| el.invisible()).child(
                    Button::new(format!("{prefix}-menu"))
                        .ghost()
                        .accessibility_label("Actions")
                        .icon(IconName::Ellipsis)
                        .tooltip(status.unwrap_or_else(|| "Actions".to_string()))
                        .h(px(row_height))
                        .min_h(px(row_height))
                        .min_w(px(TOUCH_TARGET_PX))
                        // Framework limitation (pinned gpui-component 1.0.0,
                        // `menu/popup_menu.rs`): `PopupMenuItem` has no
                        // `Styled` impl and no size/min-height setter, so
                        // each popup item's height is owned by the
                        // framework (its theme menu metrics), not by this
                        // row. The trigger and close buttons keep their
                        // own row-height sizing; do not try to size the
                        // items through the trigger.
                        .dropdown_menu({
                            let target = target.clone();
                            let entity = entity.clone();
                            let workspace_id = workspace_id_for_menu;
                            move |menu, _, _| {
                                let menu = match workspace_id.clone() {
                                    Some(id) => {
                                        let entity = entity.clone();
                                        menu.item(PopupMenuItem::new("New terminal here").on_click(
                                            move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.create_pane(&id, cx);
                                                    this.open_menu = None;
                                                    cx.notify();
                                                });
                                            },
                                        ))
                                    }
                                    None => menu,
                                };
                                menu.item(PopupMenuItem::new("Rename").on_click({
                                    let target = target.clone();
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.open_rename(target.clone(), window, cx)
                                        });
                                    }
                                }))
                                .item(
                                    PopupMenuItem::new("Close").on_click({
                                        let target = target.clone();
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.request_close(target.clone(), window, cx)
                                            });
                                        }
                                    }),
                                )
                            }
                        })
                        .on_open_change(move |open, _, cx| {
                            let next = open.then(|| mirror_target.clone());
                            entity.update(cx, |this, cx| {
                                if this.open_menu != next {
                                    this.open_menu = next;
                                    cx.notify();
                                }
                            });
                        }),
                ),
            )
            .child(
                div().when(!revealed, |el| el.invisible()).child(
                    Button::new(format!("{prefix}-close"))
                        .ghost()
                        .icon(IconName::X)
                        .tooltip("Close")
                        .h(px(row_height))
                        .min_h(px(row_height))
                        .min_w(px(TOUCH_TARGET_PX))
                        .on_click(cx.listener({
                            let target = target.clone();
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.request_close(target.clone(), window, cx);
                            }
                        })),
                ),
            )
    }

    fn render_tree_row(
        &self,
        row: &TreeRow,
        cursor: Option<&TreeCursor>,
        rail: bool,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let scale = theme.density_scale();
        match row {
            TreeRow::ProjectHeader {
                project_id,
                label,
                collapsed,
                thread_count,
            } => {
                let cursor_here = cursor == Some(&TreeCursor::Project(project_id.clone()));
                let focused = self.focus_handle.is_focused(window) && cursor_here;
                let chevron = if *collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                };
                div()
                    .id(format!("sidebar-project-{project_id}"))
                    .test_support()
                    .h(px(HEADER_ROW_PX))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SPACE_2 * scale))
                    .pl(px(SPACE_2 * scale))
                    .pr(px(SPACE_2 * scale))
                    .role(gpui_kit::Role::TreeItem)
                    .aria_expanded(!collapsed)
                    .aria_label(label.clone())
                    .when(cursor_here, |el| el.aria_active_descendant())
                    .when(focused, |el| el.bg(theme.selected_bg()))
                    .on_click(cx.listener({
                        let id = project_id.clone();
                        move |this, _, _, cx| {
                            if this.search_input.read(cx).value().trim().is_empty() {
                                this.toggle_workspace(&id, cx);
                            }
                        }
                    }))
                    .child(
                        Icon::new(chevron)
                            .size(px(12.0))
                            .text_color(theme.token_text_muted()),
                    )
                    .child(
                        div()
                            .id(format!("sidebar-project-{project_id}-label"))
                            .test_support()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme.font_ui_secondary()))
                            .text_color(theme.text_dim)
                            .child(if rail { String::new() } else { label.clone() }),
                    )
                    .child(
                        div()
                            .id(format!("sidebar-project-{project_id}-count"))
                            .test_support()
                            .aria_label(format!("{thread_count} threads"))
                            .flex_none()
                            .text_size(px(theme.font_ui_secondary()))
                            .text_color(theme.token_text_muted())
                            .child(if rail {
                                String::new()
                            } else {
                                thread_count.to_string()
                            }),
                    )
            }
            TreeRow::Thread {
                thread,
                brand,
                state,
                status_line,
                model_line,
            } => {
                let selected = thread.pane_id.as_deref().is_some_and(|pane_id| {
                    self.snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.get("focused_pane_id"))
                        .and_then(Value::as_str)
                        == Some(pane_id)
                });
                let cursor_here = cursor == Some(&TreeCursor::Thread(thread.id.clone()));
                let focused = self.focus_handle.is_focused(window) && cursor_here;
                let pane_id = thread.pane_id.clone();
                div()
                    .id(format!("sidebar-thread-{}", thread.id))
                    .test_support()
                    .role(gpui_kit::Role::Row)
                    .aria_selected(selected)
                    .aria_label(thread.label.clone())
                    .when(!status_line.is_empty(), |el| {
                        el.aria_description(status_line.clone())
                    })
                    .when(cursor_here, |el| el.aria_active_descendant())
                    .h(px(PANE_ROW_PX))
                    .w_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(SPACE_1 * scale))
                    .px(px(SPACE_3 * scale))
                    .when(selected, |el| el.bg(theme.selected_bg()))
                    .when(focused, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-thread-{}-focus-ring", thread.id))
                                .test_support()
                                .absolute()
                                .inset(px(2.0))
                                .rounded(px(RADIUS_SM))
                                .flex_none()
                                .focus_ring_style(window, cx),
                        )
                    })
                    .on_click(cx.listener({
                        let pane_id = pane_id.clone();
                        move |this, _, _, cx| {
                            if let Some(pane_id) = pane_id.clone() {
                                this.focus_pane_async(&pane_id, cx);
                                cx.emit(SidebarEvent::PaneFocused(pane_id));
                            }
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(SPACE_2 * scale))
                            .child(
                                div()
                                    .id(format!("sidebar-thread-{}-state", thread.id))
                                    .test_support()
                                    .w(px(MARK_SIZE_PX))
                                    .flex_none()
                                    .flex()
                                    .justify_center()
                                    .child(match state {
                                        session_status::RowState::Working
                                        | session_status::RowState::Idle => {
                                            self.status_indicator(&thread.id, thread.status, theme)
                                        }
                                        session_status::RowState::None => div().into_any_element(),
                                        session_status::RowState::Offline => {
                                            Icon::new(IconName::TriangleAlert)
                                                .size(px(ICON_SIZE_PX))
                                                .text_color(theme.warning_amber)
                                                .into_any_element()
                                        }
                                    }),
                            )
                            .child(
                                div()
                                    .id(format!("sidebar-thread-{}-brand", thread.id))
                                    .test_support()
                                    .aria_label(
                                        thread.agent.clone().unwrap_or_else(|| "Agent".to_string()),
                                    )
                                    .child(
                                        Icon::new(*brand)
                                            .size(px(ICON_SIZE_PX))
                                            .text_color(theme.token_text_muted()),
                                    ),
                            )
                            .child(
                                div()
                                    .id(format!("sidebar-thread-{}-title", thread.id))
                                    .test_support()
                                    .aria_label(thread.label.clone())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme.font_ui_body()))
                                    .text_color(theme.text_primary())
                                    .child(if rail {
                                        String::new()
                                    } else {
                                        thread.label.clone()
                                    }),
                            )
                            .child(
                                div()
                                    .id(format!("sidebar-thread-{}-model", thread.id))
                                    .test_support()
                                    .aria_label(model_line.clone())
                                    .flex_none()
                                    .truncate()
                                    .text_size(px(theme.font_ui_secondary()))
                                    .text_color(theme.token_text_muted())
                                    .child(if rail {
                                        String::new()
                                    } else {
                                        model_line.clone()
                                    }),
                            ),
                    )
                    .when(!status_line.is_empty() && !rail, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-thread-{}-location", thread.id))
                                .test_support()
                                .truncate()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.token_text_muted())
                                .child(status_line.clone()),
                        )
                    })
            }
            TreeRow::Header {
                workspace,
                collapsed,
                state,
                working,
                agent_count,
            } => {
                let id = workspace.id.clone();
                let editing = self.inline_edit.as_ref() == Some(&RowTarget::Workspace(id.clone()));
                let cursor_here = cursor == Some(&TreeCursor::Header(id.clone()));
                let focused = self.focus_handle.is_focused(window) && cursor_here;
                let chevron = if *collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                };
                let count = header_count(*working, *agent_count);
                div()
                    .id(format!("sidebar-workspace-{}", workspace.id))
                    .test_support()
                    .on_hover(cx.listener({
                        let target = RowTarget::Workspace(id.clone());
                        move |this, hovered: &bool, _, cx| {
                            this.set_hovered(&target, *hovered, cx);
                        }
                    }))
                    .h(px(HEADER_ROW_PX))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SPACE_2 * scale))
                    .pl(px(SPACE_2 * scale))
                    .pr(px(2.0 * TOUCH_TARGET_PX + SPACE_1 * scale))
                    .role(gpui_kit::Role::TreeItem)
                    .aria_expanded(!collapsed)
                    .aria_label(workspace.label.clone())
                    .aria_selected(workspace.focused)
                    .when(cursor_here, |el| el.aria_active_descendant())
                    .when(workspace.focused, |el| el.bg(theme.selected_bg()))
                    .when(focused, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-workspace-{id}-focus-ring"))
                                .test_support()
                                .absolute()
                                .inset(px(2.0))
                                .rounded(px(RADIUS_SM))
                                .flex_none()
                                .focus_ring_style(window, cx),
                        )
                    })
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| {
                            if this.search_input.read(cx).value().trim().is_empty() {
                                this.toggle_workspace(&id, cx);
                            }
                        }
                    }))
                    .child(
                        div()
                            .id(format!("sidebar-workspace-{}-state", workspace.id))
                            .test_support()
                            .w(px(MARK_SIZE_PX))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .child(self.aggregate_indicator(&workspace.id, *state, theme)),
                    )
                    .child(
                        Icon::new(chevron)
                            .size(px(12.0))
                            .text_color(theme.token_text_muted()),
                    )
                    .when(!editing, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-workspace-{}-label", workspace.id))
                                .test_support()
                                .aria_label(workspace.label.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.text_primary())
                                .child(if rail {
                                    String::new()
                                } else {
                                    workspace.label.clone()
                                }),
                        )
                    })
                    .when(editing, |el| {
                        el.child(self.rename_field(&format!("sidebar-workspace-{id}"), cx))
                    })
                    .child(
                        div()
                            .id(format!("sidebar-workspace-{}-count", workspace.id))
                            .test_support()
                            .aria_label(if count.is_empty() {
                                String::new()
                            } else {
                                format!("{count} working agents")
                            })
                            .flex_none()
                            .text_size(px(theme.font_ui_secondary()))
                            .text_color(theme.token_text_muted())
                            .child(if rail { String::new() } else { count }),
                    )
                    .child(self.render_row_controls(
                        &RowTarget::Workspace(id.clone()),
                        HEADER_ROW_PX,
                        scale,
                        focused || rail,
                        None,
                        cx,
                    ))
            }
            TreeRow::Pane {
                agent,
                brand,
                state,
                status_line,
                model_line,
                display_name,
            } => {
                let pane_id = agent.pane_id.clone();
                let editing = self.inline_edit.as_ref() == Some(&RowTarget::Pane(pane_id.clone()));
                let needs_input = matches!(agent.status, AgentStatus::Blocked);
                let selected = agent.selected;
                let cursor_here =
                    matches!(cursor, Some(TreeCursor::Pane(id)) if id == &agent.pane_id);
                let row_title = if agent.title.is_empty() {
                    display_name.clone()
                } else {
                    agent.title.clone()
                };
                let focused = self.focus_handle.is_focused(window)
                    && match cursor {
                        Some(TreeCursor::Pane(id)) => id == &agent.pane_id,
                        Some(TreeCursor::Project(_))
                        | Some(TreeCursor::Thread(_))
                        | Some(TreeCursor::Header(_)) => false,
                        None => selected,
                    };
                let keyboard_reveal = self.focus_handle.is_focused(window)
                    && matches!(cursor, Some(TreeCursor::Pane(id)) if id == &agent.pane_id);
                div()
                    .id(format!("sidebar-pane-{}", agent.pane_id))
                    .test_support()
                    .on_hover(cx.listener({
                        let target = RowTarget::Pane(pane_id.clone());
                        move |this, hovered: &bool, _, cx| {
                            this.set_hovered(&target, *hovered, cx);
                        }
                    }))
                    .role(gpui_kit::Role::Row)
                    .aria_selected(selected)
                    .aria_label(row_title)
                    .when(!status_line.is_empty(), |el| {
                        el.aria_description(status_line.clone())
                    })
                    .when(cursor_here, |el| el.aria_active_descendant())
                    .h(px(PANE_ROW_PX))
                    .w_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(SPACE_1 * scale))
                    .px(px(SPACE_3 * scale))
                    .when(selected, |el| el.bg(theme.selected_bg()))
                    .when(focused, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-pane-{}-focus-ring", agent.pane_id))
                                .test_support()
                                .absolute()
                                .inset(px(2.0))
                                .rounded(px(RADIUS_SM))
                                .flex_none()
                                .focus_ring_style(window, cx),
                        )
                    })
                    .on_click(cx.listener({
                        let pane_id = pane_id.clone();
                        move |this, _, _, cx| {
                            this.focus_pane_async(&pane_id, cx);
                            cx.emit(SidebarEvent::PaneFocused(pane_id.clone()));
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(SPACE_2 * scale))
                            .pr(px(96.0 * scale))
                            .child(
                                div()
                                    .id(format!("sidebar-pane-{}-state", agent.pane_id))
                                    .test_support()
                                    .w(px(MARK_SIZE_PX))
                                    .flex_none()
                                    .flex()
                                    .justify_center()
                                    .child(match state {
                                        session_status::RowState::Working
                                        | session_status::RowState::Idle => self.status_indicator(
                                            &agent.pane_id,
                                            agent.status,
                                            theme,
                                        ),
                                        session_status::RowState::None => div().into_any_element(),
                                        session_status::RowState::Offline => {
                                            Icon::new(IconName::TriangleAlert)
                                                .size(px(ICON_SIZE_PX))
                                                .text_color(theme.warning_amber)
                                                .into_any_element()
                                        }
                                    }),
                            )
                            .child(
                                div()
                                    .id(format!("sidebar-pane-{}-brand", agent.pane_id))
                                    .test_support()
                                    .aria_label(agent.agent_name.clone())
                                    .child(
                                        Icon::new(*brand)
                                            .size(px(ICON_SIZE_PX))
                                            .text_color(theme.token_text_muted()),
                                    ),
                            )
                            .when(!editing, |el| {
                                el.child(
                                    div()
                                        .id(format!("sidebar-pane-{}-title", agent.pane_id))
                                        .test_support()
                                        .aria_label(agent.title.clone())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(px(theme.font_ui_body()))
                                        .text_color(theme.text_primary())
                                        .child(if rail {
                                            String::new()
                                        } else {
                                            display_name.clone()
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .id(format!("sidebar-pane-{}-model", agent.pane_id))
                                    .test_support()
                                    .aria_label(model_line.clone())
                                    .flex_none()
                                    .truncate()
                                    .text_size(px(theme.font_ui_secondary()))
                                    .text_color(theme.token_text_muted())
                                    .child(if rail {
                                        String::new()
                                    } else {
                                        model_line.clone()
                                    }),
                            )
                            .when(editing, |el| {
                                el.child(self.rename_field(&format!("sidebar-pane-{pane_id}"), cx))
                            })
                            .when(needs_input, |el| {
                                el.child(
                                    div()
                                        .id(format!("sidebar-pane-{}-badge", agent.pane_id))
                                        .test_support()
                                        .flex_none()
                                        .text_size(px(theme.font_ui_secondary()))
                                        .text_color(theme.state_attention())
                                        .child("Needs Input"),
                                )
                            })
                            .child(self.render_row_controls(
                                &RowTarget::Pane(pane_id.clone()),
                                TOUCH_TARGET_PX,
                                scale,
                                keyboard_reveal || rail,
                                Some(if status_line.is_empty() {
                                    "Session".to_string()
                                } else {
                                    status_line.clone()
                                }),
                                cx,
                            )),
                    )
            }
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

    /// Status dot color for a protocol `AgentStatus`. Never rose (DESIGN.md
    /// §1): RUN is the working cyan, INPUT the blocked coral, DONE the
    /// emerald, ERROR the indicator ruby. Live statuses breathe between
    /// alpha 0.55 and 1.0 by `pulse` (DESIGN.md: RUN = blue/cyan pulse).
    fn status_color(status: AgentStatus, theme: &Theme, pulse: u32) -> gpui_kit::Rgba {
        session_status::badge_color(session_status::state_of(status), theme, pulse)
    }

    /// The runtime status live region, mounted directly above the search row
    /// for the sidebar's whole lifetime. The app's full-width header owns the
    /// window title and the sidebar toggle, so the sidebar carries no titlebar
    /// of its own (Orca anatomy: one title row, then Search).
    ///
    /// The region is persistent and swaps its content: it keeps
    /// `Role::Status` mounted whether or not the runtime is reachable, is an
    /// empty zero-footprint node while online, and holds the offline warning
    /// while unreachable. Screen readers announce changes to an
    /// already-mounted live region, so persistence is what makes the offline
    /// state reliably spoken. The region carries the "Runtime offline" label
    /// only while offline.
    fn render_runtime_status(&self, rail: bool, theme: &Theme, scale: f32) -> impl IntoElement {
        div()
            .id("sidebar-runtime-status")
            .test_support()
            .flex_shrink_0()
            .role(gpui_kit::Role::Status)
            .when(!self.runtime_online, |el| {
                el.aria_label("Runtime offline")
                    .child(self.render_offline_warning(rail, theme, scale))
            })
    }

    /// The offline warning content inside the persistent runtime status
    /// region: the alert icon and, outside the rail, the word "Offline".
    fn render_offline_warning(&self, rail: bool, theme: &Theme, scale: f32) -> impl IntoElement {
        div()
            .id("sidebar-offline-warning")
            .test_support()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(SPACE_1 * scale))
            .flex_shrink_0()
            .px(px(SPACE_4 * scale))
            .py(px(SPACE_2 * scale))
            .text_size(px(theme.font_ui_secondary()))
            .text_color(theme.warning_amber)
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(ICON_SIZE_PX))
                    .text_color(theme.warning_amber),
            )
            .when(!rail, |el| el.child("Offline"))
    }

    fn render_search_row(
        &self,
        rail: bool,
        theme: &Theme,
        scale: f32,
        query: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let searching = !query.trim().is_empty();
        div()
            .id("sidebar-search")
            .test_support()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(SPACE_2 * scale))
            .h(px(TOUCH_TARGET_PX))
            .flex_shrink_0()
            .px(px(SPACE_4 * scale))
            .child(
                Icon::new(IconName::Search)
                    .size(theme.scaled_icon_size())
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .id("sidebar-search-input")
                    .test_support()
                    .flex_1()
                    .min_w(px(0.0))
                    .when(!rail, |el| {
                        el.child(Input::new(&self.search_input).w_full())
                    })
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key.to_lowercase() == "escape" {
                            // An open row menu holds focus and owns Escape;
                            // reaching the search input means no menu is up.
                            this.clear_search(window, cx);
                        }
                    })),
            )
            .when(!rail && searching, |el| {
                el.child(
                    Button::new("sidebar-search-clear")
                        .ghost()
                        .icon(IconName::X)
                        .tooltip("Clear search")
                        .min_h(px(TOUCH_TARGET_PX))
                        .min_w(px(TOUCH_TARGET_PX))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_search(window, cx);
                        })),
                )
            })
    }

    fn render_bottom_bar(&self, scale: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        div()
            .id("sidebar-bottom-bar")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(SPACE_1 * scale))
            .h(px(40.0))
            .flex_shrink_0()
            .px(px(SPACE_4 * scale))
            .child(
                Button::new("sidebar-settings")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Settings).size(theme.scaled_icon_size()))
                    .tooltip("Settings")
                    .accessibility_label("Settings")
                    .min_h(px(TOUCH_TARGET_PX))
                    .min_w(px(TOUCH_TARGET_PX))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let opener = window
                            .focused(cx)
                            .or_else(|| Some(this.focus_handle.clone()));
                        cx.emit(SidebarEvent::OpenSettings(opener));
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
    }
}

fn parse_status(raw: Option<&str>) -> AgentStatus {
    raw.and_then(AgentStatus::from_wire)
        .unwrap_or(AgentStatus::Unknown)
}

/// The tab's pane ids in the engine's order. Snapshots carry `pane_ids`; older
/// ones only had pane rows, so fall back to filtering those by tab id.
fn ordered_pane_ids(tab: &Value, panes: Option<&Vec<Value>>) -> Vec<String> {
    if let Some(ids) = tab.get("pane_ids").and_then(Value::as_array) {
        return ids
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
    }
    let tab_id = tab.get("tab_id").and_then(Value::as_str);
    panes
        .map(|panes| {
            panes
                .iter()
                .filter(|pane| pane.get("tab_id").and_then(Value::as_str) == tab_id)
                .filter_map(|pane| {
                    pane.get("pane_id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn pane_field<'a>(panes: Option<&'a Vec<Value>>, pane_id: &str, field: &str) -> Option<&'a str> {
    panes?
        .iter()
        .find(|pane| pane.get("pane_id").and_then(Value::as_str) == Some(pane_id))?
        .get(field)?
        .as_str()
}

fn pane_location_line(panes: Option<&Vec<Value>>, pane_id: &str, workspace_label: &str) -> String {
    let branch = pane_field(panes, pane_id, "git_branch").filter(|value| !value.is_empty());
    let worktree = pane_field(panes, pane_id, "worktree_path").filter(|value| !value.is_empty());
    if branch.is_none() && worktree.is_none() {
        return String::new();
    }
    let path = worktree
        .or_else(|| pane_field(panes, pane_id, "cwd"))
        .unwrap_or(workspace_label);
    let path = truncate_middle(path, LOCATION_PATH_CHARS);
    match branch {
        Some(branch) => format!("{path} · {branch}"),
        None => path,
    }
}

fn matches_query(agent: &AgentRow, panes: Option<&Vec<Value>>, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if agent.title.to_lowercase().contains(needle) {
        return true;
    }
    ["cwd", "shell_path", "shell"].iter().any(|field| {
        pane_field(panes, &agent.pane_id, field)
            .is_some_and(|value| value.to_lowercase().contains(needle))
    })
}

pub fn focus_search(sidebar: &Entity<WorkspaceSidebar>, window: &mut Window, cx: &mut App) {
    sidebar.update(cx, |view, cx| view.focus_search(window, cx));
}

impl Render for WorkspaceSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        let scale = theme.density_scale();
        let rail = ShellLayout::for_width(f32::from(window.bounds().size.width)).rail;
        let query = self.search_input.read(cx).value().to_string();
        let rows = self.visible_rows(&query);
        // Prune stale mirrors whose row left the tree (collapse,
        // filter, snapshot removal). The popover unmounts silently
        // in that case and `on_open_change` never fires, so a stale
        // `open_menu` would resurrect the menu on re-expansion.
        if self
            .open_menu
            .as_ref()
            .is_some_and(|target| !Self::target_in_rows(&rows, target))
        {
            self.open_menu = None;
        }
        if self
            .hovered_row
            .as_ref()
            .is_some_and(|target| !Self::target_in_rows(&rows, target))
        {
            self.hovered_row = None;
        }
        let cursor = self
            .cursor
            .clone()
            .filter(|cursor| rows.iter().any(|row| Self::row_target(row).0 == *cursor));
        let empty = rows.is_empty();
        let searching = !query.trim().is_empty();
        let sizes = Rc::new(
            rows.iter()
                .map(|row| match row {
                    TreeRow::ProjectHeader { .. } => size(px(0.0), px(HEADER_ROW_PX)),
                    TreeRow::Thread { .. } => size(px(0.0), px(PANE_ROW_PX)),
                    TreeRow::Header { .. } => size(px(0.0), px(HEADER_ROW_PX)),
                    TreeRow::Pane { .. } => size(px(0.0), px(PANE_ROW_PX)),
                })
                .collect::<Vec<_>>(),
        );
        let tree = div()
            .id("sidebar-tree-viewport")
            .test_support()
            .flex_1()
            .min_h(px(0.0))
            .child(
                v_virtual_list(
                    cx.entity(),
                    "sidebar-tree",
                    sizes,
                    move |this, range, window, cx| {
                        // Silent-unmount robustness for the virtualized
                        // range: a row that scrolls out of the rendered
                        // range unmounts its popover silently (no
                        // `on_open_change`), leaving a stale mirror that
                        // would resurrect when the row scrolls back.
                        // Clear the mirrors for rows outside this range.
                        // Skipped for empty ranges and for gpui-base's
                        // `0..1` measure probe (`VirtualList::measure_item`
                        // renders a single off-screen item to measure
                        // it), which must never prune a live mirror.
                        let is_measure_probe = range.start == 0 && range.end == 1;
                        if !range.is_empty() && !is_measure_probe {
                            let in_range = |target: &RowTarget| {
                                rows.iter()
                                    .position(|row| {
                                        Self::row_menu_target(row).as_ref() == Some(target)
                                    })
                                    .is_some_and(|ix| range.contains(&ix))
                            };
                            if this.open_menu.as_ref().is_some_and(|t| !in_range(t)) {
                                this.open_menu = None;
                            }
                            if this.hovered_row.as_ref().is_some_and(|t| !in_range(t)) {
                                this.hovered_row = None;
                            }
                        }
                        range
                            .filter_map(|ix| rows.get(ix))
                            .map(|row| {
                                this.render_tree_row(row, cursor.as_ref(), rail, &theme, window, cx)
                                    .into_any_element()
                            })
                            .collect()
                    },
                )
                .track_scroll(&self.scroll),
            )
            .when(empty, |el| {
                el.child(
                    div()
                        .id("sidebar-empty")
                        .test_support()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(SPACE_2 * scale))
                        .px(px(SPACE_4 * scale))
                        .py(px(SPACE_2 * scale))
                        .text_size(px(12.0 * scale))
                        .text_color(theme.text_faint)
                        .when(searching && !rail, |el| {
                            el.aria_label("No panes match that search.")
                        })
                        .child(if rail {
                            String::new()
                        } else if searching {
                            "No panes match that search.".to_string()
                        } else {
                            "No workspaces yet — open a workspace to begin.".to_string()
                        })
                        .when(searching, |el| {
                            el.child(
                                Button::new("sidebar-empty-clear")
                                    .ghost()
                                    .label("Clear")
                                    .min_h(px(TOUCH_TARGET_PX))
                                    .min_w(px(TOUCH_TARGET_PX))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.clear_search(window, cx);
                                    })),
                            )
                        }),
                )
            });

        div()
            .id("workspace-sidebar")
            .test_support()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_tree_key(event, window, cx);
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.panel_bg())
            .rounded(px(theme.radius_panel()))
            .child(self.render_runtime_status(rail, &theme, scale))
            .child(self.render_search_row(rail, &theme, scale, &query, cx))
            .child(
                div()
                    .id("sidebar-projects-header")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(HEADER_ROW_PX))
                    .flex_shrink_0()
                    .px(px(SPACE_4 * scale))
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_muted())
                    .child(if rail {
                        String::new()
                    } else {
                        "Projects".to_string()
                    })
                    .when(!rail, |el| {
                        el.child(
                            Button::new("sidebar-new-workspace")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Plus).size(theme.scaled_icon_size()))
                                .tooltip("New workspace")
                                .accessibility_label("New workspace")
                                .min_h(px(TOUCH_TARGET_PX))
                                .min_w(px(TOUCH_TARGET_PX))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(SidebarEvent::NewWorkspace);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(tree)
            .child(self.render_bottom_bar(scale, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::rgb;
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use orion_core::runtime::PaneHandle;
    use orion_core::FrameSink;
    use std::sync::Mutex;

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

    crate::orion_test!(
        fn sidebar_renders_empty_state_without_panic(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            cx.draw(
                point(px(0.), px(0.)),
                size(px(264.), px(800.)),
                |window, cx| {
                    cx.new(|cx| WorkspaceSidebar::new(window, cx))
                        .into_any_element()
                },
            );
        }
    );

    #[::core::prelude::v1::test]
    fn truncate_middle_keeps_both_ends() {
        assert_eq!(truncate_middle("short", 12), "short");
        assert_eq!(truncate_middle("abcdef", 3), "a…f");
        assert_eq!(truncate_middle("abcdefgh", 5), "ab…gh");
        assert_eq!(
            truncate_middle("C:\\rust-projects\\orion", 10),
            "C:\\…\\orion"
        );
    }

    #[::core::prelude::v1::test]
    fn pane_location_line_middle_truncates_worktree_and_keeps_branch() {
        let panes = serde_json::json!([{
            "pane_id": "p1",
            "cwd": "/work/orion",
            "worktree_path": "C:/work/orion-wt",
            "git_branch": "feature/checkout-flow-v2",
        }]);
        assert_eq!(
            pane_location_line(panes.as_array(), "p1", "Orion"),
            "C:/work/orion-wt · feature/checkout-flow-v2",
            "a 16-char worktree fits the 24-char location budget untruncated"
        );
    }

    crate::orion_test!(
        fn pane_second_line_names_branch_worktree_and_model_state(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let mut snapshot = tree_snapshot();
            snapshot["panes"][0]["worktree_path"] = json!("C:/work/orion-wt");
            snapshot["panes"][0]["git_branch"] = json!("feature/checkout-flow-v2");
            snapshot["panes"][0]["model"] = json!("claude-sonnet-4-5");
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(snapshot));
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            let row = cx.update(|window, _| window.find("sidebar-pane-p1"));
            assert_eq!(
                row.label(),
                Some("Build"),
                "the pane row names itself by its title, not its status line"
            );
            assert_eq!(
                row.description(),
                Some("working · C:/work/orion-wt · feature/checkout-flow-v2"),
                "the row's second line (worktree within the 24-char budget and exact branch) is its description"
            );
            assert!(
                cx.update(|window, _| window.try_find_by_label("claude-sonnet-4-5"))
                    .is_some(),
                "the row renders the explicitly reported model"
            );
            assert_eq!(
                cx.update(|window, _| window.find_all_by_label("model unavailable").len()),
                2,
                "panes without a reported model show the plain-language unavailable state"
            );
        }
    );

    #[::core::prelude::v1::test]
    fn location_lines_use_the_wider_path_budget() {
        let long_path = "C:\\rust-projects\\orion\\worktree-alpha";
        let panes = serde_json::json!([{
            "pane_id": "p1",
            "cwd": "/work/orion",
            "worktree_path": long_path,
            "git_branch": "feature/x",
        }]);
        assert_eq!(
            pane_location_line(panes.as_array(), "p1", "Orion"),
            "C:\\rust-…\\worktree-alpha · feature/x",
            "pane location truncates at 24 chars, keeping the final segment"
        );

        let thread = ThreadEntry::parse(&json!({
            "id": "th-1", "project_id": "pr-1", "label": "Build",
            "worktree_path": long_path, "branch": "thread/build", "pane": null
        }))
        .expect("a thread row");
        assert_eq!(
            thread.location_line(),
            "thread/build · C:\\rust-…\\worktree-alpha",
            "thread location uses the same 24-char budget"
        );
    }

    #[::core::prelude::v1::test]
    fn status_parses_wire_names() {
        assert_eq!(parse_status(Some("working")), AgentStatus::Working);
        assert_eq!(parse_status(Some("blocked")), AgentStatus::Blocked);
        assert_eq!(parse_status(Some("done")), AgentStatus::Done);
        assert_eq!(parse_status(Some("error")), AgentStatus::Error);
        assert_eq!(parse_status(Some("idle")), AgentStatus::Idle);
        assert_eq!(parse_status(None), AgentStatus::Unknown);
    }

    #[::core::prelude::v1::test]
    fn status_dot_uses_theme_tokens_not_rose() {
        // Agent states never resolve to the chrome accent or the primary
        // fill; Working is the pulsing neutral-white dot.
        let theme = Theme::dark();
        for status in [
            AgentStatus::Idle,
            AgentStatus::Working,
            AgentStatus::Blocked,
            AgentStatus::Done,
            AgentStatus::Error,
        ] {
            let color = WorkspaceSidebar::status_color(status, &theme, 8);
            assert_ne!(color, theme.accent, "{:?} must not be the accent", status);
            assert_ne!(color, theme.primary, "{:?} must not be the primary", status);
        }
        assert_eq!(
            WorkspaceSidebar::status_color(AgentStatus::Working, &theme, 8),
            theme.status_working
        );
        assert_eq!(
            WorkspaceSidebar::status_color(AgentStatus::Working, &theme, 8),
            rgb(0xececec)
        );
    }

    #[::core::prelude::v1::test]
    fn thread_rows_parse_the_list_route_and_describe_their_location() {
        let row = json!({
            "id": "th-1", "project_id": "pr-1", "project_label": "Orion",
            "label": "Build", "worktree_path": "/work/orion/.orion/threads/build",
            "branch": "thread/build",
            "pane": {
                "pane_id": "pane-th", "status": "working", "model": "opus",
                "agent": "claude", "agent_label": "Claude Code"
            }
        });
        let thread = ThreadEntry::parse(&row).expect("a thread row");
        assert_eq!(thread.id, "th-1");
        assert_eq!(thread.project_id, "pr-1");
        assert_eq!(thread.project_label, "Orion");
        assert_eq!(thread.label, "Build");
        assert_eq!(thread.pane_id.as_deref(), Some("pane-th"));
        assert_eq!(thread.status, AgentStatus::Working);
        assert_eq!(thread.model.as_deref(), Some("opus"));
        assert_eq!(thread.agent.as_deref(), Some("Claude Code"));
        assert!(thread.location_line().contains("thread/build"));
        assert!(thread_matches(&thread, "orion"));
        assert!(thread_matches(&thread, "build"));
        assert!(!thread_matches(&thread, "unrelated"));

        let plain = ThreadEntry::parse(&json!({
            "id": "th-2", "project_id": "pr-2", "label": "Scratch", "pane": null
        }))
        .expect("a thread row without a pane");
        assert_eq!(plain.project_label, "Project");
        assert!(plain.pane_id.is_none());
        assert_eq!(plain.status, AgentStatus::Idle);
        assert!(plain.location_line().is_empty());
        assert!(ThreadEntry::parse(&json!({ "project_id": "pr-1" })).is_none());
    }

    crate::orion_test!(
        fn the_sidebar_renders_a_fixture_snapshot_with_stable_rows(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            use gpui_kit::test::TestWindowExt;
            use orion_core::runtime::PaneHandle;
            use orion_core::FrameSink;
            use std::cell::RefCell;
            use std::rc::Rc;

            struct FixtureRuntime {
                snapshot: Value,
            }

            impl Runtime for FixtureRuntime {
                fn identity(&self) -> Value {
                    json!({ "version": "fixture", "protocol": 1 })
                }

                fn http(&self, method: &str, path: &str, _body: &Value) -> (u16, Value) {
                    if method == "GET" && path == "/api/session" {
                        return (200, json!({ "snapshot": self.snapshot }));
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
                    self.snapshot.clone()
                }

                fn restore(&self) {}
            }

            let snapshot = json!({
                "workspaces": [{
                    "workspace_id": "ws-1", "label": "Orion", "active_tab_id": "tab-1",
                    "focused": true, "agent_status": "idle"
                }],
                "tabs": [{
                    "tab_id": "tab-1", "workspace_id": "ws-1", "label": "main",
                    "pane_ids": ["p1"], "active_pane_id": "p1", "focused": true,
                    "agent_status": "idle"
                }],
                "panes": [{
                    "pane_id": "p1", "workspace_id": "ws-1", "tab_id": "tab-1",
                    "label": "Build", "display_agent": "claude", "cwd": "/work/orion",
                    "agent_status": "idle", "focused": true
                }],
                "focused_pane_id": "p1",
            });
            let runtime: Arc<dyn Runtime> = Arc::new(FixtureRuntime { snapshot });
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| {
                root.update(app, |view, _cx| view.attach(Arc::clone(&runtime)));
            });

            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-workspace-ws-1").is_some()),
                "the fixture workspace is on screen"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "the fixture pane is on screen"
            );

            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-workspace-ws-1").is_some()),
                "the workspace keeps its identity across renders"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "the pane keeps its identity across renders"
            );

            let events = Rc::new(RefCell::new(Vec::new()));
            let collected = events.clone();
            // The subscription must outlive the click, or the event goes nowhere.
            let subscription = cx.update(|_window, app| {
                app.subscribe(&root, move |_entity, event: &SidebarEvent, _cx| {
                    collected.borrow_mut().push(event.clone());
                })
            });
            cx.update(|window, cx| window.click("sidebar-pane-p1", cx));
            assert!(
                events
                    .borrow()
                    .contains(&SidebarEvent::PaneFocused("p1".to_string())),
                "clicking the row reports its pane: {:?}",
                events.borrow()
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn threads_group_under_their_project_and_own_their_workspace_row(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            use gpui_kit::test::TestWindowExt;
            use std::cell::RefCell;
            use std::rc::Rc;

            let snapshot = json!({
                "workspaces": [
                    {
                        "workspace_id": "th-1", "label": "Build", "active_tab_id": "tab-th",
                        "focused": true, "agent_status": "working"
                    },
                    {
                        "workspace_id": "ws-2", "label": "Other", "active_tab_id": "tab-2",
                        "focused": false, "agent_status": "idle"
                    }
                ],
                "tabs": [
                    {
                        "tab_id": "tab-th", "workspace_id": "th-1", "label": "main",
                        "pane_ids": ["pane-th"], "active_pane_id": "pane-th",
                        "focused": true, "agent_status": "working"
                    },
                    {
                        "tab_id": "tab-2", "workspace_id": "ws-2", "label": "main",
                        "pane_ids": ["pane-2"], "active_pane_id": "pane-2",
                        "focused": false, "agent_status": "idle"
                    }
                ],
                "panes": [
                    {
                        "pane_id": "pane-th", "workspace_id": "th-1", "tab_id": "tab-th",
                        "label": "Build", "display_agent": "claude", "cwd": "/work/orion",
                        "agent_status": "working", "focused": true,
                        "worktree_path": "/work/orion/.orion/threads/build",
                        "git_branch": "thread/build"
                    },
                    {
                        "pane_id": "pane-2", "workspace_id": "ws-2", "tab_id": "tab-2",
                        "label": "Other", "display_agent": "codex", "cwd": "/work/other",
                        "agent_status": "idle", "focused": false
                    }
                ],
                "focused_pane_id": "pane-th",
            });
            let fixture = Arc::new(TreeFixture::new(snapshot));
            fixture.answer_threads(json!({ "threads": [{
                "id": "th-1", "project_id": "pr-1", "project_label": "Orion",
                "label": "Build", "worktree_path": "/work/orion/.orion/threads/build",
                "branch": "thread/build",
                "pane": {
                    "pane_id": "pane-th", "status": "working", "model": "opus",
                    "agent": "claude", "agent_label": "Claude Code"
                }
            }] }));
            let runtime: Arc<dyn Runtime> = fixture;
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find("sidebar-project-pr-1").is_some()),
                "the project header is in the tree"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-thread-th-1").is_some()),
                "the thread row is in the tree"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-workspace-th-1").is_none()),
                "a thread's workspace does not repeat as a workspace row"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-workspace-ws-2").is_some()),
                "a workspace without a thread is still listed"
            );

            let events = Rc::new(RefCell::new(Vec::new()));
            let collected = events.clone();
            let subscription = cx.update(|_window, app| {
                app.subscribe(&root, move |_entity, event: &SidebarEvent, _cx| {
                    collected.borrow_mut().push(event.clone());
                })
            });
            cx.update(|window, cx| window.click("sidebar-thread-th-1", cx));
            assert!(
                events
                    .borrow()
                    .contains(&SidebarEvent::PaneFocused("pane-th".to_string())),
                "clicking a thread reports its pane: {:?}",
                events.borrow()
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn branch_count_counts_distinct_nonempty_thread_branches(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            // No threads answered yet: the count is zero, so the status bar
            // omits the segment entirely.
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            assert_eq!(
                cx.update(|_, app| root.read(app).branch_count()),
                0,
                "no threads, no branches"
            );

            let fixture = Arc::new(TreeFixture::new(json!({
                "workspaces": [], "tabs": [], "panes": [], "focused_pane_id": null,
            })));
            fixture.answer_threads(json!({ "threads": [
                { "id": "th-1", "project_id": "pr-1", "label": "One",
                  "branch": "thread/build", "pane": null },
                { "id": "th-2", "project_id": "pr-1", "label": "Two",
                  "branch": "thread/build", "pane": null },
                { "id": "th-3", "project_id": "pr-1", "label": "Three",
                  "branch": "feature/checkout", "pane": null },
                { "id": "th-4", "project_id": "pr-1", "label": "Four",
                  "branch": "", "pane": null },
                { "id": "th-5", "project_id": "pr-1", "label": "Five", "pane": null },
            ] }));
            let runtime: Arc<dyn Runtime> = fixture;
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|_, app| root.read(app).branch_count()),
                2,
                "duplicates, an empty name and a missing branch never count"
            );
        }
    );

    crate::orion_test!(
        fn thread_row_trailing_joins_the_snapshot_panes_age(cx: &mut gpui_kit::TestAppContext) {
            let started = chrono::Utc::now() - chrono::Duration::minutes(2);
            let snapshot = json!({
                "workspaces": [{
                    "workspace_id": "th-1", "label": "Build", "active_tab_id": "tab-th",
                    "focused": true, "agent_status": "working"
                }],
                "tabs": [{
                    "tab_id": "tab-th", "workspace_id": "th-1", "label": "main",
                    "pane_ids": ["pane-th"], "active_pane_id": "pane-th",
                    "focused": true, "agent_status": "working"
                }],
                "panes": [{
                    "pane_id": "pane-th", "workspace_id": "th-1", "tab_id": "tab-th",
                    "label": "Build", "display_agent": "claude", "cwd": "/work/orion",
                    "agent_status": "working", "focused": true,
                    "started_at": started.to_rfc3339()
                }],
                "focused_pane_id": "pane-th",
            });
            let fixture = Arc::new(TreeFixture::new(snapshot));
            fixture.answer_threads(json!({ "threads": [{
                "id": "th-1", "project_id": "pr-1", "project_label": "Orion",
                "label": "Build",
                "pane": {
                    "pane_id": "pane-th", "status": "working", "model": "opus",
                    "agent": "claude", "agent_label": "Claude Code"
                }
            }] }));
            let runtime: Arc<dyn Runtime> = fixture;
            let (_root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| _root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find_by_label("opus · 2m").is_some()),
                "the thread trailing joins model and the snapshot pane's age"
            );
            let row = cx.update(|window, _| window.find("sidebar-thread-th-1"));
            assert_eq!(
                row.label(),
                Some("Build"),
                "the thread row names itself by its label, not its status line"
            );
        }
    );

    crate::orion_test!(
        fn clicking_a_pane_activates_it_and_moves_the_tree_selection(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|window, _| window.find("sidebar-pane-p1").selected()),
                Some(true),
                "the focused pane starts selected"
            );
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-pane-p2").selected()),
                Some(false),
                "other panes start unselected"
            );

            cx.update(|window, cx| window.click("sidebar-pane-p3", cx));
            settle_focus(&root, cx);

            let focus_calls: Vec<_> = fixture
                .calls()
                .into_iter()
                .filter(|(method, path, _)| method == "POST" && path == "/api/pane/focus")
                .collect();
            assert_eq!(
                focus_calls,
                vec![(
                    "POST".to_string(),
                    "/api/pane/focus".to_string(),
                    json!({ "pane_id": "p3" })
                )],
                "the click sends the existing focus route exactly once"
            );
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-pane-p3").selected()),
                Some(true),
                "the activated pane becomes selected"
            );
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-pane-p1").selected()),
                Some(false),
                "the previous pane is no longer selected"
            );
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-workspace-ws-2").selected()),
                Some(true),
                "the activated pane's workspace is evident in the tree"
            );
        }
    );

    crate::orion_test!(
        fn tree_focus_puts_a_ring_inside_the_selected_row_only(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_none()),
                "an unfocused tree has no row ring"
            );

            let handle = cx.update(|_, app| root.read(app).focus_handle().clone());
            cx.update(|window, app| handle.focus(window, app));
            cx.update(|window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|window, _| window.find("workspace-sidebar").focused()),
                Some(true),
                "the tree holds keyboard focus"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
                "the selected row shows the focus ring"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p2-focus-ring").is_none()),
                "unselected rows do not show a ring"
            );

            let (row, ring) = cx.update(|window, _| {
                (
                    window.find("sidebar-pane-p1").bounds(),
                    window.find("sidebar-pane-p1-focus-ring").bounds(),
                )
            });
            assert!(
                ring.top() >= row.top()
                    && ring.bottom() <= row.bottom()
                    && ring.left() >= row.left()
                    && ring.right() <= row.right(),
                "the ring stays inside the row, not around the sidebar"
            );
        }
    );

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

    crate::orion_test!(
        fn every_status_uses_the_shared_accessible_name(cx: &mut gpui_kit::TestAppContext) {
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(status_snapshot()));
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(Arc::clone(&runtime))));
            cx.update(|window, cx| window.render_frame(cx));

            for label in ["Idle", "Working", "Waiting", "Done", "Error", "Starting"] {
                let _ = cx.update(|window, _| window.find_by_label(label));
            }
        }
    );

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

    crate::orion_test!(
        fn workspaces_group_their_panes_and_collapse_together(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            for id in [
                "sidebar-workspace-ws-1",
                "sidebar-workspace-ws-2",
                "sidebar-pane-p1",
                "sidebar-pane-p2",
                "sidebar-pane-p3",
            ] {
                assert!(
                    cx.update(|window, _| window.try_find(id).is_some()),
                    "{id} is in the tree"
                );
            }
            let _ = cx.update(|window, _| window.find_by_label("2 working agents"));

            cx.update(|window, cx| window.click("sidebar-new-workspace", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "the create control does not collapse its group"
            );

            cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "collapsing a workspace hides its panes"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()),
                "every pane in the group is hidden"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p3").is_some()),
                "another workspace stays expanded"
            );
            let _ = cx.update(|window, _| window.find_by_label("2 working agents"));

            cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "the header expands its group again"
            );
        }
    );

    crate::orion_test!(
        fn pane_rows_name_status_and_show_a_monospace_subtitle(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            for label in ["Working", "Waiting"] {
                assert!(
                    cx.update(|window, _| window.try_find_by_label(label).is_some()),
                    "the {label} status indicator is named"
                );
            }
            let shell_row = cx.update(|window, _| window.find("sidebar-pane-p3"));
            assert_eq!(
                shell_row.label(),
                Some("Deploy"),
                "the shell pane row names itself by its title"
            );
            assert_eq!(
                shell_row.description(),
                Some("/bin/bash"),
                "the shell path subtitle is the row's description"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p2-badge").is_some()),
                "the needs-input badge is present"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-status-section").is_none()),
                "the old Working and Settled sections are gone"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-status").is_some()),
                "the left indicator owns the status"
            );
        }
    );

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

    crate::orion_test!(
        fn collapse_survives_sidebar_hide_and_show(cx: &mut gpui_kit::TestAppContext) {
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(tree_snapshot()));
            let (root, cx) = cx.add_window_view(|window, cx| MountHarness {
                sidebar: cx.new(|cx| WorkspaceSidebar::new(window, cx)),
                mounted: true,
            });
            let sidebar = cx.update(|_, app| root.read(app).sidebar.clone());
            cx.update(|_, app| {
                sidebar.update(app, |view, _cx| view.attach(Arc::clone(&runtime)));
            });
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "the header collapsed the group"
            );

            for mounted in [false, true] {
                cx.update(|_, app| {
                    root.update(app, |harness, cx| {
                        harness.mounted = mounted;
                        cx.notify();
                    });
                });
                cx.update(|window, cx| window.render_frame(cx));
            }
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "the collapse choice survives a hide/show cycle"
            );

            cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "the header still expands the group"
            );
        }
    );

    crate::orion_test!(
        fn tree_rows_use_precomputed_header_and_pane_heights(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            let header = cx.update(|window, _| {
                window
                    .try_find("sidebar-workspace-ws-1")
                    .expect("the header")
                    .bounds()
            });
            let pane = cx.update(|window, _| {
                window
                    .try_find("sidebar-pane-p1")
                    .expect("the pane")
                    .bounds()
            });
            assert_eq!(f32::from(header.size.height), 30.0);
            assert_eq!(f32::from(pane.size.height), 48.0);
        }
    );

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

    crate::orion_test!(
        fn project_first_rows_and_offline_warning(cx: &mut gpui_kit::TestAppContext) {
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(project_first_snapshot()));
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            let order = [
                "sidebar-workspace-ws-1",
                "sidebar-pane-p1",
                "sidebar-pane-p2",
                "sidebar-workspace-ws-2",
                "sidebar-pane-p3",
                "sidebar-pane-p4",
            ];
            let tops: Vec<f32> = order
                .iter()
                .map(|id| {
                    f32::from(
                        cx.update(|window, _| {
                            window
                                .try_find(*id)
                                .unwrap_or_else(|| panic!("{id} is rendered"))
                        })
                        .bounds()
                        .origin
                        .y,
                    )
                })
                .collect();
            assert!(
                tops.windows(2).all(|pair| pair[0] < pair[1]),
                "each project header precedes its panes: {tops:?}"
            );

            for id in [
                "sidebar-pane-p1",
                "sidebar-pane-p2",
                "sidebar-pane-p3",
                "sidebar-pane-p4",
            ] {
                let height = cx.update(|window, _| f32::from(window.find(id).bounds().size.height));
                assert_eq!(height, PANE_ROW_PX, "{id} keeps the 48px pane bound");
            }
            for id in ["sidebar-workspace-ws-1", "sidebar-workspace-ws-2"] {
                let height = cx.update(|window, _| f32::from(window.find(id).bounds().size.height));
                assert_eq!(height, HEADER_ROW_PX, "{id} keeps the 30px header bound");
            }
            cx.update(|window, cx| window.hover("sidebar-workspace-ws-1", cx));
            for id in [
                "sidebar-workspace-ws-1-menu",
                "sidebar-workspace-ws-1-close",
            ] {
                let height = cx.update(|window, _| f32::from(window.find(id).bounds().size.height));
                assert!(
                    height <= HEADER_ROW_PX,
                    "{id} fits inside the 30px header row, got {height}px"
                );
            }

            assert_eq!(
                cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::TreeItem).len()),
                2,
                "exactly two project headers, no host group"
            );
            assert_eq!(
                cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::Row).len()),
                4,
                "exactly four session rows, no host group"
            );
            let host_paths: Vec<String> = cx.update(|window, _| {
                window
                    .elements()
                    .iter()
                    .map(|element| format!("{:?}", element.path()))
                    .filter(|path| path.to_ascii_lowercase().contains("host"))
                    .collect()
            });
            assert!(host_paths.is_empty(), "no host-group ids: {host_paths:?}");
            assert!(
                cx.update(|window, _| window.try_find("sidebar-titlebar").is_none()),
                "the sidebar carries no titlebar of its own; the app header owns the title row"
            );

            focus_tree(&root, cx);
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
                "the focused row owns the rose ring"
            );
            for id in [
                "sidebar-pane-p2-focus-ring",
                "sidebar-pane-p3-focus-ring",
                "sidebar-pane-p4-focus-ring",
                "sidebar-workspace-ws-1-focus-ring",
                "sidebar-workspace-ws-2-focus-ring",
            ] {
                assert!(
                    cx.update(|window, _| window.try_find(id).is_none()),
                    "{id} is absent"
                );
            }
            let ring_paths: Vec<String> = cx.update(|window, _| {
                window
                    .elements()
                    .iter()
                    .map(|element| format!("{:?}", element.path()))
                    .filter(|path| path.contains("focus-ring"))
                    .collect()
            });
            assert_eq!(ring_paths.len(), 1, "one rose ring only: {ring_paths:?}");

            assert_eq!(
                cx.update(|window, _| {
                    window
                        .elements()
                        .iter()
                        .filter(|element| {
                            element.role() == Some(gpui_kit::Role::Row)
                                && element.description() == Some("working")
                        })
                        .count()
                }),
                3,
                "three cached working rows carry 'working' as their description while online"
            );
            cx.update(|_, app| {
                root.update(app, |view, cx| {
                    view.set_runtime_online(false, cx);
                    view.refresh();
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|window, _| {
                    window
                        .elements()
                        .iter()
                        .filter(|element| {
                            element.role() == Some(gpui_kit::Role::Row)
                                && element.description() == Some("offline")
                        })
                        .count()
                }),
                4,
                "every pane row reads offline in its description when the runtime is unreachable"
            );
            assert_eq!(
                cx.update(|window, _| {
                    window
                        .elements()
                        .iter()
                        .filter(|element| {
                            element.role() == Some(gpui_kit::Role::Row)
                                && element.description() == Some("working")
                        })
                        .count()
                }),
                0,
                "no cached working text survives the offline override"
            );
            assert_eq!(
                cx.update(|window, _| window.find_all("sidebar-offline-warning").len()),
                1,
                "exactly one offline warning id"
            );
            assert_eq!(
                cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::Status).len()),
                1,
                "exactly one status live region announces the offline warning"
            );
            assert!(
                cx.update(|window, _| window.try_find_by_label("Runtime offline").is_some()),
                "the warning carries a plain-language accessible name"
            );
        }
    );

    fn type_query(cx: &mut gpui_kit::VisualTestContext, text: &str) {
        cx.update(|window, cx| {
            window.click("sidebar-search-input", cx);
            window.input(text, cx);
        });
    }

    crate::orion_test!(
        fn search_filters_panes_by_title_cwd_and_shell(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            type_query(cx, "BUILD");
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()));
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()));
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p3").is_none()));

            cx.update(|window, cx| window.click("sidebar-search-clear", cx));
            type_query(cx, "orion/docs");
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()));
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()));

            cx.update(|window, cx| window.click("sidebar-search-clear", cx));
            type_query(cx, "bash");
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p3").is_some()));
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()));
        }
    );

    crate::orion_test!(
        fn search_expands_matching_groups_only_in_the_filtered_view(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()));

            type_query(cx, "review");
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
                "a matching group expands while filtering"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "non-matching panes stay hidden"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-workspace-ws-2").is_none()),
                "empty groups are hidden"
            );

            cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
                "a header click cannot change collapse state while filtering"
            );

            cx.update(|window, cx| window.click("sidebar-search-clear", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()),
                "the stored collapse choice returns unchanged"
            );
        }
    );

    crate::orion_test!(
        fn search_keeps_selection_and_offers_a_clearable_empty_state(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-pane-p1").selected()),
                Some(true)
            );

            type_query(cx, "deploy");
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-pane-p3").selected()),
                Some(false),
                "a result is not selected automatically"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "the selected pane can be filtered out"
            );

            cx.update(|window, cx| window.click("sidebar-search-clear", cx));
            type_query(cx, "nothing-matches");
            let _ = cx.update(|window, _| window.find_by_label("No panes match that search."));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-empty-clear").is_some()),
                "the empty state has a Clear control"
            );

            cx.update(|window, cx| window.click("sidebar-empty-clear", cx));
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-pane-p1").selected()),
                Some(true),
                "clearing restores the original selection"
            );
        }
    );

    crate::orion_test!(
        fn escape_clears_search_and_returns_focus_to_the_tree(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            type_query(cx, "bash");
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()));

            cx.update(|window, cx| window.press("escape", cx));
            assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()));
            assert_eq!(
                cx.update(|window, _| window.find("workspace-sidebar").focused()),
                Some(true),
                "Escape hands focus back to the tree"
            );
        }
    );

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

    crate::orion_test!(
        fn sidebar_settings_icon_reports_open_settings(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            let (events, subscription) = collect_events(&root, cx);

            cx.update(|window, cx| window.click("sidebar-settings", cx));
            assert!(
                events
                    .borrow()
                    .iter()
                    .any(|event| matches!(event, SidebarEvent::OpenSettings(_))),
                "the settings icon asks the app to open Settings"
            );
            assert!(
                events
                    .borrow()
                    .iter()
                    .any(|event| matches!(event, SidebarEvent::OpenSettings(Some(_)))),
                "the settings icon passes its focus so Settings can restore it"
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn lens_controls_left_the_sidebar_chrome(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            for id in [
                "sidebar-terminal-toolbar",
                "sidebar-terminal-footer",
                "sidebar-chat-footer",
            ] {
                assert!(
                    cx.update(|window, _| window.try_find(id).is_none()),
                    "{id} is no longer in the sidebar chrome"
                );
            }
            assert!(
                cx.update(|window, _| window.try_find("sidebar-new-workspace").is_some()),
                "the Projects section owns the single new-workspace control"
            );
        }
    );

    crate::orion_test!(
        fn footer_settings_reports_open_settings(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            let (events, subscription) = collect_events(&root, cx);

            cx.update(|window, cx| window.click("sidebar-settings", cx));
            assert!(
                events
                    .borrow()
                    .iter()
                    .any(|event| matches!(event, SidebarEvent::OpenSettings(_))),
                "the footer settings control asks the app to open settings"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-help").is_none()),
                "the footer help control is gone"
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn arrow_keys_move_the_focus_cursor_over_headers_and_panes(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            focus_tree(&root, cx);

            cx.update(|window, cx| window.press("down", cx));
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-focus-ring")
                    .is_some()),
                "the first Down puts the cursor on the first header"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_none()),
                "the first Down does not skip the header"
            );

            cx.update(|window, cx| window.press("down", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
                "Down advances onto the first pane"
            );
            cx.update(|window, cx| window.press("down", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p2-focus-ring").is_some()),
                "Down walks the visible panes in display order"
            );

            cx.update(|window, cx| window.press("up", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
                "Up moves back one visible row"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-focus-ring")
                    .is_none()),
                "only the cursor row carries a ring"
            );
        }
    );

    fn tree_ring_present(cx: &mut gpui_kit::VisualTestContext, id: &'static str) -> bool {
        cx.update(|window, _| window.try_find(id).is_some())
    }

    fn sidebar_cursor(
        root: &Entity<WorkspaceSidebar>,
        cx: &mut gpui_kit::VisualTestContext,
    ) -> Option<TreeCursor> {
        cx.update(|_, app| root.read(app).cursor.clone())
    }

    crate::orion_test!(
        fn home_end_and_page_keys_move_the_tree_cursor(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            focus_tree(&root, cx);

            // Rows: ws-1 header, p1, p2, ws-2 header, p3.
            cx.update(|window, cx| window.press("pagedown", cx));
            assert!(
                tree_ring_present(cx, "sidebar-pane-p3-focus-ring"),
                "PageDown with no cursor starts on the last row"
            );
            assert!(
                !tree_ring_present(cx, "sidebar-pane-p1-focus-ring"),
                "the initially selected pane loses the ring once the cursor moves"
            );

            cx.update(|window, cx| window.press("pageup", cx));
            assert!(
                tree_ring_present(cx, "sidebar-workspace-ws-1-focus-ring"),
                "PageUp from the last row clamps to the first row"
            );

            cx.update(|window, cx| window.press("end", cx));
            assert!(
                tree_ring_present(cx, "sidebar-pane-p3-focus-ring"),
                "End moves the cursor to the last row"
            );

            cx.update(|window, cx| window.press("home", cx));
            assert!(
                tree_ring_present(cx, "sidebar-workspace-ws-1-focus-ring"),
                "Home moves the cursor to the first row"
            );

            cx.update(|window, cx| window.press("pagedown", cx));
            assert!(
                tree_ring_present(cx, "sidebar-pane-p3-focus-ring"),
                "PageDown past the end clamps to the last row"
            );
            assert!(
                !tree_ring_present(cx, "sidebar-workspace-ws-2-focus-ring"),
                "only the clamped cursor row carries a ring"
            );
        }
    );

    crate::orion_test!(
        fn page_keys_move_by_ten_rows_and_clamp(cx: &mut gpui_kit::TestAppContext) {
            let pane_ids: Vec<String> = (0..15).map(|i| format!("bp{i}")).collect();
            let panes: Vec<Value> = pane_ids
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    json!({
                        "pane_id": id, "workspace_id": "ws-b", "tab_id": "tab-b",
                        "label": format!("Pane {i}"), "display_agent": "claude",
                        "cwd": "/work/orion", "agent_status": "idle", "focused": i == 0,
                    })
                })
                .collect();
            let snapshot = json!({
                "workspaces": [{
                    "workspace_id": "ws-b", "label": "Big", "active_tab_id": "tab-b",
                    "focused": true, "agent_status": "idle",
                }],
                "tabs": [{
                    "tab_id": "tab-b", "workspace_id": "ws-b", "label": "main",
                    "pane_ids": pane_ids, "active_pane_id": "bp0", "focused": true,
                }],
                "panes": panes,
                "focused_pane_id": "bp0",
            });
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(snapshot));
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));
            focus_tree(&root, cx);

            // Rows: ws-b header (0), bp0..bp14 (1..=15).
            let press = |cx: &mut gpui_kit::VisualTestContext, key: &str| {
                let key = key.to_string();
                cx.update(|window, cx| window.press(key.as_str(), cx));
            };
            press(cx, "pagedown");
            assert_eq!(
                sidebar_cursor(&root, cx),
                Some(TreeCursor::Pane("bp14".to_string())),
                "PageDown with no cursor lands on the last row"
            );
            press(cx, "pageup");
            assert_eq!(
                sidebar_cursor(&root, cx),
                Some(TreeCursor::Pane("bp4".to_string())),
                "PageUp moves back exactly 10 rows"
            );
            press(cx, "pagedown");
            assert_eq!(
                sidebar_cursor(&root, cx),
                Some(TreeCursor::Pane("bp14".to_string())),
                "PageDown moves forward exactly 10 rows"
            );
            press(cx, "pageup");
            press(cx, "pageup");
            assert_eq!(
                sidebar_cursor(&root, cx),
                Some(TreeCursor::Header("ws-b".to_string())),
                "PageUp twice from the last row clamps to the first row"
            );
            press(cx, "pagedown");
            assert_eq!(
                sidebar_cursor(&root, cx),
                Some(TreeCursor::Pane("bp9".to_string())),
                "PageDown from the first row advances exactly 10 rows"
            );
            press(cx, "home");
            assert_eq!(
                sidebar_cursor(&root, cx),
                Some(TreeCursor::Header("ws-b".to_string())),
                "Home lands on the first row"
            );
            press(cx, "end");
            assert_eq!(
                sidebar_cursor(&root, cx),
                Some(TreeCursor::Pane("bp14".to_string())),
                "End lands on the last row"
            );
        }
    );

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

    crate::orion_test!(
        fn escape_closes_the_open_menu_without_clearing_search(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            type_query(cx, "build");

            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
            assert!(
                cx.update(|window, _| row_menu_open(window)),
                "the row menu is open"
            );

            // The framework popup owns focus while open, so Escape is its
            // innermost dismissal target.
            cx.update(|window, cx| window.press("escape", cx));

            assert!(
                cx.update(|window, _| !row_menu_open(window)),
                "Escape closes the open menu"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).open_menu.clone()),
                None,
                "the open-menu mirror is cleared"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                    && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()),
                "the search query survives: the filtered view is unchanged"
            );
            assert_eq!(
                cx.update(|window, _| window.find("workspace-sidebar").focused()),
                Some(true),
                "Escape keeps focus in the tree"
            );
        }
    );

    crate::orion_test!(
        fn escape_with_focus_on_a_menu_item_closes_only_the_menu(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            type_query(cx, "build");

            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
            assert!(
                cx.update(|window, _| window
                    .within("popup-menu")
                    .try_find_by_label("Rename")
                    .is_some()),
                "the menu item is rendered"
            );

            // The framework menu owns focus when it opens, and its items are
            // reached with the arrow keys rather than Tab focus.
            assert_eq!(
                cx.update(|window, _| window.find("popup-menu").focused()),
                Some(true),
                "keyboard focus is inside the menu"
            );
            cx.update(|window, cx| window.press("down", cx));
            assert_eq!(
                cx.update(|window, _| window
                    .within("popup-menu")
                    .find_by_label("Rename")
                    .selected()),
                Some(true),
                "the first menu item is keyboard-reachable"
            );
            assert!(
                cx.update(|window, _| row_menu_open(window)),
                "moving the selection does not close the menu"
            );

            cx.update(|window, cx| window.press("escape", cx));
            assert!(
                cx.update(|window, _| !row_menu_open(window)),
                "Escape from the menu closes the menu"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                    && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()),
                "the search query survives an Escape routed through the menu"
            );
        }
    );

    crate::orion_test!(
        fn outside_click_closes_the_menu_and_menu_items_still_work(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            let (events, subscription) = collect_events(&root, cx);

            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
            assert!(
                cx.update(|window, _| row_menu_open(window)),
                "the row menu is open"
            );

            // A click on another row is outside the menu: the menu closes
            // and the row still focuses its pane.
            cx.update(|window, cx| window.click("sidebar-pane-p2", cx));
            settle_focus(&root, cx);
            assert!(
                cx.update(|window, _| !row_menu_open(window)),
                "clicking another row closes the open menu"
            );
            assert!(
                events
                    .borrow()
                    .contains(&SidebarEvent::PaneFocused("p2".to_string())),
                "the other row's click still focuses its pane: {:?}",
                events.borrow()
            );

            // A click on the sidebar chrome (outside any row) also closes it.
            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
            assert!(
                cx.update(|window, _| row_menu_open(window)),
                "the row menu reopened"
            );
            cx.update(|window, cx| window.click("workspace-sidebar", cx));
            assert!(
                cx.update(|window, _| !row_menu_open(window)),
                "clicking the sidebar root closes the open menu"
            );

            // Menu items still render and fire: Rename opens the inline
            // editor instead of being dismissed by the outside click.
            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
            cx.update(|window, cx| click_menu_item(window, "Rename", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-rename-input").is_some()),
                "the Rename menu item opens the inline editor"
            );
            cx.update(|window, cx| {
                window.click("sidebar-pane-p1-rename-input", cx);
                window.press("escape", cx);
            });
            assert!(
                route_calls(&fixture, "/api/pane/rename").is_empty(),
                "cancelling the rename sends no rename request"
            );

            // And the menu Close item still closes its (settled) pane.
            cx.update(|window, cx| window.hover("sidebar-pane-p3", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p3-menu", cx));
            cx.update(|window, cx| click_menu_item(window, "Close", cx));
            assert_eq!(
                route_calls(&fixture, "/api/pane/close"),
                vec![(
                    "POST".to_string(),
                    "/api/pane/close".to_string(),
                    json!({ "pane_id": "p3" })
                )],
                "the menu Close item still fires its close action"
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn open_menu_does_not_resurrect_after_its_group_collapses(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
            assert!(
                cx.update(|window, _| row_menu_open(window)),
                "the row menu is open"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).open_menu.clone()),
                Some(RowTarget::Pane("p1".to_string())),
                "the open-menu mirror tracks the open row"
            );

            // Collapse the group programmatically: no outside click
            // dismisses the popover, so p1 leaves the tree and its
            // popover unmounts silently (no `on_open_change`). The
            // mirror must be pruned, not left to resurrect.
            cx.update(|_, app| {
                root.update(app, |view, cx| view.toggle_workspace("ws-1", cx));
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert_eq!(
                cx.update(|_, app| root.read(app).open_menu.clone()),
                None,
                "the mirror clears when its row leaves the tree"
            );

            cx.update(|_, app| {
                root.update(app, |view, cx| view.toggle_workspace("ws-1", cx));
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert_eq!(
                cx.update(|_, app| root.read(app).open_menu.clone()),
                None,
                "re-expanding does not resurrect the open menu"
            );
            assert!(
                cx.update(|window, _| !row_menu_open(window)),
                "no row menu is showing"
            );
        }
    );

    crate::orion_test!(
        fn open_menu_does_not_resurrect_after_scrolling_offscreen(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(many_panes_snapshot()));
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
            assert!(
                cx.update(|window, _| row_menu_open(window)),
                "the row menu is open on the first pane"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).open_menu.clone()),
                Some(RowTarget::Pane("p1".to_string())),
                "the open-menu mirror tracks the open row"
            );

            // Scroll to the end: p1 leaves the virtualized range and
            // its popover unmounts silently (no `on_open_change`).
            // Both mirrors must clear.
            cx.update(|_, app| {
                root.update(app, |view, _cx| {
                    view.scroll.scroll_to_item(29, ScrollStrategy::Top);
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "the open row scrolled out of the rendered range"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).open_menu.clone()),
                None,
                "the open-menu mirror clears when its row scrolls away"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).hovered_row.clone()),
                None,
                "the hover mirror clears when its row scrolls away"
            );

            // Scrolling back must not resurrect the menu.
            cx.update(|_, app| {
                root.update(app, |view, _cx| {
                    view.scroll.scroll_to_item(0, ScrollStrategy::Top);
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert_eq!(
                cx.update(|_, app| root.read(app).open_menu.clone()),
                None,
                "scrolling back does not resurrect the open menu"
            );
            assert!(
                cx.update(|window, _| !row_menu_open(window)),
                "no row menu is showing"
            );
        }
    );

    crate::orion_test!(
        fn enter_activates_the_focused_pane_and_keeps_focus_in_the_tree(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            use std::cell::RefCell;
            use std::rc::Rc;

            let (root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            focus_tree(&root, cx);

            let events = Rc::new(RefCell::new(Vec::new()));
            let collected = events.clone();
            let subscription = cx.update(|_window, app| {
                app.subscribe(&root, move |_entity, event: &SidebarEvent, _cx| {
                    collected.borrow_mut().push(event.clone());
                })
            });

            cx.update(|window, cx| window.press("up", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p3-focus-ring").is_some()),
                "Up from no cursor parks the cursor on the last visible pane"
            );
            cx.update(|window, cx| window.press("enter", cx));
            settle_focus(&root, cx);

            assert_eq!(
                focus_calls(&fixture),
                vec![(
                    "POST".to_string(),
                    "/api/pane/focus".to_string(),
                    json!({ "pane_id": "p3" })
                )],
                "Enter activates the pane under the cursor"
            );
            assert!(
                events
                    .borrow()
                    .contains(&SidebarEvent::PaneFocused("p3".to_string())),
                "keyboard activation reports the same event as a click: {:?}",
                events.borrow()
            );
            assert_eq!(
                cx.update(|window, _| window.find("workspace-sidebar").focused()),
                Some(true),
                "keyboard activation leaves focus in the tree"
            );
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-pane-p3").selected()),
                Some(true),
                "the activated pane and its workspace become selected"
            );
            assert_eq!(
                cx.update(|window, _| window.find("sidebar-workspace-ws-2").selected()),
                Some(true),
                "the activated pane's workspace is evident in the tree"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p3-focus-ring").is_some()),
                "the cursor ring stays on the activated pane"
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn enter_on_a_header_toggles_the_group(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            focus_tree(&root, cx);

            cx.update(|window, cx| window.press("down", cx));
            cx.update(|window, cx| window.press("enter", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "Enter collapses the group under the cursor"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-focus-ring")
                    .is_some()),
                "the cursor stays on the header"
            );

            cx.update(|window, cx| window.press("enter", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "Enter expands the group again"
            );
        }
    );

    crate::orion_test!(
        fn left_and_right_collapse_and_expand_the_group_under_the_cursor(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            focus_tree(&root, cx);

            cx.update(|window, cx| window.press("down", cx));
            cx.update(|window, cx| window.press("right", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "Right on an expanded group changes nothing"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-focus-ring")
                    .is_some()),
                "an ineffective collapse key leaves the cursor where it was"
            );

            cx.update(|window, cx| window.press("left", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "Left collapses the group under the cursor"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-focus-ring")
                    .is_some()),
                "the cursor stays on the header after collapsing"
            );

            cx.update(|window, cx| window.press("left", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "Left on an already collapsed group changes nothing"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-focus-ring")
                    .is_some()),
                "an ineffective Left keeps the cursor on the header"
            );

            cx.update(|window, cx| window.press("right", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "Right expands the group again"
            );

            cx.update(|window, cx| window.press("down", cx));
            cx.update(|window, cx| window.press("left", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "Left on a pane collapses its Workspace"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-focus-ring")
                    .is_some()),
                "the cursor moves to the group it just collapsed"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p3").is_some()),
                "another workspace stays expanded"
            );
        }
    );

    crate::orion_test!(
        fn navigation_and_activation_respect_the_search_filter(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            type_query(cx, "bash");
            focus_tree(&root, cx);

            cx.update(|window, cx| window.press("down", cx));
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-2-focus-ring")
                    .is_some()),
                "the cursor walks the filtered header"
            );
            cx.update(|window, cx| window.press("down", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p3-focus-ring").is_some()),
                "the cursor walks the filtered pane"
            );

            cx.update(|window, cx| window.press("enter", cx));
            settle_focus(&root, cx);

            assert_eq!(
                focus_calls(&fixture),
                vec![(
                    "POST".to_string(),
                    "/api/pane/focus".to_string(),
                    json!({ "pane_id": "p3" })
                )],
                "Enter activates only the visible pane"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
                "a hidden pane is never activated"
            );
            assert_eq!(
                cx.update(|window, _| window.find("workspace-sidebar").focused()),
                Some(true),
                "focus stays in the tree while filtering"
            );
        }
    );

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

    crate::orion_test!(
        fn the_cursor_scrolls_into_view_when_it_reaches_an_unrendered_row(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(many_panes_snapshot()));
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));
            focus_tree(&root, cx);

            cx.update(|window, cx| window.press("up", cx));
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p30-focus-ring").is_some()),
                "the cursor row is rendered after navigating to it"
            );
        }
    );

    crate::orion_test!(
        fn collapse_keys_do_not_change_hidden_state_while_filtering(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            type_query(cx, "orion");
            focus_tree(&root, cx);

            cx.update(|window, cx| window.press("down", cx));
            cx.update(|window, cx| window.press("left", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                    && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
                "collapse keys have no visible effect while filtering"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-focus-ring")
                    .is_some()),
                "ineffective collapse keys leave the cursor on the header"
            );

            cx.update(|window, cx| window.click("sidebar-search-clear", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                    && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
                "clearing the query restores the unchanged layout"
            );

            type_query(cx, "orion");
            focus_tree(&root, cx);
            cx.update(|window, cx| window.press("down", cx));
            cx.update(|window, cx| window.press("enter", cx));
            cx.update(|window, cx| window.click("sidebar-search-clear", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                    && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
                "Enter on a filtered header leaves stored collapse state alone"
            );
        }
    );

    crate::orion_test!(
        fn escape_from_the_tree_clears_search_and_keeps_tree_focus(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            type_query(cx, "bash");
            focus_tree(&root, cx);

            cx.update(|window, cx| window.press("escape", cx));
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
                "Escape from the tree clears the query"
            );
            assert_eq!(
                cx.update(|window, _| window.find("workspace-sidebar").focused()),
                Some(true),
                "Escape keeps focus in the tree"
            );
        }
    );

    fn route_calls(fixture: &TreeFixture, path: &str) -> Vec<(String, String, Value)> {
        fixture
            .calls()
            .into_iter()
            .filter(|(_, call_path, _)| call_path == path)
            .collect()
    }

    crate::orion_test!(
        fn row_menus_offer_only_rename_and_close(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            for (row, menu, offers_terminal) in [
                ("sidebar-pane-p1", "sidebar-pane-p1-menu", false),
                (
                    "sidebar-workspace-ws-1",
                    "sidebar-workspace-ws-1-menu",
                    true,
                ),
            ] {
                assert!(cx.update(|window, _| window.try_find(row).is_some()));
                cx.update(|window, cx| window.hover(row, cx));
                cx.update(|window, cx| window.click(menu, cx));
                assert!(
                    cx.update(|window, _| window
                        .within("popup-menu")
                        .try_find_by_label("Rename")
                        .is_some()),
                    "the {row} menu offers Rename"
                );
                assert!(
                    cx.update(|window, _| window
                        .within("popup-menu")
                        .try_find_by_label("Close")
                        .is_some()),
                    "the {row} menu offers Close"
                );
                assert_eq!(
                    cx.update(|window, _| window
                        .within("popup-menu")
                        .try_find_by_label("New terminal here")
                        .is_some()),
                    offers_terminal,
                    "only a workspace row offers New terminal here ({row})"
                );
                assert!(
                    cx.update(|window, _| window
                        .within("popup-menu")
                        .try_find_by_label("Duplicate")
                        .is_none()),
                    "the {row} menu has no Duplicate item"
                );
                assert!(
                    cx.update(|window, _| window
                        .within("popup-menu")
                        .try_find_by_label("Copy path")
                        .is_none()),
                    "the {row} menu has no Copy path item"
                );
                assert!(
                    cx.update(|window, _| window.try_find(format!("{row}-drag-handle")).is_none()),
                    "the {row} row has no drag handle"
                );
                // Moving the pointer into the overlay menu leaves the row,
                // yet the open menu keeps its controls revealed.
                cx.update(|window, cx| window.hover("popup-menu", cx));
                assert!(
                    cx.update(|window, _| window.find(menu).visible()),
                    "the {row} controls stay revealed while its menu is open"
                );
                cx.update(|window, cx| window.click(menu, cx));
                assert!(
                    cx.update(|window, _| !row_menu_open(window)),
                    "the {row} menu closes from its trigger"
                );
            }
        }
    );

    crate::orion_test!(
        fn workspace_menu_new_terminal_creates_a_pane_in_its_workspace(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            let (events, subscription) = collect_events(&root, cx);

            cx.update(|window, cx| window.hover("sidebar-workspace-ws-1", cx));
            cx.update(|window, cx| window.click("sidebar-workspace-ws-1-menu", cx));
            cx.update(|window, cx| click_menu_item(window, "New terminal here", cx));

            let calls = route_calls(&fixture, "/api/tab/create");
            assert_eq!(calls.len(), 1, "one tab-create request: {calls:?}");
            assert_eq!(
                calls[0].2.get("workspace_id").and_then(Value::as_str),
                Some("ws-1"),
                "the new terminal lands in the row's workspace"
            );
            assert!(
                events
                    .borrow()
                    .contains(&SidebarEvent::PaneCreated("ws-1".to_string())),
                "the created pane is reported to the app: {:?}",
                events.borrow()
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn inline_rename_commits_through_the_existing_route(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            let (events, subscription) = collect_events(&root, cx);

            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
            cx.update(|window, cx| click_menu_item(window, "Rename", cx));
            cx.update(|window, cx| {
                window.click("sidebar-pane-p1-rename-input", cx);
                for _ in 0..5 {
                    window.press("backspace", cx);
                }
                window.input("Renamed Build", cx);
                window.press("enter", cx);
            });

            assert_eq!(
                route_calls(&fixture, "/api/pane/rename"),
                vec![(
                    "POST".to_string(),
                    "/api/pane/rename".to_string(),
                    json!({ "pane_id": "p1", "label": "Renamed Build" })
                )],
                "Enter sends the pane rename through the existing route"
            );
            assert!(
                events
                    .borrow()
                    .contains(&SidebarEvent::PaneRenamed("p1".to_string())),
                "the rename is reported to the app"
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn escape_cancels_inline_rename_without_a_request(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| window.hover("sidebar-workspace-ws-1", cx));
            cx.update(|window, cx| window.click("sidebar-workspace-ws-1-menu", cx));
            cx.update(|window, cx| click_menu_item(window, "Rename", cx));
            cx.update(|window, cx| {
                window.click("sidebar-workspace-ws-1-rename-input", cx);
                window.input("Discarded", cx);
                window.press("escape", cx);
            });

            assert!(
                route_calls(&fixture, "/api/workspace/rename").is_empty(),
                "Escape sends no rename request"
            );
            assert_eq!(
                cx.update(|window, _| window
                    .find("sidebar-workspace-ws-1")
                    .label()
                    .map(str::to_string)),
                Some("Orion".to_string()),
                "the workspace header row still names itself after the cancelled rename"
            );
        }
    );

    crate::orion_test!(
        fn pane_rows_are_single_line(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-subtitle").is_none()),
                "the second status line is gone"
            );
        }
    );

    crate::orion_test!(
        fn runtime_status_region_is_persistent_and_swaps_content(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::Status).len()),
                1,
                "the status live region stays mounted while the runtime is online"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-runtime-status").is_some()),
                "the persistent region keeps its stable id"
            );
            assert!(
                cx.update(|window, _| window.try_find_by_label("Runtime offline").is_none()),
                "an online region never claims the runtime is offline"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-offline-warning").is_none()),
                "the offline warning content is not mounted while online"
            );

            cx.update(|_, app| {
                root.update(app, |view, cx| {
                    view.set_runtime_online(false, cx);
                    view.refresh();
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::Status).len()),
                1,
                "still exactly one status live region after going offline"
            );
            assert!(
                cx.update(|window, _| window.try_find_by_label("Runtime offline").is_some()),
                "the region gains the offline label"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-offline-warning").is_some()),
                "the region gains the offline warning content"
            );
        }
    );

    crate::orion_test!(
        fn offline_overrides_cached_agent_state(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|_, app| {
                root.update(app, |view, cx| {
                    view.set_runtime_online(false, cx);
                    view.refresh();
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find("sidebar-offline-warning").is_some()),
                "an unreachable runtime shows a plain-language warning in the sidebar header"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-status").is_none()),
                "a cached working state is not painted while offline"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find("sidebar-workspace-ws-1-state-status")
                    .is_none()),
                "the project aggregate is not painted as idle while offline"
            );
        }
    );

    crate::orion_test!(
        fn a_failed_session_request_reports_offline_over_cached_working(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let fixture = Arc::new(TreeFixture::new(project_first_snapshot()));
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            let described = |cx: &mut gpui_kit::VisualTestContext, text: &str| {
                let text = text.to_string();
                cx.update(|window, _| {
                    window
                        .elements()
                        .iter()
                        .filter(|element| {
                            element.role() == Some(gpui_kit::Role::Row)
                                && element.description() == Some(text.as_str())
                        })
                        .count()
                })
            };
            assert_eq!(
                described(cx, "working"),
                3,
                "the cached snapshot has working rows before the failure"
            );
            assert!(
                described(cx, "idle") > 0,
                "the cached snapshot has an idle row before the failure"
            );

            fixture.fail_session();
            cx.update(|_, app| {
                root.update(app, |view, _cx| {
                    assert!(
                        view.refresh(),
                        "a failed snapshot request is reported as a real change"
                    );
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find("sidebar-offline-warning").is_some()),
                "a failed /api/session request marks the runtime offline"
            );
            assert_eq!(
                described(cx, "offline"),
                4,
                "every row reads offline when the snapshot request fails"
            );
            assert_eq!(
                described(cx, "working"),
                0,
                "no cached working state survives the failed request"
            );
            assert_eq!(
                described(cx, "idle"),
                0,
                "no idle word is shown while the runtime is unreachable"
            );
        }
    );

    crate::orion_test!(
        fn the_close_control_is_hidden_until_the_row_is_hovered(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                !cx.update(|window, _| window.find("sidebar-pane-p1-close").visible()),
                "the close control is hidden at rest"
            );
            cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
            assert!(
                cx.update(|window, _| window.find("sidebar-pane-p1-close").visible()),
                "hovering the row reveals the close control"
            );

            cx.update(|window, cx| window.hover("sidebar-workspace-ws-1", cx));
            focus_tree(&root, cx);
            cx.update(|window, cx| {
                window.press("down", cx);
                window.press("down", cx);
            });
            assert!(
                cx.update(|window, _| window.find("sidebar-pane-p1-menu").visible()),
                "a real keyboard cursor reveals the row menu without hover"
            );
        }
    );

    crate::orion_test!(
        fn elapsed_status_line_names_session_age(cx: &mut gpui_kit::TestAppContext) {
            let mut snapshot = tree_snapshot();
            let started = chrono::Utc::now() - chrono::Duration::minutes(2);
            snapshot["panes"][0]["started_at"] = json!(started.to_rfc3339());
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(snapshot));
            let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
            cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            let row = cx.update(|window, _| window.find("sidebar-pane-p1"));
            assert_eq!(
                row.label(),
                Some("Build"),
                "the pane row names itself by its title, not its status line"
            );
            assert_eq!(
                row.description(),
                Some("working · session 2m"),
                "the elapsed status is the row's description"
            );
        }
    );

    crate::orion_test!(
        fn sidebar_rows_name_themselves_by_title_and_cursor_stays_on_the_container(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, _fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));

            let (pane_label, pane_description, header_label) = cx.update(|window, _| {
                let pane = window.find("sidebar-pane-p1");
                let header = window.find("sidebar-workspace-ws-1");
                (
                    pane.label().map(str::to_string),
                    pane.description().map(str::to_string),
                    header.label().map(str::to_string),
                )
            });
            assert_eq!(
                pane_label.as_deref(),
                Some("Build"),
                "the pane row's accessible name starts with its title"
            );
            assert!(
                pane_description.as_deref().is_some_and(|d| !d.is_empty()),
                "the pane row keeps its status line as its description: {pane_description:?}"
            );
            assert_eq!(
                header_label.as_deref(),
                Some("Orion"),
                "the workspace header row itself carries the workspace label"
            );

            // Keyboard focus stays on the container while the cursor (and its
            // aria-active-descendant claim) moves between rows.
            focus_tree(&root, cx);
            cx.update(|window, cx| {
                window.press("down", cx);
                window.press("down", cx);
            });
            assert_eq!(
                cx.update(|window, _| window.find("workspace-sidebar").focused()),
                Some(true),
                "the container still holds keyboard focus"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
                "the first cursor move lands on the selected pane row"
            );

            cx.update(|window, cx| window.press("down", cx));
            assert_eq!(
                cx.update(|window, _| window.find("workspace-sidebar").focused()),
                Some(true),
                "the container still holds keyboard focus after the cursor moves"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p2-focus-ring").is_some()),
                "the cursor row's ring follows the cursor to the next pane"
            );
            assert!(
                cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_none()),
                "the previous row no longer carries the cursor ring"
            );
        }
    );

    crate::orion_test!(
        fn closing_a_settled_pane_needs_no_confirmation(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            let (events, subscription) = collect_events(&root, cx);

            cx.update(|window, cx| window.hover("sidebar-pane-p3", cx));
            cx.update(|window, cx| window.click("sidebar-pane-p3-menu", cx));
            cx.update(|window, cx| click_menu_item(window, "Close", cx));

            assert_eq!(
                route_calls(&fixture, "/api/pane/close"),
                vec![(
                    "POST".to_string(),
                    "/api/pane/close".to_string(),
                    json!({ "pane_id": "p3" })
                )],
                "a settled pane closes without a dialog"
            );
            assert!(
                events
                    .borrow()
                    .contains(&SidebarEvent::PaneClosed("p3".to_string())),
                "the close is reported to the app"
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn closing_a_running_pane_asks_for_confirmation_first(cx: &mut gpui_kit::TestAppContext) {
            let fixture = Arc::new(TreeFixture::new(tree_snapshot()));
            let runtime: Arc<dyn Runtime> = fixture.clone();
            // The confirmation is a Root-owned overlay, so the sidebar is
            // opened under a kit Root, as production's `gpui_kit::open_window`
            // puts it, instead of as a bare test-window root.
            let window = cx.open_window(size(px(264.0), px(800.0)), |window, cx| {
                let sidebar = cx.new(|cx| WorkspaceSidebar::new(window, cx));
                sidebar.update(cx, |sidebar, _cx| sidebar.attach(runtime.clone()));
                gpui_kit::base::Root::new(sidebar, window, cx)
            });
            let handle: AnyWindowHandle = window.into();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            let _ = cx.update_window(handle, |_, window, cx| {
                window.hover("sidebar-pane-p1", cx);
                window.click("sidebar-pane-p1-menu", cx)
            });
            let _ = cx.update_window(handle, |_, window, cx| click_menu_item(window, "Close", cx));
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Close running agent?")
                    .is_some())
                    .expect("the sidebar window"),
                "a running pane asks for confirmation"
            );
            assert!(
                route_calls(&fixture, "/api/pane/close").is_empty(),
                "a running pane waits for the confirmation instead of closing"
            );
        }
    );

    crate::orion_test!(
        fn closing_a_running_workspace_uses_the_session_confirmation(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let mut snapshot = tree_snapshot();
            snapshot["workspaces"][0]["agent_status"] = json!("working");
            let fixture = Arc::new(TreeFixture::new(snapshot));
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let window = cx.open_window(size(px(264.0), px(800.0)), |window, cx| {
                let sidebar = cx.new(|cx| WorkspaceSidebar::new(window, cx));
                sidebar.update(cx, |sidebar, _cx| sidebar.attach(runtime.clone()));
                gpui_kit::base::Root::new(sidebar, window, cx)
            });
            let handle: AnyWindowHandle = window.into();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            let _ = cx.update_window(handle, |_, window, cx| {
                window.hover("sidebar-workspace-ws-1", cx);
                window.click("sidebar-workspace-ws-1-menu", cx)
            });
            let _ = cx.update_window(handle, |_, window, cx| click_menu_item(window, "Close", cx));
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Close running session?")
                    .is_some())
                    .expect("the sidebar window"),
                "a running workspace asks for confirmation"
            );
            assert!(
                route_calls(&fixture, "/api/workspace/close").is_empty(),
                "a running workspace waits for the confirmation instead of closing"
            );
        }
    );

    crate::orion_test!(
        fn projects_plus_emits_new_workspace_without_creating_a_tab(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx, fixture) = open_tree_fixture(cx);
            cx.update(|window, cx| window.render_frame(cx));
            let (events, subscription) = collect_events(&root, cx);

            cx.update(|window, cx| window.click("sidebar-new-workspace", cx));

            assert_eq!(
                events
                    .borrow()
                    .iter()
                    .filter(|event| matches!(event, SidebarEvent::NewWorkspace))
                    .count(),
                1,
                "the plus control asks the app for a new workspace"
            );
            assert!(
                route_calls(&fixture, "/api/tab/create").is_empty(),
                "the plus control creates no tab"
            );
            drop(subscription);
        }
    );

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

    crate::orion_test!(
        fn slash_and_ctrl_k_focus_search_from_another_view(cx: &mut gpui_kit::TestAppContext) {
            cx.update(crate::app::register_search_shortcuts);
            let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(tree_snapshot()));
            let (root, cx) = cx.add_window_view(|window, cx| ShortcutHarness {
                sidebar: cx.new(|cx| WorkspaceSidebar::new(window, cx)),
                other: cx.focus_handle(),
            });
            let sidebar = cx.update(|_, app| root.read(app).sidebar.clone());
            cx.update(|_, app| sidebar.update(app, |view, _cx| view.attach(runtime)));
            cx.update(|window, cx| window.render_frame(cx));

            let other = cx.update(|_, app| root.read(app).other.clone());
            for key in ["/", "secondary-k"] {
                cx.update(|window, app| other.focus(window, app));
                cx.update(|window, cx| window.press(key, cx));
                cx.update(|window, app| {
                    let handle = root
                        .read(app)
                        .sidebar
                        .read(app)
                        .search_input
                        .read(app)
                        .focus_handle(app);
                    assert!(
                        handle.is_focused(window),
                        "{key} focuses the sidebar search input"
                    );
                });
            }
        }
    );
}
