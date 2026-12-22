//! Main application view with engine integration.

mod assets;
mod cache;
mod lens;
mod lifecycle;
mod panes;
mod pty;
mod render;
mod runtime;
mod shortcuts;
mod status;
mod status_bar;
mod usage;
mod view;

#[cfg(test)]
pub(crate) mod tests;

pub use self::pty::{pty_sink, spawn_pty_pump};
pub use self::shortcuts::{
    parse_search_keys, register_saved_shortcuts, register_search_shortcuts,
    register_shell_shortcuts, saved_keys_for_command, saved_search_keys, DEFAULT_NEXT_LENS_KEYS,
    DEFAULT_PREVIOUS_LENS_KEYS, DEFAULT_SEARCH_KEYS, DEFAULT_TOGGLE_REVIEW_COLUMN_KEYS,
    DEFAULT_TOGGLE_SIDEBAR_KEYS, FOCUS_SEARCH_COMMAND, NEXT_LENS_COMMAND, PREVIOUS_LENS_COMMAND,
    TOGGLE_REVIEW_COLUMN_COMMAND, TOGGLE_SIDEBAR_COMMAND,
};

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use gpui_kit::component::input::InputState;
use gpui_kit::*;
use orion_core::engine::store::{default_data_dir, Store};
use orion_core::runtime::Runtime;

use crate::chat::ChatView;
use crate::diff_view::ChangesView;
use crate::files_view::FileTree;
use crate::new_workspace::NewWorkspaceModal;
use crate::review_pane::ReviewPane;
use crate::settings::{Preferences, SettingsModal};
use crate::shell_model::{clamp_window_bounds, LensBook, RightColumnMode};
use crate::shell_picker::ShellPickerModal;
use crate::sidebar::{TabEntry, WorkspaceEntry};
use crate::source_control::SourceControl;
use crate::terminal::TerminalPane;
use crate::workspace::WorkspaceSidebar;

use self::assets::ShellAssets;
use self::usage::UsageWindow;

/// Which chat asked the shell for something: the focused pane's chat, or the
/// split canvas's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChatPane {
    Focused,
    Split,
}

/// The lenses over the same pane: chat-first by default, terminal one click away,
/// changes one click away like the terminal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lens {
    Chat,
    Terminal,
    Changes,
}

impl Lens {
    /// The segment's name, in the tab strip and in assistive technology.
    fn label(self) -> &'static str {
        match self {
            Lens::Chat => "Chat",
            Lens::Terminal => "Terminal",
            Lens::Changes => "Changes",
        }
    }
}

// Shell shortcuts with shipped defaults the saved keybindings can replace,
// on the same pattern as the sidebar search command.
gpui_kit::actions!(
    shell,
    [NextLens, PreviousLens, ToggleReviewColumn, ToggleSidebar]
);

