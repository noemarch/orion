//! Settings modal (P4): Appearance (dark/light), Density (comfortable/
//! compact), and Key bar extras computed from a saved `Preferences` shape.
//!
//! Persisted via `PUT /api/preferences` with the web client's wire names
//! (`theme`, `density`, `keyBarExtras` — see `src/lib/settings.ts`
//! `DEFAULT_SETTINGS` and `src/lib/keys.ts` `KeyBarExtra`/`KEY_BAR_EXTRAS`)
//! through the in-process `Runtime::http` seam. Escape closes the modal.
//!
//! Palettes beyond Quiet Slate, quick replies, and language remain out of
//! scope. The covered groups match the web defaults (dark, comfortable,
//! `["alt"]`, alerts on, input alerts on, done alerts long).

use crate::modal_shell::ModalShell;
use crate::shell_model::{
    WindowGeometry, SIDEBAR_WIDTH_MAX_PX, SIDEBAR_WIDTH_MIN_PX, SIDEBAR_WIDTH_WIDE_PX,
};
use crate::theme::{Density, Theme, ThemeMode, TOUCH_TARGET_PX};
use crate::widgets::{EmptyState, ListRow};
use gpui_kit::assets::IconName;
use gpui_kit::base::component_traits::Disableable;
use gpui_kit::base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::component::Sizable;
use gpui_kit::*;
use gpui_kit::{div, px, Context, FocusHandle, Render, Styled, Window};
use orion_core::runtime::Runtime;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// Key-bar extras in `KEY_BAR_EXTRAS` order (`src/lib/keys.ts`); each pair is
/// one choice on the web side. `alt` is the sticky modifier button,
/// `shift-tab` is BackTab, `home-end`/`page-up-down` are pairs, the rest are
/// single chords/characters.
pub const KEY_BAR_EXTRAS: &[&str] = &[
    "alt",
    "shift-tab",
    "home-end",
    "page-up-down",
    "ctrl-d",
    "ctrl-z",
    "pipe",
    "tilde",
    "slash",
];

const UI_SIZE_CHOICES: [(Option<u8>, &str); 6] = [
    (None, "Auto"),
    (Some(12), "12"),
    (Some(14), "14"),
    (Some(16), "16"),
    (Some(18), "18"),
    (Some(20), "20"),
];

fn ui_size_key(size: Option<u8>) -> SharedString {
    match size {
        None => "auto".into(),
        Some(value) => value.to_string().into(),
    }
}

fn ui_size_from_key(key: &str) -> Option<u8> {
    if key == "auto" {
        None
    } else {
        key.parse().ok()
    }
}

// The wire accepts 11..=20, so a stored value outside the standard choices
// needs its own option or the dropdown would render with nothing selected.
fn ui_size_options(current: Option<u8>) -> Vec<(SharedString, SharedString)> {
    let mut options: Vec<(SharedString, SharedString)> = UI_SIZE_CHOICES
        .iter()
        .map(|(size, label)| {
            let text = match size {
                None => (*label).to_string(),
                Some(value) => format!("{value} px"),
            };
            (ui_size_key(*size), text.into())
        })
        .collect();
    if let Some(value) = current {
        if (11..=20).contains(&value)
            && !UI_SIZE_CHOICES.iter().any(|(size, _)| *size == Some(value))
        {
            options.push((value.to_string().into(), format!("{value} px").into()));
        }
    }
    options
}

pub const SHELL_WIRE_KINDS: &[&str] = &["powershell", "pwsh", "bash", "cmd", "zsh"];

#[cfg(windows)]
const DEFAULT_SHELL: &str = "powershell";
#[cfg(target_os = "macos")]
const DEFAULT_SHELL: &str = "zsh";
#[cfg(all(not(windows), not(target_os = "macos")))]
const DEFAULT_SHELL: &str = "bash";

fn about_text() -> String {
    format!(
        "Orion v{} · wire protocol {}",
        env!("CARGO_PKG_VERSION"),
        orion_core::runtime::PROTOCOL_VERSION
    )
}

/// The About page's update-status line, derived from one cached
/// `GET /api/orion/update` answer. An error reaches the screen only when it
/// is one of the engine's sanitized taxonomy strings; anything else — a
/// future engine bug, a raw message — collapses to a generic failure so no
/// raw error text or URL is ever shown.
fn update_status_text(body: &Value) -> String {
    if body.get("pending").and_then(Value::as_bool) == Some(true) {
        return "Checking for updates…".to_string();
    }
    if let Some(error) = body
        .get("error")
        .and_then(Value::as_str)
        .filter(|error| !error.is_empty())
    {
        return if orion_core::engine::update::is_known_error(error) {
            format!("Check failed: {error}")
        } else {
            "Check failed: unknown error".to_string()
        };
    }
    if body.get("update_available").and_then(Value::as_bool) == Some(true) {
        return match body.get("latest_version").and_then(Value::as_str) {
            Some(version) if !version.is_empty() => format!("Update available: {version}"),
            _ => "Update available: a new version is available".to_string(),
        };
    }
    if let Some(checked_at) = body
        .get("checked_at")
        .and_then(Value::as_str)
        .filter(|stamp| !stamp.is_empty())
    {
        return format!("Up to date (checked {checked_at})");
    }
    "Not checked yet".to_string()
}

/// Re-reads the cached update answer into the store. `GET` never fetches on
/// the engine side, so this is safe to run whenever the modal attaches.
fn refresh_update_status(cx: &mut App) {
    let engine = cx.global::<SettingsStore>().engine.clone();
    let Some(engine) = engine else {
        return;
    };
    let (status, body) = engine.http("GET", "/api/orion/update", &Value::Null);
    if status != 200 {
        return;
    }
    let text = update_status_text(&body);
    let (changed, view_id) = {
        let store = cx.global_mut::<SettingsStore>();
        let changed = store.update_status.as_deref() != Some(text.as_str());
        if changed {
            store.update_status = Some(text);
        }
        (changed, store.view_id)
    };
    if changed {
        if let Some(view_id) = view_id {
            cx.notify(view_id);
        }
    }
}

/// One paired device as the Devices page shows it: identity and role only,
/// never the token (the engine stores only its hash and never sends it back).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PairedDevice {
    id: String,
    label: String,
    role: String,
    created_at: String,
    last_seen_at: Option<String>,
}

fn devices_from_body(body: &Value) -> Vec<PairedDevice> {
    let Some(rows) = body.get("devices").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let id = row.get("id").and_then(Value::as_str)?;
            Some(PairedDevice {
                id: id.to_string(),
                label: row
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("Device")
                    .to_string(),
                role: row
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("drive")
                    .to_string(),
                created_at: row
                    .get("created_at")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                last_seen_at: row
                    .get("last_seen_at")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
        .collect()
}

fn device_detail_text(device: &PairedDevice) -> String {
    let last_seen = device.last_seen_at.as_deref().unwrap_or("never");
    format!("Paired {} · Last seen {last_seen}", device.created_at)
}

fn pairing_status_text(code: &str, expires_at: &str) -> String {
    format!(
        "Code {code} — enter it on the device before {expires_at}. \\
         The device chooses watch (read-only) or drive (full access) when it exchanges the code."
    )
}

/// Re-reads the paired-device list into the store. `GET /api/devices` is the
/// same route the gateway serves, reached over the runtime wire like every
/// other settings read.
fn refresh_devices(cx: &mut App) {
    let engine = cx.global::<SettingsStore>().engine.clone();
    let Some(engine) = engine else {
        return;
    };
    let (status, body) = engine.http("GET", "/api/devices", &Value::Null);
    if status != 200 {
        return;
    }
    let parsed = devices_from_body(&body);
    let (changed, view_id) = {
        let store = cx.global_mut::<SettingsStore>();
        let changed = store.devices != parsed;
        if changed {
            store.devices = parsed;
            if let Some(armed) = &store.revoke_armed {
                if !store.devices.iter().any(|device| &device.id == armed) {
                    store.revoke_armed = None;
                }
            }
        }
        (changed, store.view_id)
    };
    if changed {
        if let Some(view_id) = view_id {
            cx.notify(view_id);
        }
    }
}

/// Starts a pairing: the engine mints a 6-digit code (10-minute TTL) and the
/// page shows it with its expiry. No token exists until a device exchanges
/// the code, so nothing secret is rendered before then.
fn start_pairing(cx: &mut App) {
    let (engine, view_id) = {
        let store = cx.global::<SettingsStore>();
        (store.engine.clone(), store.view_id)
    };
    let Some(engine) = engine else {
        return;
    };
    let (status, body) = engine.http("POST", "/api/devices/pair/start", &json!({}));
    let text = if status == 200 {
        match (
            body.get("code").and_then(Value::as_str),
            body.get("expires_at").and_then(Value::as_str),
        ) {
            (Some(code), Some(expires)) => {
                let store = cx.global_mut::<SettingsStore>();
                store.pairing_code = Some(code.to_string());
                pairing_status_text(code, expires)
            }
            _ => "Pairing could not be started".to_string(),
        }
    } else {
        "Pairing could not be started".to_string()
    };
    cx.global_mut::<SettingsStore>().device_status = Some(text);
    if let Some(view_id) = view_id {
        cx.notify(view_id);
    }
}

/// Revokes one device (second, confirming click). The local list drops the
/// row only after the engine answers 204, so a failed revoke stays visible.
fn revoke_device(cx: &mut App, device_id: &str) {
    let (engine, view_id) = {
        let store = cx.global::<SettingsStore>();
        (store.engine.clone(), store.view_id)
    };
    let Some(engine) = engine else {
        return;
    };
    let (status, _) = engine.http("DELETE", &format!("/api/devices/{device_id}"), &Value::Null);
    let store = cx.global_mut::<SettingsStore>();
    if status == 204 {
        store.forget_device(device_id);
        store.device_status = Some("Device revoked".to_string());
    } else {
        store.device_status = Some("Revoke failed — the device is still paired".to_string());
    }
    if let Some(view_id) = view_id {
        cx.notify(view_id);
    }
}

/// A user-supplied shell path: trimmed, control characters dropped, capped at
/// 1024 chars. Existence is checked by the engine at launch time, not here.
fn sanitize_shell_path(value: &str) -> String {
    value
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(1024)
        .collect()
}

/// Human labels for the extras checkboxes (keyboard notation, as on the web).
fn extra_label(extra: &str) -> &str {
    match extra {
        "alt" => "Alt modifier",
        "shift-tab" => "Shift+Tab (BackTab)",
        "home-end" => "Home / End",
        "page-up-down" => "PageUp / PageDown",
        "ctrl-d" => "Ctrl+D (^D)",
        "ctrl-z" => "Ctrl+Z (^Z)",
        "pipe" => "Pipe (|)",
        "tilde" => "Tilde (~)",
        "slash" => "Slash (/)",
        other => other,
    }
}

/// Extras expressed as key-bar items. Each entry is `(extra, label, chord)`;
/// chord names are the `engine::pane::encode_key` vocabulary (`ctrl+X`,
/// arrows, `home`/`end`/`pageup`/`pagedown`/`delete`, lowercase letters) —
/// verified in `crates/orion-core/src/engine/pane.rs` (`shift+tab` is its
/// own CSI Z sequence, `ctrl+d`/`ctrl+z` are control characters, and `|`,
/// `~`, `/` are single literal characters).
fn extra_keys(extra: &str) -> &'static [(&'static str, &'static str)] {
    match extra {
        "shift-tab" => &[("⇧Tab", "shift+tab")],
        "home-end" => &[("Home", "home"), ("End", "end")],
        "page-up-down" => &[("PgUp", "pageup"), ("PgDn", "pagedown")],
        "ctrl-d" => &[("^D", "ctrl+d")],
        "ctrl-z" => &[("^Z", "ctrl+z")],
        "pipe" => &[("|", "|")],
        "tilde" => &[("~", "~")],
        "slash" => &[("/", "/")],
        _ => &[],
    }
}

fn extra_description(extra: &str) -> String {
    if extra == "alt" {
        return "Sticky Alt modifier".to_string();
    }
    let keys = extra_keys(extra);
    if keys.len() == 1 && keys[0].0 != keys[0].1 {
        format!("Sends {} ({})", keys[0].0, keys[0].1)
    } else {
        let labels = keys
            .iter()
            .map(|(label, _)| *label)
            .collect::<Vec<_>>()
            .join(", ");
        format!("Sends {labels}")
    }
}

fn alerts_dependents_disabled(prefs: &Preferences) -> bool {
    !prefs.alerts_on
}

/// The saved preferences shape: theme, density, key-bar extras, alerts.
#[derive(Debug, Clone, PartialEq)]
pub struct Preferences {
    pub theme: ThemeMode,
    pub density: Density,
    /// Body size in px (11–20); `None` follows the density's body size.
    pub ui_font_size: Option<u8>,
    pub key_bar_extras: Vec<String>,
    /// The terminal's font family: a comma-separated list in fallback order.
    /// Defaults to the explicit monospace stack (see `crate::terminal_font`).
    pub terminal_font: String,
    /// The terminal's font size in pixels. 13 is the default (Orbit's default).
    pub terminal_font_size: u32,
    pub alerts_on: bool,
    pub alert_input: bool,
    pub alert_done: String,
    pub default_shell: String,
    /// An optional absolute path to a shell executable, sent to the engine.
    pub shell_path: String,
    pub window_bounds: Option<WindowGeometry>,
    pub sidebar_width: f32,
    /// The SnapShots feature: on Windows, the both-Shift shortcut captures
    /// the focused window as a snapshot. Default off.
    pub snapshots: bool,
    /// Whether voice dictation is enabled. Default false.
    pub voice_enabled: bool,
    /// Path to a Whisper model file (ggml or GGUF format). Default empty.
    pub voice_model_path: String,
}

impl Default for Preferences {
    /// `DEFAULT_SETTINGS` in Orbit `src/lib/settings.ts`: dark, comfortable,
    /// `["alt"]`, alerts on, input alerts on, done alerts long.
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            density: Density::Comfortable,
            ui_font_size: None,
            key_bar_extras: vec!["alt".to_string()],
            terminal_font: crate::terminal_font::TERMINAL_FONT_STACK.to_string(),
            terminal_font_size: 13,
            alerts_on: true,
            alert_input: true,
            alert_done: "long".to_string(),
            default_shell: DEFAULT_SHELL.to_string(),
            shell_path: String::new(),
            window_bounds: None,
            sidebar_width: SIDEBAR_WIDTH_WIDE_PX,
            snapshots: false,
            voice_enabled: false,
            voice_model_path: String::new(),
        }
    }
}

