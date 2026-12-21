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

mod actions;
mod chrome;
mod model;
mod render;
mod row_render;
mod rows;
#[cfg(test)]
mod tests;
mod view;

pub use self::model::{TabEntry, ThreadEntry, WorkspaceEntry};
pub use self::view::focus_search;

use self::model::{RowTarget, TreeCursor};
use gpui_kit::base::VirtualListScrollHandle;
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use orion_core::runtime::Runtime;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

gpui_kit::actions!(sidebar, [FocusSidebarSearch]);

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

impl gpui_kit::EventEmitter<SidebarEvent> for WorkspaceSidebar {}
