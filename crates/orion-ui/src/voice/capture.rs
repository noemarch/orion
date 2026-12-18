//! WASAPI capture thread for voice dictation on Windows.
//! Follows the pattern from crates/orion-ui/src/snapshots/service.rs:
//!   - Named thread + Arc<AtomicBool> stop
//!   - flume channel for audio samples
//!   - Samples in memory only: never logged/persisted/uploaded
//!   - 60s hard auto-stop
//!
//! Non-Windows: cfg stub returning a disabled state that compiles.
//!
//! NOTE on the Windows bindings: the pinned `windows-sys` 0.59.0 has NO
//! `IAudioClient`/`IMMDevice*` interface types (its
//! `Win32::Media::Audio` module is constants/structs only — verified
//! against the 0.59.0 source tree). The COM vtables below are therefore
//! defined locally with the same layout/signatures as the `windows`
//! crate at the same 0.59.0 tag, and every actual `windows-sys` call
//! used (`CoInitializeEx`, `CoCreateInstance`, `CoTaskMemFree`,
//! `CoUninitialize`, and the constants) is taken from that pinned
//! version's `Win32::System::Com` / `Win32::Media::Audio` modules.
//! Audio samples are memory-only: they are never logged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::thread;
#[cfg(windows)]
use std::time::{Duration, Instant};

/// The service handle: the capture thread is stopped through it.
pub struct VoiceCaptureService {
    stop: Arc<AtomicBool>,
}

impl VoiceCaptureService {
    /// Returns a fresh service with its own stop flag.
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Stops the capture thread. The thread checks the flag and exits;
    /// the channel is dropped with the sender.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Alias for [`VoiceCaptureService::stop`].
    pub fn stop_capture(&self) {
        self.stop();
    }
}

impl Default for VoiceCaptureService {
    fn default() -> Self {
        Self::new()
    }
}

/// Starts the WASAPI capture thread on Windows.
///
/// Returns the service handle and a flume receiver. The caller drains
/// the receiver; the thread drops the sender on stop. Chunks are mono
/// f32 samples at [`crate::voice::TARGET_SAMPLE_RATE`] Hz.
#[cfg(windows)]
pub fn start_capture() -> (VoiceCaptureService, flume::Receiver<Vec<f32>>) {
    let (tx, rx) = flume::unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    thread::Builder::new()
        .name("orion-voice-capture".to_string())
        .spawn(move || run(tx, thread_stop))
        .expect("spawn the voice capture thread");
    (VoiceCaptureService { stop }, rx)
}

/// Non-Windows stub: capture not available; the returned receiver is
/// disconnected because its sender is dropped immediately.
#[cfg(not(windows))]
pub fn start_capture() -> (VoiceCaptureService, flume::Receiver<Vec<f32>>) {
    let service = VoiceCaptureService::new();
    let (tx, rx) = flume::unbounded();
    drop(tx); // channel unusable: the receiver sees a closed channel
    (service, rx)
}

/// Decoded capture format (from the device mix format).
#[cfg(windows)]
#[derive(Clone, Copy)]
struct CaptureFormat {
    /// Effective wave format tag (`WAVE_FORMAT_PCM` or
    /// `WAVE_FORMAT_IEEE_FLOAT`, resolved through
    /// `WAVE_FORMAT_EXTENSIBLE` subformats).
    tag: u32,
    /// Container bits per sample (the stride used to walk packets).
    bits_per_sample: u16,
    channels: usize,
    sample_rate: u32,
}

#[cfg(windows)]
impl CaptureFormat {
    /// Bytes per sample frame (one sample from every channel).
    fn frame_bytes(&self) -> usize {
        (usize::from(self.bits_per_sample.max(1) / 8)).max(1) * self.channels.max(1)
    }
}

/// `WAVE_FORMAT_EXTENSIBLE` tag (0xFFFE).
#[cfg(windows)]
const WAVE_FORMAT_EXTENSIBLE: u32 = 0xFFFE;

