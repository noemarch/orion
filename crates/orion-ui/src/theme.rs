//! Theme tokens (DESIGN.md §2, the generated table — the source of truth;
//! values mirrored value-for-value). The default palette is the Orca neutral
//! family: near-black zinc ground in dark, paper zinc in light, with no
//! saturated chrome accent. The legacy, Herd-reference and `restyle_*` token
//! groups are retuned lockstep over that one neutral ramp, so panels that
//! meet at a seam agree whichever group painted them; the additive
//! `surface_canvas`/`diff_*` tokens keep their own names for callers.
//!
//! Usage: views call [`Theme::current()`] in `render` and bind its tokens to
//! backgrounds/text. The app sets the current theme from saved preferences.
//! A module-level accessor is used instead of threading `Theme` through every
//! constructor; the accessor is the single seam, so swapping it for DI later
//! does not touch call sites.
//!
//! Density (DESIGN.md §1): comfortable/compact scales spacing and text
//! without changing information architecture. [`Theme::density_scale`]
//! multiplies spacing tokens; text sizes use [`Theme::text_size`].

use gpui_kit::{px, rgb, rgba, App, Hsla, Rgba};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{LazyLock, Mutex};

/// Shared physical-size tokens from DESIGN.md §Scale (issue #16).
///
/// These are fixed physical minimums, not density-scaled values: the touch
/// target stays 44px even in compact density. Read them directly rather than
/// multiplying by [`Theme::density_scale`].
pub const TOUCH_TARGET_PX: f32 = 44.0;
pub const ICON_SIZE_PX: f32 = 18.0;
pub const MARK_SIZE_PX: f32 = 22.0;
pub const AVATAR_SIZE_PX: f32 = 32.0;
pub const AVATAR_SIZE_COMPACT_PX: f32 = 26.0;
pub const DOT_SIZE_PX: f32 = 7.0;

/// Standard icon size for a given UI scale (DESIGN.md §Scale).
pub fn scaled_icon_size(scale: f32) -> f32 {
    ICON_SIZE_PX * scale
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_wire(self) -> &'static str {
        match self {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    pub fn from_wire(s: &str) -> Self {
        match s {
            "light" => ThemeMode::Light,
            _ => ThemeMode::Dark,
        }
    }
}

/// UI density, persisted as `settings.density` ("comfortable"/"compact").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

impl Density {
    pub fn as_wire(self) -> &'static str {
        match self {
            Density::Comfortable => "comfortable",
            Density::Compact => "compact",
        }
    }

    pub fn from_wire(s: &str) -> Self {
        match s {
            "compact" => Density::Compact,
            _ => Density::Comfortable,
        }
    }
}

/// One palette generation: Quiet Slate dark is the default (DESIGN.md §1).
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub mode: ThemeMode,
    pub density: Density,
    /// The chosen body size in px (`uiFontSize`), or `None` to follow density.
    pub ui_font_size: Option<u8>,
    /// Surface/base `--bg`.
    pub surface_base: Rgba,
    /// Surface/panel `--bg-panel`.
    pub surface_panel: Rgba,
    /// Surface/elevated `--bg-elevated`.
    pub surface_elevated: Rgba,
    /// Surface/hover `--bg-hover`.
    pub surface_hover: Rgba,
    /// Surface/input `--bg-input`.
    pub surface_input: Rgba,
    /// `--border`.
    pub border: Rgba,
    /// `--border-strong`.
    pub border_strong: Rgba,
    /// Text/primary `--text`.
    pub text: Rgba,
    /// Text/dim `--text-dim`.
    pub text_dim: Rgba,
    /// Text/strong `--text-strong`.
    pub text_strong: Rgba,
    /// Accent `--accent` — the neutral focus-ring gray; there is no saturated
    /// chrome accent (the old rose is retired, not reassigned).
    pub accent: Rgba,
    /// Accent/tint `--accent-tint`.
    pub accent_tint: Rgba,
    /// Primary `--primary`.
    pub primary: Rgba,
    /// Primary/hover `--primary-hover`.
    pub primary_hover: Rgba,
    /// Primary/text `--primary-text`.
    pub primary_text: Rgba,
    /// Primary/tint `--primary-tint`.
    pub primary_tint: Rgba,
    /// Syntax/keyword `--syntax-keyword`.
    pub syntax_keyword: Rgba,
    /// Syntax/string `--syntax-string`.
    pub syntax_string: Rgba,
    /// Syntax/number `--syntax-number`.
    pub syntax_number: Rgba,
    /// Syntax/type `--syntax-type`.
    pub syntax_type: Rgba,
    /// Syntax/variable `--syntax-variable`.
    pub syntax_variable: Rgba,
    /// Syntax/meta `--syntax-meta`.
    pub syntax_meta: Rgba,
    /// Status/idle `--status-idle`.
    pub status_idle: Rgba,
    /// Status/working `--status-working` (#7fc4de dark).
    pub status_working: Rgba,
    /// Status/blocked `--status-blocked`.
    pub status_blocked: Rgba,
    /// Status/done `--status-done`.
    pub status_done: Rgba,
    /// Working/tint `--status-working-tint`.
    pub status_working_tint: Rgba,
    /// Blocked/tint `--status-blocked-tint`.
    pub status_blocked_tint: Rgba,
    /// Done/tint `--status-done-tint`.
    pub status_done_tint: Rgba,
    /// Indicator/working `--indicator-working` (sidebar RUN pulse).
    pub indicator_working: Rgba,
    /// Indicator/blocked `--indicator-blocked` (sidebar ERROR).
    pub indicator_blocked: Rgba,
    /// Indicator/done `--indicator-done` (sidebar DONE).
    pub indicator_done: Rgba,
    /// Indicator/idle `--indicator-idle`.
    pub indicator_idle: Rgba,
    /// Indicator/unknown `--indicator-unknown`.
    pub indicator_unknown: Rgba,
    /// Danger/text `--danger-text`.
    pub danger_text: Rgba,
    /// Danger/tint `--danger-tint`.
    pub danger_tint: Rgba,
    /// Notice `--notice`.
    pub notice: Rgba,
    /// Overlay/scrim `--scrim`.
    pub scrim: Rgba,
    /// Terminal/background `--term-bg`.
    pub term_bg: Rgba,
    /// Terminal/foreground `--term-fg`.
    pub term_fg: Rgba,
    /// Terminal/cursor `--term-cursor`.
    pub term_cursor: Rgba,
    /// Terminal/selection `--term-selection`.
    pub term_selection: Rgba,

    // The Herd-reference palette (DESIGN.md §2, generated table). Additive:
    // every token above keeps its Quiet Slate value, so existing views are
    // untouched.
    /// App canvas `--surface-canvas`: the deepest ground, behind every panel.
    pub surface_canvas: Rgba,
    /// Bare surface `--surface-subtle`: gutters and inset fills one step off the canvas.
    pub surface_subtle: Rgba,
    /// Raised card `--surface-raised`: a panel lifted off the canvas.
    pub surface_raised: Rgba,
    /// Raised card, level 2 `--surface-raised-2`: a panel nested in a raised card.
    pub surface_raised_2: Rgba,
    /// Raised card, level 3 `--surface-raised-3`: the deepest nesting before an edge is needed.
    pub surface_raised_3: Rgba,
    /// Hairline divider `--border-soft`: the quiet edge between adjacent rows.
    pub border_soft: Rgba,
    /// Secondary text `--text-muted`: labels and metadata beside primary text.
    pub text_muted: Rgba,
    /// Tertiary text `--text-faint`: placeholders, counts and disabled labels.
    pub text_faint: Rgba,
    /// Accent emphasis `--accent-emphasis`: the loud end of the accent, for selected marks.
    pub accent_emphasis: Rgba,
    /// Informational blue `--info-blue`: hints and neutral notices.
    pub info_blue: Rgba,
    /// Diff add `--diff-add`: the added-line marker and its `+` glyph.
    pub diff_add: Rgba,
    /// Diff del `--diff-del`: the removed-line marker and its `-` glyph.
    pub diff_del: Rgba,
    /// Warning amber `--warning-amber`: cautions that are not errors.
    pub warning_amber: Rgba,
    /// Review purple `--review-purple`: review and comment affordances in a diff.
    pub review_purple: Rgba,
    /// Diff add fill `--diff-add-fill`: the added-line background wash.
    pub diff_add_fill: Rgba,
    /// Diff del fill `--diff-del-fill`: the removed-line background wash.
    pub diff_del_fill: Rgba,
    /// Diff gutter `--diff-gutter`: the line-number gutter background.
    pub diff_gutter: Rgba,
    /// Diff hunk background `--diff-hunk-bg`: the `@@` hunk-header strip.
    pub diff_hunk_bg: Rgba,
    /// Diff hunk text `--diff-hunk-text`: the `@@` hunk-header label.
    pub diff_hunk_text: Rgba,
    /// Diff code `--diff-code`: unchanged code text.
    pub diff_code: Rgba,
    /// Diff add text `--diff-add-text`: added code text on [`Theme::diff_add_fill`].
    pub diff_add_text: Rgba,
    /// Diff del text `--diff-del-text`: removed code text on [`Theme::diff_del_fill`].
    pub diff_del_text: Rgba,
    /// Composer background `--composer-bg`: the prompt input's ground.
    pub composer_bg: Rgba,
    /// Composer border `--composer-border`: the prompt input's edge.
    pub composer_border: Rgba,
    /// Status link `--status-link`: connection and session text in the status bar.
    pub status_link: Rgba,
    /// Tab active background `--tab-active-bg`: the selected tab's ground.
    pub tab_active_bg: Rgba,
    /// Tab active marker `--tab-active-marker`: the selected tab's top marker.
    pub tab_active_marker: Rgba,
    /// Inline code background `--inline-code-bg`: a code span in prose.
    pub inline_code_bg: Rgba,
    /// Inline code text `--inline-code-text`: a code span's text in prose.
    pub inline_code_text: Rgba,
    /// Link blue `--link-blue`: links inside prose and the review pane.
    pub link_blue: Rgba,
    /// Scrollbar thumb `--scrollbar-thumb`: the draggable scrollbar thumb.
    pub scrollbar_thumb: Rgba,
    /// Chip border `--chip-border`: the edge of a filter or label chip.
    pub chip_border: Rgba,
    /// Badge border `--badge-border`: the edge of a count badge.
    pub badge_border: Rgba,
    /// Badge background `--badge-bg`: the ground of a count badge.
    pub badge_bg: Rgba,
    /// Code comment `--code-comment`: comments and doc lines in highlighted code.
    pub code_comment: Rgba,

    // Phase 1 restyle palette (approved tokens). Additive: every palette above
    // keeps its value, so existing views and `sync_gpui_kit` are untouched.
    // These fields back the token accessors below; raw hex lives only here.
    /// `--window-bg`: the application window's ground.
    pub restyle_window_bg: Rgba,
    /// `--panel-bg`: a panel's ground.
    pub restyle_panel_bg: Rgba,
    /// `--hover-bg`: a hovered row's ground.
    pub restyle_hover_bg: Rgba,
    /// `--selected-bg`: a selected row's ground.
    pub restyle_selected_bg: Rgba,
    /// `--block-prompt-bg`: a prompt block's ground.
    pub restyle_block_prompt_bg: Rgba,
    /// `--block-output-bg`: an output block's ground.
    pub restyle_block_output_bg: Rgba,
    /// `--border-subtle`: the quietest divider edge.
    pub restyle_border_subtle: Rgba,
    /// `--text-primary`: primary body text.
    pub restyle_text_primary: Rgba,
    /// `--text-muted`: secondary text.
    pub restyle_text_muted: Rgba,
    /// `--text-dim`: tertiary text.
    pub restyle_text_dim: Rgba,
    /// `--accent`: neutral white/ink, for active-tab underlines and small highlights only.
    pub restyle_accent: Rgba,
    /// `--code-accent`: neutral gray, for file paths and inline code.
    pub restyle_code_accent: Rgba,
    /// `--state-attention`: amber attention state.
    pub restyle_state_attention: Rgba,
    /// `--diff-add-text`: added code text.
    pub restyle_diff_add_text: Rgba,
    /// `--diff-remove-text`: removed code text.
    pub restyle_diff_remove_text: Rgba,
    /// `--diff-add-bg`: added-line background wash.
    pub restyle_diff_add_bg: Rgba,
    /// `--diff-remove-bg`: removed-line background wash.
    pub restyle_diff_remove_bg: Rgba,
    /// `--diff-hunk-bg`: the `@@` hunk-header strip.
    pub restyle_diff_hunk_bg: Rgba,
    /// `--close-hover-bg`: the red fill of the close control on hover.
    pub restyle_close_hover_bg: Rgba,
    /// `--close-hover-fg`: the icon color on the close control's red hover.
    pub restyle_close_hover_fg: Rgba,
}

