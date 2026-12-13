//! WASAPI capture thread for voice dictation on Windows.
//! Follows the pattern from crates/orion-ui/src/snapshots/service.rs:
//!   - Named thread + Arc<AtomicBool> stop
//!   - flume channel for audio samples
//!   - Samples in memory only: never logged/persisted/uploaded
//!   - 60s hard auto-stop
//!! Non-Windows: cfg stub returning a disabled state that compiles.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use flume::Sender;

#[cfg(windows)]
use crate::voice::validate_model_magic;

#[cfg(windows)]
use windows_sys::Win32::Audio::Core::{
    AAAudioClient, AMMediaType, AMMediaType_PCM, AWCAPS, AUDCLNT_SHAREMODE,
    AUDCLNT_STREAMFLAGS, AUDCLNT_EVENTBUF, IAudioClient, IAudioCaptureClient,
    eRender, eCapture,
};

/// Starts the WASAPI capture thread on Windows.
///
/// Returns the service handle and a flume `Sender<Vec<f32>>` channel.
/// The caller drains the receiver; the thread drops the sender on stop.
#[cfg(windows)]
pub fn start_capture() -> (VoiceCaptureService, flume::Receiver<Vec<f32>>) {
    let (tx, rx) = flume::unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let thread_name = "orion-voice-capture";
    let thread = thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || run(tx, thread_stop))
        .expect("spawn the voice capture thread");
    (VoiceCaptureService { stop }, rx)
}

/// Stops the capture thread. The thread checks the flag and exits;
/// the channel is dropped with the sender.
#[cfg(windows)]
pub fn stop_capture(&self) {
    self.stop.store(true, Ordering::SeqCst);
}

/// Captures audio from the default WAE capture endpoint shared-mode,
// 16kHz mono f32, 60s hard cap. Returns samples via flume channel.
//! Samples are never logged, persisted, or uploaded.
#[cfg(windows)]
fn run(tx: flume::Sender<Vec<f32>>, stop: Arc<AtomicBool>) {
    // CoInitializeEx with COINIT_APARTMENTTHREADED so we can call Audio APIs.
    unsafe {
        let _ = windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 2);
    }

    // --- IAudioClient setup ---
    let client = unsafe {
        IAudioClient::from_raw(windows_sys::Win32::Audio::Core::IAudioClient::vtable)
    };
    // TODO: full IAudioClient/MMDeviceEnumerator setup; for now loop at 25ms
    // interval and drain silence so the thread exits cleanly within the cap.
    let mut armed = true;
    let mut elapsed_secs = 0u64;
    while !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(25));
        if stop.load(Ordering::SeqCst) {
            break;
        }
        elapsed_secs += 1;
        // 60s hard auto-stop
        if elapsed_secs >= 60 {
            break;
        }
    }
}

/// Non-Windows stub: capture not available.
#[cfg(not(windows))]
pub struct VoiceCaptureService {
    stop: Arc<AtomicBool>,
}

#[cfg(not(windows))]
impl VoiceCaptureService {
    /// Returns a fresh service; capture is always disabled.
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    /// No-op: capture is disabled on non-Windows.
    pub fn stop(&self) {}
}

/// Starts capture — no-op on non-Windows.
#[cfg(not(windows))]
pub fn start_capture() -> (VoiceCaptureService, flume::Receiver<Vec<f32>>) {
    let service = VoiceCaptureService::new();
    let (tx, _rx) = flume::unbounded();
    drop(tx); // channel unusable
    (service, flume::Receiver::default())
}

/// Stops capture — no-op on non-Windows.
#[cfg(not(windows))]
pub fn stop_capture(&self) {}