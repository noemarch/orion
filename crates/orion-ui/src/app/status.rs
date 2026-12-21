//! Status and exit watchers: the pane's status line is polled off the UI
//! thread, and the engine's pushed `pty-exit` frames are cached on the
//! terminal view.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gpui_kit::{App, Entity};
use orion_core::runtime::Runtime;
use serde_json::Value;

use crate::session_status;
use crate::terminal::TerminalPane;

/// How often the status line is refreshed from the pane.
const STATUS_POLL_MS: u64 = 500;

/// The status-line poller. `pane.status()` is a synchronous socket
/// round-trip on the daemon path (30s timeout), so it never runs on the UI
/// thread: a dedicated thread asks the pane what it is doing every
/// `STATUS_POLL_MS` and pushes the answer into a one-slot channel; the async
/// task applies it to the view. A stale line is fine; a frozen UI is not.
/// On error the thread keeps the last value on screen (the view is only
/// updated with a fresh answer). A newer attach bumps `attach_generation`,
/// which stops this poller the same way it stops the pump.
pub(super) fn spawn_status_poller(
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
pub(super) struct RestartAnswer {
    pub(super) status: u16,
    pub(super) answer: Value,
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
pub(super) fn spawn_exit_watcher(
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
pub(super) fn tab_has_running_agent(snapshot: Option<&Value>, tab_id: &str) -> bool {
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

pub(super) fn pane_is_shell(pane: &Value) -> bool {
    if pane.get("pane_kind").and_then(Value::as_str) == Some("shell") {
        return true;
    }
    matches!(
        pane.get("agent").and_then(Value::as_str),
        Some("powershell" | "pwsh" | "bash" | "cmd")
    )
}