fn tint(hex: u32, alpha_pct: u8) -> Rgba {
    let a = ((alpha_pct as u32 * 255) + 50) / 100;
    rgba((hex << 8) | a)
}

impl Theme {
    pub const TOUCH_TARGET_PX: f32 = crate::theme::TOUCH_TARGET_PX;
    pub const ICON_SIZE_PX: f32 = crate::theme::ICON_SIZE_PX;
    pub const MARK_SIZE_PX: f32 = crate::theme::MARK_SIZE_PX;
    pub const AVATAR_SIZE_PX: f32 = crate::theme::AVATAR_SIZE_PX;
    pub const AVATAR_SIZE_COMPACT_PX: f32 = crate::theme::AVATAR_SIZE_COMPACT_PX;
    pub const DOT_SIZE_PX: f32 = crate::theme::DOT_SIZE_PX;

    /// Quiet Slate dark (DESIGN.md §2, dark column). The default before
    /// settings load (DESIGN.md §1).
    pub fn dark() -> Self {
        Self::for_mode(ThemeMode::Dark, Density::Comfortable)
    }

    /// Quiet Slate light (DESIGN.md §2, light column).
    pub fn light() -> Self {
        Self::for_mode(ThemeMode::Light, Density::Comfortable)
    }

    pub fn for_mode(mode: ThemeMode, density: Density) -> Self {
        match mode {
            ThemeMode::Dark => Theme {
                mode,
                density,
                ui_font_size: None,
                surface_base: rgb(0x0a0a0b),
                surface_panel: rgb(0x131315),
                surface_elevated: rgb(0x1c1c1f),
                surface_hover: rgb(0x212124),
                surface_input: rgb(0x101012),
                border: rgb(0x26262a),
                border_strong: rgb(0x3a3a3e),
                text: rgb(0xececec),
                text_dim: rgb(0xa1a1aa),
                text_strong: rgb(0xffffff),
                accent: rgb(0xd4d4d8),
                accent_tint: tint(0xd4d4d8, 12),
                primary: rgb(0xf4f4f5),
                primary_hover: rgb(0xe4e4e7),
                primary_text: rgb(0x0a0a0b),
                primary_tint: tint(0xf4f4f5, 16),
                syntax_keyword: rgb(0xbb9af7),
                syntax_string: rgb(0x9ece6a),
                syntax_number: rgb(0xff9e64),
                syntax_type: rgb(0x7dcfff),
                syntax_variable: rgb(0xc0caf5),
                syntax_meta: rgb(0xb49dd6),
                status_idle: rgb(0x71717a),
                status_working: rgb(0xececec),
                status_blocked: rgb(0xe5b84b),
                status_done: rgb(0x3fb950),
                status_working_tint: tint(0xececec, 14),
                status_blocked_tint: tint(0xe5b84b, 14),
                status_done_tint: tint(0x3fb950, 14),
                indicator_working: rgb(0xececec),
                indicator_blocked: rgb(0xf85149),
                indicator_done: rgb(0x3fb950),
                indicator_idle: rgb(0x71717a),
                indicator_unknown: rgb(0x71717a),
                danger_text: rgb(0xf3a3a3),
                danger_tint: tint(0xf85149, 12),
                notice: rgb(0xe5b84b),
                scrim: rgba(0x000000b3),
                term_bg: rgb(0x0a0a0b),
                term_fg: rgb(0xececec),
                term_cursor: rgb(0xe4e4e7),
                term_selection: rgb(0x2a2a2e),
                surface_canvas: rgb(0x0a0a0b),
                surface_subtle: rgb(0x131315),
                surface_raised: rgb(0x161618),
                surface_raised_2: rgb(0x1c1c1f),
                surface_raised_3: rgb(0x26262a),
                border_soft: rgb(0x1e1e21),
                text_muted: rgb(0xa1a1aa),
                text_faint: rgb(0x71717a),
                accent_emphasis: rgb(0xe4e4e7),
                info_blue: rgb(0xececec),
                diff_add: rgb(0x3fb950),
                diff_del: rgb(0xf85149),
                warning_amber: rgb(0xe5b84b),
                review_purple: rgb(0xa1a1aa),
                diff_add_fill: tint(0x3fb950, 10),
                diff_del_fill: tint(0xf85149, 10),
                diff_gutter: rgb(0x131315),
                diff_hunk_bg: rgb(0x1c1c1f),
                diff_hunk_text: rgb(0xa1a1aa),
                diff_code: rgb(0xececec),
                diff_add_text: rgb(0x7ee2a0),
                diff_del_text: rgb(0xf3a3a3),
                composer_bg: rgb(0x101012),
                composer_border: rgb(0x3a3a3e),
                status_link: rgb(0xa1a1aa),
                tab_active_bg: rgb(0x161618),
                tab_active_marker: rgb(0xe4e4e7),
                inline_code_bg: rgb(0x26262a),
                inline_code_text: rgb(0xa1a1aa),
                link_blue: rgb(0xececec),
                scrollbar_thumb: rgb(0x2e2e33),
                chip_border: rgb(0x3f3f46),
                badge_border: rgb(0x3a3a3e),
                badge_bg: rgb(0x26262a),
                code_comment: rgb(0x71717a),
                restyle_window_bg: rgb(0x0a0a0b),
                restyle_panel_bg: rgb(0x131315),
                restyle_hover_bg: rgb(0x212124),
                restyle_selected_bg: rgb(0x2a2a2e),
                restyle_block_prompt_bg: rgb(0x1f1f23),
                restyle_block_output_bg: rgb(0x17171a),
                restyle_border_subtle: rgb(0x1e1e21),
                restyle_text_primary: rgb(0xececec),
                restyle_text_muted: rgb(0xa1a1aa),
                // One step over `text_faint` (#71717a): a tertiary tier, not a
                // second copy of the faintest one.
                restyle_text_dim: rgb(0x8b8b93),
                restyle_accent: rgb(0xe4e4e7),
                restyle_code_accent: rgb(0xd4d4d8),
                restyle_state_attention: rgb(0xe5b84b),
                restyle_diff_add_text: rgb(0x7ee2a0),
                restyle_diff_remove_text: rgb(0xf3a3a3),
                restyle_diff_add_bg: tint(0x3fb950, 10),
                restyle_diff_remove_bg: tint(0xf85149, 10),
                restyle_diff_hunk_bg: rgb(0x1c1c1f),
                restyle_close_hover_bg: rgb(0xd73a49),
                restyle_close_hover_fg: rgb(0xffffff),
            },
            ThemeMode::Light => Theme {
                mode,
                density,
                ui_font_size: None,
                surface_base: rgb(0xfafafa),
                surface_panel: rgb(0xffffff),
                surface_elevated: rgb(0xf4f4f5),
                surface_hover: rgb(0xececee),
                surface_input: rgb(0xffffff),
                border: rgb(0xe4e4e7),
                border_strong: rgb(0xd4d4d8),
                text: rgb(0x18181b),
                text_dim: rgb(0x52525b),
                text_strong: rgb(0x09090b),
                accent: rgb(0x18181b),
                accent_tint: tint(0x18181b, 10),
                primary: rgb(0x18181b),
                primary_hover: rgb(0x27272a),
                primary_text: rgb(0xfafafa),
                primary_tint: tint(0x18181b, 14),
                syntax_keyword: rgb(0xa33a17),
                syntax_string: rgb(0x4b6b18),
                syntax_number: rgb(0x8a3f7a),
                syntax_type: rgb(0x155a72),
                syntax_variable: rgb(0x7a5418),
                syntax_meta: rgb(0x5d4791),
                status_idle: rgb(0x71717a),
                status_working: rgb(0x18181b),
                status_blocked: rgb(0x9a6a00),
                status_done: rgb(0x1a7f37),
                status_working_tint: tint(0x18181b, 12),
                status_blocked_tint: tint(0x9a6a00, 12),
                status_done_tint: tint(0x1a7f37, 12),
                indicator_working: rgb(0x18181b),
                indicator_blocked: rgb(0xcf222e),
                indicator_done: rgb(0x1a7f37),
                indicator_idle: rgb(0x71717a),
                indicator_unknown: rgb(0x71717a),
                danger_text: rgb(0x8f1d1d),
                danger_tint: tint(0xcf222e, 10),
                notice: rgb(0x9a6a00),
                scrim: rgba(0x00000052),
                term_bg: rgb(0xfafafa),
                term_fg: rgb(0x18181b),
                term_cursor: rgb(0x18181b),
                term_selection: rgb(0xe4e4e7),
                surface_canvas: rgb(0xfafafa),
                surface_subtle: rgb(0xffffff),
                surface_raised: rgb(0xf4f4f5),
                surface_raised_2: rgb(0xececee),
                surface_raised_3: rgb(0xe4e4e7),
                border_soft: rgb(0xe4e4e7),
                text_muted: rgb(0x52525b),
                text_faint: rgb(0x71717a),
                accent_emphasis: rgb(0x09090b),
                info_blue: rgb(0x18181b),
                diff_add: rgb(0x1a7f37),
                diff_del: rgb(0xcf222e),
                warning_amber: rgb(0x9a6a00),
                review_purple: rgb(0x52525b),
                diff_add_fill: tint(0x1a7f37, 10),
                diff_del_fill: tint(0xcf222e, 10),
                diff_gutter: rgb(0xffffff),
                diff_hunk_bg: rgb(0xf4f4f5),
                diff_hunk_text: rgb(0x52525b),
                diff_code: rgb(0x18181b),
                diff_add_text: rgb(0x1a7f37),
                diff_del_text: rgb(0xb62324),
                composer_bg: rgb(0xffffff),
                composer_border: rgb(0xd4d4d8),
                status_link: rgb(0x52525b),
                tab_active_bg: rgb(0xf4f4f5),
                tab_active_marker: rgb(0x18181b),
                inline_code_bg: rgb(0xe4e4e7),
                inline_code_text: rgb(0x52525b),
                link_blue: rgb(0x18181b),
                scrollbar_thumb: rgb(0xd4d4d8),
                chip_border: rgb(0xa1a1aa),
                badge_border: rgb(0xd4d4d8),
                badge_bg: rgb(0xe4e4e7),
                code_comment: rgb(0x71717a),
                restyle_window_bg: rgb(0xfafafa),
                restyle_panel_bg: rgb(0xffffff),
                restyle_hover_bg: rgb(0xececee),
                restyle_selected_bg: rgb(0xe4e4e7),
                restyle_block_prompt_bg: rgb(0xececee),
                restyle_block_output_bg: rgb(0xf4f4f5),
                // The light ground and panel are both near-white, so the
                // column edge carries the hierarchy the dark mode gets from
                // its ground/panel step.
                restyle_border_subtle: rgb(0xe4e4e7),
                restyle_text_primary: rgb(0x18181b),
                restyle_text_muted: rgb(0x52525b),
                // One step over `text_faint` (#71717a), mirroring dark.
                restyle_text_dim: rgb(0x5f5f67),
                restyle_accent: rgb(0x18181b),
                restyle_code_accent: rgb(0x3f3f46),
                restyle_state_attention: rgb(0x9a6a00),
                restyle_diff_add_text: rgb(0x1a7f37),
                restyle_diff_remove_text: rgb(0xb62324),
                restyle_diff_add_bg: tint(0x1a7f37, 10),
                restyle_diff_remove_bg: tint(0xcf222e, 10),
                restyle_diff_hunk_bg: rgb(0xf4f4f5),
                restyle_close_hover_bg: rgb(0xb42331),
                restyle_close_hover_fg: rgb(0xffffff),
            },
        }
    }

