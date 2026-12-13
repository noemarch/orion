//! SnapShots (Item 10f): capture the focused window as a PNG when the
//! Snapshots setting is enabled and the user presses both Shift keys.
//!
//! The capture is Windows-only; elsewhere [`capture::capture_foreground_window_png`]
//! returns a typed unsupported error. The trigger service is likewise
//! Windows-only (dedicated STA thread, both-Shift edge).
//!
//! The service is started only while the Snapshots setting is enabled and
//! stopped when it is disabled.

pub mod capture;
pub mod service;

use std::sync::{Mutex, OnceLock};

struct Slot {
    service: Option<service::SnapshotService>,
    rx: Option<flume::Receiver<Vec<u8>>>,
}

fn slot() -> &'static Mutex<Slot> {
    static SLOT: OnceLock<Mutex<Slot>> = OnceLock::new();
    SLOT.get_or_init(|| {
        Mutex::new(Slot {
            service: None,
            rx: None,
        })
    })
}

/// Applies the Snapshots preference: start the trigger service when the
/// feature is enabled, stop it when disabled.
pub fn set_enabled(enabled: bool) {
    let mut slot = slot().lock().unwrap();
    if slot.service.is_some() && !enabled {
        if let Some(current) = slot.service.as_ref() {
            current.stop();
        }
        slot.service = None;
        slot.rx = None;
    } else if enabled && slot.service.is_none() {
        let (service, rx) = service::start_service();
        slot.service = Some(service);
        slot.rx = Some(rx);
    }
}

/// Takes every captured PNG that has arrived since the last call.
pub fn take_pending() -> Vec<Vec<u8>> {
    let slot = slot().lock().unwrap();
    match slot.rx.as_ref() {
        Some(rx) => rx.try_iter().collect(),
        None => Vec::new(),
    }
}

/// Drains captured PNG bytes from the service channel. Each capture is
/// saved once under the app data attachments dir through the core seam and
/// handed to `attach` as a local file path; the app attaches it as a
/// Snapshot chip to the focused pane's composer when one exists.
#[cfg(windows)]
pub fn drain_snapshots(rx: flume::Receiver<Vec<u8>>, attach: impl Fn(std::path::PathBuf)) {
    for png in rx {
        let dir = orion_core::engine::store::default_data_dir().join("attachments");
        let id = orion_core::engine::composer::image_content_id(&png);
        if let Ok(path) = orion_core::engine::composer::save_clipboard_image(&dir, "png", &png, id)
        {
            attach(path);
        }
    }
}

/// Attaches one captured PNG to a composer as a Snapshot chip through the
/// existing image seam. The GPUI drain calls this for the focused pane's
/// composer when one exists; with no focused pane the capture is a no-op.
pub fn attach_snapshot(
    model: &mut crate::composer::ComposerModel,
    png: &[u8],
) -> std::io::Result<std::path::PathBuf> {
    let dir = orion_core::engine::store::default_data_dir().join("attachments");
    model.attach_snapshot_image(&dir, png)
}
