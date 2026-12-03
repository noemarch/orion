//! The seam between the shell and the engine.
//!
//! The shell can hold the engine in its own process or reach one over a socket; both answer the
//! same questions, so the shell has one code path either way. The engine owns the terminals; the
//! shell owns nothing but the view.

pub mod client;
pub mod daemon;
pub mod framing;
pub mod limits;
pub mod lock;
pub mod persist;
pub mod registry;
pub mod terminal;
pub mod traits;
pub mod transport;

pub use client::{FrameConnection, FrameSink, RemotePane, RuntimeClient};
pub use daemon::{serve, RuntimeDaemon};
pub use framing::{read_frame, write_frame, MAX_FRAME_BYTES, PROTOCOL_VERSION};
pub use limits::RuntimeLimits;
pub use lock::RuntimeLock;
pub use persist::RuntimeStore;
pub use registry::{Registry, RegistryEvent, RestoredTerminals, TerminalInfo};
pub use terminal::{OutputSink, Terminal};
pub use traits::{PaneHandle, Runtime};
pub use transport::{current_session, socket_path, RuntimeListener, RuntimeStream};

use std::path::PathBuf;

/// Where a daemon started by a shell writes its output, so a runtime that dies
/// while starting can say why instead of leaving the shell with a silent timeout.
pub fn daemon_log_path(session: &str) -> PathBuf {
    transport::runtime_dir().join(format!("{}.log", transport::sanitize(session)))
}

/// Opens the daemon's log for appending, creating the runtime directory.
pub fn open_daemon_log(session: &str) -> std::io::Result<std::fs::File> {
    transport::ensure_runtime_dir()?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(daemon_log_path(session))
}

/// The last line the daemon wrote, or `None` when it wrote nothing.
///
/// A failed start ends with the error the daemon exited on, so the last line —
/// not the first — explains the most recent attempt.
pub fn read_daemon_log(session: &str) -> Option<String> {
    let text = std::fs::read_to_string(daemon_log_path(session)).ok()?;
    let line = {
        let mut last = None;
        for line in text.lines() {
            let line = line.trim();
            if !line.is_empty() {
                last = Some(line);
            }
        }
        last.map(|line| line.strip_prefix("Error: ").unwrap_or(line))
            .map(|line| {
                match line.char_indices().nth(300) {
                    Some((cut, _)) => &line[..cut],
                    None => line,
                }
                .to_string()
            })
    };
    line
}
