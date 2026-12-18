//! Main application view with engine integration.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{Icon, Selectable, Sizable, WindowExt};
use gpui_kit::prelude::{FluentBuilder, StatefulInteractiveElement};
use gpui_kit::*;
use gpui_kit::{
    div, px, App, Context, Entity, Render, Size, Subscription, Window, WindowBounds, WindowOptions,
};
use orion_core::engine::store::{default_data_dir, Store};
use orion_core::runtime::{PaneHandle, Runtime, RuntimeClient, RuntimeStream};
use orion_core::{Engine, FrameSink, Role};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::chat::{ChatEvent, ChatView};
use crate::diff_view::ChangesView;
use crate::files_view::FileTree;
use crate::new_workspace::{recent_directory, NewWorkspaceEvent, NewWorkspaceModal};
use crate::pane_seam::seam_of;
use crate::review_pane::ReviewPane;
use crate::session_status;
use crate::settings::{KeyBarExtras, Preferences, SettingsModal};
use crate::shell_model::{
    clamp_window_bounds, cycle_lens, effective_conversation_width, lens_segment_state,
    reference_layout, review_column_visible_for_terminal, sidebar_visible, LensBook,
    RightColumnMode, ShellLayout, WindowGeometry, FILES_SURFACE_WIDTH_WIDE, LENS_ORDER,
};
use crate::shell_picker::{ShellPickerEvent, ShellPickerModal};
use crate::sidebar::{focus_search, FocusSidebarSearch, SidebarEvent, TabEntry, WorkspaceEntry};
use crate::source_control::{SourceControl, SourceControlEvent};
use crate::terminal::{TerminalPane, TerminalPaneEvent};
use crate::theme::{Theme, ICON_SIZE_PX, MARK_SIZE_PX, TOUCH_TARGET_PX};
use crate::workspace::WorkspaceSidebar;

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
    editing_tab: Option<(String, String)>,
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

/// The runtime session this shell belongs to.
///
/// `ORION_RUNTIME_SESSION` names an isolated runtime, which is how a second
/// shell and the tests keep out of each other's way.
fn runtime_session() -> String {
    std::env::var("ORION_RUNTIME_SESSION")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "default".to_string())
}

/// The runtime the shell talks to.
///
/// The runtime is another process: the terminals it owns outlive this window.
/// When no runtime is running, one is started and waited for.
async fn connect_or_start_runtime(session: &str) -> Result<Arc<dyn Runtime>, String> {
    if let Some(runtime) = try_connect_runtime(session).await {
        return Ok(runtime);
    }
    start_runtime(session)?;
    // The runtime needs a moment to bind its socket.
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if let Some(runtime) = try_connect_runtime(session).await {
            return Ok(runtime);
        }
    }
    // The daemon is detached, so a failed start is invisible here as anything
    // but a timeout. Its own words are the only explanation left.
    Err(orion_core::runtime::read_daemon_log(session)
        .unwrap_or_else(|| "the runtime did not answer before the shell gave up".to_string()))
}

/// A runtime that answers, if one is listening.
async fn try_connect_runtime(session: &str) -> Option<Arc<dyn Runtime>> {
    let stream = RuntimeStream::connect(session).await.ok()?;
    // The handshake writes a frame and waits for the answer, so it belongs on a
    // blocking thread rather than an async worker.
    let client = tokio::task::spawn_blocking(move || RuntimeClient::new(Box::new(stream)))
        .await
        .ok()?
        .ok()?;
    Some(Arc::new(client) as Arc<dyn Runtime>)
}

/// Starts a runtime for `session`.
///
/// The runtime is detached: it must outlive the shell that started it, or
/// closing the shell would take the terminals with it.
fn start_runtime(session: &str) -> Result<(), String> {
    let mut command = runtime_command()?;
    command.arg("daemon");
    command.env("ORION_RUNTIME_SESSION", session);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        // Give the daemon a hidden console rather than no console at all. With
        // DETACHED_PROCESS it has none, so every console child it spawns without
        // explicit flags gets a fresh *visible* window. A hidden console is
        // inherited by those children, so they stay invisible. The daemon still
        // outlives this shell - process lifetime does not follow the parent.
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(daemon_log_stdio(session))
        .stderr(daemon_log_stdio(session))
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not start the runtime: {error}"))
}

/// A handle the daemon writes its output to, so a failed start leaves a reason
/// behind instead of vanishing into a null device.
fn daemon_log_stdio(session: &str) -> std::process::Stdio {
    match orion_core::runtime::open_daemon_log(session) {
        Ok(file) => std::process::Stdio::from(file),
        Err(_) => std::process::Stdio::null(),
    }
}

/// The command that starts a runtime.
///
/// `ORION_BIN` wins, then the binary beside the shell's own, then the cargo
/// target directories a development build leaves both binaries in, then `PATH`.
fn runtime_command() -> Result<std::process::Command, String> {
    if let Some(path) = std::env::var_os("ORION_BIN").filter(|value| !value.is_empty()) {
        let path = std::path::PathBuf::from(path);
        if path.is_file() {
            return Ok(std::process::Command::new(path));
        }
        return Err(format!(
            "ORION_BIN names `{}`, which is not a file",
            path.display()
        ));
    }
    let exe_name = if cfg!(windows) { "orion.exe" } else { "orion" };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(candidate) = runtime_candidates(dir, exe_name)
                .into_iter()
                .find(|candidate| candidate.is_file())
            {
                return Ok(std::process::Command::new(candidate));
            }
        }
    }
    Ok(std::process::Command::new("orion"))
}

/// The places a runtime can sit when it is not beside the shell.
///
/// `cargo run --bin orion-ui` leaves both binaries in the cargo target
/// directory, which is not the shell's own directory when `CARGO_TARGET_DIR`
/// moves it.
fn runtime_candidates(dir: &std::path::Path, exe_name: &str) -> Vec<std::path::PathBuf> {
    let mut candidates = vec![dir.join(exe_name)];
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR").filter(|value| !value.is_empty()) {
        let target = std::path::PathBuf::from(target);
        candidates.push(target.join("debug").join(exe_name));
        candidates.push(target.join("release").join(exe_name));
    }
    // A shell run from `target/debug` finds a release runtime, and the reverse,
    // by stepping to the sibling profile directory.
    if let (Some(profile), Some(target)) = (dir.file_name(), dir.parent()) {
        for sibling in ["debug", "release"] {
            if profile != std::ffi::OsStr::new(sibling) {
                candidates.push(target.join(sibling).join(exe_name));
            }
        }
    }
    candidates
}

/// The banner shown when the shell runs on its in-process engine.
///
/// It carries the runtime's own last words, because the common failures — a
/// taken session, a missing binary — need different fixes and the generic
/// sentence hid that.
fn runtime_notice(reason: &str) -> String {
    format!(
        "Orion could not start or reach its runtime, so terminals will end when Orion closes. The runtime said: {reason}. Check that `orion` sits beside `orion-ui`, set ORION_BIN, or put it on PATH."
    )
}

/// Capacity of the PTY output channel between the attach sink (PTY reader
/// thread) and the pump. flume has no byte-aware bound, so this is a
/// message-count bound: 256 chunks. Chunks are PTY frames, typically a few
/// KiB; even if every chunk were 64 KiB (the pump's per-tick feed cap), the
/// queue holds at most ~16 MiB. The producer blocks when the channel is
/// full (bounded-channel rule: block, never drop) — that is intended backpressure
/// on the PTY reader thread and never touches the UI thread.
const PTY_CHANNEL_CAPACITY: usize = 256;

/// The connection id the split canvas's terminal attaches with.
///
/// The main pane owns `"gpu-terminal"`. The split needs an id of its own:
/// a detach removes the attachment by key, and the split's key must never
/// take the main pane's attachment away.
const SPLIT_CONNECTION: &str = "gpu-terminal-split";

/// How often the status line is refreshed from the pane.
const STATUS_POLL_MS: u64 = 500;

/// The renderer's frame budget: the grid asks for one repaint per frame, not
/// one per chunk of output.
const FRAME_BUDGET: std::time::Duration = std::time::Duration::from_millis(16);

/// The sink the terminal lens attaches a pane with, and the channel it feeds.
///
/// The sink runs on the PTY reader thread, so it can only push into a
/// channel; the pump drains that channel, feeds the grid, and notifies the
/// view so GPUI repaints. The sender blocks when the pump falls behind: that
/// is the intended backpressure on the reader thread, and it never touches the
/// UI thread.
pub fn pty_sink() -> (flume::Receiver<String>, FrameSink) {
    let (pty_tx, pty_rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
    let sink: FrameSink = Arc::new(move |frame: Value| {
        if frame["type"] == "pty-data" {
            if let Some(data) = frame["data"].as_str() {
                // Blocks the PTY reader thread when the pump falls behind;
                // that is the intended backpressure.
                let _ = pty_tx.send(data.to_string());
            }
        }
    });
    (pty_rx, sink)
}

/// The PTY output pump shared by the main pane attach and the focused
/// runtime terminal. Drains the channel in 64 KiB ticks so a flood of output
/// does not block the UI thread for the whole chunk, feeds the grid, and
/// notifies only when the screen revision changed. A newer attach bumps
/// `attach_generation`, which stops this pump from feeding.
pub fn spawn_pty_pump(
    terminal_pane: Entity<TerminalPane>,
    pty_rx: flume::Receiver<String>,
    generation: Arc<AtomicU64>,
    cx: &mut App,
) {
    let mine = generation.fetch_add(1, Ordering::SeqCst) + 1;
    cx.spawn(async move |cx| {
        // The renderer gets at most one repaint per frame: a flood of output
        // asks for a frame, not a frame per chunk. The wait happens before the
        // feed, so the grid stays at most one frame behind the terminal.
        let mut last_notify = Instant::now() - FRAME_BUDGET;
        while let Ok(first) = pty_rx.recv_async().await {
            // A newer attach owns the view now; stop feeding it.
            if generation.load(Ordering::SeqCst) != mine {
                break;
            }
            let since = last_notify.elapsed();
            if since < FRAME_BUDGET {
                cx.background_executor().timer(FRAME_BUDGET - since).await;
            }
            let generation = Arc::clone(&generation);
            cx.update(|cx| {
                if generation.load(Ordering::SeqCst) != mine {
                    return;
                }
                terminal_pane.update(cx, |view, cx| {
                    // Feed at most ~64 KiB per pump tick so a flood of output
                    // does not block the UI thread for the whole chunk.
                    const CHUNK_LIMIT: usize = 64 * 1024;
                    let before = view.revision();
                    let mut fed = first.len();
                    view.feed(&first);
                    while fed < CHUNK_LIMIT {
                        match pty_rx.try_recv() {
                            Ok(more) => {
                                fed += more.len();
                                view.feed(&more);
                            }
                            Err(_) => break,
                        }
                    }
                    if view.revision() != before {
                        cx.notify();
                    }
                });
            });
            last_notify = Instant::now();
        }
        // Final notify to flush any pending repaint.
        cx.update(|cx| {
            terminal_pane.update(cx, |_view, cx| {
                cx.notify();
            });
        });
    })
    .detach();
}

/// Attach the split canvas's terminal view to one pane and start its pump.
///
/// The split watches the pane's output; it does not own the pane's PTY.
/// The attach uses the role the main pane already sends (`Role::Interact`),
/// so the daemon's connection role does not change and the main pane keeps
/// its input, and it asks to keep the size, so the attach-time resize is
/// suppressed and the PTY keeps the size it already had. The view observes:
/// its render follows its own box and never resizes the PTY.
fn attach_split_terminal(
    view: &Entity<TerminalPane>,
    pane: Arc<dyn PaneHandle>,
    generation: &Arc<AtomicU64>,
    cx: &mut App,
) -> bool {
    // The split's own channel and pump: the split's output must not reach
    // the main pane's grid, and its backpressure must not stall the main
    // pane's reader.
    let (pty_rx, sink) = pty_sink();
    if pane
        .attach(SPLIT_CONNECTION, sink, Role::Interact, 120, 32, true)
        .is_err()
    {
        return false;
    }
    view.update(cx, |view, cx| {
        view.set_pane(pane);
        view.set_observe(true);
        cx.notify();
    });
    spawn_pty_pump(view.clone(), pty_rx, Arc::clone(generation), cx);
    true
}

/// Let the split canvas go: the pane keeps no split attachment and the
/// split's pump stops feeding the grid it was reading.
fn detach_split_terminal(pane: Option<&Arc<dyn PaneHandle>>, generation: &Arc<AtomicU64>) {
    if let Some(pane) = pane {
        pane.detach(SPLIT_CONNECTION);
    }
    // The pump stops at its next chunk: the generation it claimed is stale.
    generation.fetch_add(1, Ordering::SeqCst);
}

/// The status-line poller. `pane.status()` is a synchronous socket
/// round-trip on the daemon path (30s timeout), so it never runs on the UI
/// thread: a dedicated thread asks the pane what it is doing every
/// `STATUS_POLL_MS` and pushes the answer into a one-slot channel; the async
/// task applies it to the view. A stale line is fine; a frozen UI is not.
/// On error the thread keeps the last value on screen (the view is only
/// updated with a fresh answer). A newer attach bumps `attach_generation`,
/// which stops this poller the same way it stops the pump.
fn spawn_status_poller(
    terminal_pane: Entity<TerminalPane>,
    pane: Arc<dyn orion_core::runtime::PaneHandle>,
    generation: Arc<AtomicU64>,
    cx: &mut App,
) {
    // The pump claims the generation before this runs; read it, never bump it.
    let mine = generation.load(Ordering::SeqCst);
    let weak = terminal_pane.downgrade();
    // One slot: a slow UI drops intermediate answers, never the latest.
    let (tx, rx) = flume::bounded::<String>(1);
    let thread_generation = Arc::clone(&generation);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(STATUS_POLL_MS));
            if thread_generation.load(Ordering::SeqCst) != mine {
                break;
            }
            // Blocking round-trip on the daemon path; this thread exists so
            // the UI thread never waits on it.
            let status = pane.status().as_wire().to_string();
            // The receiver is gone when the view is gone; stop the thread.
            if tx.send(status).is_err() {
                break;
            }
        }
    });
    cx.spawn(async move |cx| {
        while let Ok(status) = rx.recv_async().await {
            if generation.load(Ordering::SeqCst) != mine {
                break;
            }
            let applied = cx.update(|cx| {
                weak.update(cx, |view, cx| {
                    if view.set_status_line(status) {
                        cx.notify();
                    }
                })
                .is_ok()
            });
            // The view is gone (or the app is shutting down): stop polling.
            if !applied {
                break;
            }
        }
    })
    .detach();
}

/// One `pty-exit` push, decoded on the engine's broadcast thread.
struct ExitNotice {
    pane_id: String,
    code: Option<i32>,
}

/// One restart answer, carried from the request thread to the UI.
struct RestartAnswer {
    status: u16,
    answer: Value,
}

/// Capacity of the exit-notice channel. A pane exits once, so a handful of
/// slots covers several panes ending at the same moment.
const EXIT_CHANNEL_CAPACITY: usize = 16;

/// Watch the engine's pushed `pty-exit` frames and cache each pane's exit
/// code on the terminal view.
///
/// The exit code is not in the session snapshot and `PaneHandle` has no exit
/// accessor, so this push is the only exact source. The sink runs on the
/// engine's broadcast thread and only pushes into a channel; the async task
/// applies the notice on the UI thread. Render never asks the pane.
fn spawn_exit_watcher(
    engine: &Arc<dyn Runtime>,
    terminal_pane: Entity<TerminalPane>,
    cx: &mut App,
) {
    let (tx, rx) = flume::bounded::<ExitNotice>(EXIT_CHANNEL_CAPACITY);
    let _connection = engine.connect(Arc::new(move |frame: Value| {
        if frame.get("type").and_then(Value::as_str) != Some("pty-exit") {
            return;
        }
        let Some(pane_id) = frame.get("pane_id").and_then(Value::as_str) else {
            return;
        };
        let code = frame
            .get("code")
            .and_then(Value::as_i64)
            .and_then(|code| i32::try_from(code).ok());
        // The receiver is gone when the view is gone; the sink is then a no-op.
        let _ = tx.send(ExitNotice {
            pane_id: pane_id.to_string(),
            code,
        });
    }));
    cx.spawn(async move |cx| {
        while let Ok(notice) = rx.recv_async().await {
            cx.update(|cx| {
                terminal_pane.update(cx, |view, cx| {
                    if view.set_exit_code(&notice.pane_id, notice.code) {
                        cx.notify();
                    }
                });
            });
        }
    })
    .detach();
}

/// Whether any agent pane in `tab_id` is running or waiting, by the same
/// condition the sidebar uses to ask before closing a pane: the pane's wire
/// status through `session_status` into `SessionState::is_working` (Working,
/// Blocked/waiting, or Starting). Shell panes are not agents and never count,
/// exactly as the sidebar's row state treats them.
fn tab_has_running_agent(snapshot: Option<&Value>, tab_id: &str) -> bool {
    let Some(panes) = snapshot
        .and_then(|snapshot| snapshot.get("panes"))
        .and_then(Value::as_array)
    else {
        return false;
    };
    panes.iter().any(|pane| {
        pane.get("tab_id").and_then(Value::as_str) == Some(tab_id)
            && !pane_is_shell(pane)
            && session_status::state_from_wire(pane.get("agent_status").and_then(Value::as_str))
                .is_working()
    })
}

fn pane_is_shell(pane: &Value) -> bool {
    if pane.get("pane_kind").and_then(Value::as_str) == Some("shell") {
        return true;
    }
    matches!(
        pane.get("agent").and_then(Value::as_str),
        Some("powershell" | "pwsh" | "bash" | "cmd")
    )
}

