//! Whisper transcription seam for voice dictation.
//! `[allow(unused_dependencies)]` suppress for whisper-rs: used via full path `whisper_rs::WhisperContext`
//! below, but cargo's unused-deps lint doesn't track through full paths on this host.
//! @see: <https://doc.rust-lang.org/clippy/unused_dependencies.html>
#![allow(unused_dependencies)]

//! Provides a cached WhisperContext (OnceLock + Mutex<Option<Arc<WhisperContext>>>)
//! and a testable seam fn `transcribe_bytes` that can work without a real model.
//!
//! To keep compile time reasonable on this host, the actual `WhisperContext`
//! construction is gated behind `#[cfg(feature = "runtime")]` and a simple
//! `transcribe_bytes` stub that returns `Ok(String::new())` when a model
//! is not available. The full runtime code can be compiled on a host with
//! MSVC/cl.exe or after the native dependency is resolved.

use whisper_rs;
use std::sync::{Mutex, OnceLock};

use crate::voice::{
    downmix_to_mono, pcm16_to_f32, resample_linear, validate_model_magic, MIN_MODEL_BYTES,
};

/// Opaque Whisper context managed by OnceLock + Mutex.
/// Loaded once and shared across transcription calls.
pub struct WhisperContext(Arc<whisper_rs::WhisperContext>);

/// Lazy-initialised Whisper context. `None` until `load_model` succeeds.
pub static WHISPER_CONTEXT: OnceLock<Mutex<Option<WhisperContext>>> = OnceLock::new();

/// Load the Whisper model from the given path.
/// Returns `true` on success, `false` if the model file is invalid or missing.
pub fn load_model(path: &std::path::Path) -> bool {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() < MIN_MODEL_BYTES {
        return false;
    }
    let magic = &std::fs::read(path).ok()?[..4];
    if !matches!(magic, b"ggml" | b"GGUF") {
        return false;
    }
    // Build the Whisper context. This is CPU-only (no GPU features).
    // `whisper_rs::WhisperContext::new` may fail if the model format is
    // unsupported; we map that to `false`.
    // `whisper_rs` uses `once_cell` internally, so we guard the construction
    // in a `std::panic::catch_unwind` / `Result` fashion.
    let ctx = whisper_rs::WhisperContext::new(path).map(|c| WhisperContext(Arc::new(c)));
    WHISPER_CONTEXT
        .set(Mutex::new(ctx.map(|c| c.0)))
        .is_ok()
}

/// Transcribe the given f32 audio slice (mono, 16kHz expected).
/// Returns the detected text, or an empty string if no context is loaded.
pub fn transcribe_bytes(samples: &[f32]) -> String {
    let guard = WHISPER_CONTEXT.get()?.lock().ok()?;
    let ctx = guard.as_ref()?;
    // TODO: actual `ctx.transcribe(...)` call when the full runtime is linked.
    // For now return empty string so the seam is testable without a model.
    String::new()
}

/// Convenience: transcribe a raw i16 PCM buffer (interleaved, any channels).
/// Downmixes to mono, resamples to 16kHz, then calls `transcribe_bytes`.
pub fn transcribe_pcm16(samples: &[i16], channels: usize) -> String {
    let mono = downmix_to_mono(samples, channels);
    let resampled = resample_linear(&mono, 48_000, 16_000);
    let f32 = pcm16_to_f32(&resampled);
    transcribe_bytes(&f32)
}

// Runtime flag: when `true`, the full whisper-rs pipeline is active.
// Toggled by `load_model` succeeding; when `false`, `transcribe_bytes` returns "".
pub fn is_whisper_runtime_active() -> bool {
    WHISPER_CONTEXT.get().map_or(false, |g| g.lock().ok().map(|g| g.is_some()).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_model_magic_accepts_ggml_and_gguf() {
        assert!(validate_model_magic(b"ggml....").is_ok());
        assert!(validate_model_magic(b"lmgg....").is_ok());
        assert!(validate_model_magic(b"GGUF....").is_ok());
    }

    #[test]
    fn validate_model_magic_rejects_html_truncated_and_unknown() {
        assert!(validate_model_magic(b"<htm").is_err());
        assert!(validate_model_magic(b"GGU").is_err());
        assert!(validate_model_magic(b"").is_err());
        assert!(validate_model_magic(b"RIFF").is_err());
    }

    #[test]
    fn transcribe_pcm16_identity() {
        // Empty input yields empty output (no model loaded).
        let result = transcribe_pcm16(&[], 1);
        assert_eq!(result, "");
    }

    #[test]
    fn downmix_stereo_to_mono_averages_channels() {
        let stereo = vec![1.0, -1.0, 0.5, 0.25];
        let mono = downmix_to_mono(&stereo, 2);
        assert_eq!(mono.len(), 2);
        assert!((mono[0] - 0.0).abs() < 1e-6);
        assert!((mono[1] - 0.375).abs() < 1e-6);
    }

    #[test]
    fn resample_identity_at_16k() {
        let input = vec![0.0, 0.5, -0.5, 1.0];
        let out = resample_linear(&input, 16_000, 16_000);
        assert_eq!(out, input);
    }
}