#[cfg(windows)]
impl CaptureFormat {
    /// # Safety
    /// `mix_ptr` must point to a valid `WAVEFORMATEX` (as returned by
    /// `IAudioClient::GetMixFormat`).
    unsafe fn from_mix_format(
        mix_ptr: *const windows_sys::Win32::Media::Audio::WAVEFORMATEX,
    ) -> Self {
        use windows_sys::Win32::Media::Audio::WAVEFORMATEX;
        // WAVEFORMATEX is packed in windows-sys; read it unaligned.
        let fmt: WAVEFORMATEX = unsafe { std::ptr::read_unaligned(mix_ptr) };
        let mut tag = u32::from(fmt.wFormatTag);
        if tag == WAVE_FORMAT_EXTENSIBLE && fmt.cbSize >= 22 {
            // WAVEFORMATEXTENSIBLE: wValidBitsPerSample at offset 18,
            // SubFormat GUID at offset 24. Its data1 distinguishes
            // KSDATAFORMAT_SUBTYPE_PCM (1) from IEEE float (3).
            let sub_format_data1: u32 = unsafe {
                (mix_ptr as *const u8)
                    .add(24)
                    .cast::<u32>()
                    .read_unaligned()
            };
            if sub_format_data1 == 1 || sub_format_data1 == 3 {
                tag = sub_format_data1;
            }
        }
        Self {
            tag,
            bits_per_sample: fmt.wBitsPerSample,
            channels: usize::from(fmt.nChannels).max(1),
            sample_rate: fmt.nSamplesPerSec,
        }
    }
}

/// Converts one interleaved capture packet to mono f32 samples in
/// [-1.0, 1.0] at the packet's own sample rate. Unsupported encodings
/// yield an empty vector. Pure byte conversion: samples are never
/// logged.
fn packet_to_mono(data: &[u8], tag: u32, bits_per_sample: u16, channels: usize) -> Vec<f32> {
    // WAVE_FORMAT_PCM / WAVE_FORMAT_IEEE_FLOAT values (windows-sys
    // `Win32::Media::Audio::WAVE_FORMAT_PCM` = 1 and
    // `Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT` = 3 in 0.59.0),
    // kept local so this pure conversion also builds off Windows.
    const WAVE_FORMAT_PCM: u32 = 1;
    const WAVE_FORMAT_IEEE_FLOAT: u32 = 3;

    let channels = channels.max(1);
    let bytes_per_sample = usize::from(bits_per_sample / 8);
    if bytes_per_sample == 0 {
        return Vec::new();
    }
    let frame_bytes = bytes_per_sample * channels;
    let frames = data.len() / frame_bytes;

    let mut interleaved = Vec::with_capacity(frames * channels);
    for frame in data[..frames * frame_bytes].chunks_exact(frame_bytes) {
        for sample in frame.chunks_exact(bytes_per_sample) {
            let value = if tag == WAVE_FORMAT_IEEE_FLOAT {
                match bytes_per_sample {
                    4 => f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]),
                    8 => f64::from_le_bytes([
                        sample[0], sample[1], sample[2], sample[3], sample[4], sample[5],
                        sample[6], sample[7],
                    ]) as f32,
                    _ => return Vec::new(),
                }
            } else if tag == WAVE_FORMAT_PCM {
                match bytes_per_sample {
                    1 => (f32::from(sample[0]) - 128.0) / 128.0,
                    2 => f32::from(i16::from_le_bytes([sample[0], sample[1]])) / 32768.0,
                    3 => {
                        let v = i32::from(sample[0])
                            | (i32::from(sample[1]) << 8)
                            | (i32::from(sample[2]) << 16);
                        let v = if v & 0x0080_0000 != 0 {
                            v - 0x0100_0000
                        } else {
                            v
                        };
                        v as f32 / 8388608.0
                    }
                    4 => {
                        i32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]) as f32
                            / 2147483648.0
                    }
                    _ => return Vec::new(),
                }
            } else {
                return Vec::new();
            };
            interleaved.push(value);
        }
    }
    crate::voice::downmix_to_mono(&interleaved, channels)
}

