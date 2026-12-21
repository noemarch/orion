//! Sidebar data model: the row types the view paints and the pure helpers
//! that read the engine snapshot, plus the tree-row vocabulary shared by the
//! row builders.

use crate::agents::AgentRow;
use crate::session_status;
use crate::theme::Theme;
use gpui_kit::assets::IconName;
use orion_core::protocol::AgentStatus;
use serde_json::Value;

// Spacing scale from DESIGN.md §4 (4px base). The theme owns the density-scaled
// spacing tokens (`space_1()`…`space_5()`); rows read them from `Theme`.
pub(super) const HEADER_ROW_PX: f32 = 30.0;
pub(super) const PANE_ROW_PX: f32 = 48.0;

/// The one leading content inset for the sidebar column, shared by its
/// chrome rows and by every top-level tree row.
pub(super) fn sidebar_inset(theme: &Theme) -> f32 {
    theme.space_4()
}

/// A tree row's leading inset: the shared column inset plus one indent step
/// per level of real hierarchy (project → thread, workspace → pane).
pub(super) fn tree_indent(theme: &Theme, depth: usize) -> f32 {
    sidebar_inset(theme) + depth as f32 * theme.space_3()
}
/// Character budget for worktree/cwd paths in location lines. Wide enough
/// that sibling worktrees stay discriminable ("C:\rust-project…\orion"
/// territory) instead of collapsing to a stub like "C:\r…\orion"; the
/// row layout still truncates downstream.
pub(super) const LOCATION_PATH_CHARS: usize = 24;
/// Rows travelled by PageUp/PageDown in the tree.
pub(super) const TREE_PAGE_ROWS: usize = 10;

pub(super) fn truncate_middle(s: &str, max_chars: usize) -> String {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RowTarget {
    Pane(String),
    Workspace(String),
}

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

pub(super) fn thread_matches(thread: &ThreadEntry, needle: &str) -> bool {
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

pub(super) enum TreeRow {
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

pub(super) fn header_count(working: usize, agent_count: usize) -> String {
    if agent_count <= 1 {
        String::new()
    } else {
        working.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TreeCursor {
    Project(String),
    Thread(String),
    Header(String),
    Pane(String),
}

pub(super) fn parse_status(raw: Option<&str>) -> AgentStatus {
    raw.and_then(AgentStatus::from_wire)
        .unwrap_or(AgentStatus::Unknown)
}

/// The tab's pane ids in the engine's order. Snapshots carry `pane_ids`; older
/// ones only had pane rows, so fall back to filtering those by tab id.
pub(super) fn ordered_pane_ids(tab: &Value, panes: Option<&Vec<Value>>) -> Vec<String> {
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

pub(super) fn pane_field<'a>(
    panes: Option<&'a Vec<Value>>,
    pane_id: &str,
    field: &str,
) -> Option<&'a str> {
    panes?
        .iter()
        .find(|pane| pane.get("pane_id").and_then(Value::as_str) == Some(pane_id))?
        .get(field)?
        .as_str()
}

pub(super) fn pane_location_line(
    panes: Option<&Vec<Value>>,
    pane_id: &str,
    workspace_label: &str,
) -> String {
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

pub(super) fn matches_query(agent: &AgentRow, panes: Option<&Vec<Value>>, needle: &str) -> bool {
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