    pub fn for_preferences(mode: ThemeMode, density: Density, ui_font_size: Option<u8>) -> Self {
        Theme {
            ui_font_size: ui_font_size.filter(|size| (11..=20).contains(size)),
            ..Self::for_mode(mode, density)
        }
    }

    /// The live theme. Falls back to Quiet Slate dark with comfortable
    /// density before the app installs saved preferences.
    ///
    /// A read is one relaxed atomic load, not a `Mutex` lock: the palette is a
    /// pure function of (mode, density), and every `set_current` caller passes
    /// a `for_mode` value (or its `dark()`/`light()` wrappers), so the two
    /// packed bits reconstruct the exact Theme (see `CURRENT_KEY`).
    pub fn current() -> Theme {
        let key = CURRENT_KEY.load(Ordering::Relaxed);
        let mode = if key & MODE_BIT != 0 {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        let density = if key & DENSITY_BIT != 0 {
            Density::Compact
        } else {
            Density::Comfortable
        };
        let ui_font_size = match CURRENT_UI_FONT_SIZE.load(Ordering::Relaxed) {
            0 => None,
            size => Some(size),
        };
        Theme::for_preferences(mode, density, ui_font_size)
    }

    /// Install the theme every view reads via [`Theme::current()`].
    ///
    /// Only the (mode, density) key is stored; see [`Theme::current`] for the
    /// caller invariant that makes this lossless.
    pub fn set_current(theme: Theme) {
        let mut key = 0u8;
        if theme.mode == ThemeMode::Light {
            key |= MODE_BIT;
        }
        if theme.density == Density::Compact {
            key |= DENSITY_BIT;
        }
        CURRENT_KEY.store(key, Ordering::Relaxed);
        CURRENT_UI_FONT_SIZE.store(theme.ui_font_size.unwrap_or(0), Ordering::Relaxed);
    }

    /// The ratio between the chosen body size and the density's body size.
    pub fn ui_scale(self) -> f32 {
        self.text_size() / self.density_body_size()
    }

    /// Standard icon size scaled by the interface's UI scale (DESIGN.md §Scale).
    pub fn scaled_icon_size(&self) -> gpui_kit::Pixels {
        px(ICON_SIZE_PX * self.ui_scale())
    }

    fn density_body_size(self) -> f32 {
        match self.density {
            Density::Comfortable => 14.0,
            Density::Compact => 13.0,
        }
    }

    /// Spacing/text scale for the density (DESIGN.md §1: scales without
    /// changing information architecture).
    pub fn density_scale(self) -> f32 {
        match self.density {
            Density::Comfortable => 1.0,
            Density::Compact => 0.85,
        }
    }

    /// Body text size in px for the density (comfortable 14, compact 13 —
    /// `BODY_FONT` in `src/lib/settings.ts`).
    pub fn text_size(self) -> f32 {
        self.ui_font_size
            .map_or_else(|| self.density_body_size(), f32::from)
    }

    /// Chat prose size in px for the density (comfortable 15, compact 14 —
    /// `--fs-chat`, DESIGN.md §Scale).
    pub fn chat_prose_size(self) -> f32 {
        self.ui_scale()
            * match self.density {
                Density::Comfortable => 15.0,
                Density::Compact => 14.0,
            }
    }

    /// Chat code size in px for the density (comfortable 13, compact 12 —
    /// `--fs-sm`).
    pub fn chat_code_size(self) -> f32 {
        self.ui_scale()
            * match self.density {
                Density::Comfortable => 13.0,
                Density::Compact => 12.0,
            }
    }

    /// A markdown heading's size in px: h1 is `--fs-xl` (18/17), h2 `--fs-lg`
    /// (16/15), h3 and below the prose size (`--fs-chat`).
    pub fn chat_heading_size(self, level: u8) -> f32 {
        match (level, self.density) {
            (1, Density::Comfortable) => 18.0 * self.ui_scale(),
            (1, Density::Compact) => 17.0 * self.ui_scale(),
            (2, Density::Comfortable) => 16.0 * self.ui_scale(),
            (2, Density::Compact) => 15.0 * self.ui_scale(),
            _ => self.chat_prose_size(),
        }
    }

    /// Row height in px for the density (32 comfortable, 28 compact).
    pub fn row_height(self) -> f32 {
        match self.density {
            Density::Comfortable => 32.0,
            Density::Compact => 28.0,
        }
    }

    /// `window_bg` — the application window's ground.
    pub fn window_bg(&self) -> Rgba {
        self.restyle_window_bg
    }

    /// `panel_bg` — a panel's ground.
    pub fn panel_bg(&self) -> Rgba {
        self.restyle_panel_bg
    }

    /// `hover_bg` — a hovered row's ground.
    pub fn hover_bg(&self) -> Rgba {
        self.restyle_hover_bg
    }

    /// `selected_bg` — a selected row's ground.
    pub fn selected_bg(&self) -> Rgba {
        self.restyle_selected_bg
    }

    /// `block_prompt_bg` — a prompt block's ground.
    pub fn block_prompt_bg(&self) -> Rgba {
        self.restyle_block_prompt_bg
    }

    /// `block_output_bg` — an output block's ground.
    pub fn block_output_bg(&self) -> Rgba {
        self.restyle_block_output_bg
    }

    /// `border_subtle` — the quietest divider edge.
    pub fn border_subtle(&self) -> Rgba {
        self.restyle_border_subtle
    }

    /// `text_primary` — primary body text.
    pub fn text_primary(&self) -> Rgba {
        self.restyle_text_primary
    }

    /// `text_muted` — secondary text. Prefixed because the legacy field of the
    /// same name holds the original Quiet Slate value.
    pub fn token_text_muted(&self) -> Rgba {
        self.restyle_text_muted
    }

    /// `text_dim` — tertiary text.
    pub fn token_text_dim(&self) -> Rgba {
        self.restyle_text_dim
    }

    /// `accent` — neutral, for active-tab underlines and small highlights only.
    pub fn token_accent(&self) -> Rgba {
        self.restyle_accent
    }

    /// `code_accent` — neutral gray, for file paths and inline code.
    pub fn code_accent(&self) -> Rgba {
        self.restyle_code_accent
    }

    /// `state_attention` — amber attention state.
    pub fn state_attention(&self) -> Rgba {
        self.restyle_state_attention
    }

    /// `diff_add_text` — added code text.
    pub fn token_diff_add_text(&self) -> Rgba {
        self.restyle_diff_add_text
    }

    /// `diff_remove_text` — removed code text.
    pub fn diff_remove_text(&self) -> Rgba {
        self.restyle_diff_remove_text
    }

    /// `diff_add_bg` — added-line background wash.
    pub fn diff_add_bg(&self) -> Rgba {
        self.restyle_diff_add_bg
    }

    /// `diff_remove_bg` — removed-line background wash.
    pub fn diff_remove_bg(&self) -> Rgba {
        self.restyle_diff_remove_bg
    }

    /// `diff_hunk_bg` — the `@@` hunk-header strip.
    pub fn token_diff_hunk_bg(&self) -> Rgba {
        self.restyle_diff_hunk_bg
    }

    /// `close_hover_bg` — the red fill of the close control on hover.
    pub fn close_hover_bg(&self) -> Rgba {
        self.restyle_close_hover_bg
    }

    /// `close_hover_fg` — the icon color on the close control's red hover.
    pub fn close_hover_fg(&self) -> Rgba {
        self.restyle_close_hover_fg
    }

    /// `radius_panel` — panel corner radius, scaled by density.
    pub fn radius_panel(&self) -> f32 {
        12.0 * self.density_scale()
    }

    /// `radius_card` — card corner radius, scaled by density.
    pub fn radius_card(&self) -> f32 {
        10.0 * self.density_scale()
    }

    /// `radius_control` — control corner radius, scaled by density.
    pub fn radius_control(&self) -> f32 {
        8.0 * self.density_scale()
    }

    /// `radius_sm` — chip and inner-control corner radius, scaled by density.
    pub fn radius_sm(&self) -> f32 {
        6.0 * self.density_scale()
    }

    /// `space_1` — the tightest spacing step, scaled by density.
    pub fn space_1(&self) -> f32 {
        4.0 * self.density_scale()
    }

    /// `space_2` — the second spacing step, scaled by density.
    pub fn space_2(&self) -> f32 {
        8.0 * self.density_scale()
    }

    /// `space_3` — the third spacing step, scaled by density.
    pub fn space_3(&self) -> f32 {
        12.0 * self.density_scale()
    }

    /// `space_4` — the fourth spacing step, scaled by density.
    pub fn space_4(&self) -> f32 {
        16.0 * self.density_scale()
    }

    /// `space_5` — the widest spacing step, scaled by density.
    pub fn space_5(&self) -> f32 {
        24.0 * self.density_scale()
    }

    /// `panel_gap` — the gap between panels, scaled by density.
    pub fn panel_gap(&self) -> f32 {
        8.0 * self.density_scale()
    }

    /// `panel_padding` — the inset inside a panel, scaled by density.
    pub fn panel_padding(&self) -> f32 {
        16.0 * self.density_scale()
    }

    /// `font_ui_body` — body UI font size, scaled by density.
    pub fn font_ui_body(&self) -> f32 {
        13.0 * self.density_scale() * self.ui_scale()
    }

    /// `font_ui_secondary` — secondary UI font size, scaled by density.
    pub fn font_ui_secondary(&self) -> f32 {
        12.0 * self.density_scale() * self.ui_scale()
    }

    /// `font_ui_caption` — the smallest UI label (chips, badges, section
    /// headers, timestamps), scaled by density.
    pub fn font_ui_caption(&self) -> f32 {
        11.0 * self.density_scale() * self.ui_scale()
    }

    /// `font_title` — title font size, scaled by density.
    pub fn font_title(&self) -> f32 {
        14.0 * self.density_scale() * self.ui_scale()
    }

    /// `font_title_lg` — large title font size, scaled by density.
    pub fn font_title_lg(&self) -> f32 {
        15.0 * self.density_scale() * self.ui_scale()
    }

    /// `font_mono` — monospace font size, scaled by density.
    pub fn font_mono(&self) -> f32 {
        12.5 * self.density_scale() * self.ui_scale()
    }

    /// `font_mono_family` — the monospace face for code, tool rows and diffs.
    pub fn font_mono_family(&self) -> &'static str {
        "JetBrains Mono"
    }