// ---------------------------------------------------------------------
// Local COM vtables (see the module note: windows-sys 0.59.0 defines
// none of these interfaces). Layouts and signatures match the
// `windows` crate at tag 0.59.0. Unused slots are `usize` placeholders
// so the offsets of the slots we call stay exact.
// ---------------------------------------------------------------------

#[cfg(windows)]
use windows_sys::core::{GUID, HRESULT};
#[cfg(windows)]
use windows_sys::Win32::Media::Audio::WAVEFORMATEX;

#[cfg(windows)]
#[repr(C)]
struct IUnknownVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[cfg(windows)]
#[repr(C)]
struct IMMDeviceEnumeratorVtbl {
    base__: IUnknownVtbl,
    enum_audio_endpoints: usize,
    get_default_audio_endpoint:
        unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> HRESULT,
    get_device: usize,
    register_endpoint_notification_callback: usize,
    unregister_endpoint_notification_callback: usize,
}

#[cfg(windows)]
#[repr(C)]
struct IMMDeviceVtbl {
    base__: IUnknownVtbl,
    activate: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        u32,
        *const c_void,
        *mut *mut c_void,
    ) -> HRESULT,
    open_property_store: usize,
    get_id: usize,
    get_state: usize,
}

#[cfg(windows)]
#[repr(C)]
struct IAudioClientVtbl {
    base__: IUnknownVtbl,
    initialize: unsafe extern "system" fn(
        *mut c_void,
        i32,
        u32,
        i64,
        i64,
        *const WAVEFORMATEX,
        *const GUID,
    ) -> HRESULT,
    get_buffer_size: usize,
    get_stream_latency: usize,
    get_current_padding: usize,
    is_format_supported: usize,
    get_mix_format: unsafe extern "system" fn(*mut c_void, *mut *mut WAVEFORMATEX) -> HRESULT,
    get_device_period: usize,
    start: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    stop: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    reset: usize,
    set_event_handle: usize,
    get_service: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
}

#[cfg(windows)]
#[repr(C)]
struct IAudioCaptureClientVtbl {
    base__: IUnknownVtbl,
    get_buffer: unsafe extern "system" fn(
        *mut c_void,
        *mut *mut u8,
        *mut u32,
        *mut u32,
        *mut u64,
        *mut u64,
    ) -> HRESULT,
    release_buffer: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    get_next_packet_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
}

/// IID_IMMDeviceEnumerator.
#[cfg(windows)]
const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
/// IID_IAudioClient.
#[cfg(windows)]
const IID_IAUDIO_CLIENT: GUID = GUID::from_u128(0x1cb9ad4c_dbfa_4c32_b178_c2f568a703b2);
/// IID_IAudioCaptureClient.
#[cfg(windows)]
const IID_IAUDIO_CAPTURE_CLIENT: GUID = GUID::from_u128(0xc8adbd64_e71e_48a0_a4de_185c395cd317);

/// # Safety
/// `this` must be a live COM object whose first field is a vtable of
/// type `T` (every interface here starts with the `IUnknown` slots).
#[cfg(windows)]
unsafe fn vtable<'a, T>(this: *mut c_void) -> &'a T {
    unsafe { &**(this as *const *const T) }
}

/// Calls `IUnknown::Release` on a COM pointer, if non-null.
///
/// # Safety
/// `this` must be null or a live COM interface pointer owned by the
/// caller (exactly one release per acquired reference).
#[cfg(windows)]
unsafe fn release_com(this: *mut c_void) {
    if !this.is_null() {
        let vt = unsafe { vtable::<IUnknownVtbl>(this) };
        unsafe {
            (vt.release)(this);
        }
    }
}

