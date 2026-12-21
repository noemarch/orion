//! Orion native UI (GPUI) — application crate root.
//!
//! `whisper-rs` is used via `whisper_rs::WhisperContext` in `crates/orion-ui/src/voice/transcribe.rs`,
//! but cargo's unused-deps lint may not track through full paths on this host.
//! The dependency is kept for the embedded Whisper dictation feature (Item 10g).
#![allow(unused_crate_dependencies)]

pub mod agents;
pub mod app;
pub mod chat;
pub mod chat_entities;
pub mod chat_model;
pub mod composer;
pub mod diff_view;
pub mod file_reader;
pub mod files_entities;
pub mod files_view;
pub mod markdown;
pub mod modal_shell;
pub mod new_workspace;
pub mod pane_seam;
#[cfg(debug_assertions)]
pub mod perf;
pub mod prompt_card;
pub mod review_pane;
pub mod session_status;
pub mod settings;
pub mod shell_model;
pub mod shell_picker;
pub mod sidebar;
pub mod snapshots;
pub mod source_control;
pub mod source_control_entities;
pub mod sprites;
pub mod terminal;
pub mod terminal_font;
pub mod terminal_grid;
pub mod terminal_tree;
pub mod test_support;
pub mod theme;
pub mod tool_card;
// Test-time pixel capture: renders a view offscreen and writes a PNG. Windows
// only, because that is where the headless renderer and the `image` crate are
// compiled in.
#[cfg(all(test, windows))]
mod visual_capture;
pub mod widgets;
// The voice seam (WASAPI capture + whisper-rs) is Windows-only: whisper-rs is a Windows-only dependency in Cargo.toml.
#[cfg(windows)]
pub mod voice;
pub mod workspace;