pub struct OrionApp {
    workspace_sidebar: Entity<WorkspaceSidebar>,
    terminal_pane: Entity<TerminalPane>,
    chat_view: Entity<ChatView>,
    file_tree: Entity<FileTree>,
    changes_view: Entity<ChangesView>,
    /// The reference layout's right-hand review column, a presentation over the
    /// same [`ChangesView`] the Changes lens renders.
    review_pane: Entity<ReviewPane>,
    /// Whether the review column is wanted; it still collapses when the window
    /// is too narrow or a split pane is up.
    review_open: bool,
    /// What the right-hand column shows: the diff review or the focused pane's
    /// read-only transcript. Defaults to Review.
    right_column_mode: RightColumnMode,
    /// The read-only transcript in the right column. It shares the focused
    /// pane with the center chat but never offers a composer or stop control.
    transcript_view: Entity<ChatView>,
    /// The Source Control panel in the right column. It observes the same
    /// [`ChangesView`] as Review, so its draft and row selection survive a
    /// mode switch without being rebuilt.
    source_control: Entity<SourceControl>,
    /// The pane the Source Control panel was last wired to. A pane whose PTY
    /// handle is not available yet still gets its status fetched once; render
    /// must not re-attach (and re-fetch) on every frame while it waits.
    source_control_pane: Option<String>,
    /// Whether the left sidebar is mounted. When false the sidebar div is not
    /// mounted at all (zero width); the entity stays alive so selection and
    /// scroll survive a hide/show cycle. Distinct from the narrow-width rail.
    sidebar_open: bool,
    settings: Entity<SettingsModal>,
    /// Set when a snapshot chip was attached; render best-effort activates
    /// the GPUI window (Windows focus-stealing prevention may refuse).
    snapshot_activate: bool,
    new_workspace: Entity<NewWorkspaceModal>,
    shell_picker: Entity<ShellPickerModal>,
    /// The runtime the shell talks to: the engine in this process, or one in
    /// the daemon. The shell holds the runtime, not the terminals.
    engine: Arc<dyn Runtime>,
    lens_book: LensBook,
    /// The pane whose lens is active; the switcher writes here.
    focused_pane: Option<String>,
    /// The pane currently attached to the main lens views.
    attached_pane: Option<String>,
    /// Increments per attach so an old PTY pump stops feeding a replaced pane.
    attach_generation: Arc<AtomicU64>,
    /// Increments per split attach so the split's own PTY pump stops feeding a
    /// replaced pane.
    split_attach_generation: Arc<AtomicU64>,
    /// The tab being renamed and the kit input that owns its draft; the
    /// input, not the shell root, holds the editing keys.
    editing_tab: Option<(String, Entity<InputState>)>,
    split_chat_view: Entity<ChatView>,
    split_terminal_pane: Entity<TerminalPane>,
    split_attached_pane: Option<String>,
    split_file_tree: Entity<FileTree>,
    split_changes_view: Entity<ChangesView>,
    subscriptions: Vec<Subscription>,
    bounds_save_generation: u64,
    /// Keyboard focus for the shell chrome (tab rename).
    focus_handle: gpui_kit::FocusHandle,
    /// The last lifecycle command that failed, shown as one plain sentence.
    notice: Option<String>,
    /// Shell state derived from the sidebar snapshot. Refreshed on session
    /// events (and once at startup), never in `render`, so the frame path
    /// reads cached values instead of cloning the whole session JSON.
    last_render_prefs: Option<Preferences>,
    cached_live_panes: Vec<String>,
    cached_shell_panes: Vec<String>,
    cached_agent_label: String,
    /// The focused pane's reported model, when the snapshot names one.
    cached_agent_model: Option<String>,
    /// Distinct thread branches in the sidebar, for the status bar segment.
    cached_branch_count: usize,
    /// The focused pane's parsed quota windows, when its usage answer is a
    /// quota. Cached structured (not just the formatted string) so the
    /// reset countdown can be recomputed as time passes.
    cached_usage_windows: Option<Vec<UsageWindow>>,
    /// The primary quota window's used percent, for the usage bar. Set only
    /// in the quota arm, so token answers never grow a bar.
    cached_usage_quota_percent: Option<f64>,
    cached_has_workspaces: bool,
    cached_split_panes: Vec<String>,
    cached_workspaces: Vec<WorkspaceEntry>,
    cached_tabs: Vec<TabEntry>,
    cached_tabs_workspace_id: Option<String>,
    /// Last sidebar session-body token seen by the observer. Pulse ticks leave
    /// it unchanged, so the observer skips the cache rebuild and repaint.
    cached_sidebar_fingerprint: Option<String>,
    /// Locally derived status counts. `None` means the read failed: no number
    /// is invented for a host or a pane the shell could not observe.
    cached_host_count: Option<usize>,
    cached_working_agents: usize,
    cached_pane_count: usize,
    cached_session_available: bool,
    /// Self-labeling local usage text for the focused pane, when the
    /// usage read answered with figures. `None` is the explicit
    /// "usage unavailable locally" fallback, never a bare number.
    cached_usage: Option<String>,
    /// Exact figures for the usage slot's aria label.
    cached_usage_aria: Option<String>,
}