impl Preferences {
    pub fn has_extra(&self, extra: &str) -> bool {
        self.key_bar_extras.iter().any(|e| e == extra)
    }

    pub fn toggle_extra(&mut self, extra: &str) {
        if let Some(pos) = self.key_bar_extras.iter().position(|e| e == extra) {
            self.key_bar_extras.remove(pos);
        } else if KEY_BAR_EXTRAS.contains(&extra) {
            self.key_bar_extras.push(extra.to_string());
        }
    }

    /// The wire shape `PUT /api/preferences` expects under `"settings"`.
    pub fn settings_value(&self) -> Value {
        json!({
            "theme": self.theme.as_wire(),
            "density": self.density.as_wire(),
            "uiFontSize": self.ui_font_size,
            "keyBarExtras": self.key_bar_extras,
            "terminalFont": self.terminal_font,
            "terminalFontSize": self.terminal_font_size,
            "alertsOn": self.alerts_on,
            "alertInput": self.alert_input,
            "alertDone": self.alert_done,
            "defaultShell": self.default_shell,
            "shellPath": self.shell_path,
            "windowBounds": self.window_bounds.map(|bounds| {
                json!({
                    "x": bounds.x,
                    "y": bounds.y,
                    "width": bounds.width,
                    "height": bounds.height,
                })
            }),
            "sidebarWidth": self.sidebar_width,
            "snapshots": self.snapshots,
            "voiceEnabled": self.voice_enabled,
            "voiceModelPath": self.voice_model_path,
        })
    }

    pub fn from_settings(settings: &Value) -> Self {
        let defaults = Preferences::default();
        let get_str = |key: &str| settings.get(key).and_then(Value::as_str).unwrap_or("");
        let extras = settings
            .get("keyBarExtras")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .filter(|e| KEY_BAR_EXTRAS.contains(e))
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or(defaults.key_bar_extras.clone());
        let theme = match get_str("theme") {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => defaults.theme,
        };
        let density = match get_str("density") {
            "compact" => Density::Compact,
            "comfortable" => Density::Comfortable,
            _ => defaults.density,
        };
        let alerts_on = settings
            .get("alertsOn")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.alerts_on);
        let alert_input = settings
            .get("alertInput")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.alert_input);
        let alert_done = match get_str("alertDone") {
            "off" | "long" | "always" => get_str("alertDone").to_string(),
            _ => defaults.alert_done.clone(),
        };
        let ui_font_size = settings
            .get("uiFontSize")
            .and_then(Value::as_u64)
            .and_then(|value| u8::try_from(value).ok())
            .filter(|value| (11..=20).contains(value));
        let terminal_font = settings
            .get("terminalFont")
            .and_then(Value::as_str)
            .map(crate::terminal_font::sanitize_font_family)
            .unwrap_or_else(|| defaults.terminal_font.clone());
        let terminal_font_size = settings
            .get("terminalFontSize")
            .and_then(Value::as_u64)
            .map(|value| value.clamp(10, 22) as u32)
            .unwrap_or(13);
        let default_shell = match get_str("defaultShell") {
            value if SHELL_WIRE_KINDS.contains(&value) => value.to_string(),
            _ => defaults.default_shell.clone(),
        };
        let shell_path = settings
            .get("shellPath")
            .and_then(Value::as_str)
            .map(sanitize_shell_path)
            .unwrap_or_default();
        let finite_number = |value: Option<&Value>| {
            value
                .and_then(Value::as_f64)
                .map(|value| value as f32)
                .filter(|value| value.is_finite())
        };
        let window_bounds = settings.get("windowBounds").and_then(|bounds| {
            Some(WindowGeometry {
                x: finite_number(bounds.get("x"))?,
                y: finite_number(bounds.get("y"))?,
                width: finite_number(bounds.get("width"))?,
                height: finite_number(bounds.get("height"))?,
            })
        });
        let sidebar_width = finite_number(settings.get("sidebarWidth"))
            .map(|width| width.clamp(SIDEBAR_WIDTH_MIN_PX, SIDEBAR_WIDTH_MAX_PX))
            .unwrap_or(defaults.sidebar_width);
        let snapshots = settings
            .get("snapshots")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.snapshots);
        let voice_enabled = settings
            .get("voiceEnabled")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.voice_enabled);
        let voice_model_path = settings
            .get("voiceModelPath")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();
        Self {
            theme,
            density,
            ui_font_size,
            key_bar_extras: extras,
            terminal_font,
            terminal_font_size,
            alerts_on,
            alert_input,
            alert_done,
            default_shell,
            shell_path,
            window_bounds,
            sidebar_width,
            snapshots,
            voice_enabled,
            voice_model_path,
        }
    }
}

/// What the terminal key bar should show (the settings-driven part).
/// Base keys (Esc/Tab/^C/Enter/arrows/Ctrl/Shift) are always present —
/// see `DEFAULT_KEY_BAR_ITEMS` in `src/lib/keyBar.ts`.
#[derive(Debug, Clone, Default)]
pub struct KeyBarExtras {
    pub alt: bool,
    pub shift_tab: bool,
    pub home_end: bool,
    pub page_up_down: bool,
    pub ctrl_d: bool,
    pub ctrl_z: bool,
    pub pipe: bool,
    pub tilde: bool,
    pub slash: bool,
}

impl KeyBarExtras {
    pub fn from_preferences(prefs: &Preferences) -> Self {
        Self {
            alt: prefs.has_extra("alt"),
            shift_tab: prefs.has_extra("shift-tab"),
            home_end: prefs.has_extra("home-end"),
            page_up_down: prefs.has_extra("page-up-down"),
            ctrl_d: prefs.has_extra("ctrl-d"),
            ctrl_z: prefs.has_extra("ctrl-z"),
            pipe: prefs.has_extra("pipe"),
            tilde: prefs.has_extra("tilde"),
            slash: prefs.has_extra("slash"),
        }
    }

    pub fn any(&self) -> bool {
        self.alt
            || self.shift_tab
            || self.home_end
            || self.page_up_down
            || self.ctrl_d
            || self.ctrl_z
            || self.pipe
            || self.tilde
            || self.slash
    }

    /// Extra `(label, chord)` items in `KEY_BAR_EXTRAS` order, for the bar.
    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        let mut out = Vec::new();
        if self.shift_tab {
            out.extend_from_slice(extra_keys("shift-tab"));
        }
        if self.home_end {
            out.extend_from_slice(extra_keys("home-end"));
        }
        if self.page_up_down {
            out.extend_from_slice(extra_keys("page-up-down"));
        }
        if self.ctrl_d {
            out.extend_from_slice(extra_keys("ctrl-d"));
        }
        if self.ctrl_z {
            out.extend_from_slice(extra_keys("ctrl-z"));
        }
        if self.pipe {
            out.extend_from_slice(extra_keys("pipe"));
        }
        if self.tilde {
            out.extend_from_slice(extra_keys("tilde"));
        }
        if self.slash {
            out.extend_from_slice(extra_keys("slash"));
        }
        out
    }
}

/// One Whisper model the Voice page can download.
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum WhisperModel {
    Tiny,
    Base,
}

#[cfg(windows)]
impl WhisperModel {
    /// The model's name in copy; the row title names the model, the button
    /// only says what pressing it does.
    fn label(self) -> &'static str {
        match self {
            Self::Tiny => "Tiny",
            Self::Base => "Base",
        }
    }

    async fn download(self) -> Result<(), String> {
        match self {
            Self::Tiny => download_whisper_model_tiny().await,
            Self::Base => download_whisper_model_base().await,
        }
    }
}

/// A model download's state: idle, running, or the result that replaces the
/// progress. A setting field cannot own state, so the bridge holds it.
#[cfg(windows)]
#[derive(Default, Clone, PartialEq, Eq)]
enum ModelDownload {
    #[default]
    Idle,
    Running,
    Done,
    Failed(String),
}