impl OrionApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = runtime_session();
        let startup = tokio::runtime::Runtime::new()
            .map_err(|error| format!("could not start the async runtime: {error}"))
            .and_then(|rt| rt.block_on(connect_or_start_runtime(&session)));
        // Without a runtime of its own the shell keeps the engine in this
        // process, and the reader is told the terminals will not survive it.
        let (engine, notice) = match startup {
            Ok(engine) => {
                orion_core::trace::record(orion_core::trace::Event::BackendConnected);
                (engine, None)
            }
            Err(reason) => (
                Arc::new(Engine::new()) as Arc<dyn Runtime>,
                Some(runtime_notice(&reason)),
            ),
        };
        Self::with_runtime(window, cx, engine, notice)
    }

    /// Polls the SnapShots service channel on the background executor and
    /// attaches each capture as a Snapshot chip to the focused pane's chat
    /// composer, then best-effort brings Orion to the front. With no focused
    /// pane the capture is a no-op.
    #[cfg(windows)]
    fn start_snapshot_drain(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let pending = crate::snapshots::take_pending();
            if pending.is_empty() {
                continue;
            }
            for png in pending {
                let dir = default_data_dir().join("attachments");
                // The save touches disk, so do it off the UI thread.
                let saved = cx
                    .background_executor()
                    .spawn(async move {
                        orion_core::engine::composer::save_clipboard_image(
                            &dir,
                            "png",
                            &png,
                            orion_core::engine::composer::image_content_id(&png),
                        )
                    })
                    .await;
                if let Ok(path) = saved {
                    let _ = this.update(cx, |this, cx| {
                        this.chat_view.update(cx, |chat, cx| {
                            chat.composer().update(cx, |composer, _| {
                                composer.model_mut().attach_snapshot_path(path.clone());
                            });
                        });
                        cx.notify();
                    });
                }
            }
            // Bring-front is best-effort: flag it for render, where the
            // GPUI window is available. Windows may refuse focus stealing.
            let _ = this.update(cx, |this, cx| {
                this.snapshot_activate = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// Build the shell around a chosen runtime. `new` connects the real one;
    /// tests pass a fake so the status counts and transcript are driven without
    /// a daemon.
    fn with_runtime(
        window: &mut Window,
        cx: &mut Context<Self>,
        engine: Arc<dyn Runtime>,
        notice: Option<String>,
    ) -> Self {
        let workspace_sidebar = cx.new(|cx| WorkspaceSidebar::new(window, cx));
        let terminal_pane = cx.new(TerminalPane::new);
        let chat_view = cx.new(|cx| ChatView::new(window, cx));
        let transcript_view = cx.new(|cx| ChatView::new(window, cx));
        transcript_view.update(cx, |view, _cx| view.set_read_only(true));
        let file_tree = cx.new(FileTree::new);
        let changes_view = cx.new(ChangesView::new);
        let review_pane = cx.new(|cx| ReviewPane::new(changes_view.clone(), cx));
        let source_control = cx.new(|cx| SourceControl::new(changes_view.clone(), window, cx));
        let settings = cx.new(SettingsModal::new);
        let new_workspace = cx.new(|cx| NewWorkspaceModal::new(window, cx));
        let shell_picker = cx.new(ShellPickerModal::new);
        let split_chat_view = cx.new(|cx| ChatView::new(window, cx));
        let split_terminal_pane = cx.new(TerminalPane::new);
        let split_file_tree = cx.new(FileTree::new);
        let split_changes_view = cx.new(ChangesView::new);
        workspace_sidebar.update(cx, |view, cx| {
            view.set_runtime_online(notice.is_none(), cx);
        });

        let mut app = Self {
            workspace_sidebar,
            terminal_pane,
            chat_view,
            transcript_view,
            file_tree,
            changes_view,
            review_pane,
            source_control,
            source_control_pane: None,
            review_open: true,
            right_column_mode: RightColumnMode::default(),
            sidebar_open: true,
            settings,
            snapshot_activate: false,
            new_workspace,
            shell_picker,
            engine,
            lens_book: LensBook::new(),
            focused_pane: None,
            attached_pane: None,
            attach_generation: Arc::new(AtomicU64::new(0)),
            split_attach_generation: Arc::new(AtomicU64::new(0)),
            editing_tab: None,
            split_chat_view,
            split_terminal_pane,
            split_attached_pane: None,
            split_file_tree,
            split_changes_view,
            subscriptions: Vec::new(),
            bounds_save_generation: 0,
            focus_handle: cx.focus_handle().tab_stop(true),
            notice,
            last_render_prefs: None,
            cached_live_panes: Vec::new(),
            cached_shell_panes: Vec::new(),
            cached_agent_label: "the agent".to_string(),
            cached_agent_model: None,
            cached_branch_count: 0,
            cached_usage_windows: None,
            cached_usage_quota_percent: None,
            cached_has_workspaces: false,
            cached_split_panes: Vec::new(),
            cached_workspaces: Vec::new(),
            cached_tabs: Vec::new(),
            cached_tabs_workspace_id: None,
            cached_sidebar_fingerprint: None,
            cached_host_count: None,
            cached_working_agents: 0,
            cached_pane_count: 0,
            cached_session_available: false,
            cached_usage: None,
            cached_usage_aria: None,
        };

        // Apply the persisted Snapshots preference at launch: the service
        // runs only while the setting is enabled (default off).
        #[cfg(windows)]
        {
            let (status, body) = app.engine.http("GET", "/api/preferences", &Value::Null);
            if status == 200 {
                let effective = orion_core::preferences::effective(&body, None);
                crate::snapshots::set_enabled(Preferences::from_settings(&effective).snapshots);
            }
        }
        #[cfg(windows)]
        app.start_snapshot_drain(cx);

        // Lifecycle clicks are events, so the shell re-renders at once instead
        // of waiting for the next sidebar poll.
        let sidebar_events = app.workspace_sidebar.clone();
        let modal_events = app.new_workspace.clone();
        let sidebar_sub = cx.subscribe(&sidebar_events, |this, _, event: &SidebarEvent, cx| {
            match event {
                SidebarEvent::NewWorkspace => this.open_new_workspace(cx, None),
                SidebarEvent::CloseWorkspace(_)
                | SidebarEvent::PaneRenamed(_)
                | SidebarEvent::WorkspaceRenamed(_)
                | SidebarEvent::PaneClosed(_)
                | SidebarEvent::PaneCreated(_) => {
                    this.workspace_sidebar
                        .update(cx, |view, _cx| view.refresh());
                }
                SidebarEvent::PaneFocused(pane_id) => {
                    this.focused_pane = Some(pane_id.clone());
                    this.attach_pane(cx, pane_id);
                }
                SidebarEvent::OpenSettings(opener) => {
                    let opener = opener.clone();
                    let project = this
                        .workspace_sidebar
                        .read(cx)
                        .workspaces()
                        .iter()
                        .find(|workspace| workspace.focused)
                        .and_then(|workspace| workspace.cwd.clone());
                    this.settings.update(cx, |view, cx| {
                        view.set_project(project, cx);
                        view.open_with_focus(opener);
                        cx.notify();
                    });
                }
                SidebarEvent::TerminalLens => this.set_lens(Lens::Terminal, cx),
                SidebarEvent::ChatLens => this.set_lens(Lens::Chat, cx),
            }
            this.refresh_shell_cache(cx);
            cx.notify();
        });
        let modal_sub = cx.subscribe(&modal_events, |this, _, event: &NewWorkspaceEvent, cx| {
            let NewWorkspaceEvent::Created(pane_id) = event;
            this.workspace_sidebar
                .update(cx, |view, _cx| view.refresh());
            this.focused_pane = Some(pane_id.clone());
            this.attach_pane(cx, pane_id);
            this.refresh_shell_cache(cx);
            cx.notify();
        });
        let shell_picker_events = app.shell_picker.clone();
        let shell_picker_sub = cx.subscribe(
            &shell_picker_events,
            |this, _, event: &ShellPickerEvent, cx| {
                let ShellPickerEvent::Created(pane_id) = event;
                this.workspace_sidebar
                    .update(cx, |view, _cx| view.refresh());
                this.lens_book.set(Some(pane_id), Lens::Terminal);
                this.focused_pane = Some(pane_id.clone());
                let attach_id = pane_id.clone();
                cx.spawn(async move |this: WeakEntity<Self>, cx| {
                    let _ = this.update(cx, |this, cx| this.attach_pane(cx, &attach_id));
                })
                .detach();
                this.terminal_pane.update(cx, |view, _cx| view.take_focus());
                this.refresh_shell_cache(cx);
                cx.notify();
            },
        );
        // The chat asks the shell for the Terminal Lens or for a file: the
        // lens switch and the file viewer live in the app root.
        let chat_events = app.chat_view.clone();
        let split_chat_events = app.split_chat_view.clone();
        let chat_sub = cx.subscribe(&chat_events, |this, _, event: &ChatEvent, cx| {
            this.handle_chat_event(event, ChatPane::Focused, cx);
            cx.notify();
        });
        let split_chat_sub = cx.subscribe(&split_chat_events, |this, _, event: &ChatEvent, cx| {
            this.handle_chat_event(event, ChatPane::Split, cx);
            cx.notify();
        });
        // A Restart click is a view event: the engine call belongs to the app,
        // which can keep the blocking round-trip off the UI thread.
        let terminal_events = app.terminal_pane.clone();
        let terminal_sub = cx.subscribe(
            &terminal_events,
            |this, _, event: &TerminalPaneEvent, cx| {
                let TerminalPaneEvent::RestartRequested { pane_id } = event;
                this.restart_pane(pane_id.clone(), cx);
            },
        );
        // A row click is a view event: the diff lives in the Review column, so
        // the shell switches back to it instead of leaving the click invisible.
        let source_control_events = app.source_control.clone();
        let source_control_sub = cx.subscribe(
            &source_control_events,
            |this, _, _event: &SourceControlEvent, cx| {
                this.right_column_mode = RightColumnMode::Review;
                cx.notify();
            },
        );
        let sidebar_observe = cx.observe(&app.workspace_sidebar, |this, view, cx| {
            // The sidebar notifies on every pulse tick while a status animates.
            // Its session data is unchanged on those ticks, so skip the costly
            // cache rebuild and repaint unless the snapshot actually moved.
            let unchanged =
                view.read(cx).snapshot_fingerprint() == this.cached_sidebar_fingerprint.as_deref();
            if unchanged {
                return;
            }
            this.refresh_shell_cache(cx);
            cx.notify();
        });
        let bounds_observe = cx.observe_window_bounds(window, |this, window, cx| {
            let bounds = window.bounds();
            let geometry = WindowGeometry {
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y),
                width: f32::from(bounds.size.width),
                height: f32::from(bounds.size.height),
            };
            let generation = this.bounds_save_generation.wrapping_add(1);
            this.bounds_save_generation = generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.bounds_save_generation == generation {
                        this.settings
                            .update(cx, |settings, cx| settings.set_window_bounds(geometry, cx));
                    }
                });
            })
            .detach();
        });
        app.subscriptions = vec![
            sidebar_sub,
            modal_sub,
            shell_picker_sub,
            chat_sub,
            split_chat_sub,
            terminal_sub,
            source_control_sub,
            sidebar_observe,
            bounds_observe,
        ];

        // Register before the first pane attaches: an exit that happens while
        // the shell is starting must still reach the terminal view.
        spawn_exit_watcher(&app.engine, app.terminal_pane.clone(), cx);
        app.start_usage_ticker(cx);
        app.start_session(cx);
        app
    }

    /// Attach the singletons, restore the saved session, and otherwise open a
    /// default workspace through the Route Table.
    fn start_session(&mut self, cx: &mut App) {
        let engine = Arc::clone(&self.engine);
        self.workspace_sidebar
            .update(cx, |view, _cx| view.attach(Arc::clone(&engine)));
        self.settings
            .update(cx, |view, cx| view.attach(Arc::clone(&engine), cx));
        self.new_workspace
            .update(cx, |view, _cx| view.attach(Arc::clone(&engine)));
        self.shell_picker
            .update(cx, |view, _cx| view.attach(Arc::clone(&engine)));

        // Put the user back where they were before starting a fresh agent.
        engine.restore();
        self.workspace_sidebar
            .update(cx, |view, _cx| view.refresh());
        self.refresh_shell_cache(cx);

        let snapshot = engine.snapshot_value();
        let first_pane = snapshot
            .get("panes")
            .and_then(Value::as_array)
            .and_then(|panes| panes.first())
            .and_then(|pane| pane.get("pane_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let focused = snapshot
            .get("focused_pane_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(first_pane);
        if let Some(pane_id) = focused {
            self.attach_pane(cx, &pane_id);
        } else {
            self.open_default_workspace(cx);
        }
    }

    /// First run: open the current folder with Claude through
    /// `POST /api/workspace/create`. If the agent is missing the shell stays in
    /// its empty state and the New Workspace flow is the way in.
    fn open_default_workspace(&mut self, cx: &mut App) {
        let cwd = std::env::current_dir().unwrap_or_default();
        let body = json!({ "cwd": cwd.to_string_lossy(), "agent": { "kind": "claude" } });
        orion_core::trace::begin();
        orion_core::trace::record_with(
            orion_core::trace::Event::WorkspaceOpenClicked,
            Some(format!("claude in {}", cwd.to_string_lossy())),
        );
        let response = self.call_route("/api/workspace/create", &body);
        self.workspace_sidebar
            .update(cx, |view, _cx| view.refresh());
        let Some(response) = response else {
            return;
        };
        if let Some(pane_id) = response
            .get("pane_id")
            .and_then(Value::as_str)
            .map(str::to_string)
        {
            self.attach_pane(cx, &pane_id);
        }
    }

    /// Point every lens at one pane and start its PTY pump. Re-attaching is
    /// cheap and keeps workspace/tab switches showing the active pane.
    fn attach_pane(&mut self, cx: &mut App, pane_id: &str) {
        self.attach_pane_inner(cx, pane_id, false);
    }

    fn attach_pane_inner(&mut self, cx: &mut App, pane_id: &str, restarted: bool) {
        let engine = Arc::clone(&self.engine);
        if !restarted && self.attached_pane.as_deref() == Some(pane_id) {
            return;
        }
        // The Source Control panel shares the Changes view and the same pane,
        // but it only needs the runtime and pane_id to fetch status — not a
        // live PTY handle. Wire it before the pane guard so a pane without a
        // live handle (a headless fixture, a pane that has not spawned yet)
        // still shows repository status. Once per pane: render retries the
        // attach while the PTY handle is missing, and each retry would spawn
        // another status GET and race the panel's own state. Attaching only
        // refreshes; it never dispatches the draft.
        if self.source_control_pane.as_deref() != Some(pane_id) {
            self.source_control_pane = Some(pane_id.to_string());
            self.source_control.update(cx, |view, cx| {
                view.attach(cx, Arc::clone(&engine), pane_id.to_string());
            });
        }
        let Some(pane) = engine.pane_by_id(pane_id) else {
            return;
        };
        // Stop streaming the pane we are leaving; its pump also stops on the
        // generation check below.
        if let Some(previous) = self.attached_pane.take() {
            if let Some(previous_pane) = engine.pane_by_id(&previous) {
                previous_pane.detach("gpu-terminal");
            }
        }
        let engine = Arc::clone(&engine);

        // The attach sink runs on the PTY reader thread, so it can only push
        // into a channel; the async task below drains that channel, feeds the
        // grid, and notifies the view so GPUI repaints.
        let (pty_rx, sink) = pty_sink();
        if pane
            .attach("gpu-terminal", sink, Role::Interact, 120, 32, false)
            .is_err()
        {
            return;
        }
        self.attached_pane = Some(pane_id.to_string());

        let is_shell = engine
            .snapshot_value()
            .get("panes")
            .and_then(Value::as_array)
            .and_then(|panes| {
                panes
                    .iter()
                    .find(|pane| pane.get("pane_id").and_then(Value::as_str) == Some(pane_id))
            })
            .is_some_and(pane_is_shell);
        if is_shell {
            self.lens_book.set(Some(pane_id), Lens::Terminal);
        }

        self.terminal_pane.update(cx, |view, cx| {
            if restarted {
                view.set_restarted_pane(Arc::clone(&pane));
            } else {
                view.set_pane(Arc::clone(&pane));
            }
            cx.notify();
        });
        // The chat lens shares the same pane: conversation fetches go through
        // the wire seam, prompt answers go straight to the in-process pane.
        self.chat_view.update(cx, |view, cx| {
            let seam = seam_of(&pane);
            view.attach(Some(Arc::clone(&engine)), seam, pane_id.to_string(), cx);
        });
        // The right column's transcript is the same pane, read-only: it shows
        // the same turns and tool cards but never offers a composer.
        self.transcript_view.update(cx, |view, cx| {
            let seam = seam_of(&pane);
            view.attach(Some(Arc::clone(&engine)), seam, pane_id.to_string(), cx);
        });
        // The work-duration line reads the pane's own start time, not a guess.
        let started_at = engine
            .snapshot_value()
            .get("panes")
            .and_then(Value::as_array)
            .and_then(|panes| {
                panes
                    .iter()
                    .find(|pane| pane.get("pane_id").and_then(Value::as_str) == Some(pane_id))
            })
            .and_then(|pane| pane.get("started_at").and_then(Value::as_str))
            .map(str::to_string);
        self.chat_view
            .update(cx, |view, _cx| view.set_started_at(started_at.clone()));
        self.transcript_view
            .update(cx, |view, _cx| view.set_started_at(started_at));
        // The Changes lens shares the same pane: the file tree starts at
        // the pane's cwd, the diff runs from the pane's repository.
        self.file_tree.update(cx, |view, cx| {
            view.attach(
                cx,
                Arc::clone(&engine),
                Arc::clone(&pane),
                pane_id.to_string(),
            );
        });
        self.changes_view.update(cx, |view, _cx| {
            view.attach(Arc::clone(&engine), Arc::clone(&pane), pane_id.to_string());
        });

        let generation = Arc::clone(&self.attach_generation);
        let terminal_pane = self.terminal_pane.clone();
        spawn_pty_pump(terminal_pane.clone(), pty_rx, Arc::clone(&generation), cx);
        spawn_status_poller(terminal_pane, pane, generation, cx);
    }

    /// POST /api/pane/restart for a pane whose process ended.
    ///
    /// The call is a blocking round-trip, so a thread owns it and the answer
    /// returns through a channel; the UI thread never waits. A failure is one
    /// plain sentence, never an automatic retry.
    fn restart_pane(&mut self, pane_id: String, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let (tx, rx) = flume::bounded::<RestartAnswer>(1);
        let requested = pane_id.clone();
        std::thread::spawn(move || {
            let body = json!({ "pane_id": requested });
            let (status, answer) = engine.http("POST", "/api/pane/restart", &body);
            let _ = tx.send(RestartAnswer { status, answer });
        });
        cx.spawn(async move |this, cx| {
            let Ok(answer) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.finish_restart(&pane_id, answer, cx));
        })
        .detach();
    }

    fn finish_restart(&mut self, pane_id: &str, answer: RestartAnswer, cx: &mut App) {
        self.terminal_pane
            .update(cx, |view, _cx| view.clear_restart_pending());
        if answer.status == 200 {
            // The core replaced the pane under the same id. Re-attach to the
            // new handle with a fresh grid: the exited process's scrollback is
            // not the new process's.
            self.attached_pane = None;
            self.attach_pane_inner(cx, pane_id, true);
        } else {
            let message = crate::new_workspace::error_message(
                &answer.answer,
                "The pane could not be restarted.",
            );
            self.terminal_pane.update(cx, |view, cx| {
                view.set_restart_error(message);
                cx.notify();
            });
        }
    }

    /// Point the split canvas at one pane and start its own PTY pump.
    ///
    /// The split is a second lens over a second pane. It attaches with its own
    /// connection id and its own pump, so it never takes the main pane's
    /// attachment away and never feeds the main pane's grid.
    fn attach_split_pane(&mut self, cx: &mut App, pane_id: &str) {
        if self.split_attached_pane.as_deref() == Some(pane_id) {
            return;
        }
        let engine = Arc::clone(&self.engine);
        // The pane the split is leaving keeps no split attachment.
        if let Some(previous) = self.split_attached_pane.replace(pane_id.to_string()) {
            if let Some(previous_pane) = engine.pane_by_id(&previous) {
                previous_pane.detach(SPLIT_CONNECTION);
            }
        }
        let Some(pane) = engine.pane_by_id(pane_id) else {
            return;
        };
        self.split_chat_view.update(cx, |view, cx| {
            let seam = seam_of(&pane);
            view.attach(Some(Arc::clone(&engine)), seam, pane_id.to_string(), cx);
        });
        self.split_file_tree.update(cx, |view, cx| {
            view.attach(
                cx,
                Arc::clone(&self.engine),
                Arc::clone(&pane),
                pane_id.to_string(),
            );
        });
        self.split_changes_view.update(cx, |view, _cx| {
            view.attach(
                Arc::clone(&self.engine),
                Arc::clone(&pane),
                pane_id.to_string(),
            );
        });
        // The split's terminal watches the pane: the attach keeps the PTY's
        // size, and the view never resizes it.
        let generation = Arc::clone(&self.split_attach_generation);
        attach_split_terminal(&self.split_terminal_pane, pane, &generation, cx);
    }

    /// Let the split canvas go: the pane keeps no split attachment and the
    /// split's pump stops feeding the grid it was reading.
    fn detach_split_pane(&mut self) {
        let Some(previous) = self.split_attached_pane.take() else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        let pane = engine.pane_by_id(&previous);
        detach_split_terminal(pane.as_ref(), &self.split_attach_generation);
    }

    fn set_lens(&mut self, lens: Lens, cx: &mut impl gpui_kit::AppContext) {
        self.lens_book.set(self.focused_pane.as_deref(), lens);
        match lens {
            // The chat is the lens the reader is looking at: their next word
            // belongs in its box.
            Lens::Chat => {
                self.chat_view.update(cx, |view, _cx| view.take_focus());
            }
            // The terminal takes the keyboard too: the reader's keystrokes go
            // to the agent without a click first.
            Lens::Terminal => {
                orion_core::trace::record(orion_core::trace::Event::TerminalTabSelected);
                self.terminal_pane.update(cx, |view, _cx| view.take_focus());
            }
            Lens::Changes => {}
        }
    }

    /// What the chat asks for: the Terminal Lens has the whole output, and
    /// the Changes Lens opens the file. The split canvas answers for its own
    /// pane, not for the focused one.
    fn handle_chat_event(&mut self, event: &ChatEvent, pane: ChatPane, cx: &mut App) {
        match event {
            ChatEvent::ShowTerminal => match pane {
                ChatPane::Focused => self.set_lens(Lens::Terminal, cx),
                ChatPane::Split => {
                    if let Some(split_pane) = self.split_attached_pane.clone() {
                        self.lens_book.set(Some(&split_pane), Lens::Terminal);
                    }
                }
            },
            ChatEvent::FocusTerminal { id } => {
                // A runtime terminal is not a session pane: the daemon's
                // `pane-open` verb finds it in the runtime registry, and its
                // output reaches the shell as `pty-data` frames carrying that
                // id. The Terminal Lens takes it; the chat keeps its own pane,
                // because a runtime terminal has no conversation to read.
                if let Some(pane) = self.engine.pane_by_id(id.as_str()) {
                    let (pty_rx, sink) = pty_sink();
                    if pane
                        .attach("gpu-terminal", sink, Role::Interact, 120, 32, false)
                        .is_ok()
                    {
                        let terminal_pane = self.terminal_pane.clone();
                        terminal_pane.update(cx, |view, cx| {
                            view.set_pane(Arc::clone(&pane));
                            cx.notify();
                        });
                        // The session pane is not what the Terminal Lens shows
                        // any more, so the lens must attach it again when the
                        // reader goes back to the agent.
                        self.attached_pane = None;
                        // The pump: the focused terminal's output goes to the
                        // grid, and the generation stops the pane left behind.
                        let generation = Arc::clone(&self.attach_generation);
                        spawn_pty_pump(terminal_pane.clone(), pty_rx, Arc::clone(&generation), cx);
                        spawn_status_poller(terminal_pane, pane, generation, cx);
                    }
                }
                self.set_lens(Lens::Terminal, cx);
            }
            ChatEvent::OpenFile(path) => {
                match pane {
                    ChatPane::Focused => self.set_lens(Lens::Changes, cx),
                    ChatPane::Split => {
                        if let Some(split_pane) = self.split_attached_pane.clone() {
                            self.lens_book.set(Some(&split_pane), Lens::Changes);
                        }
                    }
                }
                // The tree does the revealing, not the reader alone: it expands
                // the file's ancestor folders, selects the row and opens the
                // file, so the tree and the reader agree on what is shown.
                let tree = match pane {
                    ChatPane::Focused => self.file_tree.clone(),
                    ChatPane::Split => self.split_file_tree.clone(),
                };
                tree.update(cx, |tree, cx| tree.reveal(cx, path.clone()));
            }
        }
    }

    /// Close one tab without ever blocking the UI thread.
    ///
    /// `POST /api/tab/close` is a synchronous round-trip on the daemon path
    /// (30s timeout) and dropping an in-process pane can wait on process
    /// termination and the session save. A dedicated thread owns the call and
    /// a one-slot channel hands the answer back; the sidebar then refreshes
    /// asynchronously for the same reason.
    fn close_tab_off_thread(&self, tab_id: String, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let (tx, rx) = flume::bounded::<(u16, Value)>(1);
        std::thread::spawn(move || {
            let body = json!({ "tab_id": tab_id });
            let (status, answer) = engine.http("POST", "/api/tab/close", &body);
            let _ = tx.send((status, answer));
        });
        cx.spawn(async move |this, cx| {
            let Ok((status, answer)) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if status == 200 {
                    this.notice = None;
                } else {
                    this.notice = Some(crate::new_workspace::error_message(
                        &answer,
                        "The tab could not be closed.",
                    ));
                }
                this.workspace_sidebar
                    .update(cx, |view, cx| view.refresh_async(cx));
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs one lifecycle command through the Route Table. A failure becomes
    /// the shell's one-line notice instead of a silent no-op.
    fn call_route(&mut self, path: &str, body: &Value) -> Option<Value> {
        let engine = Arc::clone(&self.engine);
        let (status, answer) = engine.http("POST", path, body);
        if status == 200 {
            self.notice = None;
            return Some(answer);
        }
        self.notice = Some(crate::new_workspace::error_message(
            &answer,
            "That action could not be completed.",
        ));
        None
    }

    /// Typing while a tab label is being edited renames it through
    /// `POST /api/tab/rename`; Escape cancels.
    fn handle_editing_key(&mut self, ev: &gpui_kit::KeyDownEvent, cx: &mut Context<Self>) {
        let Some((tab_id, text)) = self.editing_tab.clone() else {
            return;
        };
        let mut draft = text;
        let modifiers = &ev.keystroke.modifiers;
        let command_modifier = modifiers.control || modifiers.alt || modifiers.platform;
        match crate::shell_model::apply_text_key(
            &mut draft,
            &ev.keystroke.key,
            ev.keystroke.key_char.as_deref(),
            command_modifier,
        ) {
            crate::shell_model::TextEdit::Cancel => {
                self.editing_tab = None;
            }
            crate::shell_model::TextEdit::Commit => {
                let label = draft.trim().to_string();
                if !label.is_empty() {
                    self.call_route(
                        "/api/tab/rename",
                        &json!({ "tab_id": tab_id, "label": label }),
                    );
                    self.workspace_sidebar
                        .update(cx, |view, _cx| view.refresh());
                }
                self.editing_tab = None;
            }
            crate::shell_model::TextEdit::Changed => {
                self.editing_tab = Some((tab_id, draft));
            }
            crate::shell_model::TextEdit::Ignored => return,
        }
        cx.notify();
    }

    fn current_lens(&self) -> Lens {
        #[cfg(debug_assertions)]
        {
            if std::env::var("ORION_INITIAL_LENS").ok().as_deref() == Some("terminal") {
                return Lens::Terminal;
            }
        }
        self.lens_book.lens_for(self.focused_pane.as_deref())
    }

    /// Seed the New Workspace picker from the most recent folder.
    fn open_new_workspace(&mut self, cx: &mut App, opener: Option<FocusHandle>) {
        let (focused_cwd, any_cwd) = self.workspace_sidebar.update(cx, |view, _cx| {
            let workspaces = view.workspaces();
            let focused = workspaces
                .iter()
                .find(|workspace| workspace.focused)
                .or_else(|| workspaces.first());
            (
                focused.and_then(|workspace| workspace.cwd.clone()),
                workspaces
                    .iter()
                    .find_map(|workspace| workspace.cwd.clone()),
            )
        });
        let engine = Arc::clone(&self.engine);
        let (status, body) = engine.http("GET", "/api/preferences", &Value::Null);
        let explicit = if status == 200 {
            body.get("settings")
                .and_then(|settings| settings.get("recentDirectory"))
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            None
        };
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        let start = recent_directory(
            explicit.as_deref(),
            focused_cwd.as_deref(),
            any_cwd.as_deref(),
            &home,
        );
        let start = if start.is_empty() { None } else { Some(start) };
        self.new_workspace.update(cx, |view, cx| {
            view.open_with_focus(opener, start, cx);
        });
    }

    fn render_window_controls(window: &Window, theme: &Theme) -> impl IntoElement {
        let muted = theme.token_text_muted();
        let hover_bg = theme.hover_bg();
        let hover_fg = theme.text_primary();
        let close_hover_bg = theme.close_hover_bg();
        let close_hover_fg = theme.close_hover_fg();
        let maximized = window.is_maximized();
        let maximize_icon = if maximized {
            IconName::WindowRestore
        } else {
            IconName::WindowMaximize
        };
        let maximize_label = if maximized {
            "Restore window"
        } else {
            "Maximize window"
        };

        div()
            .flex()
            .flex_row()
            .h_full()
            .flex_shrink_0()
            .child(
                div()
                    .id("window-minimize")
                    .w(px(46.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Min)
                    .aria_label("Minimize window")
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child(Icon::new(IconName::WindowMinimize).size(px(ICON_SIZE_PX))),
            )
            .child(
                div()
                    .id("window-maximize")
                    .w(px(46.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Max)
                    .aria_label(maximize_label)
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child(Icon::new(maximize_icon).size(px(ICON_SIZE_PX))),
            )
            .child(
                div()
                    .id("window-close")
                    .w(px(46.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Close)
                    .aria_label("Close window")
                    .text_color(muted)
                    .hover(move |s| s.bg(close_hover_bg).text_color(close_hover_fg))
                    .child(Icon::new(IconName::WindowClose).size(px(ICON_SIZE_PX))),
            )
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        // The header is always mounted, so this is the one restore affordance
        // that survives a collapsed sidebar even when no tab is rendered.
        let sidebar_toggle_label = if self.sidebar_open {
            "Hide sidebar"
        } else {
            "Show sidebar"
        };
        Toolbar::new("app-header")
            .h(px(32.0))
            .w_full()
            .px(px(theme.space_3()))
            .gap(px(theme.space_3()))
            .bg(theme.window_bg())
            .content(
                Button::new("header-sidebar-toggle")
                    .ghost()
                    .xsmall()
                    .icon(IconName::PanelLeft)
                    .tooltip(sidebar_toggle_label)
                    .accessibility_label(sidebar_toggle_label)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
            .content(
                div()
                    .id("header-drag-title")
                    .window_control_area(WindowControlArea::Drag)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .text_size(px(theme.font_title()))
                    .text_color(theme.text_primary())
                    .child("Orion"),
            )
            .content(Self::render_window_controls(window, &theme))
    }

    /// The tab-strip twin of `confirm_close_pane`: closing a tab whose agent
    /// is still running asks first, and only the confirmation closes it (off
    /// the UI thread, like an immediate close).
    fn confirm_close_tab(&self, tab_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let app_entity = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let app_entity = app_entity.clone();
            let tab_id = tab_id.clone();
            alert
                .title("Close running agent?")
                .description("The agent is still running. Closing it will terminate it.")
                .confirm()
                .ok_text("Close")
                .on_ok(move |_, _, app| {
                    app_entity.update(app, |this, app_cx| {
                        this.close_tab_off_thread(tab_id.clone(), app_cx);
                    });
                    true
                })
        });
    }

    fn confirm_close_pane(&self, pane_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let app_entity = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let app_entity = app_entity.clone();
            let pane_id = pane_id.clone();
            alert
                .title("Close running agent?")
                .description("The agent is still running. Closing it will terminate it.")
                .confirm()
                .ok_text("Close")
                .on_ok(move |_, _, app| {
                    app_entity.update(app, |this, app_cx| {
                        this.call_route("/api/pane/close", &json!({ "pane_id": pane_id }));
                        this.workspace_sidebar
                            .update(app_cx, |view, _cx| view.refresh());
                        app_cx.notify();
                    });
                    true
                })
        });
    }

    /// Clear the cached usage figures and re-run the existing refresh path,
    /// which re-issues the same usage read. Shared by the refresh button and
    /// the taller hit container wrapped around it in the status bar.
    fn invalidate_cached_usage(&mut self, cx: &mut Context<Self>) {
        self.cached_usage = None;
        self.cached_usage_aria = None;
        self.cached_usage_windows = None;
        self.cached_usage_quota_percent = None;
        self.refresh_shell_cache(cx);
        cx.notify();
    }

    fn render_global_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        let dot = if self.cached_working_agents > 0 {
            theme.status_working
        } else {
            theme.status_idle
        };
        let hosts = match self.cached_host_count {
            Some(count) => format!("{count} host"),
            None => "hosts unavailable".to_string(),
        };
        let counts = if self.cached_session_available {
            format!("{} working · {hosts}", self.cached_working_agents)
        } else {
            "status unavailable locally".to_string()
        };
        let panes = if self.cached_session_available {
            format!("{} panes", self.cached_pane_count)
        } else {
            "panes unavailable".to_string()
        };
        let branches = match self.cached_branch_count {
            1 => "1 branch".to_string(),
            count => format!("{count} branches"),
        };
        let usage_text = self
            .cached_usage
            .clone()
            .unwrap_or_else(|| "usage unavailable locally".to_string());
        let usage_aria = self
            .cached_usage_aria
            .clone()
            .unwrap_or_else(|| "usage unavailable locally".to_string());
        // The tiny quota bar exists only in the quota arm: the percent is
        // set solely from parsed quota windows, so token answers (Claude,
        // OpenCode) never grow one.
        let usage_bar = self.cached_usage_quota_percent.map(|used| {
            let fill = (used.clamp(0.0, 100.0) / 100.0 * f64::from(USAGE_BAR_WIDTH_PX)) as f32;
            div()
                .id("global-status-usage-bar")
                .test_support()
                .aria_label(format!("{}% used", usage_percent(used)))
                .w(px(USAGE_BAR_WIDTH_PX))
                .h(px(4.0))
                .flex_none()
                .rounded_full()
                .bg(theme.border_subtle())
                .child(
                    div()
                        .w(px(fill))
                        .h_full()
                        .rounded_full()
                        .bg(theme.token_text_muted()),
                )
        });
        div()
            .id("global-status-bar")
            .test_support()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .px(px(theme.space_3()))
            .bg(theme.window_bg())
            .text_size(px(theme.font_ui_secondary()))
            .text_color(theme.token_text_dim())
            .child(
                div()
                    .id("global-status-dot")
                    .size(px(6.0))
                    .rounded_full()
                    .bg(dot),
            )
            .child(
                div()
                    .id("global-status-counts")
                    .test_support()
                    .aria_label(counts.clone())
                    .child(counts),
            )
            .child(
                div()
                    .id("global-status-panes")
                    .test_support()
                    .aria_label(panes.clone())
                    .child(panes),
            )
            .when(self.cached_branch_count > 0, |el| {
                el.child(
                    div()
                        .id("global-status-branches")
                        .test_support()
                        .aria_label(branches.clone())
                        .child(branches),
                )
            })
            .child(div().flex_1())
            .children(usage_bar.map(|bar| bar.into_any_element()))
            .child(
                div()
                    .id("global-status-cost")
                    .test_support()
                    .aria_label(usage_aria)
                    .child(usage_text),
            )
            .child(
                // The bar is 24px tall, so the refresh glyph's own hit area
                // is 24px — below the 44px touch target. The button keeps
                // its 24px visual size; a transparent 44px-tall container
                // centred on it carries the same refresh action, so the
                // clickable bounds meet TOUCH_TARGET_PX without growing the
                // bar. The container overflows only vertically (10px above
                // and below the bar, the button's own 24px width), so it
                // cannot steal clicks from the horizontally adjacent status
                // segments, and no ancestor clips it: GPUI masks children
                // only when overflow is not visible, and neither this bar
                // nor the root sets overflow. This mirrors the splitter hit
                // areas in `diff_view`/`files_view`.
                div()
                    .relative()
                    .w(px(24.0))
                    .h(px(24.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("global-status-refresh-hit-area")
                            .test_support()
                            .absolute()
                            .top(px(-(TOUCH_TARGET_PX - 24.0) / 2.0))
                            .left_0()
                            .w(px(24.0))
                            .h(px(TOUCH_TARGET_PX))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _, _, cx| cx.stop_propagation()),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.invalidate_cached_usage(cx);
                                // Keep the click from also reaching whatever
                                // owns the strip above the bar.
                                cx.stop_propagation();
                            }))
                            .child(
                                Button::new("global-status-refresh")
                                    .icon(IconName::RefreshCw)
                                    .ghost()
                                    .xsmall()
                                    .h(px(24.0))
                                    .min_h(px(24.0))
                                    .min_w(px(24.0))
                                    .accessibility_label("Refresh usage")
                                    .tooltip("Refresh usage")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.invalidate_cached_usage(cx);
                                        // The hit container carries the same
                                        // action for clicks in its overflow
                                        // strips; stop here so a click on the
                                        // glyph itself refreshes only once.
                                        cx.stop_propagation();
                                    })),
                            ),
                    ),
            )
            .child(format!("Orion {}", env!("CARGO_PKG_VERSION")))
    }

    fn zoom_focused_pane(&mut self, cx: &mut Context<Self>) {
        if let Some(pane_id) = self.focused_pane.clone() {
            self.call_route(
                "/api/pane/zoom",
                &json!({ "pane_id": pane_id, "mode": "toggle" }),
            );
        }
        cx.notify();
    }

    fn close_focused_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane_id) = self.focused_pane.clone() {
            if self.terminal_pane.read(cx).is_running() {
                self.confirm_close_pane(pane_id, window, cx);
            } else {
                self.call_route("/api/pane/close", &json!({ "pane_id": pane_id }));
            }
        }
        self.workspace_sidebar
            .update(cx, |view, _cx| view.refresh());
        cx.notify();
    }

    fn split_pane_by_id(&mut self, pane_id: Option<String>, cx: &mut Context<Self>) {
        if let Some(pane_id) = pane_id {
            self.call_route(
                "/api/pane/split",
                &json!({ "pane_id": pane_id, "direction": "right" }),
            );
            self.workspace_sidebar
                .update(cx, |view, _cx| view.refresh());
        }
        cx.notify();
    }

    fn split_focused_pane(&mut self, cx: &mut Context<Self>) {
        self.split_pane_by_id(self.focused_pane.clone(), cx);
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    fn rename_tab_by_id(
        &mut self,
        tab_id: String,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_tab = Some((tab_id, label));
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn close_tab_by_id(&mut self, tab_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.workspace_sidebar.update(cx, |view, _cx| {
            tab_has_running_agent(view.snapshot().as_ref(), &tab_id)
        });
        if running {
            self.confirm_close_tab(tab_id, window, cx);
        } else {
            self.close_tab_off_thread(tab_id, cx);
        }
    }

    fn create_tab(
        &mut self,
        workspace_id: String,
        agent: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.call_route(
            "/api/tab/create",
            &json!({
                "workspace_id": workspace_id,
                "agent": { "kind": agent },
                "label": label,
            }),
        );
        self.workspace_sidebar
            .update(cx, |view, _cx| view.refresh());
        cx.notify();
    }

    fn open_new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opener = window.focused(cx);
        let default = self
            .settings
            .update(cx, |view, cx| view.prefs(cx).default_shell.clone());
        let cwd = self
            .cached_workspaces
            .iter()
            .find(|workspace| workspace.focused)
            .or_else(|| self.cached_workspaces.first())
            .and_then(|workspace| workspace.cwd.clone());
        self.shell_picker.update(cx, |view, cx| {
            view.open_with_focus(opener, &default, cwd, cx);
        });
        cx.notify();
    }

    fn toggle_review(&mut self, cx: &mut Context<Self>) {
        self.review_open = !self.review_open;
        cx.notify();
    }

    fn set_lens_from_menu(&mut self, lens: Lens, cx: &mut Context<Self>) {
        self.set_lens(lens, cx);
        cx.notify();
    }

    /// Whether a modal (settings, new workspace, shell picker) is open: the
    /// shell shortcuts leave the keyboard to it, as search focus does.
    fn any_modal_open(&self, cx: &App) -> bool {
        self.settings.read(cx).is_open()
            || self.new_workspace.read(cx).is_open()
            || self.shell_picker.read(cx).is_open()
    }

    /// The segmented lens switcher in the tab strip: three named segments in
    /// `LENS_ORDER`, the current lens selected (painted and pressed, never
    /// colour alone). Clicking a segment takes the same `set_lens` path as
    /// the overflow menu's View items; the segments are ordinary tab stops.
    fn render_lens_segments(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (chat, terminal, changes) = lens_segment_state(self.current_lens());
        let selected = [chat, terminal, changes];
        let mut segments = div()
            .id("lens-segments")
            .test_support()
            .aria_label("Lens")
            .flex()
            .flex_row()
            .items_center()
            .gap_1();
        for (index, lens) in LENS_ORDER.iter().enumerate() {
            let lens = *lens;
            let is_selected = selected[index];
            let id = match lens {
                Lens::Chat => "lens-segment-chat",
                Lens::Terminal => "lens-segment-terminal",
                Lens::Changes => "lens-segment-changes",
            };
            segments = segments.child(
                div()
                    .id(id)
                    .test_support()
                    .aria_selected(is_selected)
                    .child(
                        Button::new(format!("{id}-button"))
                            .label(lens.label())
                            .xsmall()
                            .selected(is_selected)
                            .toggled(is_selected)
                            .tooltip("Lens — Ctrl+Tab next, Ctrl+Shift+Tab previous")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_lens_from_menu(lens, cx);
                            })),
                    ),
            );
        }
        segments.into_any_element()
    }

    /// The right column's mode switch: three named segments, the current
    /// mode selected (painted and pressed). Each names its mode, so the
    /// reader never has to click through the cycle to discover one.
    fn render_right_column_modes(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let mut modes = div()
            .id("right-column-modes")
            .test_support()
            .aria_label("Right column mode")
            .flex()
            .flex_row()
            .items_center()
            .gap_1();
        for mode in [
            RightColumnMode::Review,
            RightColumnMode::Transcript,
            RightColumnMode::SourceControl,
        ] {
            let is_selected = mode == self.right_column_mode;
            let id = match mode {
                RightColumnMode::Review => "right-column-mode-review",
                RightColumnMode::Transcript => "right-column-mode-transcript",
                RightColumnMode::SourceControl => "right-column-mode-source-control",
            };
            modes = modes.child(
                div()
                    .id(id)
                    .test_support()
                    .aria_selected(is_selected)
                    .child(
                        Button::new(format!("{id}-button"))
                            .label(mode.label())
                            .small()
                            .selected(is_selected)
                            .toggled(is_selected)
                            .h(px(TOUCH_TARGET_PX))
                            .min_h(px(TOUCH_TARGET_PX))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.right_column_mode = mode;
                                cx.notify();
                            })),
                    ),
            );
        }
        modes.into_any_element()
    }

    /// The focused workspace's tabs, above the lens content (TabStrip
    /// behavior): clicking a tab focuses its first pane.
    fn render_tab_strip(&self, _window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        let (tabs, ws_id, ws_agent) = {
            let workspaces = &self.cached_workspaces;
            let focused = workspaces
                .iter()
                .find(|w| w.focused)
                .or_else(|| workspaces.first());
            match focused {
                Some(ws) => {
                    let tabs = if self.cached_tabs_workspace_id.as_deref() == Some(ws.id.as_str()) {
                        self.cached_tabs.clone()
                    } else {
                        self.workspace_sidebar
                            .update(cx, |view, _cx| view.tabs(&ws.id))
                    };
                    (tabs, ws.id.clone(), ws.agent.clone())
                }
                None => (Vec::new(), String::new(), String::new()),
            }
        };
        let scale = theme.density_scale();
        let app = cx.entity();
        let ws_id_for_new = ws_id.clone();
        let ws_agent_for_new = ws_agent.clone();
        let next_tab_number = tabs.iter().map(|tab| tab.number).max().unwrap_or(0) + 1;
        let new_tab_label = format!("Tab {next_tab_number}");
        let selected_index = tabs
            .iter()
            .position(|tab| tab.focused)
            .unwrap_or(usize::MAX);
        let active = tabs.iter().find(|tab| tab.focused).or_else(|| tabs.first());
        let active_id = active.map(|tab| tab.id.clone()).unwrap_or_default();
        let active_label = active.map(|tab| tab.label.clone()).unwrap_or_default();
        TabBar::new("tab-strip")
            .bg(theme.surface_panel)
            .px_3()
            .py_1()
            .h(px(TOUCH_TARGET_PX))
            .selected_index(selected_index)
            .children(tabs.iter().map(|tab| {
                let pane_id = tab
                    .active_pane
                    .clone()
                    .or_else(|| tab.pane_ids.first().cloned());
                let tab_id = tab.id.clone();
                let split_pane_id = pane_id.clone();
                let close_id = tab_id.clone();
                let context_id = tab_id.clone();
                let context_label = tab.label.clone();
                let group = format!("tab-row-{tab_id}");
                let close_group = group.clone();
                let editing = self
                    .editing_tab
                    .as_ref()
                    .is_some_and(|(id, _)| id == &tab_id);
                let label = if editing {
                    let draft = self
                        .editing_tab
                        .as_ref()
                        .map(|(_, text)| text.clone())
                        .unwrap_or_default();
                    format!("{draft}▏")
                } else {
                    tab.label.clone()
                };
                let kit_tab = Tab::new()
                    .group(group)
                    .label(label)
                    .text_size(px(12.0 * scale))
                    .suffix(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new(format!("tab-edit-{tab_id}"))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Pencil).size(px(MARK_SIZE_PX)))
                                    .tooltip("Rename tab")
                                    .accessibility_label("Rename tab")
                                    .invisible()
                                    .group_hover(close_group.clone(), |style| style.visible())
                                    .on_click({
                                        let id = context_id.clone();
                                        let label = context_label.clone();
                                        cx.listener(move |this, _, window, cx| {
                                            this.rename_tab_by_id(
                                                id.clone(),
                                                label.clone(),
                                                window,
                                                cx,
                                            );
                                        })
                                    }),
                            )
                            .child(
                                Button::new(format!("tab-split-{tab_id}"))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Columns2).size(px(MARK_SIZE_PX)))
                                    .tooltip("Split pane")
                                    .accessibility_label("Split pane")
                                    .invisible()
                                    .group_hover(close_group.clone(), |style| style.visible())
                                    .on_click({
                                        let pane_id = split_pane_id.clone();
                                        cx.listener(move |this, _, _, cx| {
                                            this.split_pane_by_id(pane_id.clone(), cx);
                                        })
                                    }),
                            )
                            .child(
                                Button::new(format!("tab-close-{tab_id}"))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::X).size(px(MARK_SIZE_PX)))
                                    .tooltip("Close tab")
                                    .accessibility_label("Close tab")
                                    .when(!tab.focused, |button| {
                                        button
                                            .invisible()
                                            .group_hover(close_group.clone(), |style| {
                                                style.visible()
                                            })
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_tab_by_id(close_id.clone(), window, cx);
                                    })),
                            ),
                    );
                if let Some(pane_id) = pane_id {
                    kit_tab.on_click(cx.listener(move |this, _, _, cx| {
                        let sidebar = this.workspace_sidebar.clone();
                        sidebar.update(cx, |view, cx| view.focus_pane_async(&pane_id, cx));
                        cx.notify();
                    }))
                } else {
                    kit_tab
                }
            }))
            .suffix(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(self.render_lens_segments(cx))
                    .child(
                        Button::new("tab-new-terminal")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Plus).size(px(MARK_SIZE_PX)))
                            .tooltip("New terminal")
                            .accessibility_label("New terminal")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_terminal(window, cx);
                            })),
                    )
                    .child(
                        Button::new("tab-more")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Ellipsis).size(px(MARK_SIZE_PX)))
                            .tooltip("Pane and view actions")
                            .accessibility_label("Pane and view actions")
                            .dropdown_menu({
                                let app = app.clone();
                                let ws_id = ws_id_for_new.clone();
                                let ws_agent = ws_agent_for_new.clone();
                                let new_tab_label = new_tab_label.clone();
                                let active_id = active_id.clone();
                                let active_label = active_label.clone();
                                move |menu, _, _| {
                                    let app = app.clone();
                                    let ws_id = ws_id.clone();
                                    let ws_agent = ws_agent.clone();
                                    let new_tab_label = new_tab_label.clone();
                                    let active_id = active_id.clone();
                                    let active_label = active_label.clone();
                                    let zoom_app = app.clone();
                                    let split_app = app.clone();
                                    let close_pane_app = app.clone();
                                    let rename_app = app.clone();
                                    let chat_app = app.clone();
                                    let terminal_app = app.clone();
                                    let changes_app = app.clone();
                                    let review_app = app.clone();
                                    let toggle_app = app.clone();
                                    let sidebar_app = app;
                                    menu.item(PopupMenuItem::new("New tab").on_click(
                                        move |_, _, cx| {
                                            zoom_app.update(cx, |this, cx| {
                                                this.create_tab(
                                                    ws_id.clone(),
                                                    ws_agent.clone(),
                                                    new_tab_label.clone(),
                                                    cx,
                                                )
                                            });
                                        },
                                    ))
                                    .separator()
                                    .item(PopupMenuItem::new("Zoom pane").on_click(
                                        move |_, _, cx| {
                                            split_app
                                                .update(cx, |this, cx| this.zoom_focused_pane(cx));
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Split pane").on_click(
                                        move |_, _, cx| {
                                            close_pane_app
                                                .update(cx, |this, cx| this.split_focused_pane(cx));
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Close pane").on_click(
                                        move |_, window, cx| {
                                            rename_app.update(cx, |this, cx| {
                                                this.close_focused_pane(window, cx)
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Rename tab").on_click(
                                        move |_, window, cx| {
                                            chat_app.update(cx, |this, cx| {
                                                this.rename_tab_by_id(
                                                    active_id.clone(),
                                                    active_label.clone(),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        },
                                    ))
                                    .separator()
                                    .item(PopupMenuItem::label("View"))
                                    .item(PopupMenuItem::new("Chat").on_click(move |_, _, cx| {
                                        terminal_app.update(cx, |this, cx| {
                                            this.set_lens_from_menu(Lens::Chat, cx)
                                        });
                                    }))
                                    .item(PopupMenuItem::new("Terminal").on_click(
                                        move |_, _, cx| {
                                            changes_app.update(cx, |this, cx| {
                                                this.set_lens_from_menu(Lens::Terminal, cx)
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Changes").on_click(
                                        move |_, _, cx| {
                                            review_app.update(cx, |this, cx| {
                                                this.set_lens_from_menu(Lens::Changes, cx)
                                            });
                                        },
                                    ))
                                    .separator()
                                    .item(PopupMenuItem::new("Toggle review column").on_click(
                                        move |_, _, cx| {
                                            toggle_app
                                                .update(cx, |this, cx| this.toggle_review(cx));
                                        },
                                    ))
                                    .item(
                                        PopupMenuItem::new("Toggle sidebar").on_click(
                                            move |_, _, cx| {
                                                sidebar_app
                                                    .update(cx, |this, cx| this.toggle_sidebar(cx));
                                            },
                                        ),
                                    )
                                }
                            }),
                    ),
            )
    }

    /// Recompute the cached shell state from the sidebar snapshot. Called on
    /// session events and at startup, never from `render`, so the frame path
    /// never clones the whole session JSON or rebuilds these collections.
    fn refresh_shell_cache(&mut self, cx: &mut App) {
        self.cached_sidebar_fingerprint = self
            .workspace_sidebar
            .read(cx)
            .snapshot_fingerprint()
            .map(str::to_string);
        let (
            focused,
            live,
            shell_panes,
            agent_label,
            agent_model,
            branch_count,
            has_workspaces,
            split_panes,
            workspaces,
            tabs,
            tabs_ws_id,
        ) = self.workspace_sidebar.update(cx, |view, _cx| {
            let snapshot = view.snapshot();
            let focused = snapshot.as_ref().and_then(|snapshot| {
                snapshot
                    .get("focused_pane_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
            let live = snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.get("panes"))
                .and_then(Value::as_array)
                .map(|panes| {
                    panes
                        .iter()
                        .filter_map(|pane| {
                            pane.get("pane_id")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let shell_panes = snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.get("panes"))
                .and_then(Value::as_array)
                .map(|panes| {
                    panes
                        .iter()
                        .filter(|pane| pane_is_shell(pane))
                        .filter_map(|pane| {
                            pane.get("pane_id")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let focused_pane_field = |field: &str| {
                focused.as_deref().and_then(|pane_id| {
                    snapshot.as_ref().and_then(|snapshot| {
                        snapshot
                            .get("panes")
                            .and_then(Value::as_array)
                            .and_then(|panes| {
                                panes.iter().find(|pane| {
                                    pane.get("pane_id").and_then(Value::as_str) == Some(pane_id)
                                })
                            })
                            .and_then(|pane| pane.get(field).and_then(Value::as_str))
                            .map(str::to_string)
                    })
                })
            };
            let agent_label =
                focused_pane_field("display_agent").unwrap_or_else(|| "the agent".to_string());
            let agent_model = focused_pane_field("model");
            let branch_count = view.branch_count();
            let workspaces = view.workspaces();
            let has_workspaces = !workspaces.is_empty();
            let focused_ws = workspaces
                .iter()
                .find(|w| w.focused)
                .or_else(|| workspaces.first())
                .cloned();
            let (split_panes, tabs, tabs_ws_id) = match focused_ws {
                Some(ws) => {
                    let tabs = view.tabs(&ws.id);
                    let focused_tab = tabs.iter().find(|t| t.focused).or_else(|| tabs.first());
                    let split_panes = match focused_tab {
                        Some(tab) if tab.layout != "single" && tab.pane_ids.len() >= 2 => {
                            tab.pane_ids.clone()
                        }
                        _ => Vec::new(),
                    };
                    (split_panes, tabs, Some(ws.id))
                }
                None => (Vec::new(), Vec::new(), None),
            };
            (
                focused,
                live,
                shell_panes,
                agent_label,
                agent_model,
                branch_count,
                has_workspaces,
                split_panes,
                workspaces,
                tabs,
                tabs_ws_id,
            )
        });
        self.focused_pane = focused;
        self.cached_live_panes = live;
        self.cached_shell_panes = shell_panes;
        self.cached_agent_label = agent_label;
        self.cached_agent_model = agent_model;
        self.cached_branch_count = branch_count;
        self.cached_has_workspaces = has_workspaces;
        self.cached_split_panes = split_panes;
        self.cached_workspaces = workspaces;
        self.cached_tabs = tabs;
        self.cached_tabs_workspace_id = tabs_ws_id;
        self.refresh_local_status();
    }

    /// Derive the status bar's counts from the two local reads. A failed or
    /// malformed answer is an explicit unavailable state, never a zero or a
    /// guessed number. Cost is not available locally at all.
    fn refresh_local_status(&mut self) {
        let engine = Arc::clone(&self.engine);
        let (session_status, session_body) = engine.http("GET", "/api/session", &Value::Null);
        let (machines_status, machines_body) = engine.http("GET", "/api/machines", &Value::Null);

        self.cached_session_available =
            session_status == 200 && session_body.get("snapshot").is_some();
        let panes = self
            .cached_session_available
            .then(|| {
                session_body["snapshot"]
                    .get("panes")
                    .and_then(Value::as_array)
            })
            .flatten();
        self.cached_pane_count = panes.map_or(0, Vec::len);
        let states = panes
            .map(|panes| {
                panes
                    .iter()
                    .map(|pane| {
                        session_status::row_state(
                            pane.get("agent_status").and_then(Value::as_str),
                            pane_is_shell(pane),
                            true,
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.cached_working_agents = session_status::working_count(&states);

        self.cached_host_count = if machines_status == 200 {
            machines_body
                .get("machines")
                .and_then(Value::as_array)
                .map(Vec::len)
        } else {
            None
        };

        // Local usage for the focused pane, read the same synchronous way
        // as the reads above. Any non-200 or non-figure answer leaves the
        // explicit unavailable fallback in place.
        let (usage, usage_aria, windows) = match self.focused_pane.clone() {
            Some(pane_id) => {
                let (status, body) = engine.http(
                    "GET",
                    &format!("/api/pane/usage?pane_id={pane_id}"),
                    &Value::Null,
                );
                if status == 200 {
                    format_usage_label_with_windows(&body)
                } else {
                    (None, None, None)
                }
            }
            None => (None, None, None),
        };
        self.cached_usage_quota_percent = windows
            .as_ref()
            .and_then(|windows| UsageWindow::primary(windows))
            .map(|primary| primary.used_percent);
        self.cached_usage_windows = windows;
        self.cached_usage = usage;
        self.cached_usage_aria = usage_aria;
    }

    /// Recompute the quota label from the cached windows at the current
    /// time. Returns true only when a displayed string actually changed,
    /// so the ticker below never repaints an idle shell.
    fn tick_usage_label(&mut self) -> bool {
        let Some(windows) = self.cached_usage_windows.clone() else {
            return false;
        };
        let Some((display, aria)) = format_quota_usage(&windows, chrono::Utc::now().timestamp())
        else {
            return false;
        };
        if self.cached_usage.as_deref() == Some(display.as_str())
            && self.cached_usage_aria.as_deref() == Some(aria.as_str())
        {
            return false;
        }
        self.cached_usage = Some(display);
        self.cached_usage_aria = Some(aria);
        true
    }

    /// The slow usage ticker: at most one wake every 30 seconds, following
    /// the sidebar pulse pattern (timer + `cx.notify()` only on change),
    /// so a reset countdown moves as the reset approaches without repaint
    /// storms. The loop ends when this view is gone.
    fn start_usage_ticker(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(30))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.tick_usage_label() {
                    cx.notify();
                }
            });
            if this.upgrade().is_none() {
                break;
            }
        })
        .detach();
    }
}

/// Width of the status bar's tiny quota meter (px).
const USAGE_BAR_WIDTH_PX: f32 = 48.0;

/// One parsed quota window from a `/api/pane/usage` answer. Cached on the
/// shell so the reset countdown can be recomputed as time passes without
/// re-reading the figures.
#[derive(Debug, Clone, PartialEq)]
struct UsageWindow {
    key: String,
    used_percent: f64,
    resets_at: Option<i64>,
    window_minutes: Option<i64>,
    label: String,
}

impl UsageWindow {
    fn primary(windows: &[UsageWindow]) -> Option<&UsageWindow> {
        windows
            .iter()
            .find(|window| window.key == "primary")
            .or_else(|| windows.first())
    }
}

/// Parse a quota answer's windows. The primary window must carry figures —
/// without them there is no honest quota line at all, exactly as before.
/// Windows without figures are left out of the aria list, as before.
fn parse_usage_windows(body: &Value) -> Option<Vec<UsageWindow>> {
    let windows = body.get("windows").and_then(Value::as_array)?;
    let primary = windows
        .iter()
        .find(|w| w.get("key").and_then(Value::as_str) == Some("primary"))
        .or_else(|| windows.first())?;
    primary.get("used_percent").and_then(Value::as_f64)?;
    let parsed: Vec<UsageWindow> = windows
        .iter()
        .filter_map(|window| {
            Some(UsageWindow {
                key: window
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or("window")
                    .to_string(),
                used_percent: window.get("used_percent").and_then(Value::as_f64)?,
                resets_at: window.get("resets_at").and_then(Value::as_i64),
                window_minutes: window.get("window_minutes").and_then(Value::as_i64),
                label: window
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("limit")
                    .to_string(),
            })
        })
        .collect();
    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

/// A window length like `5h` / `7d` from Codex's `window_minutes`.
fn usage_window_label(window: &UsageWindow) -> String {
    match window.window_minutes {
        Some(minutes) if minutes > 0 && minutes % 10080 == 0 => {
            format!("{}d", minutes / 10080)
        }
        Some(minutes) if minutes > 0 && minutes % 1440 == 0 => {
            format!("{}d", minutes / 1440)
        }
        Some(minutes) if minutes > 0 && minutes % 60 == 0 => format!("{}h", minutes / 60),
        Some(minutes) if minutes > 0 => format!("{minutes}m"),
        _ => window.label.to_ascii_lowercase(),
    }
}

/// `resets_at` epoch seconds as a plain local `HH:MM`, when it parses.
fn usage_reset_time(secs: Option<i64>) -> Option<String> {
    let stamp = chrono::DateTime::from_timestamp(secs?, 0)?;
    Some(
        stamp
            .with_timezone(&chrono::Local)
            .format("%H:%M")
            .to_string(),
    )
}

/// Time until `resets_at` from `now` (both epoch seconds), Orca-style:
/// `2h 48m` at or above an hour, whole minutes below it. `None` once the
/// reset is at or behind `now`, where the clock time says it instead.
fn usage_countdown(resets_at: i64, now: i64) -> Option<String> {
    let remaining = resets_at.checked_sub(now)?;
    if remaining <= 0 {
        return None;
    }
    let minutes = remaining / 60;
    let (hours, mins) = (minutes / 60, minutes % 60);
    if hours > 0 {
        Some(format!("{hours}h {mins}m"))
    } else {
        Some(format!("{mins}m"))
    }
}

/// The quota display and aria lines from parsed windows at `now` (epoch
/// seconds). The visible line gains a reset countdown while the reset is
/// still ahead; the aria always carries the exact figures and clock times.
fn format_quota_usage(windows: &[UsageWindow], now: i64) -> Option<(String, String)> {
    let primary = UsageWindow::primary(windows)?;
    let mut display = format!(
        "Codex {} · {}% used",
        usage_window_label(primary),
        usage_percent(primary.used_percent)
    );
    match primary
        .resets_at
        .and_then(|resets| usage_countdown(resets, now).map(|left| format!("resets in {left}")))
    {
        Some(countdown) => display.push_str(&format!(" · {countdown}")),
        None => {
            if let Some(reset) = usage_reset_time(primary.resets_at) {
                display.push_str(&format!(" · resets {reset}"));
            }
        }
    }
    let mut aria_parts = Vec::new();
    for window in windows {
        let mut part = format!(
            "{} {}% used",
            window.key,
            usage_percent(window.used_percent)
        );
        if let Some(reset) = usage_reset_time(window.resets_at) {
            part.push_str(&format!(" (resets {reset})"));
        }
        if let Some(minutes) = window.window_minutes {
            part.push_str(&format!(" [{minutes} min window]"));
        }
        aria_parts.push(part);
    }
    if aria_parts.is_empty() {
        return None;
    }
    Some((display, format!("Codex quota: {}", aria_parts.join(", "))))
}

fn usage_percent(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn usage_abbrev(count: u64) -> String {
    if count >= 1_000_000 {
        let text = format!("{:.1}M", count as f64 / 1_000_000.0);
        text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
    } else if count >= 1_000 {
        format!("{}k", count / 1_000)
    } else {
        count.to_string()
    }
}

/// The footer's usage text from a `/api/pane/usage` answer: a short
/// self-labeling line for display and the exact figures for aria.
/// Anything that is not a figure-bearing answer is `(None, None)`, which
/// the bar renders as the explicit local-unavailable fallback — a bare
/// `%` or `$` with no label is never produced.
#[cfg(test)]
fn format_usage_label(body: &Value) -> (Option<String>, Option<String>) {
    let (display, aria, _) = format_usage_label_with_windows(body);
    (display, aria)
}

/// As [`format_usage_label`], also returning the parsed quota windows when
/// the answer is a quota, so the shell can cache them for the countdown
/// tick and the usage bar. Token and unavailable answers return `None`
/// windows — they never gain a percent or a bar.
fn format_usage_label_with_windows(
    body: &Value,
) -> (Option<String>, Option<String>, Option<Vec<UsageWindow>>) {
    match body.get("status").and_then(Value::as_str) {
        Some("quota") => {
            let Some(windows) = parse_usage_windows(body) else {
                return (None, None, None);
            };
            match format_quota_usage(&windows, chrono::Utc::now().timestamp()) {
                Some((display, aria)) => (Some(display), Some(aria), Some(windows)),
                None => (None, None, None),
            }
        }
        Some("ok") => {
            let Some(tokens) = body.get("tokens") else {
                return (None, None, None);
            };
            let count = |name: &str| tokens.get(name).and_then(Value::as_u64).unwrap_or(0);
            let (input, output, cache_read, cache_creation) = (
                count("input"),
                count("output"),
                count("cache_read"),
                count("cache_creation"),
            );
            let total = input + output + cache_read + cache_creation;
            let provider = body.get("provider").and_then(Value::as_str).unwrap_or("");
            let cost = if provider == "opencode" {
                body.get("cost_usd").and_then(Value::as_f64)
            } else {
                None
            };
            let cost_text = cost.map(|cost| format!(" · ${cost:.2}"));
            let name = match provider {
                "claude" => "Claude session",
                "opencode" => "OpenCode session",
                _ => return (None, None, None),
            };
            let suffix = if provider == "claude" {
                " (not quota)"
            } else {
                ""
            };
            let display = format!(
                "{name} · {} tok{}{suffix}",
                usage_abbrev(total),
                cost_text.as_deref().unwrap_or("")
            );
            let mut aria = format!(
                "{name} tokens: {input} input, {output} output, {cache_read} cache read, {cache_creation} cache creation (not a quota)"
            );
            if let Some(cost) = cost {
                aria.push_str(&format!(", cost ${cost:.2}"));
            }
            (Some(display), Some(aria), None)
        }
        _ => (None, None, None),
    }
}

impl Render for OrionApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(windows)]
        if self.snapshot_activate {
            self.snapshot_activate = false;
            window.activate_window();
        }
        let window_w = f32::from(window.bounds().size.width);
        let layout = ShellLayout::for_width_with_preference(
            window_w,
            self.settings.read(cx).prefs(cx).sidebar_width,
        );
        let sidebar_w = layout.sidebar_width_px;

        // Shell state is cached from session events (see `refresh_shell_cache`);
        // the frame path only reads it. Panes that left the Session do not keep
        // a lens choice alive.
        self.lens_book.retain_panes(&self.cached_live_panes);
        if let Some(pane_id) = self.focused_pane.clone() {
            // Attaching does blocking socket round-trips (pane_by_id,
            // pane.attach, status poller). Never run those inside render:
            // defer to a one-shot foreground task. The guard keeps this to a
            // single task per focus change; attach_pane also no-ops when the
            // pane is already attached.
            if self.attached_pane.as_deref() != Some(pane_id.as_str()) {
                cx.spawn(async move |this: WeakEntity<Self>, cx| {
                    let _ = this.update(cx, |this, cx| this.attach_pane(cx, &pane_id));
                })
                .detach();
            }
            // The terminal's placeholder names the agent: "Starting Claude
            // Code… (2.4s)" says far more than a blank grid.
            let agent_label = self.cached_agent_label.clone();
            self.terminal_pane
                .update(cx, |view, _cx| view.set_agent_label(&agent_label));
        }

        // The Changes lens' 5s polls run only while it is active; views are
        // preserved between lens switches (entities stay mounted above).
        let prefs = self.settings.update(cx, |view, cx| view.prefs(cx));
        if self.last_render_prefs.as_ref() != Some(&prefs) {
            Theme::set_current(Theme::for_preferences(
                prefs.theme,
                prefs.density,
                prefs.ui_font_size,
            ));
            crate::theme::sync_gpui_kit(cx);
            self.last_render_prefs = Some(prefs.clone());
        }
        let extras = KeyBarExtras::from_preferences(&prefs);
        self.terminal_pane
            .update(cx, |view, _cx| view.set_key_bar_extras(extras));
        // The terminal's font: the family the reader configured, measured by
        // the terminal itself.
        let terminal_font = prefs.terminal_font.clone();
        let terminal_font_size = prefs.terminal_font_size;
        self.terminal_pane.update(cx, |view, _cx| {
            view.set_font_family(&terminal_font);
            view.set_font_size(terminal_font_size);
        });
        let has_workspaces = self.cached_has_workspaces;
        let split_panes = &self.cached_split_panes;
        // The split canvas always shows the pane the main canvas is not:
        // otherwise focusing the second pane paints it twice.
        let split_second = if split_panes.len() >= 2 {
            split_panes
                .iter()
                .find(|pane_id| Some(pane_id.as_str()) != self.focused_pane.as_deref())
                .cloned()
                .or_else(|| split_panes.get(1).cloned())
        } else {
            None
        };
        if split_second.is_none() {
            // The split is gone: its attachment and its pump go with it.
            self.detach_split_pane();
        }
        let split_changes_active = split_second
            .as_deref()
            .is_some_and(|pane_id| self.lens_book.lens_for(Some(pane_id)) == Lens::Changes);
        self.split_file_tree
            .update(cx, |view, cx| view.set_visible(cx, split_changes_active));
        self.split_changes_view
            .update(cx, |view, _cx| view.set_visible(split_changes_active));
        let split_chat_active = split_second
            .as_deref()
            .is_some_and(|pane_id| self.lens_book.lens_for(Some(pane_id)) == Lens::Chat);
        self.split_chat_view
            .update(cx, |view, cx| view.set_visible(cx, split_chat_active));

        // The reference layout needs the window width and the split state, so
        // the lens visibility is decided here rather than before the split is
        // resolved. The review column reads the same Changes view as the
        // classic lens, so that view polls in either mode.
        let reference = reference_layout(window_w);
        let shell_terminal_active = self.current_lens() == Lens::Terminal
            && self
                .focused_pane
                .as_deref()
                .is_some_and(|pane_id| self.cached_shell_panes.iter().any(|id| id == pane_id));
        let review_visible = review_column_visible_for_terminal(
            self.review_open,
            reference.collapse_review,
            has_workspaces,
            split_second.is_some(),
            shell_terminal_active,
        );
        let changes_active = self.current_lens() == Lens::Changes;
        self.file_tree
            .update(cx, |view, cx| view.set_visible(cx, changes_active));
        self.changes_view.update(cx, |view, _cx| {
            view.set_visible(changes_active || review_visible)
        });
        // The Chat lens reads the agent's whole transcript on its poll, so it
        // only reads it while it is the lens on screen. In the three-panel
        // layout the Changes lens keeps the conversation in the middle column,
        // so the chat is on screen there too and must keep polling.
        let chat_active = self.current_lens() == Lens::Chat;
        let chat_on_screen = chat_active || (review_visible && changes_active);
        self.chat_view
            .update(cx, |view, cx| view.set_visible(cx, chat_on_screen));
        let transcript_on_screen =
            review_visible && self.right_column_mode == RightColumnMode::Transcript;
        self.transcript_view
            .update(cx, |view, cx| view.set_visible(cx, transcript_on_screen));

        let lens_body = if review_visible {
            // The review column owns the diff here; the middle column keeps
            // the conversation, or the live terminal, as its lens.
            match self.current_lens() {
                Lens::Terminal => div()
                    .id("main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.terminal_pane.clone()),
                Lens::Chat | Lens::Changes => div()
                    .id("main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.chat_view.clone()),
            }
        } else if !has_workspaces {
            div()
                .id("main-content")
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .text_color(Theme::current().text_strong)
                        .child("No workspace open"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(Theme::current().text_dim)
                        .child("Open a workspace to begin."),
                )
                .child(
                    Button::new("empty-new-workspace")
                        .label("New Workspace")
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| {
                            let opener = window.focused(cx);
                            this.open_new_workspace(cx, opener);
                            cx.notify();
                        })),
                )
        } else {
            let inner = match self.current_lens() {
                Lens::Chat => div()
                    .id("main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.chat_view.clone()),
                Lens::Terminal => div()
                    .id("main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.terminal_pane.clone()),
                Lens::Changes => {
                    // This lens is two surfaces: Files (tree, splitter, reader)
                    // and Changes (list, splitter, diff). Wide they sit side by
                    // side with a fixed Files column so the diff keeps readable
                    // width; narrow they stack, so neither surface is hidden
                    // and each keeps its own inner split. Each view is told the
                    // width its surface really receives so its splitter clamps
                    // against real room.
                    let mut main_room = window_w - sidebar_w;
                    if split_second.is_some() {
                        // The split canvas shows a second pane beside this one;
                        // each half gets half the main column.
                        main_room /= 2.0;
                    }
                    let files_room = if layout.rail {
                        main_room
                    } else {
                        FILES_SURFACE_WIDTH_WIDE
                    };
                    let changes_room = if layout.rail {
                        main_room
                    } else {
                        main_room - FILES_SURFACE_WIDTH_WIDE
                    };
                    self.file_tree
                        .update(cx, |view, _cx| view.set_available_width(files_room));
                    self.changes_view
                        .update(cx, |view, _cx| view.set_available_width(changes_room));
                    let files_surface = div()
                        .id("changes-left")
                        .flex()
                        .flex_col()
                        .min_w(px(0.0))
                        .child(self.file_tree.clone());
                    let changes_surface = div()
                        .id("changes-right")
                        .flex()
                        .flex_col()
                        .min_w(px(0.0))
                        .child(self.changes_view.clone());
                    let canvas = div().id("main-content").flex().flex_1();
                    if layout.rail {
                        canvas
                            .flex_col()
                            .child(files_surface.flex_1().min_h(px(0.0)))
                            .child(changes_surface.flex_1().min_h(px(0.0)))
                    } else {
                        canvas
                            .flex_row()
                            .child(
                                files_surface
                                    .w(px(FILES_SURFACE_WIDTH_WIDE))
                                    .min_w(px(0.0))
                                    .flex_shrink_0(),
                            )
                            .child(changes_surface.flex_1())
                    }
                }
            };
            if let Some(second_id) = split_second.clone() {
                // The split's own lenses, its own attachment and its own pump.
                self.attach_split_pane(cx, &second_id);
                let second_body = match self.lens_book.lens_for(Some(second_id.as_str())) {
                    Lens::Chat => div()
                        .id("pane-split-second-chat")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(self.split_chat_view.clone()),
                    Lens::Terminal => div()
                        .id("pane-split-second-terminal")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(self.split_terminal_pane.clone()),
                    Lens::Changes => {
                        // Same two-surface layout as the main canvas, inside
                        // this half of the split, with the half's width pushed
                        // to both views.
                        let split_room = (window_w - sidebar_w) / 2.0;
                        let files_room = if layout.rail {
                            split_room
                        } else {
                            FILES_SURFACE_WIDTH_WIDE
                        };
                        let changes_room = if layout.rail {
                            split_room
                        } else {
                            split_room - FILES_SURFACE_WIDTH_WIDE
                        };
                        self.split_file_tree
                            .update(cx, |view, _cx| view.set_available_width(files_room));
                        self.split_changes_view
                            .update(cx, |view, _cx| view.set_available_width(changes_room));
                        let files_surface = div()
                            .id("split-changes-left")
                            .flex()
                            .flex_col()
                            .min_w(px(0.0))
                            .child(self.split_file_tree.clone());
                        let changes_surface = div()
                            .id("split-changes-right")
                            .flex()
                            .flex_col()
                            .min_w(px(0.0))
                            .child(self.split_changes_view.clone());
                        let canvas = div().id("pane-split-second-changes").flex().flex_1();
                        if layout.rail {
                            canvas
                                .flex_col()
                                .child(files_surface.flex_1().min_h(px(0.0)))
                                .child(changes_surface.flex_1().min_h(px(0.0)))
                        } else {
                            canvas
                                .flex_row()
                                .child(
                                    files_surface
                                        .w(px(FILES_SURFACE_WIDTH_WIDE))
                                        .min_w(px(0.0))
                                        .flex_shrink_0(),
                                )
                                .child(changes_surface.flex_1())
                        }
                    }
                };
                div()
                    .id("pane-split-canvas")
                    .flex()
                    .flex_row()
                    .flex_1()
                    .child(inner)
                    .child(second_body)
            } else {
                inner
            }
        };
        let notice = self.notice.clone();
        let theme = Theme::current();
        let mut panels = div()
            .id("app-panels")
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0))
            .p(px(theme.space_2()))
            .gap(px(theme.panel_gap()));

        if review_visible {
            // Three persistent columns: sessions, conversation, review. The
            // middle column keeps the same header and the same live lens views;
            // the mode switcher lives in the review column's header and the
            // status bar spans the root below all three columns.
            panels = panels
                .children(sidebar_visible(self.sidebar_open).then(|| {
                    div()
                        .id("sidebar")
                        .flex()
                        .flex_col()
                        .w(px(reference.sidebar_w))
                        .min_w(px(0.0))
                        .flex_shrink_0()
                        .bg(theme.panel_bg())
                        .rounded(px(theme.radius_panel()))
                        .child(self.workspace_sidebar.clone())
                        .into_any_element()
                }))
                .child(
                    div()
                        .id("conversation-column")
                        .flex()
                        .flex_col()
                        .w(px(effective_conversation_width(
                            &reference,
                            shell_terminal_active,
                        )))
                        .flex_shrink_0()
                        .min_w(px(0.0))
                        .bg(theme.panel_bg())
                        .rounded(px(theme.radius_panel()))
                        .children(
                            has_workspaces
                                .then(|| self.render_tab_strip(window, cx).into_any_element()),
                        )
                        .children(notice.map(|message| {
                            div()
                                .id("command-notice")
                                .px_3()
                                .py_1()
                                .bg(Theme::current().surface_panel)
                                .text_size(px(11.0))
                                .text_color(Theme::current().indicator_blocked)
                                .child(message)
                                .into_any_element()
                        }))
                        .child(lens_body),
                )
                .child(
                    div()
                        .id("review-column")
                        .test_support()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .bg(theme.panel_bg())
                        .rounded(px(theme.radius_panel()))
                        .child(
                            div()
                                .id("right-column-header")
                                .flex()
                                .flex_row()
                                .items_center()
                                .h(px(TOUCH_TARGET_PX))
                                .flex_shrink_0()
                                .px(px(theme.space_2()))
                                .child(
                                    div()
                                        .id("right-column-mode-control")
                                        .test_support()
                                        .aria_label("right column mode")
                                        .h(px(TOUCH_TARGET_PX))
                                        .min_w(px(TOUCH_TARGET_PX))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .child(self.render_right_column_modes(cx)),
                                )
                                .when(
                                    self.right_column_mode == RightColumnMode::Transcript,
                                    |el| {
                                        // The transcript names its agent and model
                                        // from the same snapshot cache as the chat;
                                        // an unreported model says so, never a guess.
                                        let text = format!(
                                            "{} · {}",
                                            self.cached_agent_label,
                                            self.cached_agent_model
                                                .as_deref()
                                                .unwrap_or("model unavailable")
                                        );
                                        el.child(
                                            div()
                                                .id("right-column-transcript-header")
                                                .test_support()
                                                .aria_label(text.clone())
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme.font_ui_secondary()))
                                                .text_color(theme.token_text_muted())
                                                .child(text),
                                        )
                                    },
                                ),
                        )
                        .child(match self.right_column_mode {
                            RightColumnMode::Review => self.review_pane.clone().into_any_element(),
                            RightColumnMode::Transcript => {
                                self.transcript_view.clone().into_any_element()
                            }
                            RightColumnMode::SourceControl => {
                                self.source_control.clone().into_any_element()
                            }
                        }),
                );
        } else {
            // The classic two-column shell, unchanged: narrow windows and
            // split panes keep the full three-lens canvas.
            panels = panels
                .children(sidebar_visible(self.sidebar_open).then(|| {
                    div()
                        .id("sidebar")
                        .flex()
                        .flex_col()
                        .w(px(sidebar_w))
                        .min_w(px(0.0))
                        .bg(theme.panel_bg())
                        .rounded(px(theme.radius_panel()))
                        .child(self.workspace_sidebar.clone())
                        .into_any_element()
                }))
                .child(
                    div()
                        .id("main-column")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .bg(theme.panel_bg())
                        .rounded(px(theme.radius_panel()))
                        .children(
                            has_workspaces
                                .then(|| self.render_tab_strip(window, cx).into_any_element()),
                        )
                        .children(notice.map(|message| {
                            div()
                                .id("command-notice")
                                .px_3()
                                .py_1()
                                // The notice sits on the column's own background:
                                // without one it shows the window's black.
                                .bg(Theme::current().surface_panel)
                                .text_size(px(11.0))
                                .text_color(Theme::current().indicator_blocked)
                                .child(message)
                                .into_any_element()
                        }))
                        .child(lens_body),
                );
        }

        let root = div()
            .id("app")
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.window_bg())
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &FocusSidebarSearch, window, cx| {
                let focused = window.focused(cx);
                let text_entry = [
                    this.terminal_pane.read(cx).focus_handle().clone(),
                    this.split_terminal_pane.read(cx).focus_handle().clone(),
                    this.chat_view.read(cx).composer_focus(cx),
                    this.split_chat_view.read(cx).composer_focus(cx),
                ];
                let in_modal = this.any_modal_open(cx);
                if in_modal
                    || text_entry
                        .iter()
                        .any(|handle| focused.as_ref() == Some(handle))
                    || this
                        .chat_view
                        .read(cx)
                        .prompt_card_focus(cx)
                        .is_some_and(|handle| focused.as_ref() == Some(&handle))
                {
                    cx.stop_propagation();
                    return;
                }
                focus_search(&this.workspace_sidebar, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextLens, _, cx| {
                if this.any_modal_open(cx) {
                    cx.stop_propagation();
                    return;
                }
                let next = cycle_lens(this.current_lens(), true);
                this.set_lens_from_menu(next, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousLens, _, cx| {
                if this.any_modal_open(cx) {
                    cx.stop_propagation();
                    return;
                }
                let previous = cycle_lens(this.current_lens(), false);
                this.set_lens_from_menu(previous, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleReviewColumn, _, cx| {
                if this.any_modal_open(cx) {
                    cx.stop_propagation();
                    return;
                }
                this.toggle_review(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                if this.any_modal_open(cx) {
                    cx.stop_propagation();
                    return;
                }
                this.toggle_sidebar(cx);
            }))
            .on_key_down(cx.listener(|this, ev: &gpui_kit::KeyDownEvent, _, cx| {
                this.handle_editing_key(ev, cx)
            }))
            .child(
                div()
                    .id("app-titlebar")
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .bg(theme.window_bg())
                    .child(self.render_header(window, cx)),
            )
            .child(panels)
            .child(self.render_global_status_bar(cx))
            .child(if self.settings.update(cx, |view, _cx| view.is_open()) {
                div()
                    .id("modal-host")
                    .absolute()
                    .inset_0()
                    .child(self.settings.clone())
            } else {
                div().id("no-modal")
            })
            .child(
                if self.new_workspace.update(cx, |view, _cx| view.is_open()) {
                    div()
                        .id("new-workspace-host")
                        .absolute()
                        .inset_0()
                        .child(self.new_workspace.clone())
                } else {
                    div().id("no-new-workspace-modal")
                },
            )
            .child(
                if self.shell_picker.update(cx, |view, _cx| view.is_open()) {
                    div()
                        .id("shell-picker-host")
                        .absolute()
                        .inset_0()
                        .child(self.shell_picker.clone())
                } else {
                    div().id("no-shell-picker-modal")
                },
            );
        root
    }
}

// The default component bundle embeds only 101 icons; these Lucide glyphs are
// outside it, so register just the extras the shell uses and fall back to it.
gpui_kit::assets::icon_assets!(
    ShellIcons,
    [
        X,
        Pencil,
        Columns2,
        ZoomIn,
        MessageCircle,
        GitCompare,
        CircleQuestionMark
    ]
);

struct ShellAssets;

impl gpui_kit::AssetSource for ShellAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = ShellIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ShellIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

pub fn register_search_shortcuts(cx: &mut App) {
    bind_search_keys(cx, &[]);
}

/// The shell shortcuts' shipped defaults, on the search registration pattern:
/// bound once at startup, then any saved rule naming the command replaces
/// them (see `register_saved_shortcuts`).
pub fn register_shell_shortcuts(cx: &mut App) {
    bind_shell_keys(cx, &[]);
}

/// The saved keybinding rules on top of the defaults. A rule naming a command
/// replaces its default keys; commands with no rule keep their defaults (and
/// are bound again here, as search always was).
pub fn register_saved_shortcuts(cx: &mut App, document: &Value) {
    let rules = document
        .get("keybindings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    bind_search_keys(cx, &rules);
    bind_shell_keys(cx, &rules);
}

/// The command id the search shortcut rules name.
pub const FOCUS_SEARCH_COMMAND: &str = "sidebar.focusSearch";

/// The keys the search command is bound to when nothing overrode it.
pub const DEFAULT_SEARCH_KEYS: [&str; 2] = ["/", "ctrl-k"];

/// The command ids the shell shortcut rules name.
pub const NEXT_LENS_COMMAND: &str = "shell.nextLens";
pub const PREVIOUS_LENS_COMMAND: &str = "shell.previousLens";
pub const TOGGLE_REVIEW_COLUMN_COMMAND: &str = "shell.toggleReviewColumn";
pub const TOGGLE_SIDEBAR_COMMAND: &str = "shell.toggleSidebar";

/// The keys each shell command is bound to when nothing overrode it. Lens
/// cycling follows the browser tab chords; the toggles follow the usual
/// primary/secondary sidebar chords. None collides with search (`/`, Ctrl+K).
pub const DEFAULT_NEXT_LENS_KEYS: [&str; 1] = ["ctrl-tab"];
pub const DEFAULT_PREVIOUS_LENS_KEYS: [&str; 1] = ["ctrl-shift-tab"];
pub const DEFAULT_TOGGLE_REVIEW_COLUMN_KEYS: [&str; 1] = ["ctrl-alt-b"];
pub const DEFAULT_TOGGLE_SIDEBAR_KEYS: [&str; 1] = ["ctrl-b"];

/// Parse the settings field's comma-separated keys: trimmed, non-empty,
/// de-duplicated, and capped so a pasted novel cannot flood the keymap.
pub fn parse_search_keys(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for key in text.split(',').map(str::trim).filter(|key| !key.is_empty()) {
        if !keys.iter().any(|kept| kept == key) {
            keys.push(key.to_string());
        }
        if keys.len() == MAX_SEARCH_KEYS {
            break;
        }
    }
    keys
}

const MAX_SEARCH_KEYS: usize = 8;

/// The saved search keys, or the defaults when nothing overrode them.
pub fn saved_search_keys(document: &Value) -> Vec<String> {
    saved_keys_for_command(document, FOCUS_SEARCH_COMMAND, &DEFAULT_SEARCH_KEYS)
}

/// The saved keys naming `command`, or `defaults` when no rule overrode them:
/// the one resolution every shortcut command shares.
pub fn saved_keys_for_command(document: &Value, command: &str, defaults: &[&str]) -> Vec<String> {
    let rules: Vec<&Value> = document
        .get("keybindings")
        .and_then(Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .filter(|rule| rule.get("command").and_then(Value::as_str) == Some(command))
                .collect()
        })
        .unwrap_or_default();
    if rules.is_empty() {
        return defaults.iter().map(|key| key.to_string()).collect();
    }
    rules
        .iter()
        .filter_map(|rule| rule.get("key").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

fn bind_search_keys(cx: &mut App, rules: &[Value]) {
    for key in saved_search_keys(&json!({ "keybindings": rules })) {
        // `KeyBinding` keeps its key for the process lifetime, and this runs
        // once at startup with at most a handful of short keys.
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, FocusSidebarSearch, None)]);
    }
}

fn bind_shell_keys(cx: &mut App, rules: &[Value]) {
    let document = json!({ "keybindings": rules });
    // `KeyBinding` keeps its key for the process lifetime, and this runs
    // once at startup with at most a handful of short keys.
    for key in saved_keys_for_command(&document, NEXT_LENS_COMMAND, &DEFAULT_NEXT_LENS_KEYS) {
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, NextLens, None)]);
    }
    for key in saved_keys_for_command(
        &document,
        PREVIOUS_LENS_COMMAND,
        &DEFAULT_PREVIOUS_LENS_KEYS,
    ) {
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, PreviousLens, None)]);
    }
    for key in saved_keys_for_command(
        &document,
        TOGGLE_REVIEW_COLUMN_COMMAND,
        &DEFAULT_TOGGLE_REVIEW_COLUMN_KEYS,
    ) {
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, ToggleReviewColumn, None)]);
    }
    for key in saved_keys_for_command(
        &document,
        TOGGLE_SIDEBAR_COMMAND,
        &DEFAULT_TOGGLE_SIDEBAR_KEYS,
    ) {
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, ToggleSidebar, None)]);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane_seam::test_doubles::RecordingPane;
    use crate::pane_seam::PaneSeam;
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use orion_core::agents::LaunchSpec;
    use orion_core::engine::pane::{Pane, PaneConfig, PaneEvent};
    use orion_core::protocol::{AgentKind, TerminalSize};
    use orion_core::runtime::{FrameConnection, PROTOCOL_VERSION};
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    #[::core::prelude::v1::test]
    fn saved_search_keys_override_the_defaults() {
        assert_eq!(
            parse_search_keys(" / , ctrl-k ,, / "),
            vec!["/".to_string(), "ctrl-k".to_string()]
        );
        let document = json!({ "keybindings": [
            { "key": "ctrl-p", "command": FOCUS_SEARCH_COMMAND },
            { "key": "ctrl-j", "command": "other.command" }
        ]});
        assert_eq!(saved_search_keys(&document), vec!["ctrl-p".to_string()]);
        assert_eq!(
            saved_search_keys(&json!({})),
            vec!["/".to_string(), "ctrl-k".to_string()]
        );
        println!("QA keybindings: saved rules replace the default search keys");
    }

    #[::core::prelude::v1::test]
    fn saved_shell_keys_override_their_defaults() {
        let document = json!({ "keybindings": [
            { "key": "ctrl-.", "command": NEXT_LENS_COMMAND },
            { "key": "ctrl-j", "command": "other.command" }
        ]});
        assert_eq!(
            saved_keys_for_command(&document, NEXT_LENS_COMMAND, &DEFAULT_NEXT_LENS_KEYS),
            vec!["ctrl-.".to_string()],
            "a saved rule replaces the next-lens default"
        );
        assert_eq!(
            saved_keys_for_command(
                &document,
                TOGGLE_SIDEBAR_COMMAND,
                &DEFAULT_TOGGLE_SIDEBAR_KEYS
            ),
            vec!["ctrl-b".to_string()],
            "a command with no rule keeps its default"
        );
        assert_eq!(
            saved_keys_for_command(
                &json!({}),
                PREVIOUS_LENS_COMMAND,
                &DEFAULT_PREVIOUS_LENS_KEYS
            ),
            vec!["ctrl-shift-tab".to_string()],
            "no document at all still yields the shipped defaults"
        );
    }

    crate::orion_test!(
        fn the_pump_feeds_chunks_and_notifies_only_on_revision_change(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let view = cx.update(|app| app.new(TerminalPane::new));
            let (tx, rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
            let generation = Arc::new(AtomicU64::new(0));
            let notifies = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&notifies);
            let _subscription = cx.update(|app| {
                app.observe(&view, move |_view, _app| {
                    counter.fetch_add(1, Ordering::SeqCst);
                })
            });
            cx.update(|app| {
                spawn_pty_pump(view.clone(), rx, Arc::clone(&generation), app);
            });
            for i in 0..100 {
                tx.send(format!("chunk {i}\r\n"))
                    .expect("the pump is listening");
            }
            drop(tx);
            cx.run_until_parked();

            let revision = cx.read(|app| view.read(app).revision());
            assert!(
                revision >= 100,
                "every chunk advanced the revision: {revision}"
            );
            let notifies = notifies.load(Ordering::SeqCst);
            assert!(notifies >= 1, "the pump notified at least once");
            assert!(
                notifies <= 100,
                "the pump notified at most once per chunk: {notifies}"
            );
        }
    );

    crate::orion_test!(
        fn a_flood_of_output_asks_for_one_frame_per_frame(cx: &mut gpui_kit::TestAppContext) {
            // The pump waits out the frame budget, so it has a task outstanding:
            // parking is allowed rather than a panic.
            cx.background_executor.allow_parking();
            let view = cx.update(|app| app.new(TerminalPane::new));
            let (tx, rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
            let generation = Arc::new(AtomicU64::new(0));
            let notifies = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&notifies);
            let _subscription = cx.update(|app| {
                app.observe(&view, move |_view, _app| {
                    counter.fetch_add(1, Ordering::SeqCst);
                })
            });
            cx.update(|app| {
                spawn_pty_pump(view.clone(), rx, Arc::clone(&generation), app);
            });

            // A flood: chunks arrive over time, so the pump sees them one after
            // another rather than as one batch.
            let started = Instant::now();
            for i in 0..40 {
                tx.send(format!("chunk {i}\r\n"))
                    .expect("the pump is listening");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            drop(tx);
            // The pump's last tick lands within a frame of the channel closing.
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while Instant::now() < deadline {
                cx.run_until_parked();
                let revision = cx.read(|app| view.read(app).revision());
                if revision >= 40 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let elapsed = started.elapsed();
            let notifies = notifies.load(Ordering::SeqCst);

            assert!(
                cx.read(|app| view.read(app).revision()) >= 40,
                "every chunk reached the grid"
            );
            // One repaint per frame: the renderer is never asked for more frames
            // than the frame rate allows.
            let budget = (elapsed.as_millis() as usize / FRAME_BUDGET.as_millis() as usize) + 2;
            assert!(
                notifies <= budget,
                "the pump asked for {notifies} frames in {elapsed:?}, the budget is {budget}"
            );
        }
    );

    #[::core::prelude::v1::test]
    fn an_orion_bin_that_names_no_file_is_reported_rather_than_ignored() {
        // SAFETY: the test process owns this variable; no test reads ORION_BIN
        // concurrently because the guard is taken here and released at the end.
        unsafe {
            std::env::set_var("ORION_BIN", "G:\\nope\\orion.exe");
        }
        let resolved = runtime_command().err();
        unsafe {
            std::env::remove_var("ORION_BIN");
        }
        assert!(
            resolved
                .as_deref()
                .is_some_and(|reason| reason.contains("ORION_BIN")),
            "a wrong ORION_BIN must name itself, got {resolved:?}"
        );
    }

    #[::core::prelude::v1::test]
    fn the_runtime_is_looked_for_beside_the_shell_and_in_the_sibling_profile() {
        let debug = std::path::Path::new("G:\\Temp\\rust\\target\\debug");
        let candidates = runtime_candidates(debug, "orion.exe");
        assert_eq!(
            candidates.first(),
            Some(&debug.join("orion.exe")),
            "the shell's own directory is tried first"
        );
        assert!(
            candidates.contains(&std::path::PathBuf::from(
                "G:\\Temp\\rust\\target\\release\\orion.exe"
            )),
            "a debug shell finds a release runtime, so a partial build still starts"
        );
    }

    #[::core::prelude::v1::test]
    fn the_banner_carries_the_runtimes_own_reason() {
        let notice = runtime_notice("a runtime already holds the lock for session `default`");
        assert!(
            notice.contains("a runtime already holds the lock for session `default`"),
            "the banner repeats the reason instead of only naming install locations"
        );
        assert!(
            notice.contains("ORION_BIN"),
            "the banner names the override that fixes a misplaced runtime"
        );
    }

    #[::core::prelude::v1::test]
    fn the_pty_channel_blocks_the_producer_at_capacity() {
        let (tx, _rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
        for i in 0..PTY_CHANNEL_CAPACITY {
            tx.try_send(format!("chunk {i}"))
                .expect("the channel accepts up to its capacity");
        }
        assert!(tx.is_full(), "the channel is full at capacity");
        assert!(
            tx.try_send("one more".to_string()).is_err(),
            "the producer is blocked at capacity, not dropped"
        );
        // With the consumer paused, a blocking send waits instead of
        // growing the queue; the timeout proves it was waiting.
        assert!(
            tx.send_timeout("one more".to_string(), std::time::Duration::from_millis(50))
                .is_err(),
            "a blocked producer waits for the consumer instead of growing the queue"
        );
    }

    crate::orion_test!(
        fn a_stale_pump_stops_feeding_when_the_generation_bumps(cx: &mut gpui_kit::TestAppContext) {
            let view = cx.update(|app| app.new(TerminalPane::new));
            let (tx, rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
            let generation = Arc::new(AtomicU64::new(0));
            cx.update(|app| {
                spawn_pty_pump(view.clone(), rx, Arc::clone(&generation), app);
            });
            tx.send("first\r\n".to_string())
                .expect("the pump is listening");
            cx.run_until_parked();
            let after_first = cx.read(|app| view.read(app).revision());
            assert!(after_first >= 1, "the first chunk was fed: {after_first}");

            // A newer attach owns the view now; the stale pump must stop feeding.
            generation.fetch_add(1, Ordering::SeqCst);
            tx.send("stale\r\n".to_string())
                .expect("the pump is listening");
            drop(tx);
            cx.run_until_parked();

            let after_stale = cx.read(|app| view.read(app).revision());
            assert_eq!(
                after_first, after_stale,
                "a stale pump must not feed the grid"
            );
        }
    );

    /// What the split asked of the pane when it attached.
    #[derive(Clone)]
    struct SplitAttach {
        connection: String,
        role: Role,
        keep_size: bool,
    }

    /// A pane that records what the split asked of it and can emit output.
    struct SplitPane {
        cwd: std::path::PathBuf,
        attaches: Arc<Mutex<Vec<SplitAttach>>>,
        detaches: Arc<Mutex<Vec<String>>>,
        sink: Arc<Mutex<Option<FrameSink>>>,
    }

    impl SplitPane {
        /// The pane's output, as the PTY reader thread would deliver it.
        fn emit(&self, text: &str) {
            let sink = self.sink.lock().expect("the sink's lock").clone();
            if let Some(sink) = sink {
                sink(json!({
                    "type": "pty-data",
                    "pane_id": "split-pane",
                    "data": text,
                }));
            }
        }
    }

    impl PaneHandle for SplitPane {
        fn id(&self) -> &str {
            "split-pane"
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
            orion_core::protocol::AgentStatus::Idle
        }

        fn prompt(&self) -> Option<orion_core::prompt::DetectedPrompt> {
            None
        }

        fn attach(
            &self,
            connection: &str,
            sink: FrameSink,
            role: Role,
            _cols: u16,
            _rows: u16,
            keep_size: bool,
        ) -> orion_core::Result<()> {
            self.attaches
                .lock()
                .expect("the log's lock")
                .push(SplitAttach {
                    connection: connection.to_string(),
                    role,
                    keep_size,
                });
            // The pane keeps the connection: its output goes on reaching the
            // split until the split lets go of it.
            *self.sink.lock().expect("the sink's lock") = Some(sink);
            self.emit("split-live-output\r\n");
            Ok(())
        }

        fn detach(&self, connection: &str) {
            self.detaches
                .lock()
                .expect("the log's lock")
                .push(connection.to_string());
            // The connection keeps its sink: a detach must stop the split's
            // pump even when the connection still delivers.
        }

        fn detach_all(&self, connection: &str) {
            self.detach(connection);
        }
    }

    // The split watches the pane: it takes the output, never the size.
    crate::orion_test!(
        fn the_split_watches_the_pane_without_taking_its_size(cx: &mut gpui_kit::TestAppContext) {
            let attaches = Arc::new(Mutex::new(Vec::new()));
            let detaches = Arc::new(Mutex::new(Vec::new()));
            let pane = Arc::new(SplitPane {
                cwd: std::path::PathBuf::from("."),
                attaches: Arc::clone(&attaches),
                detaches,
                sink: Arc::new(Mutex::new(None)),
            });
            let handle: Arc<dyn PaneHandle> = pane.clone();
            let view = cx.update(|app| app.new(TerminalPane::new));
            let generation = Arc::new(AtomicU64::new(0));
            cx.update(|app| {
                assert!(
                    attach_split_terminal(&view, handle, &generation, app),
                    "the split attaches"
                );
            });

            let attaches = attaches.lock().expect("the log's lock").clone();
            assert_eq!(attaches.len(), 1, "the split attaches once");
            let attach = &attaches[0];
            assert_eq!(
                attach.connection, SPLIT_CONNECTION,
                "the split attaches under its own connection id"
            );
            assert_ne!(
                attach.connection, "gpu-terminal",
                "the split never takes the main pane's attachment"
            );
            assert_eq!(
                attach.role,
                Role::Interact,
                "the split sends the role the main pane sends: the main pane keeps the keyboard"
            );
            assert!(
                attach.keep_size,
                "the split asks to keep the pane's size: the attach does not resize it"
            );

            // The split's view shows the pane's output.
            cx.run_until_parked();
            let text = cx.read(|app| view.read(app).visible_text());
            assert!(
                text.contains("split-live-output"),
                "the split shows the pane's output: {text:?}"
            );
        }
    );

    // The split lets go of the pane: its attachment goes and its pump stops.
    crate::orion_test!(
        fn detaching_the_split_stops_its_pump(cx: &mut gpui_kit::TestAppContext) {
            let attaches = Arc::new(Mutex::new(Vec::new()));
            let detaches = Arc::new(Mutex::new(Vec::new()));
            let pane = Arc::new(SplitPane {
                cwd: std::path::PathBuf::from("."),
                attaches: Arc::clone(&attaches),
                detaches: Arc::clone(&detaches),
                sink: Arc::new(Mutex::new(None)),
            });
            let handle: Arc<dyn PaneHandle> = pane.clone();
            let view = cx.update(|app| app.new(TerminalPane::new));
            let generation = Arc::new(AtomicU64::new(0));
            cx.update(|app| {
                assert!(
                    attach_split_terminal(&view, handle, &generation, app),
                    "the split attaches"
                );
            });
            cx.run_until_parked();
            let fed = cx.read(|app| view.read(app).revision());
            assert!(fed > 0, "the split's pump fed the view: {fed}");

            // The split goes: the pane keeps no split attachment...
            let handle: Arc<dyn PaneHandle> = pane.clone();
            detach_split_terminal(Some(&handle), &generation);
            assert_eq!(
                detaches.lock().expect("the log's lock").clone(),
                vec![SPLIT_CONNECTION.to_string()],
                "the split lets go of the pane under its own connection id"
            );

            // ...and its pump stops feeding the grid it was reading.
            pane.emit("late output\r\n");
            cx.run_until_parked();
            let after = cx.read(|app| view.read(app).revision());
            assert_eq!(fed, after, "a detached split's pump must not feed the grid");
        }
    );

    /// A real pane in this process: the split's rule is about a real PTY's
    /// size, so the test uses one.
    fn real_pane() -> Option<Arc<Pane>> {
        let command = if cfg!(windows) { "more.com" } else { "cat" };
        let spec = LaunchSpec::for_command(command, &[]).ok()?;
        let events: Arc<dyn Fn(PaneEvent) + Send + Sync> = Arc::new(|_| {});
        let pane = Pane::spawn(
            PaneConfig {
                id: "split-pane".into(),
                workspace_id: "w".into(),
                tab_id: "t".into(),
                agent: AgentKind::Claude,
                label: "test".into(),
                cwd: std::env::temp_dir(),
                spec,
                shell_path: None,
                args: Vec::new(),
                launch_command: None,
                access: orion_core::access::AccessMode::Supervised,
                size: TerminalSize {
                    cols: 120,
                    rows: 32,
                    pixel_width: 0,
                    pixel_height: 0,
                },
            },
            events,
        )
        .ok()?;
        Some(Arc::new(pane))
    }

    // The agent's PTY keeps the size it had when the split opens.
    crate::orion_test!(
        fn the_split_attach_leaves_the_pane_the_size_it_had(cx: &mut gpui_kit::TestAppContext) {
            let Some(pane) = real_pane() else {
                eprintln!("skipped: no command to hold a terminal open on this machine");
                return;
            };
            // The main pane owns the size: it tells the agent how big it is.
            pane.attach(
                "gpu-terminal",
                Arc::new(|_| {}),
                Role::Interact,
                80,
                24,
                false,
            )
            .expect("the main pane attaches");
            let before = pane.size();
            assert_eq!(
                before,
                (24, 80),
                "the main pane sized the agent: {before:?}"
            );

            let view = cx.update(|app| app.new(TerminalPane::new));
            let generation = Arc::new(AtomicU64::new(0));
            let handle: Arc<dyn PaneHandle> = pane.clone();
            cx.update(|app| {
                assert!(
                    attach_split_terminal(&view, handle, &generation, app),
                    "the split attaches"
                );
            });
            assert_eq!(
                pane.size(),
                before,
                "the split did not resize the agent's PTY"
            );
        }
    );

    /// A connection that records what the shell sends and answers what the
    /// runtime would answer.
    #[derive(Clone)]
    struct RecordingConnection {
        sent: Arc<Mutex<Vec<Value>>>,
        inbox: Arc<Mutex<std::sync::mpsc::Receiver<Value>>>,
        outbox: std::sync::mpsc::Sender<Value>,
    }

    impl FrameConnection for RecordingConnection {
        fn read_frame(&mut self) -> std::io::Result<Option<Value>> {
            let inbox = self.inbox.lock().expect("the inbox's lock");
            match inbox.recv() {
                Ok(frame) => Ok(Some(frame)),
                Err(_) => Ok(None),
            }
        }

        fn write_frame(&mut self, frame: &Value) -> std::io::Result<()> {
            self.sent
                .lock()
                .expect("the log's lock")
                .push(frame.clone());
            let answer = match frame.get("type").and_then(Value::as_str) {
                Some("health") => Some(json!({
                    "ok": true,
                    "version": "0",
                    "protocol": PROTOCOL_VERSION,
                })),
                Some("pane-open") => Some(json!({
                    "id": frame.get("id").cloned().unwrap_or(Value::Null),
                    "ok": true,
                    "cwd": ".",
                })),
                _ => None,
            };
            if let Some(answer) = answer {
                let _ = self.outbox.send(answer);
            }
            Ok(())
        }

        fn clone_box(&self) -> Box<dyn FrameConnection> {
            Box::new(self.clone())
        }
    }

    // The split leaves the runtime's connection interactive.
    //
    // The role belongs to the connection, not to the pane: a split that sent
    // `observe` would turn the main pane read-only on the daemon path.
    crate::orion_test!(
        fn the_split_keeps_the_runtime_connection_interactive(cx: &mut gpui_kit::TestAppContext) {
            let (outbox, inbox) = std::sync::mpsc::channel::<Value>();
            let sent = Arc::new(Mutex::new(Vec::new()));
            let connection = RecordingConnection {
                sent: Arc::clone(&sent),
                inbox: Arc::new(Mutex::new(inbox)),
                outbox,
            };
            let client = RuntimeClient::new(Box::new(connection)).expect("the runtime answers");
            let pane = client.pane_by_id("pane-2").expect("the pane is open");

            let view = cx.update(|app| app.new(TerminalPane::new));
            let generation = Arc::new(AtomicU64::new(0));
            cx.update(|app| {
                assert!(
                    attach_split_terminal(&view, pane, &generation, app),
                    "the split attaches"
                );
            });

            let sent = sent.lock().expect("the log's lock").clone();
            let role = sent
                .iter()
                .find(|frame| frame["type"] == "role")
                .expect("the split sends a role");
            assert_eq!(
                role["mode"], "interact",
                "the split sends the role the main pane sends: the main pane keeps the keyboard"
            );
            let attach = sent
                .iter()
                .find(|frame| frame["type"] == "attach")
                .expect("the split attaches");
            assert_eq!(attach["pane_id"], "pane-2");
            assert_eq!(
                attach["keep_size"], true,
                "the split keeps the pane's size: the attach does not resize it"
            );
        }
    );

    crate::orion_test!(
        fn usage_labels_are_self_labeling_with_exact_aria_figures(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let _ = cx;
            // Codex quota: the window and reset are named, never a bare %.
            let (display, aria) = format_usage_label(&json!({
                "status": "quota", "kind": "quota", "provider": "codex", "session_id": "s1",
                "windows": [
                    {"key":"primary","label":"Primary","used_percent":42.0,"resets_at":1767225600,"window_minutes":300},
                    {"key":"secondary","label":"Secondary","used_percent":7.5,"resets_at":1767225600,"window_minutes":10080},
                ],
            }));
            let display = display.expect("quota display");
            assert!(
                display.starts_with("Codex 5h · 42% used · resets "),
                "{display}"
            );
            let aria = aria.expect("quota aria");
            assert!(aria.contains("primary 42% used"), "{aria}");
            assert!(aria.contains("secondary 7.5% used"), "{aria}");
            assert!(aria.contains("10080 min window"), "{aria}");

            // Claude tokens are session tokens, explicitly not quota.
            let (display, aria) = format_usage_label(&json!({
                "status": "ok", "kind": "tokens", "provider": "claude", "session_id": "s2",
                "tokens": {"input":1200000,"output":34567,"cache_read":1000,"cache_creation":2000},
                "cost_usd": null,
            }));
            let display = display.expect("claude display");
            assert!(
                display.starts_with("Claude session · 1.2M tok"),
                "{display}"
            );
            assert!(display.ends_with("(not quota)"), "{display}");
            assert!(!display.contains('$'), "{display}");
            assert!(
                !display.contains('%') && !display.contains("resets in"),
                "token answers never gain a percent or a countdown: {display}"
            );
            let aria = aria.expect("claude aria");
            assert!(aria.contains("1200000 input"), "{aria}");

            // OpenCode tokens carry cost only when the store reported one.
            let (display, aria) = format_usage_label(&json!({
                "status": "ok", "kind": "tokens", "provider": "opencode", "session_id": "s3",
                "tokens": {"input":84000,"output":0,"cache_read":0,"cache_creation":0},
                "cost_usd": 1.23,
            }));
            let display = display.expect("opencode display");
            assert_eq!(display, "OpenCode session · 84k tok · $1.23");
            assert!(aria.expect("opencode aria").contains("cost $1.23"));

            // Unavailable answers never become figures.
            for body in [
                json!({"status":"unavailable","reason":"unsupported_provider"}),
                json!({"status":"unavailable","reason":"no_session_bound"}),
                Value::Null,
            ] {
                assert_eq!(format_usage_label(&body), (None, None));
            }
        }
    );

    #[::core::prelude::v1::test]
    fn quota_countdown_counts_to_the_reset_and_falls_back_to_the_clock() {
        let window = |resets_at: Option<i64>| UsageWindow {
            key: "primary".to_string(),
            used_percent: 42.0,
            resets_at,
            window_minutes: Some(300),
            label: "Primary".to_string(),
        };
        let now = 1_767_200_000;

        let (display, aria) = format_quota_usage(&[window(Some(now + 2 * 3600 + 48 * 60))], now)
            .expect("a future reset formats");
        assert_eq!(display, "Codex 5h · 42% used · resets in 2h 48m");
        assert!(
            aria.starts_with("Codex quota: primary 42% used (resets "),
            "aria keeps the exact clock time: {aria}"
        );
        assert!(aria.ends_with("[300 min window]"), "{aria}");

        let (display, _) = format_quota_usage(&[window(Some(now + 25 * 60))], now)
            .expect("a sub-hour reset formats");
        assert!(
            display.ends_with("resets in 25m"),
            "under an hour the countdown is whole minutes: {display}"
        );

        // At or past the reset the countdown is gone and the clock time
        // says it instead — never a negative or zero countdown.
        let (display, _) = format_quota_usage(&[window(Some(now - 3600))], now)
            .expect("a past reset still formats");
        assert!(!display.contains("resets in"), "{display}");
        assert!(display.contains(" · resets "), "{display}");

        let (display, _) =
            format_quota_usage(&[window(None)], now).expect("no reset still formats");
        assert_eq!(display, "Codex 5h · 42% used");

        // The tick's contract: recomputing 30s later inside the same
        // displayed minute changes nothing; recomputing a couple of
        // minutes later moves the countdown.
        let resets = now + 2 * 3600 + 48 * 60;
        let early = format_quota_usage(&[window(Some(resets))], now + 1).expect("formats");
        let soon = format_quota_usage(&[window(Some(resets))], now + 31).expect("formats");
        let later = format_quota_usage(&[window(Some(resets))], now + 150).expect("formats");
        assert_eq!(early, soon, "same displayed minute, no repaint");
        assert_ne!(early, later, "the countdown moves as the reset nears");
    }

    #[::core::prelude::v1::test]
    fn quota_label_from_a_body_counts_to_a_future_reset() {
        let resets_at = chrono::Utc::now().timestamp() + 2 * 3600 + 48 * 60;
        let (display, aria) = format_usage_label(&json!({
            "status": "quota", "kind": "quota", "provider": "codex", "session_id": "s1",
            "windows": [
                {"key":"primary","label":"Primary","used_percent":42.0,"resets_at":resets_at,"window_minutes":300},
            ],
        }));
        let display = display.expect("quota display");
        assert!(
            display.ends_with("resets in 2h 48m"),
            "the body path counts down too: {display}"
        );
        assert!(
            aria.expect("quota aria").contains("(resets "),
            "aria keeps HH:MM"
        );
    }

    /// A runtime that answers the shell's local reads and the transcript poll.
    struct ShellFixture {
        snapshot: Value,
        machines: Value,
        machines_status: u16,
        conversation: Value,
        git_status: Value,
        calls: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl ShellFixture {
        fn new() -> Self {
            Self {
                snapshot: shell_snapshot(),
                machines: one_host(),
                machines_status: 200,
                conversation: tool_conversation(),
                git_status: git_status_payload(json!([])),
                calls: Arc::new(Mutex::new(Vec::new())),
            }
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
                return (200, json!({}));
            }
            if method == "GET" && path.starts_with("/api/pane/conversation") {
                return (200, self.conversation.clone());
            }
            if method == "GET" && path.starts_with("/api/git/status") {
                return (200, self.git_status.clone());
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

    crate::orion_test!(
        fn right_column_switches_modes_and_status_counts_are_local(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let mut snapshot = shell_snapshot();
            snapshot["panes"][0]["model"] = json!("opus");
            let fixture = Arc::new(ShellFixture {
                snapshot,
                ..ShellFixture::new()
            });
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, Arc::clone(&runtime));
            // Only the transcript view carries this conversation; attaching it
            // by hand keeps the center chat out of the tool-row assertion.
            cx.update_window(handle, |_, _, app| {
                root.update(app, |app, cx| {
                    let transcript = app.transcript_view.clone();
                    transcript.update(cx, |view, cx| {
                        let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
                        view.attach(Some(Arc::clone(&runtime)), seam, "p1".to_string(), cx);
                    });
                });
            })
            .expect("the window");
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find("review-column")
                    .is_some())
                    .expect("the window"),
                "the right column is mounted under its stable id"
            );
            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::Transcript,
                "the right column defaults to Transcript"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("claude · opus")
                    .is_some())
                    .expect("the window"),
                "the Transcript header names the focused pane's agent and model"
            );
            let control_height = cx
                .update_window(handle, |_, window, _| {
                    f32::from(
                        window
                            .try_find("right-column-mode-control")
                            .unwrap_or_else(|| panic!("the mode control is rendered"))
                            .bounds()
                            .size
                            .height,
                    )
                })
                .expect("the window");
            assert_eq!(control_height, TOUCH_TARGET_PX, "the mode control is 44px");
            let bar_width = cx
                .update_window(handle, |_, window, _| {
                    f32::from(
                        window
                            .try_find("global-status-bar")
                            .unwrap_or_else(|| panic!("the status bar is rendered"))
                            .bounds()
                            .size
                            .width,
                    )
                })
                .expect("the window");
            assert_eq!(
                bar_width, 1280.0,
                "the lifted status bar spans the full window width"
            );

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("2 working · 1 host")
                    .is_some())
                    .expect("the window"),
                "the bar reads the locally derived working and host counts"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("3 panes")
                    .is_some())
                    .expect("the window"),
                "the bar reads the locally derived pane count"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("usage unavailable locally")
                    .is_some())
                    .expect("the window"),
                "cost is an explicit local-unavailable state"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Read")
                    .is_some())
                    .expect("the window"),
                "the default Transcript mode renders the read-only chat's tool row"
            );

            let _ = cx.update_window(handle, |_, window, cx| {
                window.click("right-column-mode-source-control", cx)
            });
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::SourceControl,
                "the user-visible control switched to Source Control"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Read")
                    .is_none())
                    .expect("the window"),
                "Source Control mode does not mount the transcript"
            );
        }
    );

    crate::orion_test!(
        fn status_bar_refresh_hit_area_is_44px_tall_without_growing_the_bar(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let fixture = Arc::new(ShellFixture::new());
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            let bar_height = cx
                .update_window(handle, |_, window, _| {
                    f32::from(
                        window
                            .try_find("global-status-bar")
                            .unwrap_or_else(|| panic!("the status bar is rendered"))
                            .bounds()
                            .size
                            .height,
                    )
                })
                .expect("the window");
            assert_eq!(bar_height, 24.0, "the status bar stays 24px tall");

            let hit_size = cx
                .update_window(handle, |_, window, _| {
                    window
                        .try_find("global-status-refresh-hit-area")
                        .unwrap_or_else(|| panic!("the refresh hit area is rendered"))
                        .bounds()
                        .size
                })
                .expect("the window");
            assert_eq!(
                f32::from(hit_size.height),
                TOUCH_TARGET_PX,
                "the refresh hit area is 44px tall"
            );
            assert_eq!(
                f32::from(hit_size.width),
                24.0,
                "the hit area grows vertically only, never sideways"
            );

            let button_height = cx
                .update_window(handle, |_, window, _| {
                    f32::from(
                        window
                            .try_find("global-status-refresh")
                            .unwrap_or_else(|| panic!("the refresh button is rendered"))
                            .bounds()
                            .size
                            .height,
                    )
                })
                .expect("the window");
            assert_eq!(
                button_height, 24.0,
                "the refresh glyph itself stays 24px tall"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Refresh usage")
                    .is_some())
                    .expect("the window"),
                "the refresh button keeps its accessible name"
            );

            // A click in the strip above the bar, outside the 24px glyph,
            // still refreshes: seed a stale figure the handler must clear.
            cx.update(|app| {
                root.update(app, |app, _cx| {
                    app.cached_usage = Some("stale figure".to_string());
                });
            });
            let _ = cx.update_window(handle, |_, window, cx| {
                window.click_at(
                    "global-status-refresh-hit-area",
                    point(px(12.0), px(5.0)),
                    cx,
                )
            });
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            assert_ne!(
                cx.update(|app| root.read(app).cached_usage.clone()),
                Some("stale figure".to_string()),
                "a click above the bar reached the refresh action"
            );

            // And a click on the glyph itself still refreshes exactly as before.
            cx.update(|app| {
                root.update(app, |app, _cx| {
                    app.cached_usage = Some("stale figure".to_string());
                });
            });
            let _ = cx.update_window(handle, |_, window, cx| {
                window.click("global-status-refresh", cx)
            });
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            assert_ne!(
                cx.update(|app| root.read(app).cached_usage.clone()),
                Some("stale figure".to_string()),
                "a click on the glyph itself still reached the refresh action"
            );
        }
    );

    crate::orion_test!(
        fn a_failed_machines_read_says_hosts_are_unavailable(cx: &mut gpui_kit::TestAppContext) {
            let fixture = Arc::new(ShellFixture {
                machines: json!({ "machines": [] }),
                machines_status: 500,
                ..ShellFixture::new()
            });
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, _root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("2 working · hosts unavailable")
                    .is_some())
                    .expect("the window"),
                "a failed machines read is an explicit plain-language unavailable state"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("0 hosts")
                    .is_none())
                    .expect("the window"),
                "a failed read never fabricates a zero host count"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("2 working · 1 host")
                    .is_none())
                    .expect("the window"),
                "a failed read never fabricates a host count"
            );
        }
    );

    crate::orion_test!(
        fn a_lens_switch_keeps_the_readers_draft(cx: &mut gpui_kit::TestAppContext) {
            let fixture = Arc::new(ShellFixture::new());
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, Arc::clone(&runtime));
            cx.update_window(handle, |_, _, app| {
                root.update(app, |app, cx| {
                    let chat = app.chat_view.clone();
                    chat.update(cx, |view, cx| {
                        let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
                        view.attach(Some(Arc::clone(&runtime)), seam, "p1".to_string(), cx);
                    });
                });
            })
            .expect("the window");
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            cx.simulate_input(handle, "keep this draft");
            assert_eq!(
                cx.update(|app| {
                    root.read(app)
                        .chat_view
                        .read(app)
                        .composer()
                        .read(app)
                        .model()
                        .draft()
                        .to_string()
                }),
                "keep this draft",
                "the reader's words are in the draft"
            );

            cx.update_window(handle, |_, _, app| {
                root.update(app, |app, cx| {
                    app.set_lens(Lens::Terminal, cx);
                    app.set_lens(Lens::Chat, cx);
                });
            })
            .expect("the window");
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|app| {
                    root.read(app)
                        .chat_view
                        .read(app)
                        .composer()
                        .read(app)
                        .model()
                        .draft()
                        .to_string()
                }),
                "keep this draft",
                "a lens switch keeps the draft"
            );
        }
    );

    fn click_mode_button(
        cx: &mut gpui_kit::TestAppContext,
        handle: gpui_kit::AnyWindowHandle,
        mode: RightColumnMode,
    ) {
        let selector = match mode {
            RightColumnMode::Review => "right-column-mode-review",
            RightColumnMode::Transcript => "right-column-mode-transcript",
            RightColumnMode::SourceControl => "right-column-mode-source-control",
        };
        let _ = cx.update_window(handle, |_, window, cx| window.click(selector, cx));
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
    }

    crate::orion_test!(
        fn source_control_mode_third_mode_renders_panel_and_control(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let fixture = Arc::new(ShellFixture {
                git_status: git_status_payload(json!([
                    git_entry("src/a.rs", "unstaged", "M"),
                    git_entry("src/b.rs", "staged", "A"),
                ])),
                ..ShellFixture::new()
            });
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::Transcript,
                "the default mode is Transcript"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find("review-column")
                    .is_some())
                    .expect("the window"),
                "the right column is mounted in the default Transcript mode"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Transcript")
                    .is_some())
                    .expect("the window"),
                "Transcript mode names Transcript on the mode control"
            );

            click_mode_button(cx, handle, RightColumnMode::SourceControl);
            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::SourceControl,
                "the Source Control segment reaches Source Control"
            );

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find("review-column")
                    .is_some())
                    .expect("the window"),
                "the right column stays mounted in Source Control mode"
            );
            let control_height = cx
                .update_window(handle, |_, window, _| {
                    f32::from(
                        window
                            .try_find("right-column-mode-control")
                            .unwrap_or_else(|| panic!("the mode control is rendered"))
                            .bounds()
                            .size
                            .height,
                    )
                })
                .expect("the window");
            assert_eq!(control_height, TOUCH_TARGET_PX, "the mode control is 44px");
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Source Control")
                    .is_some())
                    .expect("the window"),
                "the control names the third mode"
            );
            for selector in [
                "source-control-create-pr-blocked",
                "source-control-stage-all",
            ] {
                assert!(
                    cx.update_window(handle, |_, window, _| window.try_find(selector).is_some())
                        .expect("the window"),
                    "the panel renders {selector} at 1280x800"
                );
            }
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Create PR")
                    .is_some())
                    .expect("the window"),
                "the panel's Create PR affordance is reachable"
            );
            assert_eq!(
                posts(&fixture),
                Vec::<String>::new(),
                "reaching and rendering the panel issues no POST"
            );
            click_mode_button(cx, handle, RightColumnMode::Review);
            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::Review,
                "the Review segment reaches Review directly"
            );
            println!(
                "QA source_control_mode: third mode reachable, control height={}, panel selectors present, POSTs={:?}",
                control_height,
                posts(&fixture)
            );
        }
    );

    crate::orion_test!(
        fn source_control_row_reveals_diff_in_the_review_column(cx: &mut gpui_kit::TestAppContext) {
            let fixture = Arc::new(ShellFixture {
                git_status: git_status_payload(json!([git_entry("src/a.rs", "unstaged", "M")])),
                ..ShellFixture::new()
            });
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            click_mode_button(cx, handle, RightColumnMode::SourceControl);
            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::SourceControl,
                "the panel is the visible column before the click"
            );

            cx.update_window(handle, |_, window, cx| {
                window.click("source-control-row:src/a.rs", cx)
            })
            .expect("the window");
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::Review,
                "a row click reveals the diff by switching to Review"
            );
            assert_eq!(
                cx.update(|app| root
                    .read(app)
                    .changes_view
                    .read(app)
                    .selected_path()
                    .map(str::to_string)),
                Some("src/a.rs".to_string()),
                "the revealed diff holds the clicked path"
            );
            assert_eq!(
                posts(&fixture),
                Vec::<String>::new(),
                "revealing a diff issues no git POST"
            );
            println!("QA row reveal (app): mode=Review, selected=src/a.rs, POSTs=0");
        }
    );

    crate::orion_test!(
        fn source_control_mode_round_trip_preserves_draft_and_selection(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let fixture = Arc::new(ShellFixture {
                git_status: git_status_payload(json!([
                    git_entry("src/a.rs", "unstaged", "M"),
                    git_entry("src/b.rs", "staged", "A"),
                ])),
                ..ShellFixture::new()
            });
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.update_window(handle, |_, _, app| {
                root.update(app, |app, cx| {
                    let list = crate::files_entities::RepoDiffFileList::parse(&json!({
                        "repository": {
                            "root": "/repo", "branch": "main", "head": "abc123",
                            "detached": false, "unborn": false,
                        },
                        "scope": "workspace",
                        "files": [
                            {"path": "src/a.rs", "old_path": null, "status": "modified",
                             "additions": 3, "deletions": 1, "binary": null},
                            {"path": "src/b.rs", "old_path": null, "status": "added",
                             "additions": 5, "deletions": 0, "binary": null},
                        ],
                        "total": 2, "truncated": false,
                    }))
                    .expect("parse file list");
                    app.changes_view.update(cx, |view, cx| {
                        view.apply_list(list);
                        view.select_file_now(1, cx);
                    });
                });
            })
            .expect("the window");
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            let (changes_id, review_id, panel_id) = cx.update(|app| {
                let app = root.read(app);
                (
                    app.changes_view.entity_id(),
                    app.review_pane.entity_id(),
                    app.source_control.entity_id(),
                )
            });

            click_mode_button(cx, handle, RightColumnMode::SourceControl);
            cx.update_window(handle, |_, window, cx| {
                root.update(cx, |app, cx| {
                    app.source_control.update(cx, |panel, cx| {
                        panel.focus_message(window, cx);
                    });
                });
            })
            .expect("the window");
            cx.simulate_input(handle, "keep this draft");
            assert_eq!(
                cx.update(|app| root.read(app).source_control.read(app).message(app)),
                "keep this draft",
                "the reader's words are in the Source Control draft"
            );

            click_mode_button(cx, handle, RightColumnMode::Review);
            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::Review,
                "the Review segment returns to Review"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find("review-column")
                    .is_some())
                    .expect("the window"),
                "Review is functional after the round trip"
            );
            click_mode_button(cx, handle, RightColumnMode::Transcript);
            click_mode_button(cx, handle, RightColumnMode::SourceControl);
            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::SourceControl,
                "the third mode is reachable again"
            );

            assert_eq!(
                cx.update(|app| root.read(app).source_control.read(app).message(app)),
                "keep this draft",
                "the draft survives a mode round trip"
            );
            let (changes_after, review_after, panel_after) = cx.update(|app| {
                let app = root.read(app);
                (
                    app.changes_view.entity_id(),
                    app.review_pane.entity_id(),
                    app.source_control.entity_id(),
                )
            });
            assert_eq!(
                changes_id, changes_after,
                "the shared Changes view is not rebuilt"
            );
            assert_eq!(review_id, review_after, "the Review pane is not rebuilt");
            assert_eq!(
                panel_id, panel_after,
                "the Source Control panel is not rebuilt"
            );
            assert_eq!(
                cx.update(|app| root
                    .read(app)
                    .changes_view
                    .read(app)
                    .file_list()
                    .map_or(0, |list| list.files.len())),
                2,
                "the selected row's file list survives the round trip"
            );
            assert_eq!(
                posts(&fixture),
                Vec::<String>::new(),
                "mode switches and typing never dispatch a git POST"
            );
            println!(
                "QA source_control_mode: draft={:?}, changes_entity={:?}, panel_entity={:?}, files=2, POSTs={:?}",
                cx.update(|app| root.read(app).source_control.read(app).message(app)),
                changes_after,
                panel_after,
                posts(&fixture)
            );
        }
    );

    crate::orion_test!(
        fn source_control_mode_no_repository_and_unborn_render_explicit_copy(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let no_repo = Arc::new(ShellFixture {
                git_status: json!({
                    "repository": {"root": "", "branch": null, "head": null,
                                   "detached": false, "unborn": false},
                    "entries": [], "upstream": null, "ahead": null, "behind": null,
                    "total": 0, "truncated": false, "unavailable": "No repository",
                    "limits": {"max_files": 2000, "max_list_bytes": 1048576,
                               "max_patch_bytes": 262144},
                }),
                ..ShellFixture::new()
            });
            let runtime: Arc<dyn Runtime> = no_repo.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            click_mode_button(cx, handle, RightColumnMode::SourceControl);

            let (ready, blocked) = cx
                .update_window(handle, |_, window, _| {
                    (
                        window.try_find("source-control-create-pr").is_some(),
                        window
                            .try_find("source-control-create-pr-blocked")
                            .is_some(),
                    )
                })
                .expect("the window");
            assert!(
                blocked,
                "a missing repository blocks Create PR (ready={ready}, blocked={blocked})"
            );
            assert_eq!(
                cx.update(|app| root
                    .read(app)
                    .source_control
                    .read(app)
                    .status()
                    .and_then(|status| status.unavailable_copy())
                    .map(str::to_string)),
                Some("No repository".to_string()),
                "the parsed state names the missing repository"
            );
            assert_eq!(
                posts(&no_repo),
                Vec::<String>::new(),
                "a missing repository sends no POST"
            );
            println!(
                "QA source_control_mode: no-repo copy=No repository, POSTs={:?}",
                posts(&no_repo)
            );

            let unborn = Arc::new(ShellFixture {
                git_status: json!({
                    "repository": {"root": "/repo", "branch": null, "head": null,
                                   "detached": true, "unborn": true},
                    "entries": [], "upstream": null, "ahead": null, "behind": null,
                    "total": 0, "truncated": false, "unavailable": null,
                    "limits": {"max_files": 2000, "max_list_bytes": 1048576,
                               "max_patch_bytes": 262144},
                }),
                ..ShellFixture::new()
            });
            let runtime: Arc<dyn Runtime> = unborn.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            click_mode_button(cx, handle, RightColumnMode::SourceControl);

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find("source-control-create-pr-blocked")
                    .is_some())
                    .expect("the window"),
                "an unborn HEAD blocks Create PR without a crash"
            );
            assert_eq!(
                cx.update(|app| root
                    .read(app)
                    .source_control
                    .read(app)
                    .status()
                    .and_then(|status| status.unavailable_copy())
                    .map(str::to_string)),
                Some("No upstream configured".to_string()),
                "an unborn HEAD names the missing upstream instead of guessing an action"
            );
            assert_eq!(
                posts(&unborn),
                Vec::<String>::new(),
                "an unborn HEAD sends no POST"
            );
            println!(
                "QA source_control_mode: unborn copy=No upstream configured, POSTs={:?}",
                posts(&unborn)
            );
        }
    );

    crate::orion_test!(
        fn header_toggle_opens_a_collapsed_sidebar(cx: &mut gpui_kit::TestAppContext) {
            let fixture = Arc::new(ShellFixture::new());
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, _root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find("workspace-sidebar")
                    .is_some())
                    .expect("the window"),
                "the sidebar is mounted at startup"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Hide sidebar")
                    .is_some())
                    .expect("the window"),
                "the header names the action that collapses the sidebar"
            );

            let _ = cx.update_window(handle, |_, window, cx| {
                window.click("header-sidebar-toggle", cx)
            });
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find("workspace-sidebar")
                    .is_none())
                    .expect("the window"),
                "a collapsed sidebar is not mounted"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Show sidebar")
                    .is_some())
                    .expect("the window"),
                "the header keeps a visible way to restore the sidebar"
            );

            let _ = cx.update_window(handle, |_, window, cx| {
                window.click("header-sidebar-toggle", cx)
            });
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find("workspace-sidebar")
                    .is_some())
                    .expect("the window"),
                "the header toggle restores the sidebar"
            );
            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Hide sidebar")
                    .is_some())
                    .expect("the window"),
                "the restored sidebar can be collapsed again"
            );
        }
    );

    crate::orion_test!(
        fn closing_a_tab_dispatches_off_the_ui_thread(cx: &mut gpui_kit::TestAppContext) {
            // An idle tab closes immediately, so this test still reaches the
            // dispatch it measures; a running one asks first (covered below).
            let fixture = Arc::new(ShellFixture {
                snapshot: idle_shell_snapshot(),
                ..ShellFixture::new()
            });
            let (close_threads, close_thread_rx) = flume::unbounded();
            let runtime: Arc<dyn Runtime> = Arc::new(CloseThreadFixture {
                inner: Arc::clone(&fixture),
                close_threads,
            });
            let (handle, _root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            let ui_thread = std::thread::current().id();

            let _ = cx.update_window(handle, |_, window, cx| window.click("tab-close-tab-1", cx));
            let close_thread = close_thread_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("the close route runs");
            // Let the completion write back and refresh the sidebar; a
            // re-entrant lease here would panic the way the old path did.
            cx.run_until_parked();
            assert_ne!(
                close_thread, ui_thread,
                "POST /api/tab/close must not run on the UI thread"
            );
            assert_eq!(
                posts(&fixture)
                    .into_iter()
                    .filter(|path| path == "/api/tab/close")
                    .count(),
                1,
                "the close is still dispatched exactly once"
            );
        }
    );

    crate::orion_test!(
        fn closing_a_tab_with_a_running_agent_asks_first_and_cancel_keeps_it(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            // The default shell snapshot's tab-1 panes are working. The
            // shell is opened under a kit Root (as production's
            // `gpui_kit::open_window` puts it) because the confirmation
            // dialog is a Root-owned overlay the plain test window lacks.
            let fixture = Arc::new(ShellFixture::new());
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (_shell, cx) = cx.add_window_view(|window, cx| {
                let view = cx.new(|cx| OrionApp::with_runtime(window, cx, runtime, None));
                gpui_kit::base::Root::new(view, window, cx)
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| window.click("tab-close-tab-1", cx));
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find_by_label("Close running agent?").is_some()),
                "a tab with a running agent asks for confirmation first"
            );
            assert_eq!(
                posts(&fixture)
                    .into_iter()
                    .filter(|path| path == "/api/tab/close")
                    .count(),
                0,
                "nothing is closed before the reader confirms"
            );

            cx.update(|window, cx| window.click("cancel", cx));
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|window, cx| window.render_frame(cx));

            assert_eq!(
                posts(&fixture)
                    .into_iter()
                    .filter(|path| path == "/api/tab/close")
                    .count(),
                0,
                "cancel leaves the running tab untouched"
            );
            assert!(
                cx.update(|window, _| window.try_find_by_label("Close running agent?").is_none()),
                "cancel dismisses the confirmation"
            );
        }
    );

    crate::orion_test!(
        fn closing_an_idle_tab_closes_immediately(cx: &mut gpui_kit::TestAppContext) {
            let fixture = Arc::new(ShellFixture {
                snapshot: idle_shell_snapshot(),
                ..ShellFixture::new()
            });
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, _root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            let _ = cx.update_window(handle, |_, window, cx| window.click("tab-close-tab-1", cx));
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            assert!(
                cx.update_window(handle, |_, window, _| window
                    .try_find_by_label("Close running agent?")
                    .is_none())
                    .expect("the window"),
                "an idle tab asks for no confirmation"
            );

            // The close runs on its own thread; wait for that dispatch the
            // way the off-thread test does, by observing the wire.
            let mut dispatched = false;
            for _ in 0..500 {
                if posts(&fixture)
                    .into_iter()
                    .filter(|path| path == "/api/tab/close")
                    .count()
                    == 1
                {
                    dispatched = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(dispatched, "an idle tab closes immediately, exactly once");
        }
    );

    crate::orion_test!(
        fn clicking_a_lens_segment_switches_the_lens_and_marks_it_selected(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let fixture = Arc::new(ShellFixture::new());
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            let selected = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
                cx.update_window(handle, |_, window, _| window.find(id).selected())
                    .expect("the window")
            };
            assert_eq!(
                cx.update(|app| root.read(app).current_lens()),
                Lens::Chat,
                "the shell starts on the Chat lens"
            );
            assert_eq!(
                selected(cx, "lens-segment-chat"),
                Some(true),
                "the Chat segment starts selected"
            );
            assert_eq!(
                selected(cx, "lens-segment-terminal"),
                Some(false),
                "the Terminal segment starts unselected"
            );

            let _ = cx.update_window(handle, |_, window, cx| {
                window.click("lens-segment-terminal", cx)
            });
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            assert_eq!(
                cx.update(|app| root.read(app).current_lens()),
                Lens::Terminal,
                "clicking the Terminal segment switches to it"
            );
            assert_eq!(
                selected(cx, "lens-segment-terminal"),
                Some(true),
                "the Terminal segment now reads selected"
            );
            assert_eq!(
                selected(cx, "lens-segment-chat"),
                Some(false),
                "and Chat no longer does"
            );

            let _ = cx.update_window(handle, |_, window, cx| {
                window.click("lens-segment-changes", cx)
            });
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            assert_eq!(
                cx.update(|app| root.read(app).current_lens()),
                Lens::Changes,
                "clicking the Changes segment switches to it"
            );
            assert_eq!(
                selected(cx, "lens-segment-changes"),
                Some(true),
                "the Changes segment now reads selected"
            );
        }
    );

    crate::orion_test!(
        fn shell_shortcuts_cycle_the_lens_and_toggle_the_columns(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            cx.update(register_shell_shortcuts);
            let fixture = Arc::new(ShellFixture::new());
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            // Dispatch from the app root, the surface the actions hang on.
            cx.update_window(handle, |_, window, app| {
                let focus = root.read(app).focus_handle.clone();
                focus.focus(window, app);
            })
            .expect("the window");

            let press = |cx: &mut gpui_kit::TestAppContext, key: &str| {
                // Each press starts from the app root: switching to the
                // Terminal lens leaves focus in the terminal, which rightly
                // keeps its own Tab chords (backtab goes to the agent).
                let _ = cx.update_window(handle, |_, window, app| {
                    let focus = root.read(app).focus_handle.clone();
                    focus.focus(window, app);
                    window.press(key, app)
                });
                cx.run_until_parked();
                let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            };

            press(cx, "ctrl-tab");
            assert_eq!(
                cx.update(|app| root.read(app).current_lens()),
                Lens::Terminal,
                "ctrl-tab cycles Chat forward to Terminal"
            );
            press(cx, "ctrl-tab");
            assert_eq!(
                cx.update(|app| root.read(app).current_lens()),
                Lens::Changes,
                "ctrl-tab again reaches Changes"
            );
            press(cx, "ctrl-shift-tab");
            assert_eq!(
                cx.update(|app| root.read(app).current_lens()),
                Lens::Terminal,
                "ctrl-shift-tab cycles back"
            );

            assert!(
                cx.update(|app| root.read(app).review_open),
                "the review column starts open"
            );
            press(cx, "ctrl-alt-b");
            assert!(
                !cx.update(|app| root.read(app).review_open),
                "ctrl-alt-b toggles the review column closed"
            );
            press(cx, "ctrl-alt-b");
            assert!(
                cx.update(|app| root.read(app).review_open),
                "and open again"
            );

            assert!(
                cx.update(|app| root.read(app).sidebar_open),
                "the sidebar starts open"
            );
            press(cx, "ctrl-b");
            assert!(
                !cx.update(|app| root.read(app).sidebar_open),
                "ctrl-b toggles the sidebar closed"
            );
            press(cx, "ctrl-b");
            assert!(
                cx.update(|app| root.read(app).sidebar_open),
                "and open again"
            );
        }
    );

    crate::orion_test!(
        fn right_column_segments_select_each_mode(cx: &mut gpui_kit::TestAppContext) {
            let fixture = Arc::new(ShellFixture::new());
            let runtime: Arc<dyn Runtime> = fixture.clone();
            let (handle, root) = open_shell(cx, runtime);
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

            let selected = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
                cx.update_window(handle, |_, window, _| window.find(id).selected())
                    .expect("the window")
            };
            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                RightColumnMode::Transcript,
                "the right column defaults to Transcript"
            );
            assert_eq!(
                selected(cx, "right-column-mode-transcript"),
                Some(true),
                "the Transcript segment starts selected"
            );

            for (selector, mode) in [
                ("right-column-mode-review", RightColumnMode::Review),
                (
                    "right-column-mode-source-control",
                    RightColumnMode::SourceControl,
                ),
                ("right-column-mode-transcript", RightColumnMode::Transcript),
            ] {
                let _ = cx.update_window(handle, |_, window, cx| window.click(selector, cx));
                cx.run_until_parked();
                let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
                assert_eq!(
                    cx.update(|app| root.read(app).right_column_mode),
                    mode,
                    "clicking {selector} selects {mode:?}"
                );
                assert_eq!(
                    selected(cx, selector),
                    Some(true),
                    "the {mode:?} segment reads selected"
                );
            }
        }
    );
}
