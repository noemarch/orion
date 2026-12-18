//! Whisper transcription seam for voice dictation.

use std::sync::{Arc, Mutex, OnceLock};

use whisper_rs::{FullParams, SamplingStrategy};

use crate::voice::{downmix_to_mono, pcm16_to_f32, resample_linear, validate_model_file};

/// Lazy-initialised Whisper context. `None` until `load_model` succeeds.
///
/// The pinned whisper-rs 0.16 `WhisperContext` already shares its inner
/// C context behind an internal `Arc`; we store our own `Arc` around it
/// so `transcribe_bytes` can clone the handle out of the mutex and run
/// inference without holding the lock across a transcription.
pub static WHISPER_CONTEXT: OnceLock<Mutex<Option<Arc<whisper_rs::WhisperContext>>>> =
    OnceLock::new();

/// Load the Whisper model from the given path.
/// Returns `true` on success, `false` if the model file is invalid or missing.
///
/// Validates the file first (`validate_model_file`: minimum size
/// [`crate::voice::MIN_MODEL_BYTES`] plus the ggml/GGUF magic), then
/// builds the context with
/// `whisper_rs::WhisperContext::new_with_params(path, WhisperContextParameters::default())`
/// (0.16 has no `WhisperContext::new`).
pub fn load_model(path: &std::path::Path) -> bool {
    if validate_model_file(path).is_err() {
        return false;
    }
    let ctx = match whisper_rs::WhisperContext::new_with_params(
        path,
        whisper_rs::WhisperContextParameters::default(),
    ) {
        Ok(ctx) => Arc::new(ctx),
        Err(_) => return false,
    };
    let cell = WHISPER_CONTEXT.get_or_init(|| Mutex::new(None));
    let Ok(mut guard) = cell.lock() else {
        return false;
    };
    *guard = Some(ctx);
    true
}

/// Transcribe the given f32 audio slice (mono, 16kHz expected).
/// Returns the detected text, or an empty string if no context is loaded,
/// the input is empty, or inference fails — the seam stays testable
/// without a model.
pub fn transcribe_bytes(samples: &[f32]) -> String {
    if samples.is_empty() {
        return String::new();
    }
    let Some(cell) = WHISPER_CONTEXT.get() else {
        return String::new();
    };
    // Clone the handle out, then drop the lock before running inference.
    let ctx = {
        let Ok(guard) = cell.lock() else {
            return String::new();
        };
        guard.clone()
    };
    let Some(ctx) = ctx else {
        return String::new();
    };
    let mut state = match ctx.create_state() {
        Ok(state) => state,
        Err(_) => return String::new(),
    };
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    // Auto-detect the language; keep whisper.cpp quiet on stdout.
    params.set_language(None);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_token_timestamps(false);
    if state.full(params, samples).is_err() {
        return String::new();
    }
    let mut text = String::new();
    for i in 0..state.full_n_segments() {
        if let Some(segment) = state.get_segment(i) {
            if let Ok(part) = segment.to_str_lossy() {
                text.push_str(&part);
            }
        }
    }
    text.trim().to_string()
}

/// Convenience: transcribe a raw i16 PCM buffer (interleaved, any channels).
/// Converts i16 to f32 first, then downmixes to mono and resamples to
/// 16kHz, then calls `transcribe_bytes`.
pub fn transcribe_pcm16(samples: &[i16], channels: usize) -> String {
    let f32_samples = pcm16_to_f32(samples);
    let mono = downmix_to_mono(&f32_samples, channels);
    let resampled = resample_linear(&mono, 48_000, 16_000);
    transcribe_bytes(&resampled)
}

// Runtime flag: when `true`, the full whisper-rs pipeline is active.
// Toggled by `load_model` succeeding; when `false`, `transcribe_bytes` returns "".
pub fn is_whisper_runtime_active() -> bool {
    WHISPER_CONTEXT
        .get()
        .and_then(|cell| cell.lock().ok().map(|guard| guard.is_some()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::validate_model_magic;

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
    fn transcribe_bytes_without_a_model_returns_empty() {
        // No test loads a model, so the seam must stay empty-string safe.
        assert_eq!(transcribe_bytes(&[0.0; 16_000]), "");
    }

    #[test]
    fn transcribe_pcm16_identity() {
        // Empty input yields empty output (no model loaded).
        let result = transcribe_pcm16(&[], 1);
        assert_eq!(result, "");
    }

    #[test]
    fn transcribe_pcm16_stereo_without_a_model_returns_empty() {
        let result = transcribe_pcm16(&[1000, -1000, 2000, -2000], 2);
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