#[cfg(windows)]
impl ModelDownload {
    fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }

    /// The state or result line under the model's row title.
    fn line(&self) -> String {
        match self {
            Self::Idle => "Not downloaded".to_string(),
            Self::Running => "Downloading…".to_string(),
            Self::Done => "Downloaded".to_string(),
            Self::Failed(error) => format!("Download failed. {error}"),
        }
    }
}

/// The two downloads the Voice page offers, keyed by model.
#[cfg(windows)]
#[derive(Default)]
struct ModelDownloads {
    tiny: ModelDownload,
    base: ModelDownload,
}

#[cfg(windows)]
impl ModelDownloads {
    fn get(&self, model: WhisperModel) -> &ModelDownload {
        match model {
            WhisperModel::Tiny => &self.tiny,
            WhisperModel::Base => &self.base,
        }
    }

    fn get_mut(&mut self, model: WhisperModel) -> &mut ModelDownload {
        match model {
            WhisperModel::Tiny => &mut self.tiny,
            WhisperModel::Base => &mut self.base,
        }
    }
}

// SettingField callbacks only receive `&App`/`&mut App`, so the preferences
// they read and write live in a global bridge rather than in the view entity.
#[derive(Default)]
struct SettingsStore {
    prefs: Preferences,
    engine: Option<Arc<dyn Runtime>>,
    last_body: Option<String>,
    view_id: Option<EntityId>,
    /// The full preferences document last read: `settings` plus any
    /// `projectOverrides` and `keybindings`.
    document: Value,
    /// The focused workspace's project path, when one is open.
    project: Option<String>,
    /// Which tier the controls edit.
    scope: SettingsScope,
    /// The last update-check status line shown on the About page, derived
    /// from the engine's cached `GET /api/orion/update` answer.
    update_status: Option<String>,
    /// Paired devices for the Devices page (`GET /api/devices`).
    devices: Vec<PairedDevice>,
    /// The device whose revoke is armed (first click); a second, confirming
    /// click revokes. A stray first click only swaps the buttons.
    revoke_armed: Option<String>,
    /// The pending pairing code shown while a device may exchange it.
    pairing_code: Option<String>,
    /// The Devices page's status line (pairing code/expiry, revoke outcome).
    device_status: Option<String>,
    /// The Voice page's model downloads, kept across frames.
    #[cfg(windows)]
    downloads: ModelDownloads,
}

/// The tier the Settings controls edit: the environment's settings, or the
/// focused project's override.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SettingsScope {
    #[default]
    Global,
    Project,
}

impl SettingsStore {
    /// The project path the current scope edits, if any.
    fn scope_path(&self) -> Option<&str> {
        match self.scope {
            SettingsScope::Project => self.project.as_deref(),
            SettingsScope::Global => None,
        }
    }

    /// Re-read the shown values for the current scope: the project's override
    /// over the environment settings, or the environment settings alone.
    fn apply_scope(&mut self) {
        let settings = orion_core::preferences::effective(&self.document, self.scope_path());
        self.prefs = Preferences::from_settings(&settings);
    }

    /// The scope's name, for the selector and for tests.
    fn scope_label(&self) -> String {
        match self.scope_path() {
            Some(project) => project.to_string(),
            None => "All projects".to_string(),
        }
    }

    /// Arms one device's revoke (first click shows the confirm state).
    fn arm_revoke(&mut self, device_id: &str) {
        self.revoke_armed = Some(device_id.to_string());
    }

    /// Disarms a pending revoke without touching the device list.
    fn cancel_revoke(&mut self) {
        self.revoke_armed = None;
    }

    /// Drops a revoked device from the shown list and disarms its confirm.
    fn forget_device(&mut self, device_id: &str) {
        self.devices.retain(|device| device.id != device_id);
        if self.revoke_armed.as_deref() == Some(device_id) {
            self.revoke_armed = None;
        }
    }
}

impl Global for SettingsStore {}

/// The reader's voice preferences, pulled fresh by the composer: whether
/// dictation is enabled and the Whisper model path. A missing settings global
/// (no window has installed it yet) means voice is off.
pub(crate) fn voice_prefs(cx: &App) -> (bool, String) {
    cx.try_global::<SettingsStore>()
        .map(|store| {
            (
                store.prefs.voice_enabled,
                store.prefs.voice_model_path.clone(),
            )
        })
        .unwrap_or((false, String::new()))
}

/// The Voice page's model-path input. One keyed state is shared by the path
/// row and its Choose file button, so the button can write the picked path
/// back into the field the reader sees.
fn voice_model_path_input(window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let state = window.use_keyed_state(
        SharedString::from("settings-voice-model-path-input"),
        cx,
        |window, cx| {
            let current = cx.global::<SettingsStore>().prefs.voice_model_path.clone();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(&current)
                    .placeholder("Path to model file (ggml or GGUF)")
            });
            let subscription = cx.subscribe(
                &input,
                |_, input: Entity<InputState>, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.global_mut::<SettingsStore>().prefs.voice_model_path =
                            input.read(cx).value().to_string();
                        save_prefs(cx);
                    }
                },
            );
            (input, subscription)
        },
    );
    state.read(cx).0.clone()
}

fn apply_theme(cx: &App) {
    let prefs = &cx.global::<SettingsStore>().prefs;
    Theme::set_current(Theme::for_preferences(
        prefs.theme,
        prefs.density,
        prefs.ui_font_size,
    ));
}

// A 404 (nothing written yet) keeps the defaults.
fn refresh_prefs(cx: &mut App) {
    let engine = cx.global::<SettingsStore>().engine.clone();
    let Some(engine) = engine else {
        return;
    };
    let (status, body) = engine.http("GET", "/api/preferences", &Value::Null);
    if status != 200 {
        return;
    }
    let encoded = body.to_string();
    if cx.global::<SettingsStore>().last_body.as_deref() == Some(encoded.as_str()) {
        return;
    }
    {
        let store = cx.global_mut::<SettingsStore>();
        store.last_body = Some(encoded);
        store.document = body;
        store.apply_scope();
    }
    apply_theme(cx);
}

fn save_prefs(cx: &mut App) {
    apply_theme(cx);
    let (body, engine, view_id) = {
        let store = cx.global::<SettingsStore>();
        let body = match store.scope_path() {
            // A project scope writes only the keys that differ from the
            // environment settings, and replaces the project's override so an
            // inherited key cannot stay pinned at an old value. An empty patch
            // clears the override entirely.
            Some(project) => {
                let environment = Preferences::from_settings(&orion_core::preferences::effective(
                    &store.document,
                    None,
                ))
                .settings_value();
                let current = store.prefs.settings_value();
                let mut patch = serde_json::Map::new();
                if let (Some(current), Some(environment)) =
                    (current.as_object(), environment.as_object())
                {
                    for (key, value) in current {
                        if environment.get(key) != Some(value) {
                            patch.insert(key.clone(), value.clone());
                        }
                    }
                }
                json!({
                    "project": project,
                    "replace": true,
                    "settings": Value::Object(patch),
                })
            }
            None => json!({ "settings": store.prefs.settings_value() }),
        };
        (body, store.engine.clone(), store.view_id)
    };
    if let Some(engine) = engine {
        let _ = engine.http("PUT", "/api/preferences", &body);
    }
    if let Some(view_id) = view_id {
        cx.notify(view_id);
    }
}

/// Persist the search command's keys. The local document stays in step so a
/// later environment save does not drop them.
fn save_search_keys(cx: &mut App, keys: Vec<String>) {
    let rules: Vec<Value> = keys
        .iter()
        .map(|key| json!({ "key": key, "command": crate::app::FOCUS_SEARCH_COMMAND }))
        .collect();
    let (engine, view_id) = {
        let store = cx.global_mut::<SettingsStore>();
        if !store.document.is_object() {
            store.document = json!({});
        }
        store.document["keybindings"] = Value::Array(rules.clone());
        (store.engine.clone(), store.view_id)
    };
    if let Some(engine) = engine {
        let _ = engine.http("PUT", "/api/preferences", &json!({ "keybindings": rules }));
    }
    if let Some(view_id) = view_id {
        cx.notify(view_id);
    }
}

pub struct SettingsModal {
    focus_handle: FocusHandle,
    opener_focus: Option<FocusHandle>,
    open: bool,
}

