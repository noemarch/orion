//! The SnapShots trigger service: a dedicated STA thread that polls the
//! Shift keys and, when both go down together (edge-triggered), captures
//! the foreground window and hands the PNG bytes to the app over a channel.
//!
//! The thread is started only while the Snapshots setting is enabled and
//! stopped by setting the stop flag; the receiver is dropped with the
//! sender, so the app ends the drain when the service stops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use crate::snapshots::capture;

/// The service handle: the trigger thread is stopped through it.
pub struct SnapshotService {
    stop: Arc<AtomicBool>,
}

/// Starts the trigger service on its own thread (Windows only).
///
/// Returns the service handle and the channel the captured PNG bytes are
/// sent on; the app drains the receiver.
#[cfg(windows)]
pub fn start_service() -> (SnapshotService, flume::Receiver<Vec<u8>>) {
    let (tx, rx) = flume::unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    thread::Builder::new()
        .name("orion-snapshots".to_string())
        .spawn(move || run(tx, thread_stop))
        .expect("spawn the snapshot trigger thread");
    (SnapshotService { stop }, rx)
}

#[cfg(windows)]
impl SnapshotService {
    /// Stops the trigger thread. The thread checks the flag every poll
    /// interval and exits; the channel is dropped with the sender.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[cfg(windows)]
fn run(tx: flume::Sender<Vec<u8>>, stop: Arc<AtomicBool>) {
    // CoInitializeEx with COINIT_APARTMENTTHREADED (2) so the thread can
    // call user32/GDI APIs.
    unsafe {
        let _ = windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 2);
    }
    let mut armed = true;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        thread::sleep(Duration::from_millis(25));
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let shift_left =
            is_key_down(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_LSHIFT as i32);
        let shift_right =
            is_key_down(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_RSHIFT as i32);
        if armed && shift_left && shift_right {
            // Edge: both Shift keys just went down. Capture the focused
            // window before any Orion activation.
            armed = false;
            if let Ok(bytes) = capture::capture_foreground_window_png() {
                // Failure at any stage: no chip, nothing logged.
                let _ = tx.send(bytes);
            }
        } else if !shift_left || !shift_right {
            // Re-arm only after at least one Shift key was released.
            armed = true;
        }
    }
}

#[cfg(windows)]
fn is_key_down(vk: i32) -> bool {
    let down =
        unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk) } as u16;
    down & 0x8000 != 0
}

// Non-Windows stub: the service does not exist.
#[cfg(not(windows))]
pub struct SnapshotService;

#[cfg(not(windows))]
pub fn start_service() -> (SnapshotService, flume::Receiver<Vec<u8>>) {
    let (tx, rx) = flume::unbounded();
    drop(tx);
    (SnapshotService, rx)
}
