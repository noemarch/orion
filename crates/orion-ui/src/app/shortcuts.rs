//! Shell shortcut registration: shipped defaults, saved keybinding rules, and
//! the command ids they name.

use gpui_kit::{App, KeyBinding};
use serde_json::{json, Value};

use crate::sidebar::FocusSidebarSearch;

use super::{NextLens, PreviousLens, ToggleReviewColumn, ToggleSidebar};

pub fn register_search_shortcuts(cx: &mut App) {
    bind_search_keys(cx, &[]);
}

/// The shell shortcuts' shipped defaults, on the search registration pattern:
/// bound once at startup, then any saved rule naming the command replaces
/// them (see `register_saved_shortcuts`).
pub fn register_shell_shortcuts(cx: &mut App) {
    bind_shell_keys(cx, &[]);
}

/// The saved keybinding rules on top of the defaults. A rule naming a command
/// replaces its default keys; commands with no rule keep their defaults (and
/// are bound again here, as search always was).
pub fn register_saved_shortcuts(cx: &mut App, document: &Value) {
    let rules = document
        .get("keybindings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    bind_search_keys(cx, &rules);
    bind_shell_keys(cx, &rules);
}

/// The command id the search shortcut rules name.
pub const FOCUS_SEARCH_COMMAND: &str = "sidebar.focusSearch";

/// The keys the search command is bound to when nothing overrode it.
pub const DEFAULT_SEARCH_KEYS: [&str; 2] = ["/", "ctrl-k"];

/// The command ids the shell shortcut rules name.
pub const NEXT_LENS_COMMAND: &str = "shell.nextLens";
pub const PREVIOUS_LENS_COMMAND: &str = "shell.previousLens";
pub const TOGGLE_REVIEW_COLUMN_COMMAND: &str = "shell.toggleReviewColumn";
pub const TOGGLE_SIDEBAR_COMMAND: &str = "shell.toggleSidebar";

/// The keys each shell command is bound to when nothing overrode it. Lens
/// cycling follows the browser tab chords; the toggles follow the usual
/// primary/secondary sidebar chords. None collides with search (`/`, Ctrl+K).
pub const DEFAULT_NEXT_LENS_KEYS: [&str; 1] = ["ctrl-tab"];
pub const DEFAULT_PREVIOUS_LENS_KEYS: [&str; 1] = ["ctrl-shift-tab"];
pub const DEFAULT_TOGGLE_REVIEW_COLUMN_KEYS: [&str; 1] = ["ctrl-alt-b"];
pub const DEFAULT_TOGGLE_SIDEBAR_KEYS: [&str; 1] = ["ctrl-b"];

/// Parse the settings field's comma-separated keys: trimmed, non-empty,
/// de-duplicated, and capped so a pasted novel cannot flood the keymap.
pub fn parse_search_keys(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for key in text.split(',').map(str::trim).filter(|key| !key.is_empty()) {
        if !keys.iter().any(|kept| kept == key) {
            keys.push(key.to_string());
        }
        if keys.len() == MAX_SEARCH_KEYS {
            break;
        }
    }
    keys
}

const MAX_SEARCH_KEYS: usize = 8;

/// The saved search keys, or the defaults when nothing overrode them.
pub fn saved_search_keys(document: &Value) -> Vec<String> {
    saved_keys_for_command(document, FOCUS_SEARCH_COMMAND, &DEFAULT_SEARCH_KEYS)
}

/// The saved keys naming `command`, or `defaults` when no rule overrode them:
/// the one resolution every shortcut command shares.
pub fn saved_keys_for_command(document: &Value, command: &str, defaults: &[&str]) -> Vec<String> {
    let rules: Vec<&Value> = document
        .get("keybindings")
        .and_then(Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .filter(|rule| rule.get("command").and_then(Value::as_str) == Some(command))
                .collect()
        })
        .unwrap_or_default();
    if rules.is_empty() {
        return defaults.iter().map(|key| key.to_string()).collect();
    }
    rules
        .iter()
        .filter_map(|rule| rule.get("key").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

fn bind_search_keys(cx: &mut App, rules: &[Value]) {
    for key in saved_search_keys(&json!({ "keybindings": rules })) {
        // `KeyBinding` keeps its key for the process lifetime, and this runs
        // once at startup with at most a handful of short keys.
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, FocusSidebarSearch, None)]);
    }
}

fn bind_shell_keys(cx: &mut App, rules: &[Value]) {
    let document = json!({ "keybindings": rules });
    // `KeyBinding` keeps its key for the process lifetime, and this runs
    // once at startup with at most a handful of short keys.
    for key in saved_keys_for_command(&document, NEXT_LENS_COMMAND, &DEFAULT_NEXT_LENS_KEYS) {
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, NextLens, None)]);
    }
    for key in saved_keys_for_command(
        &document,
        PREVIOUS_LENS_COMMAND,
        &DEFAULT_PREVIOUS_LENS_KEYS,
    ) {
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, PreviousLens, None)]);
    }
    for key in saved_keys_for_command(
        &document,
        TOGGLE_REVIEW_COLUMN_COMMAND,
        &DEFAULT_TOGGLE_REVIEW_COLUMN_KEYS,
    ) {
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, ToggleReviewColumn, None)]);
    }
    for key in saved_keys_for_command(
        &document,
        TOGGLE_SIDEBAR_COMMAND,
        &DEFAULT_TOGGLE_SIDEBAR_KEYS,
    ) {
        let key: &'static str = Box::leak(key.into_boxed_str());
        cx.bind_keys([KeyBinding::new(key, ToggleSidebar, None)]);
    }
}