    /// `mono_line_height` — monospace line-height ratio, scaled by density.
    pub fn mono_line_height(&self) -> f32 {
        1.5 * self.density_scale()
    }

    /// Silence for `.bg(..)`: a fully transparent color from this palette.
    pub fn transparent() -> Rgba {
        rgba(0)
    }
}

/// The chat prose's line height (`--lh-prose`, DESIGN.md §Scale).
pub const CHAT_LINE_HEIGHT: f32 = 1.65;
/// Inline code is `0.87em` of its line (DESIGN.md §Faces).
pub const CHAT_INLINE_CODE_RATIO: f32 = 0.87;

// Packed key for the live theme: bit 0 = Light, bit 1 = Compact. Every
// `set_current` caller passes `Theme::for_preferences(...)` or `for_mode`,
// so the palette is a pure function of these two bits and the key
// reconstructs it losslessly. Interface size is a separate axis because the
// 11..=20 px choice does not fit in the two-bit palette key.
const MODE_BIT: u8 = 1;
const DENSITY_BIT: u8 = 2;
static CURRENT_KEY: AtomicU8 = AtomicU8::new(0);
static CURRENT_UI_FONT_SIZE: AtomicU8 = AtomicU8::new(0);

/// Convert a theme color to the `Hsla` `TextStyle` expects.
pub fn hsla(color: Rgba) -> Hsla {
    color.into()
}