/// Captures from the default capture endpoint in shared mode
/// (`AUDCLNT_SHAREMODE_SHARED`, device mix format with PCM
/// auto-conversion), sending mono 16 kHz f32 chunks on the channel.
/// Honours the stop flag and the 60 s hard cap; every COM reference
/// is released and COM is uninitialized on exit. Samples are never
/// logged, persisted, or uploaded.
#[cfg(windows)]
fn run(tx: flume::Sender<Vec<f32>>, stop: Arc<AtomicBool>) {
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };

    let deadline = Instant::now() + Duration::from_secs(crate::voice::MAX_RECORDING_SECS);

    // COINIT_APARTMENTTHREADED so we can call the audio APIs.
    let hr = unsafe {
        CoInitializeEx(
            std::ptr::null(),
            u32::try_from(COINIT_APARTMENTTHREADED).unwrap_or(2),
        )
    };
    if hr < 0 {
        // Includes RPC_E_CHANGED_MODE: do not touch COM further and do
        // not call CoUninitialize (initialization did not succeed).
        return;
    }

    unsafe {
        run_capture(&tx, &stop, deadline);
    }
    unsafe {
        CoUninitialize();
    }
}

/// # Safety
/// Must be called from a thread that has successfully called
/// `CoInitializeEx` and has not yet called `CoUninitialize`.
#[cfg(windows)]
unsafe fn run_capture(tx: &flume::Sender<Vec<f32>>, stop: &AtomicBool, deadline: Instant) {
    use windows_sys::Win32::Media::Audio::{
        eCapture, eConsole, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    };
    use windows_sys::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

    // --- MMDeviceEnumerator -> default capture endpoint ---
    let mut enumerator: *mut c_void = std::ptr::null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &MMDeviceEnumerator,
            std::ptr::null_mut(),
            CLSCTX_ALL,
            &IID_IMM_DEVICE_ENUMERATOR,
            &mut enumerator,
        )
    };
    if hr < 0 || enumerator.is_null() {
        return;
    }

    let mut device: *mut c_void = std::ptr::null_mut();
    let hr = unsafe {
        let vt = vtable::<IMMDeviceEnumeratorVtbl>(enumerator);
        (vt.get_default_audio_endpoint)(enumerator, eCapture, eConsole, &mut device)
    };
    unsafe {
        release_com(enumerator);
    }
    if hr < 0 || device.is_null() {
        return;
    }

    // --- IMMDevice::Activate -> IAudioClient ---
    let mut client: *mut c_void = std::ptr::null_mut();
    let hr = unsafe {
        let vt = vtable::<IMMDeviceVtbl>(device);
        (vt.activate)(
            device,
            &IID_IAUDIO_CLIENT,
            CLSCTX_ALL,
            std::ptr::null(),
            &mut client,
        )
    };
    unsafe {
        release_com(device);
    }
    if hr < 0 || client.is_null() {
        return;
    }

    // --- IAudioClient setup: mix format, Initialize (shared), service ---
    let mut mix_ptr: *mut WAVEFORMATEX = std::ptr::null_mut();
    let hr = unsafe {
        let vt = vtable::<IAudioClientVtbl>(client);
        (vt.get_mix_format)(client, &mut mix_ptr)
    };
    if hr < 0 || mix_ptr.is_null() {
        unsafe {
            release_com(client);
        }
        return;
    }
    let format = unsafe { CaptureFormat::from_mix_format(mix_ptr) };

    let hr = unsafe {
        let vt = vtable::<IAudioClientVtbl>(client);
        (vt.initialize)(
            client,
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            0,
            0,
            mix_ptr,
            std::ptr::null(),
        )
    };
    // The mix format is CoTaskMem-allocated and no longer needed.
    unsafe {
        CoTaskMemFree(mix_ptr.cast::<c_void>());
    }
    if hr < 0 {
        unsafe {
            release_com(client);
        }
        return;
    }

    let mut capture: *mut c_void = std::ptr::null_mut();
    let hr = unsafe {
        let vt = vtable::<IAudioClientVtbl>(client);
        (vt.get_service)(client, &IID_IAUDIO_CAPTURE_CLIENT, &mut capture)
    };
    if hr < 0 || capture.is_null() {
        unsafe {
            release_com(client);
        }
        return;
    }

    // --- Start, then drain packets until stop / deadline ---
    let hr = unsafe {
        let vt = vtable::<IAudioClientVtbl>(client);
        (vt.start)(client)
    };
    if hr < 0 {
        unsafe {
            release_com(capture);
            release_com(client);
        }
        return;
    }

    let capture_vt = unsafe { vtable::<IAudioCaptureClientVtbl>(capture) };
    let flags_silent = u32::try_from(AUDCLNT_BUFFERFLAGS_SILENT).unwrap_or(2);

    'capture: while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
        let mut packet_frames: u32 = 0;
        let hr = unsafe { (capture_vt.get_next_packet_size)(capture, &mut packet_frames) };
        if hr < 0 || packet_frames == 0 {
            thread::sleep(Duration::from_millis(10));
            continue;
        }

        let mut data: *mut u8 = std::ptr::null_mut();
        let mut frames: u32 = 0;
        let mut flags: u32 = 0;
        let mut device_pos: u64 = 0;
        let mut qpc_pos: u64 = 0;
        let hr = unsafe {
            (capture_vt.get_buffer)(
                capture,
                &mut data,
                &mut frames,
                &mut flags,
                &mut device_pos,
                &mut qpc_pos,
            )
        };
        if hr < 0 {
            break;
        }

        // Copy the packet out first; the buffer is released before we
        // send anything downstream.
        let mono = if flags & flags_silent != 0 || data.is_null() {
            // Silent/discarded packet: emit silence for its frames.
            vec![0.0f32; frames as usize]
        } else {
            let byte_len = frames as usize * format.frame_bytes();
            let bytes = unsafe { std::slice::from_raw_parts(data, byte_len) };
            packet_to_mono(bytes, format.tag, format.bits_per_sample, format.channels)
        };

        let hr = unsafe { (capture_vt.release_buffer)(capture, frames) };
        if hr < 0 {
            break;
        }

        let chunk =
            if format.sample_rate == crate::voice::TARGET_SAMPLE_RATE || format.sample_rate == 0 {
                mono
            } else {
                crate::voice::resample_linear(
                    &mono,
                    format.sample_rate,
                    crate::voice::TARGET_SAMPLE_RATE,
                )
            };
        if !chunk.is_empty() && tx.send(chunk).is_err() {
            // Receiver dropped: the caller is gone, stop capturing.
            break 'capture;
        }
    }

    unsafe {
        let vt = vtable::<IAudioClientVtbl>(client);
        let _ = (vt.stop)(client);
        release_com(capture);
        release_com(client);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAVE_FORMAT_PCM: u32 = 1;
    const WAVE_FORMAT_IEEE_FLOAT: u32 = 3;

    #[test]
    fn pcm16_stereo_packet_downmixes_to_mono() {
        // One stereo frame: (0.5, -0.5) as i16 samples.
        let mut data = Vec::new();
        data.extend_from_slice(&16384i16.to_le_bytes());
        data.extend_from_slice(&(-16384i16).to_le_bytes());
        let mono = packet_to_mono(&data, WAVE_FORMAT_PCM, 16, 2);
        assert_eq!(mono.len(), 1);
        assert!(mono[0].abs() < 1e-6);
    }

    #[test]
    fn float_mono_packet_passes_through() {
        let data: Vec<u8> = [0.25f32, -0.75f32]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let mono = packet_to_mono(&data, WAVE_FORMAT_IEEE_FLOAT, 32, 1);
        assert_eq!(mono, vec![0.25, -0.75]);
    }

    #[test]
    fn unsupported_encoding_yields_empty() {
        assert!(packet_to_mono(&[0u8; 8], 0x1234, 16, 1).is_empty());
    }
}