impl SettingsModal {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        cx.default_global::<SettingsStore>().view_id = Some(id);
        Self {
            focus_handle: cx.focus_handle(),
            opener_focus: None,
            open: false,
        }
    }

    pub fn attach(&mut self, engine: Arc<dyn Runtime>, cx: &mut App) {
        cx.global_mut::<SettingsStore>().engine = Some(engine);
        refresh_prefs(cx);
        refresh_update_status(cx);
        refresh_devices(cx);
    }

    /// The manual update check: POST starts the engine's one fetch thread,
    /// then poll the cached GET (bounded, ~12s against the engine's 10s
    /// fetch timeout) until the answer lands. Off the frame thread, like
    /// the composer's model switch, so the modal never freezes on the
    /// network. The single-flight rule lives in the engine: repeated
    /// clicks while pending start no second fetch.
    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let engine = cx.global::<SettingsStore>().engine.clone();
        let Some(engine) = engine else {
            return;
        };
        cx.spawn(async move |view, cx| {
            let post_engine = Arc::clone(&engine);
            let (status, _) = cx
                .background_executor()
                .spawn(async move { post_engine.http("POST", "/api/orion/update", &json!({})) })
                .await;
            if status != 200 {
                let _ = view.update(cx, |_view, cx| {
                    cx.global_mut::<SettingsStore>().update_status =
                        Some("Check failed: http_error".to_string());
                    cx.notify();
                });
                return;
            }
            let _ = view.update(cx, |_view, cx| {
                cx.global_mut::<SettingsStore>().update_status =
                    Some("Checking for updates…".to_string());
                cx.notify();
            });
            let mut answer = Value::Null;
            for _ in 0..50 {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let get_engine = Arc::clone(&engine);
                let (_, body) = cx
                    .background_executor()
                    .spawn(async move { get_engine.http("GET", "/api/orion/update", &Value::Null) })
                    .await;
                answer = body;
                if answer.get("pending").and_then(Value::as_bool) != Some(true) {
                    break;
                }
            }
            let text = update_status_text(&answer);
            let _ = view.update(cx, |_view, cx| {
                cx.global_mut::<SettingsStore>().update_status = Some(text);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn prefs(&self, cx: &App) -> Preferences {
        cx.global::<SettingsStore>().prefs.clone()
    }

    pub fn set_window_bounds(&mut self, bounds: WindowGeometry, cx: &mut App) {
        if cx.global::<SettingsStore>().prefs.window_bounds == Some(bounds) {
            return;
        }
        cx.global_mut::<SettingsStore>().prefs.window_bounds = Some(bounds);
        save_prefs(cx);
    }

    /// Point the modal at the focused workspace's project. With no project
    /// focused the scope falls back to the environment settings.
    pub fn set_project(&mut self, project: Option<String>, cx: &mut App) {
        let mut changed = false;
        {
            let store = cx.global_mut::<SettingsStore>();
            if store.project != project {
                store.project = project;
                if store.project.is_none() {
                    store.scope = SettingsScope::Global;
                }
                store.apply_scope();
                changed = true;
            }
        }
        if changed {
            apply_theme(cx);
        }
    }

    /// Switch between the environment settings and the focused project's
    /// override; the controls re-read the scoped values.
    fn cycle_scope(&mut self, cx: &mut Context<Self>) {
        {
            let store = cx.global_mut::<SettingsStore>();
            store.scope = match (store.scope, store.project.is_some()) {
                (SettingsScope::Global, true) => SettingsScope::Project,
                _ => SettingsScope::Global,
            };
            store.apply_scope();
        }
        apply_theme(cx);
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open_with_focus(&mut self, opener: Option<FocusHandle>) {
        self.opener_focus = opener;
        self.open = true;
    }

    fn close(&mut self, window: &mut Window, cx: &mut App) {
        self.open = false;
        if let Some(handle) = self.opener_focus.take() {
            handle.focus(window, cx);
        }
    }
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        let scale = theme.density_scale();
        let available = f32::from(window.bounds().size.width);
        let panel_w = (760.0 * scale)
            .min(available - 32.0 * scale)
            .max(320.0 * scale);
        // One keyed state, created here so the path row and the Choose file
        // button share the same input: use_keyed_state keys on the call site,
        // so two call sites would make two inputs.
        let voice_model_input = voice_model_path_input(window, cx);

        let appearance_page = SettingPage::new("Appearance")
            .icon(IconName::Palette)
            .default_open(true)
            .resettable(false)
            .groups([
                SettingGroup::new().title("Display").items([
                    SettingItem::new(
                        "Theme",
                        SettingField::<SharedString>::dropdown(
                            vec![
                                ("dark".into(), "Dark".into()),
                                ("light".into(), "Light".into()),
                            ],
                            |cx: &App| cx.global::<SettingsStore>().prefs.theme.as_wire().into(),
                            |value: SharedString, cx: &mut App| {
                                cx.global_mut::<SettingsStore>().prefs.theme =
                                    ThemeMode::from_wire(&value);
                                save_prefs(cx);
                            },
                        ),
                    ),
                    SettingItem::new(
                        "Interface size",
                        SettingField::<SharedString>::dropdown(
                            ui_size_options(cx.global::<SettingsStore>().prefs.ui_font_size),
                            |cx: &App| ui_size_key(cx.global::<SettingsStore>().prefs.ui_font_size),
                            |value: SharedString, cx: &mut App| {
                                cx.global_mut::<SettingsStore>().prefs.ui_font_size =
                                    ui_size_from_key(&value);
                                save_prefs(cx);
                            },
                        ),
                    ),
                    SettingItem::new(
                        "Sidebar width",
                        SettingField::<SharedString>::dropdown(
                            vec![
                                ("264".into(), "Default (264 px)".into()),
                                ("300".into(), "Wide (300 px)".into()),
                                ("360".into(), "Extra wide (360 px)".into()),
                                ("420".into(), "Maximum (420 px)".into()),
                            ],
                            |cx: &App| {
                                SharedString::from(
                                    (cx.global::<SettingsStore>().prefs.sidebar_width.round()
                                        as u32)
                                        .to_string(),
                                )
                            },
                            |value: SharedString, cx: &mut App| {
                                cx.global_mut::<SettingsStore>().prefs.sidebar_width = value
                                    .parse::<f32>()
                                    .unwrap_or(SIDEBAR_WIDTH_WIDE_PX)
                                    .clamp(SIDEBAR_WIDTH_MIN_PX, SIDEBAR_WIDTH_MAX_PX);
                                save_prefs(cx);
                            },
                        ),
                    )
                    .description("Width of the pane tree on wide windows"),
                    SettingItem::new(
                        "Density",
                        SettingField::<SharedString>::dropdown(
                            vec![
                                ("comfortable".into(), "Comfortable".into()),
                                ("compact".into(), "Compact".into()),
                            ],
                            |cx: &App| cx.global::<SettingsStore>().prefs.density.as_wire().into(),
                            |value: SharedString, cx: &mut App| {
                                cx.global_mut::<SettingsStore>().prefs.density =
                                    Density::from_wire(&value);
                                save_prefs(cx);
                            },
                        ),
                    ),
                    #[cfg(windows)]
                    SettingItem::new(
                        "Snapshots",
                        SettingField::<bool>::switch(
                            |cx: &App| cx.global::<SettingsStore>().prefs.snapshots,
                            |value: bool, cx: &mut App| {
                                cx.global_mut::<SettingsStore>().prefs.snapshots = value;
                                crate::snapshots::set_enabled(value);
                                save_prefs(cx);
                            },
                        ),
                    ),
                ]),
                SettingGroup::new().title("Voice dictation").items([
                    SettingItem::new(
                        "Enable",
                        SettingField::<bool>::switch(
                            |cx: &App| cx.global::<SettingsStore>().prefs.voice_enabled,
                            |value: bool, cx: &mut App| {
                                cx.global_mut::<SettingsStore>().prefs.voice_enabled = value;
                                save_prefs(cx);
                            },
                        ),
                    ),
                    SettingItem::new(
                        "Model path",
                        SettingField::<SharedString>::render({
                            let input = voice_model_input.clone();
                            move |_, _window, _cx| Input::new(&input)
                        }),
                    ),
                    #[cfg(windows)]
                    SettingItem::new(
                        "Model file",
                        SettingField::<SharedString>::render({
                            let input = voice_model_input.clone();
                            move |_, _window, _cx| {
                                Button::new("settings-voice-model-file")
                                    .secondary()
                                    .label("Choose file…")
                                    .min_h(px(TOUCH_TARGET_PX))
                                    .min_w(px(TOUCH_TARGET_PX))
                                    .on_click({
                                        let input = input.clone();
                                        move |_, window, cx| {
                                            let receiver = cx.prompt_for_paths(PathPromptOptions {
                                                files: true,
                                                directories: false,
                                                multiple: false,
                                                prompt: Some("Choose a Whisper model file".into()),
                                            });
                                            let input = input.clone();
                                            window
                                                .spawn(cx, async move |cx| {
                                                    let Ok(Ok(Some(paths))) = receiver.await else {
                                                        return;
                                                    };
                                                    let Some(path) = paths.first() else {
                                                        return;
                                                    };
                                                    let path = path.display().to_string();
                                                    let _ = cx.update(|window, cx| {
                                                        {
                                                            let store =
                                                                cx.global_mut::<SettingsStore>();
                                                            store.prefs.voice_model_path =
                                                                path.clone();
                                                        }
                                                        save_prefs(cx);
                                                        input.update(cx, |state, cx| {
                                                            state.set_value(
                                                                path.clone(),
                                                                window,
                                                                cx,
                                                            )
                                                        });
                                                    });
                                                })
                                                .detach();
                                        }
                                    })
                            }
                        }),
                    ),
                    #[cfg(windows)]
                    download_setting(WhisperModel::Tiny, cx),
                    #[cfg(windows)]
                    download_setting(WhisperModel::Base, cx),
                ]),
            ]);

        let key_bar_page = SettingPage::new("Key bar")
            .icon(IconName::Keyboard)
            .default_open(true)
            .resettable(false)
            .groups([
                SettingGroup::new()
                    .title("Modifiers")
                    .items([SettingItem::new(
                        extra_label("alt"),
                        SettingField::<bool>::switch(
                            |cx: &App| cx.global::<SettingsStore>().prefs.has_extra("alt"),
                            |value: bool, cx: &mut App| {
                                {
                                    let store = cx.global_mut::<SettingsStore>();
                                    if store.prefs.has_extra("alt") != value {
                                        store.prefs.toggle_extra("alt");
                                    }
                                }
                                save_prefs(cx);
                            },
                        ),
                    )
                    .description(extra_description("alt"))]),
                SettingGroup::new()
                    .title("Shortcuts")
                    .items(KEY_BAR_EXTRAS.iter().skip(1).map(|extra| {
                        let extra = *extra;
                        SettingItem::new(
                            extra_label(extra),
                            SettingField::<bool>::switch(
                                move |cx: &App| cx.global::<SettingsStore>().prefs.has_extra(extra),
                                move |value: bool, cx: &mut App| {
                                    {
                                        let store = cx.global_mut::<SettingsStore>();
                                        if store.prefs.has_extra(extra) != value {
                                            store.prefs.toggle_extra(extra);
                                        }
                                    }
                                    save_prefs(cx);
                                },
                            ),
                        )
                        .description(extra_description(extra))
                    })),
            ]);

        let dependents_disabled = alerts_dependents_disabled(&cx.global::<SettingsStore>().prefs);
        let keybindings_page = SettingPage::new("Keybindings")
            .icon(IconName::Keyboard)
            .default_open(false)
            .resettable(false)
            .groups([SettingGroup::new()
                .title("Commands")
                .items([SettingItem::new(
                    "Focus sidebar search",
                    SettingField::<SharedString>::render(|_, window, cx| {
                        let current =
                            crate::app::saved_search_keys(&cx.global::<SettingsStore>().document)
                                .join(", ");
                        let state = window.use_keyed_state(
                            SharedString::from("settings-keybinding-search-input"),
                            cx,
                            |window, cx| {
                                let input = cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .default_value(&current)
                                        .placeholder("/, ctrl-k")
                                });
                                let subscription = cx.subscribe(
                                    &input,
                                    |_, input: Entity<InputState>, event: &InputEvent, cx| {
                                        if matches!(event, InputEvent::Change) {
                                            let keys = crate::app::parse_search_keys(
                                                &input.read(cx).value(),
                                            );
                                            save_search_keys(cx, keys);
                                        }
                                    },
                                );
                                (input, subscription)
                            },
                        );
                        let (input, _) = state.read(cx);
                        Input::new(input)
                    }),
                )
                .layout(Axis::Vertical)])]);

        let alerts_page = SettingPage::new("Alerts")
            .icon(IconName::Bell)
            .default_open(true)
            .resettable(false)
            .groups([SettingGroup::new().title("Notifications").items([
                SettingItem::new(
                    "Alerts on",
                    SettingField::<bool>::switch(
                        |cx: &App| cx.global::<SettingsStore>().prefs.alerts_on,
                        |value: bool, cx: &mut App| {
                            cx.global_mut::<SettingsStore>().prefs.alerts_on = value;
                            save_prefs(cx);
                        },
                    ),
                )
                .description("Master switch for terminal alerts"),
                SettingItem::new(
                    "Input alerts",
                    SettingField::<bool>::switch(
                        |cx: &App| cx.global::<SettingsStore>().prefs.alert_input,
                        |value: bool, cx: &mut App| {
                            cx.global_mut::<SettingsStore>().prefs.alert_input = value;
                            save_prefs(cx);
                        },
                    ),
                )
                .description(if dependents_disabled {
                    "Requires alerts on"
                } else {
                    "Notify when the agent needs input"
                })
                .disabled(dependents_disabled),
                SettingItem::new(
                    "Done alerts",
                    SettingField::<SharedString>::dropdown(
                        vec![
                            ("long".into(), "Long".into()),
                            ("always".into(), "Always".into()),
                            ("off".into(), "Off".into()),
                        ],
                        |cx: &App| cx.global::<SettingsStore>().prefs.alert_done.clone().into(),
                        |value: SharedString, cx: &mut App| {
                            cx.global_mut::<SettingsStore>().prefs.alert_done = value.to_string();
                            save_prefs(cx);
                        },
                    ),
                )
                .description(if dependents_disabled {
                    "Requires alerts on"
                } else {
                    "Notify when a turn completes"
                })
                .disabled(dependents_disabled),
            ])]);

        let shell_options: Vec<(SharedString, SharedString)> = orion_core::ShellKind::ALL
            .iter()
            .map(|kind| (kind.wire_kind().into(), kind.display_name().into()))
            .collect();
        let terminal_page = SettingPage::new("Terminal")
            .icon(IconName::Terminal)
            .default_open(true)
            .resettable(false)
            .groups([SettingGroup::new().title("Default shell").items([
                SettingItem::new(
                    "Shell",
                    SettingField::<SharedString>::dropdown(
                        shell_options,
                        |cx: &App| {
                            SharedString::from(
                                cx.global::<SettingsStore>().prefs.default_shell.clone(),
                            )
                        },
                        |value: SharedString, cx: &mut App| {
                            cx.global_mut::<SettingsStore>().prefs.default_shell =
                                value.to_string();
                            save_prefs(cx);
                        },
                    ),
                ),
                SettingItem::new(
                    "Shell path (optional)",
                    SettingField::<SharedString>::render(|_, window, cx| {
                        let current = cx.global::<SettingsStore>().prefs.shell_path.clone();
                        let state = window.use_keyed_state(
                            SharedString::from("settings-shell-path-input"),
                            cx,
                            |window, cx| {
                                let input = cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .default_value(&current)
                                        .placeholder("C:\\path\\to\\shell.exe")
                                });
                                let subscription = cx.subscribe(
                                    &input,
                                    |_, input: Entity<InputState>, event: &InputEvent, cx| {
                                        if matches!(event, InputEvent::Change) {
                                            cx.global_mut::<SettingsStore>().prefs.shell_path =
                                                input.read(cx).value().to_string();
                                            save_prefs(cx);
                                        }
                                    },
                                );
                                (input, subscription)
                            },
                        );
                        let (input, _) = state.read(cx);
                        Input::new(input)
                    }),
                )
                .layout(Axis::Vertical),
            ])]);

        let update_check_view = cx.weak_entity();
        let about_page = SettingPage::new("About")
            .icon(IconName::Info)
            .default_open(true)
            .resettable(false)
            .groups([SettingGroup::new().title("Version").items([
                SettingItem::render(|_, _, _cx| {
                    let theme = Theme::current();
                    div()
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.text_dim)
                        .child(about_text())
                }),
                SettingItem::render({
                    let update_check_view = update_check_view.clone();
                    move |_, _, _cx| {
                        let weak = update_check_view.clone();
                        div().child(
                            Button::new("settings-check-updates")
                                .debug_selector(|| "settings-check-updates".to_string())
                                .secondary()
                                .compact()
                                .label("Check for updates")
                                .on_click(move |_, _, app| {
                                    let weak = weak.clone();
                                    let _ = weak.update(app, |this, cx| {
                                        this.check_for_updates(cx);
                                    });
                                }),
                        )
                    }
                }),
                SettingItem::render(|_, _, cx| {
                    let theme = Theme::current();
                    let status = cx
                        .global::<SettingsStore>()
                        .update_status
                        .clone()
                        .unwrap_or_else(|| "Not checked yet".to_string());
                    div()
                        .id("settings-update-status")
                        .debug_selector(|| "settings-update-status".to_string())
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.text_dim)
                        .child(status)
                }),
            ])]);

        // Devices: paired phones/browsers and their watch/drive roles. The
        // list arrives over the same Runtime::http seam as preferences; the
        // revoke controls are ordinary buttons (keyboard tab stops inside
        // the modal's focus trap) sized to the 44px touch target, and the
        // destructive action needs the confirm click.
        let (device_rows, revoke_armed, device_status) = {
            let store = cx.global::<SettingsStore>();
            (
                store.devices.clone(),
                store.revoke_armed.clone(),
                store.device_status.clone(),
            )
        };
        let mut device_items: Vec<SettingItem> = Vec::new();
        // Two single-child items (buttons, then the status line): the kit's
        // virtualized list measures a custom item from its first child, so a
        // multi-child render item would truncate the status line (the same
        // trap the About page items avoid).
        device_items.push(SettingItem::render(|_, _, _cx| {
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("settings-device-pair")
                        .debug_selector(|| "settings-device-pair".to_string())
                        .primary()
                        .label("Pair new device")
                        .accessibility_label("Pair new device")
                        .min_h(px(TOUCH_TARGET_PX))
                        .min_w(px(TOUCH_TARGET_PX))
                        .on_click(|_, _, app| start_pairing(app)),
                )
                .child(
                    Button::new("settings-devices-refresh")
                        .debug_selector(|| "settings-devices-refresh".to_string())
                        .secondary()
                        .label("Refresh")
                        .accessibility_label("Refresh paired devices")
                        .min_h(px(TOUCH_TARGET_PX))
                        .min_w(px(TOUCH_TARGET_PX))
                        .on_click(|_, _, app| refresh_devices(app)),
                )
        }));
        device_items.push(SettingItem::render(move |_, _, _cx| {
            let theme = Theme::current();
            div()
                .id("settings-device-pairing-code")
                .debug_selector(|| "settings-device-pairing-code".to_string())
                .text_size(px(theme.font_ui_secondary()))
                .text_color(theme.text_dim)
                .child(device_status.clone().unwrap_or_else(|| {
                    "Pairing codes last ten minutes and are exchanged once, on the device."
                        .to_string()
                }))
        }));
        if device_rows.is_empty() {
            device_items.push(SettingItem::render(|_, _, _cx| {
                let theme = Theme::current();
                EmptyState::new("No paired devices yet.", "")
                    .id("settings-devices-empty")
                    .debug_selector(|| "settings-devices-empty".to_string())
                    .min_h(px(TOUCH_TARGET_PX))
                    .justify_center()
                    .flex_none()
                    .items_start()
                    .text_left()
                    .gap(px(theme.space_1()))
                    .p(px(0.0))
                    .text_color(theme.text_dim)
            }));
        }
        // The kit's virtualized list measures items wider than the content
        // column (it does not subtract the sidebar), so a flush-right row
        // would overflow the panel. Cap each device row to the content
        // column width (panel − padding − sidebar − group inset).
        let sidebar_w = if panel_w < 560.0 * scale {
            120.0
        } else {
            200.0
        } * scale;
        let device_row_max_w = (panel_w - sidebar_w - 64.0 * scale).max(200.0 * scale);
        for device in device_rows {
            let armed = revoke_armed.as_deref() == Some(device.id.as_str());
            device_items.push(SettingItem::render({
                let device = device.clone();
                move |_, _, _cx| {
                    let theme = Theme::current();
                    let scale = theme.density_scale();
                    let id = device.id.clone();
                    let confirm_id = id.clone();
                    let mut actions = div().h_flex().items_center().gap_2();
                    if armed {
                        actions = actions
                            .child(
                                Button::new(SharedString::from(format!(
                                    "settings-device-revoke-confirm-{id}"
                                )))
                                .debug_selector({
                                    let id = id.clone();
                                    move || format!("settings-device-revoke-confirm-{id}")
                                })
                                .danger()
                                .label("Confirm revoke")
                                .accessibility_label(format!("Confirm revoking {}", device.label))
                                .min_h(px(TOUCH_TARGET_PX))
                                .min_w(px(TOUCH_TARGET_PX))
                                .on_click(move |_, _, app| revoke_device(app, &confirm_id)),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "settings-device-revoke-cancel-{id}"
                                )))
                                .debug_selector({
                                    let id = id.clone();
                                    move || format!("settings-device-revoke-cancel-{id}")
                                })
                                .secondary()
                                .label("Cancel")
                                .accessibility_label("Cancel revoke")
                                .min_h(px(TOUCH_TARGET_PX))
                                .min_w(px(TOUCH_TARGET_PX))
                                .on_click(move |_, _, app| {
                                    let view_id = app.global::<SettingsStore>().view_id;
                                    app.global_mut::<SettingsStore>().cancel_revoke();
                                    if let Some(view_id) = view_id {
                                        app.notify(view_id);
                                    }
                                }),
                            );
                    } else {
                        let arm_id = id.clone();
                        actions = actions.child(
                            Button::new(SharedString::from(format!("settings-device-revoke-{id}")))
                                .debug_selector({
                                    let id = id.clone();
                                    move || format!("settings-device-revoke-{id}")
                                })
                                .secondary()
                                .label("Revoke")
                                .accessibility_label(format!("Revoke {}", device.label))
                                .min_h(px(TOUCH_TARGET_PX))
                                .min_w(px(TOUCH_TARGET_PX))
                                .on_click(move |_, _, app| {
                                    let view_id = app.global::<SettingsStore>().view_id;
                                    app.global_mut::<SettingsStore>().arm_revoke(&arm_id);
                                    if let Some(view_id) = view_id {
                                        app.notify(view_id);
                                    }
                                }),
                        );
                    }
                    ListRow::new(SharedString::from(format!("settings-device-{id}")))
                        .debug_selector(move || format!("settings-device-{id}"))
                        // The setting item already owns the row inset; the
                        // row only adds its height and trailing lane.
                        .px(px(0.0))
                        .max_w(px(device_row_max_w))
                        .justify_between()
                        .gap(px(12.0 * scale))
                        .child(
                            div()
                                .v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0 * scale))
                                .child(
                                    div()
                                        .text_size(px(theme.font_ui_secondary()))
                                        .text_color(theme.text_strong)
                                        .child(SharedString::from(format!(
                                            "{} · {}",
                                            device.label, device.role
                                        ))),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme.font_ui_caption()))
                                        .text_color(theme.text_dim)
                                        .child(device_detail_text(&device)),
                                ),
                        )
                        .child(actions)
                }
            }));
        }
        let devices_page = SettingPage::new("Devices")
            .icon(IconName::Globe)
            .default_open(true)
            .resettable(false)
            .groups([SettingGroup::new()
                .title("Paired devices")
                .items(device_items)]);

        // The modal chrome (scrim, panel, header, close) is ModalShell's; this
        // body is what it frames: the scope row and the settings pages.
        let body = div()
            .v_flex()
            .gap(px(12.0 * scale))
            .w_full()
            // The pages keep the height they had inside the old fixed panel;
            // ModalShell caps the frame and scrolls whatever overflows.
            .h(px(600.0 * scale))
            .child(
                div()
                    .id("settings-scope-row")
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(theme.font_ui_caption()))
                            .text_color(theme.text_dim)
                            .child("Applying settings for"),
                    )
                    .child(
                        Button::new("settings-scope")
                            .debug_selector(|| "settings-scope".to_string())
                            .secondary()
                            .compact()
                            .label(cx.global::<SettingsStore>().scope_label())
                            .icon(IconName::ChevronDown)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cycle_scope(cx);
                            })),
                    ),
            )
            .child(
                div().size_full().flex_1().child(
                    Settings::new("settings-panel-content")
                        .pages([
                            appearance_page,
                            key_bar_page,
                            keybindings_page,
                            alerts_page,
                            terminal_page,
                            about_page,
                            devices_page,
                        ])
                        .with_group_variant(GroupBoxVariant::Outline)
                        .with_size(gpui_kit::component::Size::default())
                        .sidebar_width(px(if panel_w < 560.0 * scale {
                            120.0
                        } else {
                            200.0
                        } * scale))
                        .sidebar_size_range(px(100.0 * scale)..px(360.0 * scale)),
                ),
            );

        if self.open && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window, cx);
        }

        let view = cx.entity();
        let close = move |window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.close(window, cx);
                cx.notify();
            });
        };

        ModalShell::new(
            "settings",
            "Settings",
            &self.focus_handle,
            self.opener_focus.clone(),
            760.0,
            600.0,
            body,
            close,
        )
        .close_label("Close settings")
    }
}