// The last palette pushed into the gpui-kit global theme. The kit theme is
// global mutable state; the app re-syncs it only when this key changes, so a
// per-frame call stays cheap.
#[derive(PartialEq)]
struct KitSyncKey {
    dark: bool,
    density_scale: f32,
    ui_font_size: Option<u8>,
}

static KIT_SYNCED: LazyLock<Mutex<Option<KitSyncKey>>> = LazyLock::new(|| Mutex::new(None));

// Push the current Quiet Slate palette into gpui-kit's global theme.
//
// gpui-kit components (Button, Input, Sidebar, ...) paint from
// `Theme::global(cx)`; this is the seam that makes them read Orion's
// colors instead of the kit defaults. Call it after [`Theme::set_current`]
// — the kit `init(cx)` installs the defaults, and every Orion theme
// change (mode or density) rewrites them from this module's table.
pub(crate) fn sync_gpui_kit(cx: &mut App) {
    use gpui_kit::component::theme::{Theme as KitTheme, ThemeMode as KitThemeMode};

    let t = Theme::current();
    let mode = match t.mode {
        ThemeMode::Dark => KitThemeMode::Dark,
        ThemeMode::Light => KitThemeMode::Light,
    };
    let is_dark = matches!(mode, KitThemeMode::Dark);
    let scale = t.density_scale();
    let ui_font_size = t.ui_font_size;

    if let Ok(guard) = KIT_SYNCED.lock() {
        if guard.as_ref().is_some_and(|key| {
            key.dark == is_dark && key.density_scale == scale && key.ui_font_size == ui_font_size
        }) {
            return;
        }
    }

    // `change` loads the kit's registered palette for the mode; the edit
    // that follows replaces the colors Quiet Slate owns. A second edit is
    // required only because `change` reloads after a mode switch.
    KitTheme::change(mode, None, cx);
    KitTheme::update(cx, |theme| {
        let c = &mut theme.colors;
        c.background = t.surface_base.into();
        c.foreground = t.text.into();
        c.border = t.border.into();
        c.input = t.surface_input.into();
        c.accent = t.accent.into();
        c.accent_foreground = t.primary_text.into();
        c.primary = t.primary.into();
        c.primary_foreground = t.primary_text.into();
        c.primary_hover = t.primary_hover.into();
        c.primary_active = t.primary.into();
        c.secondary = t.surface_elevated.into();
        c.secondary_foreground = t.text.into();
        c.secondary_hover = t.surface_hover.into();
        c.secondary_active = t.surface_hover.into();
        c.muted = t.surface_panel.into();
        c.muted_foreground = t.text_dim.into();
        c.danger = t.danger_tint.into();
        c.danger_foreground = t.danger_text.into();
        c.danger_active = t.danger_tint.into();
        c.danger_hover = t.danger_tint.into();
        c.success = t.status_done.into();
        c.success_foreground = t.primary_text.into();
        c.success_active = t.status_done.into();
        c.success_hover = t.status_done.into();
        c.warning = t.status_blocked.into();
        c.warning_foreground = t.text_strong.into();
        c.warning_active = t.status_blocked.into();
        c.warning_hover = t.status_blocked.into();
        c.info = t.status_working.into();
        c.info_foreground = t.text_strong.into();
        c.info_active = t.status_working.into();
        c.info_hover = t.status_working.into();
        // The neutral accent is the focus ring and caret; selection fills neutral.
        c.ring = t.accent.into();
        c.caret = t.accent.into();
        c.popover = t.surface_elevated.into();
        c.popover_foreground = t.text.into();
        c.tab = t.surface_panel.into();
        c.tab_foreground = t.text_dim.into();
        c.tab_active = t.accent_tint.into();
        c.tab_active_foreground = t.text_strong.into();
        c.tab_bar = t.surface_panel.into();
        c.sidebar = t.surface_base.into();
        c.sidebar_foreground = t.text.into();
        c.sidebar_accent = t.surface_hover.into();
        c.sidebar_accent_foreground = t.text_strong.into();
        c.sidebar_border = t.border.into();
        c.sidebar_primary = t.primary.into();
        c.sidebar_primary_foreground = t.primary_text.into();
        c.list = t.surface_panel.into();
        c.list_hover = t.surface_hover.into();
        c.list_active = t.accent_tint.into();
        c.list_active_border = t.accent.into();
        theme.font_size = px(t.text_size());
        theme.mono_font_size = px(t.chat_code_size());
    });

    if let Ok(mut guard) = KIT_SYNCED.lock() {
        *guard = Some(KitSyncKey {
            dark: is_dark,
            density_scale: scale,
            ui_font_size,
        });
    }
}

/// The standard xterm 256-colour palette, as red, green, blue triples.
///
/// Index 0-15 are the sixteen ANSI colours, 16-231 are the 6x6x6 colour cube and
/// 232-255 are the greyscale ramp.
pub const XTERM_256: [(u8, u8, u8); 256] = build_xterm_256();

/// The sixteen ANSI colours, ordered as terminals number them (xterm defaults).
const ANSI_16: [(u8, u8, u8); 16] = [
    (0, 0, 0),
    (205, 0, 0),
    (0, 205, 0),
    (205, 205, 0),
    (0, 0, 238),
    (205, 0, 205),
    (0, 205, 205),
    (229, 229, 229),
    (127, 127, 127),
    (255, 0, 0),
    (0, 255, 0),
    (255, 255, 0),
    (92, 92, 255),
    (255, 0, 255),
    (0, 255, 255),
    (255, 255, 255),
];

/// One axis of the 6x6x6 cube: level 0 is off, levels 1-5 are 95, 135, ... 255.
const fn cube_level(level: usize) -> u8 {
    if level == 0 {
        0
    } else {
        55 + 40 * (level as u8)
    }
}

/// Fill the palette at compile time: fixed ANSI block, computed cube, computed
/// greyscale ramp. A computed table cannot drift from the documented formula.
const fn build_xterm_256() -> [(u8, u8, u8); 256] {
    let mut table = [(0, 0, 0); 256];
    let mut i = 0;
    while i < 16 {
        table[i] = ANSI_16[i];
        i += 1;
    }
    while i < 232 {
        let n = i - 16;
        table[i] = (
            cube_level(n / 36),
            cube_level((n % 36) / 6),
            cube_level(n % 6),
        );
        i += 1;
    }
    while i < 256 {
        let grey = 8 + 10 * (i - 232) as u8;
        table[i] = (grey, grey, grey);
        i += 1;
    }
    table
}