#[cfg(test)]
impl OrionApp {
    /// Build the shell around a test runtime without connecting to or starting
    /// a daemon. `with_runtime` is `pub(super)` so `new` stays the only
    /// production constructor; this re-exports it to test harnesses outside
    /// `app` (the offscreen capture in `visual_capture.rs`).
    pub(crate) fn with_test_runtime(
        window: &mut Window,
        cx: &mut Context<Self>,
        engine: Arc<dyn Runtime>,
        notice: Option<String>,
    ) -> Self {
        Self::with_runtime(window, cx, engine, notice)
    }

    /// Test seams for the offscreen captures (`visual_capture.rs`): reach the
    /// state a click would reach, without a pointer. They change only local
    /// shell state; the next render lays it out exactly as a click would.
    pub(crate) fn set_right_column_mode_for_test(
        &mut self,
        mode: RightColumnMode,
        cx: &mut Context<Self>,
    ) {
        self.right_column_mode = mode;
        cx.notify();
    }

    pub(crate) fn set_sidebar_open_for_test(&mut self, open: bool, cx: &mut Context<Self>) {
        self.sidebar_open = open;
        cx.notify();
    }

    pub(crate) fn set_lens_for_test(&mut self, lens: Lens, cx: &mut Context<Self>) {
        self.set_lens(lens, cx);
        cx.notify();
    }

    pub(crate) fn open_settings_for_test(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |view, cx| {
            view.open_with_focus(None);
            cx.notify();
        });
        cx.notify();
    }

    /// The shared diff view, so a capture can prove it holds a file list and a
    /// patch instead of a still-loading column.
    pub(crate) fn changes_view_for_test(&self) -> &Entity<ChangesView> {
        &self.changes_view
    }

    /// The Files surface, so a test can prove its reader agrees with the diff
    /// column about the open file.
    pub(crate) fn file_tree_for_test(&self) -> &Entity<crate::files_view::FileTree> {
        &self.file_tree
    }

    /// The main terminal view, so a capture can prove the fixture's PTY output
    /// reached the grid instead of the starting placeholder.
    pub(crate) fn terminal_pane_for_test(&self) -> &Entity<TerminalPane> {
        &self.terminal_pane
    }
}

pub fn run() {
    gpui_kit::application().with_assets(ShellAssets).run(|cx| {
        gpui_kit::init(cx);
        let document = Store::at(default_data_dir()).load_preferences();
        let saved = document.get("settings").cloned();
        register_search_shortcuts(cx);
        register_shell_shortcuts(cx);
        register_saved_shortcuts(cx, &document);
        let prefs = saved
            .as_ref()
            .map(crate::settings::Preferences::from_settings)
            .unwrap_or_default();
        let displays = cx.displays();
        let display_id = displays.first().map(|display| display.id());
        let display = displays
            .first()
            .map(|display| display.bounds())
            .unwrap_or_else(|| Bounds::new(Point::default(), Size::new(px(1920.0), px(1080.0))));
        let window_bounds = match prefs.window_bounds {
            Some(geometry) => {
                let clamped = clamp_window_bounds(
                    geometry,
                    f32::from(display.origin.x),
                    f32::from(display.origin.y),
                    f32::from(display.size.width),
                    f32::from(display.size.height),
                );
                WindowBounds::Windowed(Bounds::new(
                    Point::new(px(clamped.x), px(clamped.y)),
                    Size::new(px(clamped.width), px(clamped.height)),
                ))
            }
            None => WindowBounds::centered(display_id, Size::new(px(1600.0), px(900.0)), cx),
        };
        gpui_kit::open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Orion".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_bounds: Some(window_bounds),
                ..Default::default()
            },
            cx,
            |window, cx| cx.new(|cx| OrionApp::new(window, cx)),
        )
        .detach_and_log_err(cx);
    });
    // The startup timeline, when the reader asked for one.
    orion_core::trace::print_report();
}