/// One model's download row: a secondary button that reports its own
/// progress, and a description line carrying the state or the result.
#[cfg(windows)]
fn download_setting(model: WhisperModel, cx: &App) -> SettingItem {
    let status = cx.global::<SettingsStore>().downloads.get(model).clone();
    let running = status.is_running();
    let button_id = match model {
        WhisperModel::Tiny => "download-tiny",
        WhisperModel::Base => "download-base",
    };
    SettingItem::new(
        format!("{} model", model.label()),
        SettingField::<SharedString>::render(move |_, _window, _cx| {
            Button::new(button_id)
                .label("Download")
                .secondary()
                .loading(running)
                .disabled(running)
                .min_h(px(TOUCH_TARGET_PX))
                .min_w(px(TOUCH_TARGET_PX))
                .on_click(move |_, window, cx| start_model_download(model, window, cx))
        }),
    )
    .description(status.line())
}

/// Start one model download off the frame thread. The thread owns the tokio
/// runtime the HTTP client needs; the foreground task waits on its channel so
/// the row can show progress and then the result.
#[cfg(windows)]
fn start_model_download(model: WhisperModel, window: &mut Window, cx: &mut App) {
    if cx
        .global::<SettingsStore>()
        .downloads
        .get(model)
        .is_running()
    {
        return;
    }
    *cx.global_mut::<SettingsStore>().downloads.get_mut(model) = ModelDownload::Running;
    notify_settings(cx);
    let (sender, receiver) = flume::unbounded();
    std::thread::spawn(move || {
        let result = match tokio::runtime::Runtime::new() {
            Ok(runtime) => runtime.block_on(model.download()),
            Err(error) => Err(format!("The download could not start: {error}")),
        };
        let _ = sender.send(result);
    });
    window
        .spawn(cx, async move |cx| {
            let result = receiver
                .recv_async()
                .await
                .unwrap_or_else(|_| Err("The download stopped before it finished.".to_string()));
            let _ = cx.update(|_window, cx| {
                *cx.global_mut::<SettingsStore>().downloads.get_mut(model) = match result {
                    Ok(()) => ModelDownload::Done,
                    Err(error) => ModelDownload::Failed(error),
                };
                notify_settings(cx);
            });
        })
        .detach();
}