/// The colour at `index` in the xterm palette.
///
/// Every `u8` is in the palette. A caller that must tell "the terminal's default
/// colour" apart from a palette colour matches its own colour type first and
/// calls this only for palette indices.
pub fn xterm_256(index: u8) -> Rgba {
    let (r, g, b) = XTERM_256[usize::from(index)];
    rgb_color(r, g, b)
}

/// A 24-bit colour, as a program asked for it.
pub fn rgb_color(r: u8, g: u8, b: u8) -> Rgba {
    rgb(u32::from_be_bytes([0, r, g, b]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn dark_defaults_match_design_table() {
        let theme = Theme::dark();
        assert_eq!(theme.surface_base, rgb(0x0a0a0b));
        assert_eq!(theme.status_working, rgb(0xececec));
        assert_eq!(theme.accent, rgb(0xd4d4d8));
        assert_eq!(theme.density, Density::Comfortable);
        assert_eq!(theme.density_scale(), 1.0);
    }

    #[::core::prelude::v1::test]
    fn light_matches_design_table() {
        let theme = Theme::light();
        assert_eq!(theme.surface_base, rgb(0xfafafa));
        assert_eq!(theme.text, rgb(0x18181b));
        assert_eq!(theme.border, rgb(0xe4e4e7));
    }

    #[::core::prelude::v1::test]
    fn orbit_token_table_matches_design_doc() {
        let theme = Theme::dark();
        assert_eq!(theme.primary_hover, gpui_kit::rgb(0xe4e4e7));
        assert_eq!(theme.primary_text, gpui_kit::rgb(0x0a0a0b));
        assert_eq!(theme.syntax_keyword, gpui_kit::rgb(0xbb9af7));
    }

    #[::core::prelude::v1::test]
    fn the_chat_reading_scale_follows_the_design_table() {
        let comfortable = Theme::dark();
        assert_eq!(comfortable.chat_prose_size(), 15.0, "--fs-chat");
        assert_eq!(comfortable.chat_code_size(), 13.0, "--fs-sm");
        assert_eq!(comfortable.chat_heading_size(1), 18.0, "--fs-xl");
        assert_eq!(comfortable.chat_heading_size(2), 16.0, "--fs-lg");
        assert_eq!(comfortable.chat_heading_size(3), 15.0, "--fs-chat");
        assert_eq!(
            comfortable.chat_heading_size(6),
            comfortable.chat_prose_size(),
            "h3 and below read as prose"
        );

        let compact = Theme {
            density: Density::Compact,
            ..Theme::dark()
        };
        assert_eq!(compact.chat_prose_size(), 14.0);
        assert_eq!(compact.chat_code_size(), 12.0);
        assert_eq!(compact.chat_heading_size(1), 17.0);
        assert_eq!(compact.chat_heading_size(2), 15.0);
        assert_eq!(compact.chat_heading_size(3), 14.0);
    }

    #[::core::prelude::v1::test]
    fn compact_scales_without_changing_architecture() {
        let theme = Theme::for_mode(ThemeMode::Dark, Density::Compact);
        assert!(theme.density_scale() < 1.0);
        assert_eq!(theme.text_size(), 13.0);
        assert_eq!(theme.row_height(), 28.0);
        // Colors are density-independent.
        assert_eq!(theme.accent, Theme::dark().accent);
    }

    #[::core::prelude::v1::test]
    fn current_falls_back_to_dark_and_can_be_set() {
        let theme = Theme::current();
        assert_eq!(theme.mode, ThemeMode::Dark);
        Theme::set_current(Theme::light());
        assert_eq!(Theme::current().mode, ThemeMode::Light);
        Theme::set_current(Theme::dark());
    }

    #[::core::prelude::v1::test]
    fn the_palette_starts_with_the_ansi_colours() {
        assert_eq!(xterm_256(0), rgb(0x000000), "index 0 is black");
        assert_eq!(xterm_256(1), rgb(0xcd0000), "index 1 is maroon");
        assert_eq!(xterm_256(4), rgb(0x0000ee), "index 4 is navy");
        assert_eq!(xterm_256(7), rgb(0xe5e5e5), "index 7 is silver");
        assert_eq!(xterm_256(15), rgb(0xffffff), "index 15 is bright white");
    }

    #[::core::prelude::v1::test]
    fn the_cube_starts_at_sixteen() {
        assert_eq!(xterm_256(16), rgb(0x000000), "cube origin is off-black");
        // index 21 is n=5: r=0, g=0, b=5 -> level 5 -> 55 + 40*5 = 255.
        assert_eq!(xterm_256(21), rgb(0x0000ff));
        assert_eq!(xterm_256(196), rgb(0xff0000), "cube pure red");
        assert_eq!(xterm_256(231), rgb(0xffffff), "cube far corner is white");
    }

    /// xterm's ramp is `8 + 10 * (i - 232)`, so the lightest step is 238, not
    /// pure white -- index 15 is the white ANSI colour.
    #[::core::prelude::v1::test]
    fn the_greyscale_ramp_ends_at_white() {
        assert_eq!(xterm_256(232), rgb(0x080808));
        assert_eq!(xterm_256(243), rgb(0x767676));
        assert_eq!(xterm_256(255), rgb(0xeeeeee), "ramp ends at 238");
    }

    #[::core::prelude::v1::test]
    fn a_truecolor_value_is_the_colour_it_names() {
        assert_eq!(rgb_color(10, 20, 30), rgb(0x0a141e));
        assert_eq!(rgb_color(0, 0, 0), rgb(0x000000));
        assert_eq!(rgb_color(255, 255, 255), rgb(0xffffff));
    }

    #[::core::prelude::v1::test]
    fn herd_reference_dark_tokens_match_design_table() {
        let theme = Theme::dark();
        assert_eq!(theme.surface_canvas, rgb(0x0a0a0b));
        assert_eq!(theme.surface_subtle, rgb(0x131315));
        assert_eq!(theme.surface_raised, rgb(0x161618));
        assert_eq!(theme.surface_raised_2, rgb(0x1c1c1f));
        assert_eq!(theme.surface_raised_3, rgb(0x26262a));
        assert_eq!(theme.border_soft, rgb(0x1e1e21));
        assert_eq!(theme.text_muted, rgb(0xa1a1aa));
        assert_eq!(theme.text_faint, rgb(0x71717a));
        assert_eq!(theme.accent_emphasis, rgb(0xe4e4e7));
        assert_eq!(theme.info_blue, rgb(0xececec));
        assert_eq!(theme.diff_add, rgb(0x3fb950));
        assert_eq!(theme.diff_del, rgb(0xf85149));
        assert_eq!(theme.warning_amber, rgb(0xe5b84b));
        assert_eq!(theme.review_purple, rgb(0xa1a1aa));
        // 10% fills: alpha 26 on both.
        assert_eq!(theme.diff_add_fill, rgba(0x3fb9501a));
        assert_eq!(theme.diff_del_fill, rgba(0xf851491a));
        assert_eq!(theme.diff_gutter, rgb(0x131315));
        assert_eq!(theme.diff_hunk_bg, rgb(0x1c1c1f));
        assert_eq!(theme.diff_hunk_text, rgb(0xa1a1aa));
        assert_eq!(theme.diff_code, rgb(0xececec));
        assert_eq!(theme.diff_add_text, rgb(0x7ee2a0));
        assert_eq!(theme.diff_del_text, rgb(0xf3a3a3));
        assert_eq!(theme.composer_bg, rgb(0x101012));
        assert_eq!(theme.composer_border, rgb(0x3a3a3e));
        assert_eq!(theme.status_link, rgb(0xa1a1aa));
        assert_eq!(theme.tab_active_bg, rgb(0x161618));
        assert_eq!(theme.tab_active_marker, rgb(0xe4e4e7));
        assert_eq!(theme.inline_code_bg, rgb(0x26262a));
        assert_eq!(theme.inline_code_text, rgb(0xa1a1aa));
        assert_eq!(theme.link_blue, rgb(0xececec));
        assert_eq!(theme.scrollbar_thumb, rgb(0x2e2e33));
        assert_eq!(theme.chip_border, rgb(0x3f3f46));
        assert_eq!(theme.badge_border, rgb(0x3a3a3e));
        assert_eq!(theme.badge_bg, rgb(0x26262a));
        assert_eq!(theme.code_comment, rgb(0x71717a));
    }

    #[::core::prelude::v1::test]
    fn herd_reference_light_tokens_match_design_table() {
        let theme = Theme::light();
        assert_eq!(theme.surface_canvas, rgb(0xfafafa));
        assert_eq!(theme.surface_subtle, rgb(0xffffff));
        assert_eq!(theme.surface_raised, rgb(0xf4f4f5));
        assert_eq!(theme.surface_raised_2, rgb(0xececee));
        assert_eq!(theme.surface_raised_3, rgb(0xe4e4e7));
        assert_eq!(theme.border_soft, rgb(0xe4e4e7));
        assert_eq!(theme.text_muted, rgb(0x52525b));
        assert_eq!(theme.text_faint, rgb(0x71717a));
        assert_eq!(theme.accent_emphasis, rgb(0x09090b));
        assert_eq!(theme.info_blue, rgb(0x18181b));
        assert_eq!(theme.diff_add, rgb(0x1a7f37));
        assert_eq!(theme.diff_del, rgb(0xcf222e));
        assert_eq!(theme.warning_amber, rgb(0x9a6a00));
        assert_eq!(theme.review_purple, rgb(0x52525b));
        // 10% fills: alpha 26 on both.
        assert_eq!(theme.diff_add_fill, rgba(0x1a7f371a));
        assert_eq!(theme.diff_del_fill, rgba(0xcf222e1a));
        assert_eq!(theme.diff_gutter, rgb(0xffffff));
        assert_eq!(theme.diff_hunk_bg, rgb(0xf4f4f5));
        assert_eq!(theme.diff_hunk_text, rgb(0x52525b));
        assert_eq!(theme.diff_code, rgb(0x18181b));
        assert_eq!(theme.diff_add_text, rgb(0x1a7f37));
        assert_eq!(theme.diff_del_text, rgb(0xb62324));
        assert_eq!(theme.composer_bg, rgb(0xffffff));
        assert_eq!(theme.composer_border, rgb(0xd4d4d8));
        assert_eq!(theme.status_link, rgb(0x52525b));
        assert_eq!(theme.tab_active_bg, rgb(0xf4f4f5));
        assert_eq!(theme.tab_active_marker, rgb(0x18181b));
        assert_eq!(theme.inline_code_bg, rgb(0xe4e4e7));
        assert_eq!(theme.inline_code_text, rgb(0x52525b));
        assert_eq!(theme.link_blue, rgb(0x18181b));
        assert_eq!(theme.scrollbar_thumb, rgb(0xd4d4d8));
        assert_eq!(theme.chip_border, rgb(0xa1a1aa));
        assert_eq!(theme.badge_border, rgb(0xd4d4d8));
        assert_eq!(theme.badge_bg, rgb(0xe4e4e7));
        assert_eq!(theme.code_comment, rgb(0x71717a));
    }

    #[::core::prelude::v1::test]
    fn phase1_restyle_tokens_match_spec() {
        let dark = Theme::dark();
        assert_eq!(dark.window_bg(), rgb(0x0a0a0b));
        assert_eq!(dark.panel_bg(), rgb(0x131315));
        assert_eq!(dark.hover_bg(), rgb(0x212124));
        assert_eq!(dark.selected_bg(), rgb(0x2a2a2e));
        assert_eq!(dark.block_prompt_bg(), rgb(0x1f1f23));
        assert_eq!(dark.block_output_bg(), rgb(0x17171a));
        assert_eq!(dark.border_subtle(), rgb(0x1e1e21));
        assert_eq!(dark.text_primary(), rgb(0xececec));
        assert_eq!(dark.token_text_muted(), rgb(0xa1a1aa));
        // Tertiary text is its own tier, one step over `text_faint`.
        assert_eq!(dark.token_text_dim(), rgb(0x8b8b93));
        assert_ne!(dark.token_text_dim(), dark.text_faint);
        assert_eq!(dark.token_accent(), rgb(0xe4e4e7));
        assert_eq!(dark.code_accent(), rgb(0xd4d4d8));
        assert_eq!(dark.state_attention(), rgb(0xe5b84b));
        assert_eq!(dark.token_diff_add_text(), rgb(0x7ee2a0));
        assert_eq!(dark.diff_remove_text(), rgb(0xf3a3a3));
        assert_eq!(dark.diff_add_bg(), rgba(0x3fb9501a));
        assert_eq!(dark.diff_remove_bg(), rgba(0xf851491a));
        assert_eq!(dark.token_diff_hunk_bg(), rgb(0x1c1c1f));

        assert_eq!(dark.radius_panel(), 12.0);
        assert_eq!(dark.radius_card(), 10.0);
        assert_eq!(dark.radius_control(), 8.0);
        assert_eq!(dark.radius_sm(), 6.0);
        assert_eq!(dark.space_1(), 4.0);
        assert_eq!(dark.space_2(), 8.0);
        assert_eq!(dark.space_3(), 12.0);
        assert_eq!(dark.space_4(), 16.0);
        assert_eq!(dark.space_5(), 24.0);
        assert_eq!(dark.panel_gap(), 8.0);
        assert_eq!(dark.panel_padding(), 16.0);
        assert_eq!(dark.font_ui_body(), 13.0);
        assert_eq!(dark.font_ui_secondary(), 12.0);
        assert_eq!(dark.font_title(), 14.0);
        assert_eq!(dark.font_title_lg(), 15.0);
        assert_eq!(dark.font_mono(), 12.5);
        assert_eq!(dark.font_mono_family(), "JetBrains Mono");
        assert_eq!(dark.mono_line_height(), 1.5);

        let compact = Theme::for_mode(ThemeMode::Dark, Density::Compact);
        let scale = compact.density_scale();
        assert_eq!(compact.radius_panel(), 12.0 * scale);
        assert_eq!(compact.space_5(), 24.0 * scale);
        assert_eq!(compact.font_mono(), 12.5 * scale);
        assert_eq!(compact.mono_line_height(), 1.5 * scale);
        assert_eq!(compact.window_bg(), dark.window_bg());
    }

    fn parse_doc_color(cell: &str) -> Option<Rgba> {
        let value = cell.trim().trim_matches('`').trim();
        if let Some(hex) = value.strip_prefix('#') {
            return u32::from_str_radix(hex, 16).ok().map(rgb);
        }
        let inner = value.strip_prefix("rgba(")?.strip_suffix(')')?;
        let parts = inner.split(',').map(str::trim).collect::<Vec<_>>();
        if parts.len() != 4 {
            return None;
        }
        let r = u32::from(parts[0].parse::<u8>().ok()?);
        let g = u32::from(parts[1].parse::<u8>().ok()?);
        let b = u32::from(parts[2].parse::<u8>().ok()?);
        let alpha = ((parts[3].parse::<f32>().ok()? * 255.0) + 0.5) as u32;
        Some(rgba((r << 24) | (g << 16) | (b << 8) | alpha))
    }

    fn doc_token_color(theme: &Theme, token: &str) -> Option<Rgba> {
        Some(match token {
            "--bg" => theme.surface_base,
            "--bg-panel" => theme.surface_panel,
            "--bg-elevated" => theme.surface_elevated,
            "--bg-hover" => theme.surface_hover,
            "--bg-input" => theme.surface_input,
            "--border" => theme.border,
            "--border-strong" => theme.border_strong,
            "--text" => theme.text,
            "--text-dim" => theme.text_dim,
            "--text-strong" => theme.text_strong,
            "--accent" => theme.accent,
            "--accent-tint" => theme.accent_tint,
            "--primary" => theme.primary,
            "--primary-hover" => theme.primary_hover,
            "--primary-text" => theme.primary_text,
            "--primary-tint" => theme.primary_tint,
            "--status-idle" => theme.status_idle,
            "--status-working" => theme.status_working,
            "--status-blocked" => theme.status_blocked,
            "--status-done" => theme.status_done,
            "--status-working-tint" => theme.status_working_tint,
            "--status-blocked-tint" => theme.status_blocked_tint,
            "--status-done-tint" => theme.status_done_tint,
            "--indicator-working" => theme.indicator_working,
            "--indicator-blocked" => theme.indicator_blocked,
            "--indicator-done" => theme.indicator_done,
            "--indicator-idle" => theme.indicator_idle,
            "--indicator-unknown" => theme.indicator_unknown,
            "--danger-tint" => theme.danger_tint,
            "--danger-text" => theme.danger_text,
            "--notice" => theme.notice,
            "--scrim" => theme.scrim,
            "--term-bg" => theme.term_bg,
            "--term-fg" => theme.term_fg,
            "--term-cursor" => theme.term_cursor,
            "--term-selection" => theme.term_selection,
            "--syntax-keyword" => theme.syntax_keyword,
            "--syntax-string" => theme.syntax_string,
            "--syntax-number" => theme.syntax_number,
            "--syntax-type" => theme.syntax_type,
            "--syntax-variable" => theme.syntax_variable,
            "--syntax-meta" => theme.syntax_meta,
            "--surface-canvas" => theme.surface_canvas,
            "--surface-subtle" => theme.surface_subtle,
            "--surface-raised" => theme.surface_raised,
            "--surface-raised-2" => theme.surface_raised_2,
            "--surface-raised-3" => theme.surface_raised_3,
            "--border-soft" => theme.border_soft,
            "--text-muted" => theme.text_muted,
            "--text-faint" => theme.text_faint,
            "--accent-emphasis" => theme.accent_emphasis,
            "--info-blue" => theme.info_blue,
            "--diff-add" => theme.diff_add,
            "--diff-del" => theme.diff_del,
            "--warning-amber" => theme.warning_amber,
            "--review-purple" => theme.review_purple,
            "--diff-add-fill" => theme.diff_add_fill,
            "--diff-del-fill" => theme.diff_del_fill,
            "--diff-gutter" => theme.diff_gutter,
            "--diff-hunk-bg" => theme.diff_hunk_bg,
            "--diff-hunk-text" => theme.diff_hunk_text,
            "--diff-code" => theme.diff_code,
            "--diff-add-text" => theme.diff_add_text,
            "--diff-del-text" => theme.diff_del_text,
            "--composer-bg" => theme.composer_bg,
            "--composer-border" => theme.composer_border,
            "--status-link" => theme.status_link,
            "--tab-active-bg" => theme.tab_active_bg,
            "--tab-active-marker" => theme.tab_active_marker,
            "--inline-code-bg" => theme.inline_code_bg,
            "--inline-code-text" => theme.inline_code_text,
            "--link-blue" => theme.link_blue,
            "--scrollbar-thumb" => theme.scrollbar_thumb,
            "--chip-border" => theme.chip_border,
            "--badge-border" => theme.badge_border,
            "--badge-bg" => theme.badge_bg,
            "--code-comment" => theme.code_comment,
            _ => return None,
        })
    }

    #[::core::prelude::v1::test]
    fn native_tokens_match_the_design_table() {
        let doc = include_str!("../../../DESIGN.md");
        let table = doc
            .split("<!-- BEGIN GENERATED THEMES -->")
            .nth(1)
            .expect("the generated table has a begin marker")
            .split("<!-- END GENERATED THEMES -->")
            .next()
            .expect("the generated table has an end marker");
        let dark = Theme::dark();
        let light = Theme::light();
        let mut checked = 0usize;
        for row in table.lines().filter(|line| line.starts_with('|')) {
            let cells = row.split('|').map(str::trim).collect::<Vec<_>>();
            if cells.len() < 6 {
                continue;
            }
            let token = cells[2].trim_matches('`');
            let (Some(expected_dark), Some(expected_light)) =
                (parse_doc_color(cells[3]), parse_doc_color(cells[4]))
            else {
                continue;
            };
            let (Some(actual_dark), Some(actual_light)) = (
                doc_token_color(&dark, token),
                doc_token_color(&light, token),
            ) else {
                continue;
            };
            assert_eq!(actual_dark, expected_dark, "dark {token} matches DESIGN.md");
            assert_eq!(
                actual_light, expected_light,
                "light {token} matches DESIGN.md"
            );
            checked += 1;
        }
        assert!(
            checked >= 60,
            "the drift test covered {checked} token pairs, not a token or two"
        );
    }

    #[::core::prelude::v1::test]
    fn interface_size_follows_the_chosen_body_size() {
        let base = Theme::dark();
        assert_eq!(base.text_size(), 14.0);
        assert_eq!(base.ui_scale(), 1.0);

        let larger = Theme::for_preferences(ThemeMode::Dark, Density::Comfortable, Some(18));
        assert_eq!(larger.ui_font_size, Some(18));
        assert_eq!(larger.text_size(), 18.0);
        let scale = 18.0 / 14.0;
        assert_eq!(larger.ui_scale(), scale);
        assert_eq!(larger.chat_prose_size(), 15.0 * scale);
        assert_eq!(larger.chat_code_size(), 13.0 * scale);
        assert_eq!(larger.chat_heading_size(1), 18.0 * scale);
        assert_eq!(larger.font_ui_body(), 13.0 * 1.0 * scale);
        assert_eq!(larger.font_mono(), 12.5 * 1.0 * scale);
        // Spacing is a density concern, not an interface-size one.
        assert_eq!(larger.row_height(), base.row_height());
        assert_eq!(larger.space_4(), base.space_4());
    }

    #[::core::prelude::v1::test]
    fn interface_size_multiplies_compact_density() {
        let base = Theme::for_mode(ThemeMode::Dark, Density::Compact);
        let chosen = Theme::for_preferences(ThemeMode::Dark, Density::Compact, Some(13));
        assert_eq!(base.text_size(), 13.0);
        assert_eq!(chosen.text_size(), 13.0);
        assert_eq!(chosen.ui_scale(), 1.0);
        assert_eq!(chosen.chat_prose_size(), base.chat_prose_size());

        let smaller = Theme::for_preferences(ThemeMode::Dark, Density::Compact, Some(11));
        let scale = 11.0 / 13.0;
        assert_eq!(smaller.ui_scale(), scale);
        assert_eq!(smaller.chat_prose_size(), 14.0 * scale);
    }

    #[::core::prelude::v1::test]
    fn caption_is_the_smallest_ui_size_and_follows_both_scales() {
        let base = Theme::dark();
        assert_eq!(base.font_ui_caption(), 11.0);
        assert!(base.font_ui_caption() < base.font_ui_secondary());

        let compact = Theme::for_mode(ThemeMode::Dark, Density::Compact);
        assert_eq!(compact.font_ui_caption(), 11.0 * compact.density_scale());

        let larger = Theme::for_preferences(ThemeMode::Dark, Density::Comfortable, Some(18));
        assert_eq!(larger.font_ui_caption(), 11.0 * larger.ui_scale());
    }

    #[::core::prelude::v1::test]
    fn for_mode_keeps_following_density() {
        let theme = Theme::for_mode(ThemeMode::Light, Density::Compact);
        assert_eq!(theme.ui_font_size, None);
        assert_eq!(theme.text_size(), 13.0);
        assert_eq!(theme.ui_scale(), 1.0);
    }

    #[::core::prelude::v1::test]
    fn touch_target_is_a_fixed_44px_minimum_even_in_compact_density() {
        let compact = Theme::for_mode(ThemeMode::Dark, Density::Compact);
        assert!(
            compact.density_scale() < 1.0,
            "compact scales other tokens down"
        );
        assert_eq!(
            TOUCH_TARGET_PX, 44.0,
            "touch target is a fixed physical minimum, not density-scaled"
        );
        assert_eq!(
            Theme::TOUCH_TARGET_PX,
            TOUCH_TARGET_PX,
            "module and Theme constants agree"
        );
    }

    fn design_px(token: &str, column: usize) -> f32 {
        let doc = include_str!("../../../DESIGN.md");
        for row in doc.lines().filter(|line| line.starts_with('|')) {
            let cells = row.split('|').map(str::trim).collect::<Vec<_>>();
            if cells.len() < 5 || cells[1].trim_matches('`') != token {
                continue;
            }
            let value = cells[column].trim_matches('`').trim();
            let number = value.strip_suffix("px").expect("a px size in DESIGN.md");
            return number.parse::<f32>().expect("a numeric px size");
        }
        panic!("no DESIGN.md scale row for {token}");
    }

    #[::core::prelude::v1::test]
    fn shared_size_tokens_match_design_md() {
        assert_eq!(ICON_SIZE_PX, design_px("--icon-size", 2));
        assert_eq!(MARK_SIZE_PX, design_px("--mark-size", 2));
        assert_eq!(AVATAR_SIZE_PX, design_px("--avatar-size", 2));
        assert_eq!(AVATAR_SIZE_COMPACT_PX, design_px("--avatar-size", 3));
        assert_eq!(DOT_SIZE_PX, design_px("--dot-size", 2));
        assert_eq!(TOUCH_TARGET_PX, design_px("--touch-target", 2));
    }

    #[::core::prelude::v1::test]
    fn scaled_icon_size_grows_with_ui_font_size() {
        let small = Theme::for_preferences(ThemeMode::Dark, Density::Comfortable, Some(12));
        let base = Theme::for_preferences(ThemeMode::Dark, Density::Comfortable, Some(14));
        let large = Theme::for_preferences(ThemeMode::Dark, Density::Comfortable, Some(20));
        assert!(small.scaled_icon_size() < base.scaled_icon_size());
        assert!(base.scaled_icon_size() < large.scaled_icon_size());
        assert_eq!(base.scaled_icon_size(), px(ICON_SIZE_PX * base.ui_scale()));
    }
}
