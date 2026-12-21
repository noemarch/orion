//! Tree building and keyboard navigation: the snapshot becomes ordered
//! [`TreeRow`]s, the cursor walks them, and key events move or activate.

use super::model::{
    matches_query, pane_field, pane_location_line, thread_matches, truncate_middle, RowTarget,
    ThreadEntry, TreeCursor, TreeRow, LOCATION_PATH_CHARS, TREE_PAGE_ROWS,
};
use super::SidebarEvent;
use super::WorkspaceSidebar;
use crate::agents::{agent_rows, AgentRow};
use crate::session_status;
use gpui_kit::assets::IconName;
use gpui_kit::{Context, KeyDownEvent, ScrollStrategy, Window};
use serde_json::Value;
use std::collections::HashSet;

impl WorkspaceSidebar {
    pub(super) fn visible_rows(&self, query: &str) -> Vec<TreeRow> {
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

    pub(super) fn row_target(row: &TreeRow) -> (TreeCursor, &str) {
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
    pub(super) fn row_menu_target(row: &TreeRow) -> Option<RowTarget> {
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
    pub(super) fn target_in_rows(rows: &[TreeRow], target: &RowTarget) -> bool {
        rows.iter()
            .any(|row| Self::row_menu_target(row).as_ref() == Some(target))
    }

    fn cursor_index(&self, rows: &[TreeRow]) -> Option<usize> {
        let cursor = self.cursor.as_ref()?;
        rows.iter()
            .position(|row| Self::row_target(row).0 == *cursor)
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

    pub(super) fn handle_tree_key(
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
}