/// Repaint the settings modal after a bridge field changed.
#[cfg(windows)]
fn notify_settings(cx: &mut App) {
    let view_id = cx.global::<SettingsStore>().view_id;
    if let Some(view_id) = view_id {
        cx.notify(view_id);
    }
}

#[cfg(windows)]
async fn download_whisper_model_tiny() -> Result<(), String> {
    download_whisper_model(
        crate::voice::TINY_MODEL_NAME,
        crate::voice::TINY_MODEL_URL,
        crate::voice::TINY_MODEL_BYTES,
        crate::voice::TINY_MODEL_SHA256,
    )
    .await
}

#[cfg(windows)]
async fn download_whisper_model_base() -> Result<(), String> {
    download_whisper_model(
        crate::voice::BASE_MODEL_NAME,
        crate::voice::BASE_MODEL_URL,
        crate::voice::BASE_MODEL_BYTES,
        crate::voice::BASE_MODEL_SHA256,
    )
    .await
}

/// Streams one Whisper model into the models dir, checks the 16-byte header
/// with the voice module's shared magic validator, verifies the file's
/// SHA-256 against the declared constant, and only then promotes the `.part`
/// file to its final name. Failures remove the partial file.
#[cfg(windows)]
async fn download_whisper_model(
    name: &str,
    url: &str,
    expected_bytes: u64,
    expected_sha256: &str,
) -> Result<(), String> {
    let models_dir = crate::voice::default_models_dir();
    std::fs::create_dir_all(&models_dir)
        .map_err(|e| format!("Failed to create models dir: {e}"))?;
    let part_path = models_dir.join(format!("{name}.part"));
    let final_path = models_dir.join(name);
    // Remove any existing partial file from a previous failed attempt.
    let _ = std::fs::remove_file(&part_path);
    // Remove any existing final file.
    let _ = std::fs::remove_file(&final_path);
    let client = reqwest::Client::new();
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Failed to start download: {e}"))?;
    let total_size = response
        .content_length()
        .filter(|&c| c > 0)
        .ok_or_else(|| "Unknown content length".to_string())?;
    // Minimum sane size check: the declared model size, so a short or HTML
    // error page is rejected before anything is written.
    if total_size < expected_bytes {
        let _ = std::fs::remove_file(&part_path);
        return Err("Downloaded file is too small (possible HTML error page)".to_string());
    }
    // Save to .part file by reading bytes and writing.
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("Failed to download: {e}"))?;
    let mut file =
        std::fs::File::create(&part_path).map_err(|e| format!("Failed to create file: {e}"))?;
    std::io::Write::write_all(&mut file, &bytes)
        .map_err(|e| format!("Failed to write file: {e}"))?;
    // Validate magic bytes on the 16-byte header.
    let mut file = std::fs::File::open(&part_path).map_err(|_| "Failed to read downloaded file")?;
    use std::io::Read;
    let mut head = [0u8; 16];
    let read = file
        .read(&mut head)
        .map_err(|_| "Failed to read file header")?;
    if let Err(error) = crate::voice::validate_model_magic(&head[..read]) {
        let _ = std::fs::remove_file(&part_path);
        return Err(error);
    }
    // Verify the checksum before promoting the partial file.
    let digest = crate::voice::sha256_file_hex(&part_path)
        .map_err(|_| "Failed to read downloaded file".to_string())?;
    if !digest.eq_ignore_ascii_case(expected_sha256) {
        let _ = std::fs::remove_file(&part_path);
        return Err("Downloaded file failed its integrity check; please try again.".to_string());
    }
    // Rename .part to final.
    std::fs::rename(&part_path, &final_path).map_err(|e| format!("Failed to rename file: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt;
    use std::ops::Deref;

    struct SettingsRoot {
        view: Entity<SettingsModal>,
        opener: FocusHandle,
    }

    impl Render for SettingsRoot {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().track_focus(&self.opener).child(self.view.clone())
        }
    }

    crate::orion_test!(
        fn the_modal_traps_focus_and_restores_the_opener(cx: &mut gpui_kit::TestAppContext) {
            let opener = cx.update(|app| app.focus_handle().tab_stop(true));
            let (root, cx) = cx.add_window_view(|_, cx| SettingsRoot {
                view: cx.new(SettingsModal::new),
                opener: opener.clone(),
            });
            cx.update(|window, cx| opener.focus(window, cx));

            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |view, cx| {
                    view.open_with_focus(Some(opener.clone()));
                    cx.notify();
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| {
                let modal = root.read(cx).view.clone();
                assert!(
                    modal.read(cx).focus_handle.is_focused(window),
                    "the modal owns the keyboard on open"
                );
            });

            cx.simulate_keystrokes("tab");
            cx.update(|window, cx| {
                let modal = root.read(cx).view.clone();
                assert!(
                    modal.read(cx).focus_handle.contains_focused(window, cx),
                    "Tab kept focus inside the modal"
                );
            });

            cx.simulate_keystrokes("shift-tab");
            cx.update(|window, cx| {
                let modal = root.read(cx).view.clone();
                assert!(
                    modal.read(cx).focus_handle.contains_focused(window, cx),
                    "Shift+Tab kept focus inside the modal"
                );
            });

            cx.simulate_keystrokes("escape");
            cx.update(|window, cx| {
                let modal = root.read(cx).view.clone();
                assert!(!modal.read(cx).is_open(), "Escape closed the modal");
                assert!(opener.is_focused(window), "focus returned to the opener");
            });
        }
    );

    fn assert_panel_fits(cx: &mut gpui_kit::TestAppContext, width: f32) {
        let window = cx.open_window(
            Size {
                width: px(width),
                height: px(800.0),
            },
            |_window, cx| SettingsRoot {
                view: cx.new(SettingsModal::new),
                opener: cx.focus_handle(),
            },
        );
        let root = window.root(cx).expect("the settings root");
        let mut cx = gpui_kit::VisualTestContext::from_window(*window.deref(), cx);
        cx.update(|_window, app| {
            let view = root.read(app).view.clone();
            view.update(app, |view, cx| {
                view.open_with_focus(None);
                cx.notify();
            });
        });
        cx.update(|window, cx| window.render_frame(cx));

        let panel = cx
            .debug_bounds("settings-panel")
            .unwrap_or_else(|| panic!("the settings panel is drawn at {width}px"));
        let window = cx.update(|window, _cx| window.bounds());
        assert!(
            f32::from(panel.size.width) > 0.0,
            "the panel has width at {width}px"
        );
        assert!(
            f32::from(panel.size.height) > 0.0,
            "the panel has height at {width}px"
        );
        assert!(
            f32::from(panel.origin.x) >= f32::from(window.origin.x),
            "the panel is inside the left edge at {width}px: {panel:?}"
        );
        assert!(
            f32::from(panel.origin.x) + f32::from(panel.size.width)
                <= f32::from(window.origin.x) + f32::from(window.size.width),
            "the panel is inside the right edge at {width}px: {panel:?}"
        );
    }

    crate::orion_test!(
        fn settings_panel_fits_at_desktop_width(cx: &mut gpui_kit::TestAppContext) {
            assert_panel_fits(cx, 1280.0);
        }
    );

    crate::orion_test!(
        fn settings_panel_fits_at_narrow_width(cx: &mut gpui_kit::TestAppContext) {
            assert_panel_fits(cx, 480.0);
        }
    );

    crate::orion_test!(
        fn the_panel_has_one_close_control(cx: &mut gpui_kit::TestAppContext) {
            let window = cx.open_window(
                Size {
                    width: px(1280.0),
                    height: px(800.0),
                },
                |_window, cx| SettingsRoot {
                    view: cx.new(SettingsModal::new),
                    opener: cx.focus_handle(),
                },
            );
            let root = window.root(cx).expect("the settings root");
            let mut cx = gpui_kit::VisualTestContext::from_window(*window.deref(), cx);
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |view, cx| {
                    view.open_with_focus(None);
                    cx.notify();
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            let close = cx
                .debug_bounds("settings-close")
                .expect("the header close control is drawn");
            let panel = cx
                .debug_bounds("settings-panel")
                .expect("the settings panel is drawn");
            assert!(
                f32::from(close.size.width) <= 60.0,
                "the close control is a single 44px button: {close:?}"
            );
            assert!(
                f32::from(panel.origin.x + panel.size.width - close.origin.x - close.size.width)
                    <= 40.0,
                "the close control is right-aligned in the header: {close:?} {panel:?}"
            );
            assert!(
                cx.debug_bounds("settings-done").is_none(),
                "there is no second close control"
            );
        }
    );

    crate::orion_test!(
        fn about_page_draws_the_update_check_controls(cx: &mut gpui_kit::TestAppContext) {
            let window = cx.open_window(
                Size {
                    width: px(1280.0),
                    height: px(800.0),
                },
                |_window, cx| SettingsRoot {
                    view: cx.new(SettingsModal::new),
                    opener: cx.focus_handle(),
                },
            );
            let root = window.root(cx).expect("the settings root");
            let mut cx = gpui_kit::VisualTestContext::from_window(*window.deref(), cx);
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |view, cx| {
                    view.open_with_focus(None);
                    cx.notify();
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            let panel = cx
                .debug_bounds("settings-panel")
                .expect("the settings panel is drawn");
            // The About nav row's exact offset depends on the theme density
            // the harness paints with, so walk down the nav column until the
            // About page (and its button) is the one on screen.
            for dy in [300.0, 340.0, 380.0, 420.0, 460.0, 500.0] {
                let row = gpui_kit::point(panel.origin.x + px(80.0), panel.origin.y + px(dy));
                cx.simulate_click(row, gpui_kit::Modifiers::none());
                cx.run_until_parked();
                cx.update(|window, cx| window.render_frame(cx));
                if cx.debug_bounds("settings-check-updates").is_some() {
                    break;
                }
            }
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.debug_bounds("settings-check-updates").is_some(),
                "the About page draws its Check for updates button"
            );
            assert!(
                cx.debug_bounds("settings-update-status").is_some(),
                "the About page draws its update status line"
            );
        }
    );

    crate::orion_test!(
        fn devices_page_lists_a_device_and_revokes_only_on_confirm(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            use orion_core::engine::store::Store;
            use orion_core::Engine;

            let dir =
                std::env::temp_dir().join(format!("orion-devices-page-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let engine = Engine::with_store(Store::at(dir.clone()));
            let (_, issued) = engine.http("POST", "/api/devices/pair/start", &Value::Null);
            let code = issued["code"].as_str().expect("pairing code").to_string();
            let (_, paired) = engine.http(
                "POST",
                "/api/devices/pair",
                &json!({ "code": code, "label": "Phone", "role": "watch" }),
            );
            let device_id = paired["device"]["id"]
                .as_str()
                .expect("device id")
                .to_string();
            let runtime: Arc<dyn Runtime> = Arc::new(engine.clone());

            let window = cx.open_window(
                Size {
                    width: px(1280.0),
                    height: px(800.0),
                },
                |_window, cx| SettingsRoot {
                    view: cx.new(SettingsModal::new),
                    opener: cx.focus_handle(),
                },
            );
            let root = window.root(cx).expect("the settings root");
            let mut cx = gpui_kit::VisualTestContext::from_window(*window.deref(), cx);
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |view, cx| {
                    view.attach(runtime.clone(), cx);
                    view.open_with_focus(None);
                    cx.notify();
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            // Walk the nav column until the Devices page is the one on screen
            // (its row offset depends on the harness density).
            let panel = cx.debug_bounds("settings-panel").expect("panel drawn");
            for dy in (200..580).step_by(20) {
                let row =
                    gpui_kit::point(panel.origin.x + px(80.0), panel.origin.y + px(dy as f32));
                cx.simulate_click(row, gpui_kit::Modifiers::none());
                cx.run_until_parked();
                cx.update(|window, cx| window.render_frame(cx));
                if cx.debug_bounds("settings-device-pair").is_some() {
                    break;
                }
            }
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            let pair = cx
                .debug_bounds("settings-device-pair")
                .expect("the Pair new device button is drawn");
            assert!(
                f32::from(pair.size.height) >= 40.0,
                "the pair control meets the touch target: {pair:?}"
            );
            // debug_bounds takes a 'static selector; leak the formatted one.
            let revoke_selector: &'static str =
                Box::leak(format!("settings-device-revoke-{device_id}").into_boxed_str());
            let revoke = cx
                .debug_bounds(revoke_selector)
                .unwrap_or_else(|| panic!("the revoke control is drawn: {revoke_selector}"));
            assert!(
                f32::from(revoke.size.height) >= 40.0,
                "the revoke control meets the touch target: {revoke:?}"
            );
            assert!(
                f32::from(revoke.origin.x + revoke.size.width)
                    <= f32::from(panel.origin.x + panel.size.width),
                "the revoke control stays inside the panel: {revoke:?} in {panel:?}"
            );

            // First click arms the confirm; the device is still paired.
            cx.simulate_click(revoke.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            let armed =
                cx.update(|_window, app| app.global::<SettingsStore>().revoke_armed.clone());
            assert_eq!(
                armed.as_deref(),
                Some(device_id.as_str()),
                "the revoke click arms the confirm (revoke bounds: {revoke:?})"
            );
            let confirm_selector: &'static str =
                Box::leak(format!("settings-device-revoke-confirm-{device_id}").into_boxed_str());
            let confirm = cx
                .debug_bounds(confirm_selector)
                .unwrap_or_else(|| panic!("the confirm control is drawn: {confirm_selector}"));
            let (_, listed) = engine.http("GET", "/api/devices", &Value::Null);
            assert_eq!(
                listed["devices"].as_array().expect("devices").len(),
                1,
                "arming alone must not revoke"
            );

            // Confirming revokes it in the engine and drops the row.
            cx.simulate_click(confirm.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            let (_, listed) = engine.http("GET", "/api/devices", &Value::Null);
            assert_eq!(
                listed["devices"].as_array().expect("devices").len(),
                0,
                "the confirmed revoke reaches the engine"
            );
            assert!(
                cx.debug_bounds(revoke_selector).is_none(),
                "the revoked row is gone from the page"
            );

            // Pairing starts from the page and shows the code line.
            let pair = cx.debug_bounds("settings-device-pair").expect("pair drawn");
            cx.simulate_click(pair.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("settings-device-pairing-code").is_some(),
                "the pairing code line is drawn after starting a pairing"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    );

    #[::core::prelude::v1::test]
    fn wire_key_set_is_unchanged() {
        let value = Preferences::default().settings_value();
        let mut keys = value
            .as_object()
            .expect("the wire body is an object")
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "alertDone",
                "alertInput",
                "alertsOn",
                "defaultShell",
                "density",
                "keyBarExtras",
                "shellPath",
                "sidebarWidth",
                "snapshots",
                "terminalFont",
                "terminalFontSize",
                "theme",
                "uiFontSize",
                "voiceEnabled",
                "voiceModelPath",
                "windowBounds",
            ],
            "the sixteen persisted keys are unchanged"
        );
    }

    #[::core::prelude::v1::test]
    fn snapshots_preference_defaults_off() {
        assert!(
            !Preferences::default().snapshots,
            "Snapshots is off by default"
        );
        let prefs = Preferences::from_settings(&serde_json::json!({}));
        assert!(!prefs.snapshots, "an absent snapshots key stays off");
    }

    #[::core::prelude::v1::test]
    fn layout_round_trips_through_settings() {
        let prefs = Preferences {
            window_bounds: Some(WindowGeometry {
                x: 40.0,
                y: 60.0,
                width: 1440.0,
                height: 900.0,
            }),
            sidebar_width: 312.0,
            ..Preferences::default()
        };
        let restored = Preferences::from_settings(&prefs.settings_value());
        assert_eq!(restored.window_bounds, prefs.window_bounds);
        assert_eq!(restored.sidebar_width, 312.0);
    }

    #[::core::prelude::v1::test]
    fn layout_survives_a_settings_restart() {
        use orion_core::engine::store::Store;
        use orion_core::Engine;

        let dir = std::env::temp_dir().join(format!("orion-layout-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let engine = Engine::with_store(Store::at(dir.clone()));
        let body = json!({ "settings": {
            "windowBounds": { "x": 40.0, "y": 60.0, "width": 1440.0, "height": 900.0 },
            "sidebarWidth": 312.0,
        }});
        let (status, _) = engine.http("PUT", "/api/preferences", &body);
        assert_eq!(status, 200);

        let restarted = Engine::with_store(Store::at(dir));
        let (status, saved) = restarted.http("GET", "/api/preferences", &Value::Null);
        assert_eq!(status, 200);
        let prefs = Preferences::from_settings(saved.get("settings").expect("saved settings"));
        assert_eq!(
            prefs.window_bounds,
            Some(WindowGeometry {
                x: 40.0,
                y: 60.0,
                width: 1440.0,
                height: 900.0,
            })
        );
        assert_eq!(prefs.sidebar_width, 312.0);
    }

    #[::core::prelude::v1::test]
    fn alert_dependents_disable_without_changing_stored_values() {
        let mut prefs = Preferences::default();
        assert!(!alerts_dependents_disabled(&prefs));
        prefs.alerts_on = false;
        prefs.alert_input = false;
        prefs.alert_done = "off".into();
        let stored = prefs.clone();
        assert!(alerts_dependents_disabled(&prefs));
        assert_eq!(prefs, stored, "disabling is derived, not persisted");
    }

    #[::core::prelude::v1::test]
    fn single_choice_options_cover_every_wire_value() {
        let sizes = ui_size_options(Some(11));
        for key in ["auto", "11", "12", "14", "16", "18", "20"] {
            assert!(
                sizes.iter().any(|(value, _)| value.as_str() == key),
                "the interface size dropdown offers {key}"
            );
        }
        assert_eq!(ui_size_key(None), "auto");
        assert_eq!(ui_size_from_key("auto"), None);
        assert_eq!(ui_size_from_key("11"), Some(11));

        let shell_keys = orion_core::ShellKind::ALL
            .iter()
            .map(|kind| kind.wire_kind())
            .collect::<Vec<_>>();
        assert_eq!(shell_keys.len(), 5);
        assert!(shell_keys.contains(&"powershell"));
        assert!(shell_keys.contains(&"pwsh"));

        for extra in KEY_BAR_EXTRAS {
            assert!(
                !extra_description(extra).is_empty(),
                "every key bar toggle carries a description"
            );
        }
    }

    #[::core::prelude::v1::test]
    fn defaults_match_web_default_settings() {
        let prefs = Preferences::default();
        assert_eq!(prefs.theme, ThemeMode::Dark);
        assert_eq!(prefs.density, Density::Comfortable);
        assert_eq!(prefs.key_bar_extras, vec!["alt".to_string()]);
    }

    #[::core::prelude::v1::test]
    fn settings_defaults_match_orbit_defaults() {
        let prefs = Preferences::default();
        assert_eq!(prefs.theme.as_wire(), "dark");
        assert_eq!(prefs.density.as_wire(), "comfortable");
        assert_eq!(prefs.key_bar_extras, vec!["alt".to_string()]);
        assert!(prefs.alerts_on);
        assert!(prefs.alert_input);
        assert_eq!(prefs.alert_done, "long");
    }

    #[::core::prelude::v1::test]
    fn extras_sanitize_against_known_list() {
        let settings = json!({
            "theme": "light", "density": "compact",
            "keyBarExtras": ["bogus", "pipe", "ctrl-d", "pipe"],
        });
        let prefs = Preferences::from_settings(&settings);
        assert_eq!(prefs.theme, ThemeMode::Light);
        assert_eq!(prefs.density, Density::Compact);
        // Unknown entries are dropped, order follows the wire (dedup is the
        // web's `sanitizeKeyBarExtras` filter-by-list behavior).
        assert!(prefs.key_bar_extras.contains(&"pipe".to_string()));
        assert!(prefs.key_bar_extras.contains(&"ctrl-d".to_string()));
        assert!(!prefs.key_bar_extras.contains(&"bogus".to_string()));
    }

    #[::core::prelude::v1::test]
    fn extras_keys_use_encoder_vocabulary() {
        // shift+tab is accepted by encode_key (CSI Z), ctrl chords lowercase,
        // pipe/tilde/slash are single literals.
        let keys = KeyBarExtras {
            shift_tab: true,
            ctrl_d: true,
            pipe: true,
            ..Default::default()
        }
        .keys();
        assert!(keys.contains(&("⇧Tab", "shift+tab")));
        assert!(keys.contains(&("^D", "ctrl+d")));
        assert!(keys.contains(&("|", "|")));
    }

    #[::core::prelude::v1::test]
    fn default_shell_round_trips_through_settings() {
        let prefs = Preferences::default();
        let value = prefs.settings_value();
        assert_eq!(
            value.get("defaultShell").and_then(Value::as_str),
            Some(prefs.default_shell.as_str())
        );
        let restored = Preferences::from_settings(&value);
        assert_eq!(restored.default_shell, prefs.default_shell);
    }

    #[::core::prelude::v1::test]
    fn invalid_default_shell_falls_back_to_the_platform_default() {
        let settings = json!({ "defaultShell": "fish" });
        let prefs = Preferences::from_settings(&settings);
        assert_eq!(prefs.default_shell, Preferences::default().default_shell);
    }

    #[::core::prelude::v1::test]
    fn settings_value_carries_the_chosen_default_shell() {
        let prefs = Preferences {
            default_shell: "cmd".to_string(),
            ..Preferences::default()
        };
        assert_eq!(prefs.settings_value()["defaultShell"], "cmd");
    }

    #[::core::prelude::v1::test]
    fn default_shell_matches_the_current_os() {
        #[cfg(windows)]
        let expected = "powershell";
        #[cfg(target_os = "macos")]
        let expected = "zsh";
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let expected = "bash";
        assert_eq!(Preferences::default().default_shell, expected);
    }

    #[::core::prelude::v1::test]
    fn shell_path_round_trips_through_settings() {
        let mut prefs = Preferences::default();
        assert_eq!(prefs.shell_path, "");
        prefs.shell_path = "C:\\tools\\nu.exe".to_string();
        let value = prefs.settings_value();
        assert_eq!(
            value.get("shellPath").and_then(Value::as_str),
            Some("C:\\tools\\nu.exe")
        );
        let restored = Preferences::from_settings(&value);
        assert_eq!(restored.shell_path, prefs.shell_path);
    }

    #[::core::prelude::v1::test]
    fn invalid_shell_path_is_sanitized() {
        let settings = json!({ "shellPath": "  C:\\Program Files\\pwsh.exe\n  " });
        let prefs = Preferences::from_settings(&settings);
        assert_eq!(prefs.shell_path, "C:\\Program Files\\pwsh.exe");

        let settings = json!({ "shellPath": "C:\\a\u{0}b\u{1f}c.exe" });
        let prefs = Preferences::from_settings(&settings);
        assert_eq!(prefs.shell_path, "C:\\abc.exe");

        let long = "a".repeat(2000);
        let settings = json!({ "shellPath": long });
        let prefs = Preferences::from_settings(&settings);
        assert_eq!(prefs.shell_path.chars().count(), 1024);
    }

    #[::core::prelude::v1::test]
    fn terminal_font_defaults_are_non_empty_and_monospace() {
        let prefs = Preferences::default();
        assert_eq!(
            prefs.terminal_font,
            crate::terminal_font::TERMINAL_FONT_STACK,
            "the default family is the explicit monospace stack"
        );
        assert!(!prefs.terminal_font.is_empty());
        let families = crate::terminal_font::terminal_font_families(&prefs.terminal_font);
        assert!(
            families
                .iter()
                .any(|name| !crate::terminal_font::is_symbol_family(name)),
            "a real monospace face is available for cell sizing: {families:?}"
        );
        assert!(
            families
                .iter()
                .any(|name| crate::terminal_font::is_symbol_family(name)),
            "the symbols-only face stays in the stack for glyph fallback"
        );
    }

    #[::core::prelude::v1::test]
    fn about_reports_the_running_version_and_protocol() {
        let text = about_text();
        assert!(
            text.contains(env!("CARGO_PKG_VERSION")),
            "About shows the binary version: {text}"
        );
        assert!(
            text.contains(&orion_core::runtime::PROTOCOL_VERSION.to_string()),
            "About shows the wire protocol: {text}"
        );
    }

    #[::core::prelude::v1::test]
    fn update_status_text_covers_the_cached_states() {
        assert_eq!(
            update_status_text(&json!({})),
            "Not checked yet",
            "no check yet reads as not checked"
        );
        assert_eq!(
            SettingsStore::default().update_status,
            None,
            "the store starts with no check on record"
        );
        assert_eq!(
            update_status_text(&json!({ "pending": true })),
            "Checking for updates…"
        );
        assert_eq!(
            update_status_text(&json!({
                "update_available": true,
                "latest_version": "v2.0.0",
            })),
            "Update available: v2.0.0"
        );
        assert_eq!(
            update_status_text(&json!({
                "update_available": false,
                "checked_at": "2026-12-09T00:00:00Z",
            })),
            "Up to date (checked 2026-12-09T00:00:00Z)"
        );
        assert_eq!(
            update_status_text(&json!({ "error": "rate_limited" })),
            "Check failed: rate_limited"
        );
        let raw = update_status_text(&json!({
            "error": "boom https://api.github.com/repos/noemarch/orion/releases/latest"
        }));
        assert_eq!(
            raw, "Check failed: unknown error",
            "a non-taxonomy error never reaches the screen verbatim"
        );
        assert!(!raw.contains("boom"), "no raw error text leaks: {raw}");
    }

    #[::core::prelude::v1::test]
    fn devices_parse_from_the_wire_body() {
        let body = json!({ "devices": [
            { "id": "d1", "label": "Phone", "role": "watch",
              "created_at": "2026-12-01", "last_seen_at": "2026-12-10" },
            { "id": "d2", "label": "Tablet", "role": "drive",
              "created_at": "2026-12-02", "last_seen_at": null },
            { "label": "no id", "role": "watch" },
        ]});
        let devices = devices_from_body(&body);
        assert_eq!(devices.len(), 2, "rows without an id are skipped");
        assert_eq!(devices[0].role, "watch");
        assert_eq!(devices[0].last_seen_at.as_deref(), Some("2026-12-10"));
        assert_eq!(devices[1].last_seen_at, None);
        assert!(device_detail_text(&devices[0]).contains("Last seen 2026-12-10"));
        assert!(device_detail_text(&devices[1]).contains("Last seen never"));
        assert!(devices_from_body(&json!({})).is_empty());
        assert!(pairing_status_text("123456", "2026-12-12T10:00:00Z").contains("watch"));
        assert!(pairing_status_text("123456", "2026-12-12T10:00:00Z").contains("123456"));
    }

    #[::core::prelude::v1::test]
    fn revoke_arms_before_it_removes_anything() {
        let mut store = SettingsStore {
            devices: vec![PairedDevice {
                id: "d1".to_string(),
                label: "Phone".to_string(),
                role: "watch".to_string(),
                created_at: "2026-12-01".to_string(),
                last_seen_at: None,
            }],
            ..Default::default()
        };
        // First click only arms the confirm state; the row stays.
        store.arm_revoke("d1");
        assert_eq!(store.devices.len(), 1);
        assert_eq!(store.revoke_armed.as_deref(), Some("d1"));
        // Cancel disarms without touching the list.
        store.cancel_revoke();
        assert_eq!(store.revoke_armed, None);
        assert_eq!(store.devices.len(), 1);
        // The confirmed path drops the row and clears the armed state.
        store.arm_revoke("d1");
        store.forget_device("d1");
        assert!(store.devices.is_empty());
        assert_eq!(store.revoke_armed, None);
    }

    #[cfg(windows)]
    #[::core::prelude::v1::test]
    fn model_download_lines_name_the_state_and_result() {
        assert_eq!(ModelDownload::default().line(), "Not downloaded");
        assert_eq!(ModelDownload::Running.line(), "Downloading…");
        assert_eq!(ModelDownload::Done.line(), "Downloaded");
        assert_eq!(
            ModelDownload::Failed("No connection.".into()).line(),
            "Download failed. No connection."
        );
    }

    #[::core::prelude::v1::test]
    fn interface_font_size_defaults_to_following_density() {
        assert_eq!(Preferences::default().ui_font_size, None);
        assert_eq!(
            Preferences::from_settings(&json!({})).ui_font_size,
            None,
            "a record with no uiFontSize follows the density"
        );
    }

    #[::core::prelude::v1::test]
    fn interface_font_size_round_trips_through_settings() {
        let prefs = Preferences {
            ui_font_size: Some(18),
            ..Preferences::default()
        };
        let value = prefs.settings_value();
        assert_eq!(value["uiFontSize"], 18);
        assert_eq!(Preferences::from_settings(&value).ui_font_size, Some(18));
    }

    #[::core::prelude::v1::test]
    fn interface_font_size_is_clamped_to_the_supported_range() {
        let too_small = Preferences::from_settings(&json!({ "uiFontSize": 5 }));
        let too_large = Preferences::from_settings(&json!({ "uiFontSize": 99 }));
        let non_numeric = Preferences::from_settings(&json!({ "uiFontSize": "big" }));
        assert_eq!(too_small.ui_font_size, None);
        assert_eq!(too_large.ui_font_size, None);
        assert_eq!(non_numeric.ui_font_size, None);
        assert_eq!(
            Preferences::from_settings(&json!({ "uiFontSize": 11 })).ui_font_size,
            Some(11)
        );
        assert_eq!(
            Preferences::from_settings(&json!({ "uiFontSize": 20 })).ui_font_size,
            Some(20)
        );
    }

    #[::core::prelude::v1::test]
    fn terminal_font_defaults_keep_an_explicit_size() {
        let prefs = Preferences::default();
        assert_eq!(
            prefs.terminal_font_size, 13,
            "an explicit pixel size is carried"
        );
        let restored = Preferences::from_settings(&json!({}));
        assert_eq!(restored.terminal_font, prefs.terminal_font);
        assert_eq!(restored.terminal_font_size, prefs.terminal_font_size);
    }
}
