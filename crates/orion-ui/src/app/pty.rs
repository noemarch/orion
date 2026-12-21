//! PTY plumbing: the attach sink, the output pump, and the split terminal's
//! attach and detach.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::{App, Entity};
use orion_core::runtime::PaneHandle;
use orion_core::{FrameSink, Role};
use serde_json::Value;

use crate::terminal::TerminalPane;

/// Capacity of the PTY output channel between the attach sink (PTY reader
/// thread) and the pump. flume has no byte-aware bound, so this is a
/// message-count bound: 256 chunks. Chunks are PTY frames, typically a few
/// KiB; even if every chunk were 64 KiB (the pump's per-tick feed cap), the
/// queue holds at most ~16 MiB. The producer blocks when the channel is
/// full (bounded-channel rule: block, never drop) — that is intended backpressure
/// on the PTY reader thread and never touches the UI thread.
pub(super) const PTY_CHANNEL_CAPACITY: usize = 256;

/// The connection id the split canvas's terminal attaches with.
///
/// The main pane owns `"gpu-terminal"`. The split needs an id of its own:
/// a detach removes the attachment by key, and the split's key must never
/// take the main pane's attachment away.
pub(super) const SPLIT_CONNECTION: &str = "gpu-terminal-split";

/// The renderer's frame budget: the grid asks for one repaint per frame, not
/// one per chunk of output.
pub(super) const FRAME_BUDGET: std::time::Duration = std::time::Duration::from_millis(16);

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
pub(super) fn attach_split_terminal(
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
pub(super) fn detach_split_terminal(
    pane: Option<&Arc<dyn PaneHandle>>,
    generation: &Arc<AtomicU64>,
) {
    if let Some(pane) = pane {
        pane.detach(SPLIT_CONNECTION);
    }
    // The pump stops at its next chunk: the generation it claimed is stale.
    generation.fetch_add(1, Ordering::SeqCst);
}
