//! Offscreen pixel capture for the design review loop.
//!
//! `docs/visual/` holds manual OS screenshots taken with the app on screen.
//! This harness renders a real Orion view in a headless window and writes the
//! pixels straight from the renderer, so a design change can be compared
//! before and after without a visible window or a human with a screenshot key.
//!
//! # What makes it work
//!
//! - The window comes from [`HeadlessAppContext`], which is GPUI's test
//!   platform: deterministic scheduling, and — because it is built with
//!   [`gpui_kit::platform::current_headless_renderer`] — a real offscreen
//!   renderer (Direct3D 11 on Windows, WARP when there is no GPU).
//! - `Window::render_to_image` (gpui `window.rs`) rasterises the frame the
//!   window last drew into an `image::RgbaImage`; the renderer readback is the
//!   only way to get pixels, and the plain test harness Orion's UI tests use
//!   has no renderer, so this context is built here instead.
//! - Text comes from [`gpui_kit::platform::current_text_system`], which is
//!   DirectWrite on Windows. The headless *platform* shapes no text, so a
//!   capture built from `current_platform(true).text_system()` would draw
//!   empty boxes.
//!
//! # Scale
//!
//! Two scales are in play, and they multiply:
//!
//! - The interface scale, from [`Theme`]: [`Theme::ui_scale`] (the chosen body
//!   size over the density's) and [`Theme::density_scale`]. They are the two
//!   axes saved preferences move (`uiFontSize` and `density` in
//!   `settings.rs`), so every capture pins them to the shipped defaults
//!   (Comfortable density, no body-size override: both 1.0) through
//!   [`pinned_theme`] and asserts them. A capture cannot silently move to
//!   compact density or a larger body and still be compared with the old one.
//! - The device scale factor, from the platform: the gpui test platform opens
//!   every window at 2x ([`DEVICE_SCALE`]). One logical pixel is a 2x2 block of
//!   device pixels, so a 14px body is 28 device px and the 640x400 logical
//!   window is a 1280x800 PNG. Every size printed here is device pixels;
//!   divide by [`DEVICE_SCALE`] before reading it as a layout number.
//!
//! # Captures
//!
//! Files land in [`OUT_DIR`], outside the repository: they are review
//! material, not test fixtures, and nothing here commits them. Each capture
//! is named after the view and the theme it was rendered in, and each is
//! printed with its device-pixel dimensions, its PNG byte size and an FNV-1a
//! hash of the raw RGBA bytes: a pair of runs is identical exactly when the
//! dimensions and the hash are. Every scene is captured in both themes at one
//! size and one scale, so a before/after pair differs only by the design
//! change under review.
//!
//! The scenes:
//!
//! - [`EmptyStateSample`]: one panel on the window ground, the original thin
//!   baseline.
//! - [`NarrowStressSample`]: the same panel at 320 logical px with a title
//!   longer than its header and a description long enough to wrap.
//! - [`ShellSample`]: a full-window shell composed from the real widgets
//!   (see its docs for why it is composed rather than the real app).
//! - `app-window`: the real [`crate::app::OrionApp`] at 1280x800 logical,
//!   constructed around the shell tests' fake runtime with preferences pinned
//!   to the capture theme, so no daemon is started and nothing is read from
//!   disk.
//! - `app-window-populated`: the same app and fixture, but with one pane
//!   attached and a transcript holding the reader's prompt, the agent's prose
//!   and a tool call, so the real chat view draws turns instead of its loading
//!   placeholder. Its snapshot carries no pane start times: both the sidebar
//!   and the chat print an elapsed label against the wall clock, and a capture
//!   that changed every hour would not compare with the last one.
//!
//! ```text
//! cargo test -p orion-ui --lib visual_capture -- --nocapture
//! ```
//!
//! The test is one function on purpose: [`Theme::current`] is process-wide,
//! so captures that ran as parallel tests could each paint the other's
//! palette.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::app::tests::{populated_conversation, timeless_shell_snapshot, ShellFixture};
use crate::app::OrionApp;
use crate::settings::Preferences;
use crate::shell_model::{panel_row_chrome, reference_layout_in};
use crate::theme::{Density, Theme, ThemeMode, MARK_SIZE_PX, TOUCH_TARGET_PX};
use crate::widgets::{EmptyState, ListRow, Panel, Segment, Segmented, StatusPill};
use gpui_kit::assets::IconName;
use gpui_kit::base::component_traits::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    div, px, AnyWindowHandle, App, AppContext as _, Context, Entity, HeadlessAppContext,
    InteractiveElement as _, IntoElement, ParentElement, Render, Role,
    StatefulInteractiveElement as _, Styled, Task, Window, WindowBounds, WindowOptions,
};
use orion_core::runtime::Runtime;
use orion_core::session_state::SessionState;

/// Where captures are written. Outside the repository on purpose; see the
/// module docs.
const OUT_DIR: &str = r"G:\Temp\tmp\opencode\visual";

/// The device scale factor the gpui test platform opens every window at
/// (`TestWindow`'s historical 2x default). Asserted for every capture: every
/// pixel size in this module is device pixels, twice the logical layout.
const DEVICE_SCALE: f32 = 2.0;

/// The logical size of the baseline capture window: 1280x800 device px.
const WINDOW: (f32, f32) = (640.0, 400.0);

/// The logical size of the stress capture: a narrow column, 640x800 device px.
const NARROW: (f32, f32) = (320.0, 400.0);

/// The logical size of the shell capture: the app's own test window size,
/// 2560x1600 device px.
const SHELL: (f32, f32) = (1280.0, 800.0);

/// The logical size of the real-app capture: 1280x800 logical, 2560x1600
/// device px.
const APP: (f32, f32) = (1280.0, 800.0);

/// The baseline view: a themed window ground, a panel with a title, and the
/// empty state that fills it. Small, but every token a design change usually
/// moves — ground, panel surface, border, text colours and sizes, spacing —
/// reaches the pixels through it.
struct EmptyStateSample;

impl Render for EmptyStateSample {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        div()
            .size_full()
            .bg(theme.window_bg())
            .text_color(theme.text_primary())
            .p(px(theme.panel_padding()))
            .child(
                Panel::new("visual-capture-panel")
                    .title("Visual capture")
                    .body(
                        EmptyState::new(
                            "No sessions yet",
                            "Start an agent to see its terminal, transcript and diff here.",
                        )
                        .id("visual-capture-empty"),
                    ),
            )
    }
}

/// The stress view: the baseline panel in a 320 logical px window, with a
/// title longer than its header and a description long enough to wrap. The
/// header truncates (ellipsis) while the empty state's description wraps, so
/// one capture proves both behaviours.
struct NarrowStressSample;

impl Render for NarrowStressSample {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.window_bg())
            .text_color(theme.text_primary())
            .p(px(theme.panel_padding()))
            .child(
                Panel::new("stress-panel")
                    .flex_1()
                    .min_h(px(0.0))
                    .title("Session workspace with a title far longer than this narrow column")
                    .body(
                        // `EmptyState`'s refinements land on the kit empty
                        // inside its identity wrapper, so the wrapper is what
                        // has to fill the panel body and center the block.
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(px(0.0))
                            .justify_center()
                            .child(
                                EmptyState::new(
                                    "No sessions yet",
                                    "Start an agent to see its terminal, transcript and diff here. \
                                     In a narrow column this description wraps onto several lines \
                                     instead of clipping at the panel edge.",
                                )
                                .id("stress-empty"),
                            ),
                    ),
            )
    }
}

/// A full-window shell: titlebar, tab strip, the three reference columns and
/// the status bar.
///
/// This is composed from the real widgets and kit components rather than
/// being the real [`crate::app::OrionApp`]: `OrionApp::new` connects to or
/// *starts* a runtime daemon before it renders. The real app is captured
/// separately as the `app-window` scene, built around the shell tests' fake
/// runtime through the test-only `OrionApp::with_test_runtime` seam. Every
/// element here is the one the shell uses: [`Panel`], [`ListRow`],
/// [`StatusPill`], [`Segmented`], the kit `TabBar`, `Empty`, `Button` and
/// `StatusBar`, at the reference layout's own column widths.
struct ShellSample;

impl Render for ShellSample {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        let layout = reference_layout_in(SHELL.0, panel_row_chrome(&theme));
        div()
            .id("shell-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.window_bg())
            .text_color(theme.text_primary())
            .child(titlebar(&theme))
            .child(
                div()
                    .id("shell-columns")
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.0))
                    .p(px(theme.space_2()))
                    .gap(px(theme.panel_gap()))
                    .child(sidebar_column(&theme, layout.sidebar_w))
                    .child(conversation_column(&theme, layout.conversation_w))
                    .child(review_column(&theme)),
            )
            .child(status_bar(&theme))
    }
}

/// The 32px titlebar: sidebar toggle, the app name, window controls.
fn titlebar(theme: &Theme) -> impl IntoElement {
    let muted = theme.token_text_muted();
    let control = move |id: &'static str,
                        label: &'static str,
                        area: gpui_kit::WindowControlArea,
                        icon: IconName|
          -> gpui_kit::AnyElement {
        div()
            .id(id)
            .w(px(46.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .window_control_area(area)
            .aria_label(label)
            .text_color(muted)
            .child(Icon::new(icon).size(px(crate::theme::ICON_SIZE_PX)))
            .into_any_element()
    };
    div()
        .id("shell-titlebar")
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .h(px(32.0))
        .flex_shrink_0()
        .px(px(theme.space_3()))
        .gap(px(theme.space_3()))
        .bg(theme.window_bg())
        .child(
            Button::new("shell-sidebar-toggle")
                .ghost()
                .xsmall()
                .icon(IconName::PanelLeft),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(theme.font_title()))
                .text_color(theme.text_primary())
                .child("Orion"),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .h_full()
                .child(control(
                    "shell-window-minimize",
                    "Minimize window",
                    gpui_kit::WindowControlArea::Min,
                    IconName::WindowMinimize,
                ))
                .child(control(
                    "shell-window-maximize",
                    "Maximize window",
                    gpui_kit::WindowControlArea::Max,
                    IconName::WindowMaximize,
                ))
                .child(control(
                    "shell-window-close",
                    "Close window",
                    gpui_kit::WindowControlArea::Close,
                    IconName::WindowClose,
                )),
        )
}

/// A small section label with an optional trailing hint.
fn section_label(theme: &Theme, label: &'static str, hint: &'static str) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .h(px(32.0))
        .flex_shrink_0()
        // The sidebar's one content inset, shared with every top-level row
        // (`sidebar_inset`), so the header and the tree share a spine.
        .px(px(theme.space_4()))
        // The same header hairline the conversation's tab strip draws.
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(theme.font_ui_secondary()))
        .text_color(theme.token_text_muted())
        .child(label)
        .child(div().text_color(theme.text_faint).child(hint))
}

/// One sidebar thread row: state dot, title, agent line, count.
fn thread_row(
    theme: &Theme,
    id: &'static str,
    title: &'static str,
    meta: &'static str,
    state: SessionState,
    selected: bool,
) -> impl IntoElement {
    ListRow::new(id)
        .selected(selected)
        // One hierarchy step under the project row (`tree_indent` depth 1:
        // the shared inset plus one 12px indent step).
        .pl(px(theme.space_4() + theme.space_3()))
        .leading(
            StatusPill::from_state(state, theme, 0)
                .word("")
                .aria_label(crate::session_status::badge_word(state))
                .role(Role::Image)
                .id(format!("{id}-status"))
                .size(px(MARK_SIZE_PX)),
        )
        .title(title)
        .meta(meta)
        .trailing(
            div()
                .text_size(px(theme.font_ui_caption()))
                // A count is metadata beside the row, not a shortcut hint:
                // the muted tier, as the real sidebar count uses.
                .text_color(theme.token_text_muted())
                .child("1"),
        )
}

/// The left column: project header, thread rows, settings row.
fn sidebar_column(theme: &Theme, width: f32) -> impl IntoElement {
    Panel::new("shell-sidebar")
        .w(px(width))
        .flex_shrink_0()
        .child(section_label(theme, "Projects", "+"))
        .child(
            div()
                .id("shell-sidebar-rows")
                .flex()
                .flex_col()
                .gap(px(1.0))
                .min_h(px(0.0))
                .child(
                    ListRow::new("shell-project")
                        .pl(px(theme.space_4()))
                        .leading(div().text_color(theme.token_text_muted()).child("▾"))
                        .title("Orion")
                        .trailing(
                            div()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.token_text_muted())
                                .child("8"),
                        ),
                )
                .child(thread_row(
                    theme,
                    "shell-thread-main",
                    "main",
                    "claude · working",
                    SessionState::Running,
                    true,
                ))
                .child(thread_row(
                    theme,
                    "shell-thread-review",
                    "review",
                    "codex · waiting",
                    SessionState::NeedsInput,
                    false,
                ))
                .child(thread_row(
                    theme,
                    "shell-thread-docs",
                    "docs",
                    "claude · settled",
                    SessionState::Idle,
                    false,
                )),
        )
        .child(div().flex_1())
        .child(
            ListRow::new("shell-settings")
                .pl(px(theme.space_4()))
                .title("Settings")
                .trailing(
                    div()
                        .text_size(px(theme.font_ui_caption()))
                        .text_color(theme.text_faint)
                        .child("Ctrl+,"),
                ),
        )
}

/// The 44px tab strip above the conversation: tabs, the lens switcher and
/// the new-tab control.
fn tab_strip(theme: &Theme) -> impl IntoElement {
    // Underline tabs beside a segmented pill: two control classes, two
    // silhouettes (see the app's tab strip).
    TabBar::new("shell-tab-strip")
        .underline()
        .bg(theme.panel_bg())
        .px_3()
        .py_1()
        .h(px(TOUCH_TARGET_PX))
        .selected_index(0)
        .children([Tab::new().label("main"), Tab::new().label("review")])
        .suffix(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    Segmented::new("shell-lens-segments")
                        .aria_label("Lens")
                        .segments([
                            Segment::new("shell-lens-chat", "Chat").selected(true),
                            Segment::new("shell-lens-terminal", "Terminal"),
                            Segment::new("shell-lens-changes", "Changes"),
                        ]),
                )
                .child(
                    Button::new("shell-tab-new")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus),
                ),
        )
}

/// The transcript's status line: agent, state and turn count.
fn chat_status_row(theme: &Theme) -> impl IntoElement {
    div()
        .id("shell-chat-status")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme.space_2()))
        .h(px(theme.row_height()))
        .px_3()
        .text_size(px(theme.font_ui_secondary()))
        .text_color(theme.token_text_dim())
        .child("claude · working · 2 turns")
}

/// The conversation's empty state: the kit `Empty` anatomy the chat view
/// paints when the transcript is readable and holds no turns.
fn chat_empty() -> impl IntoElement {
    Empty::new().header(
        EmptyHeader::new()
            .title(EmptyTitle::new().child("No conversation yet."))
            .description(EmptyDescription::new().child(
                "This agent has not written a transcript. The terminal lens shows its live output.",
            )),
    )
}

/// The prompt box under the conversation.
fn composer_row(theme: &Theme) -> impl IntoElement {
    div()
        .id("shell-composer")
        .flex_shrink_0()
        .p(px(theme.space_2()))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme.space_2()))
                .min_h(px(TOUCH_TARGET_PX))
                .px(px(theme.space_3()))
                .rounded(px(theme.radius_control()))
                .bg(theme.composer_bg)
                .border_1()
                .border_color(theme.composer_border)
                .text_size(px(theme.font_ui_body()))
                // The placeholder is body-adjacent, not a shortcut hint: the
                // muted tier, one step over `text_faint`.
                .text_color(theme.token_text_muted())
                .child(div().flex_1().child("Ask Orion to change something…"))
                // An empty draft has nothing to send: the real composer
                // renders no primary Send until the box holds words.
                .child(
                    Button::new("shell-send")
                        .label("Send")
                        .small()
                        .disabled(true),
                ),
        )
}

/// The middle column: tab strip over status line, empty conversation and
/// composer.
fn conversation_column(theme: &Theme, width: f32) -> impl IntoElement {
    Panel::new("shell-conversation")
        .w(px(width))
        .flex_shrink_0()
        .min_w(px(0.0))
        .child(tab_strip(theme))
        .body(
            div()
                .id("shell-conversation-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .child(chat_status_row(theme))
                // The kit empty centers itself; the wrapper must be a flex
                // column that fills the region for it to have the room.
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(chat_empty()),
                )
                .child(composer_row(theme)),
        )
}

/// A `@@` hunk header strip.
fn hunk_row(theme: &Theme, label: &'static str) -> impl IntoElement {
    div()
        .h(px(20.0))
        .px_3()
        .flex()
        .items_center()
        .bg(theme.token_diff_hunk_bg())
        .font_family(theme.font_mono_family())
        .text_size(px(theme.chat_code_size()))
        .text_color(theme.diff_hunk_text)
        .child(label)
}

/// Which wash and marker one diff line paints.
#[derive(Clone, Copy)]
enum DiffKind {
    Context,
    Added,
    Removed,
}

/// One line of the diff preview, in the mono face on its own wash.
fn diff_line(theme: &Theme, kind: DiffKind, text: &'static str) -> impl IntoElement {
    let (wash, color, marker) = match kind {
        DiffKind::Context => (Theme::transparent(), theme.diff_code, " "),
        DiffKind::Added => (theme.diff_add_bg(), theme.token_diff_add_text(), "+"),
        DiffKind::Removed => (theme.diff_remove_bg(), theme.diff_remove_text(), "−"),
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme.space_2()))
        .h(px(20.0))
        .px_3()
        .bg(wash)
        .font_family(theme.font_mono_family())
        .text_size(px(theme.chat_code_size()))
        .text_color(color)
        .child(marker)
        // The real review pane scrolls a long line horizontally. A still
        // capture cannot show that, so the text ellipsizes rather than
        // disappearing under the column's right edge.
        .child(div().flex_1().min_w(px(0.0)).truncate().child(text))
}

/// The right column: the mode switcher over a diff preview.
fn review_column(theme: &Theme) -> impl IntoElement {
    Panel::new("shell-review")
        .flex_1()
        .min_w(px(0.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(TOUCH_TARGET_PX))
                .flex_shrink_0()
                .px(px(theme.space_2()))
                // The same header hairline as the other two columns.
                .border_b_1()
                .border_color(theme.border)
                .child(
                    Segmented::new("shell-right-column-modes")
                        .aria_label("Right column mode")
                        .segments([
                            Segment::new("shell-mode-review", "Review"),
                            Segment::new("shell-mode-transcript", "Transcript").selected(true),
                            Segment::new("shell-mode-source-control", "Source Control"),
                        ]),
                ),
        )
        .body(
            div()
                .id("shell-diff")
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .text_size(px(theme.font_ui_secondary()))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme.space_2()))
                        .h(px(theme.row_height()))
                        .px_3()
                        .child(
                            div()
                                .min_w(px(0.0))
                                .truncate()
                                .text_color(theme.text_primary())
                                .child("crates/orion-ui/src/theme.rs"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_1()
                                .child(div().text_color(theme.token_diff_add_text()).child("+12"))
                                .child(div().text_color(theme.diff_remove_text()).child("−3")),
                        ),
                )
                .child(hunk_row(theme, "@@ -1130,6 +1130,8 @@ impl Theme"))
                .child(diff_line(
                    theme,
                    DiffKind::Context,
                    "    pub fn ui_scale(self) -> f32 {",
                ))
                .child(diff_line(
                    theme,
                    DiffKind::Removed,
                    "        self.text_size() / 14.0",
                ))
                .child(diff_line(
                    theme,
                    DiffKind::Added,
                    "        self.text_size() / self.density_body_size()",
                ))
                .child(diff_line(theme, DiffKind::Context, "    }"))
                .child(hunk_row(theme, "@@ -1213,3 +1215,4 @@ mod tests"))
                .child(diff_line(
                    theme,
                    DiffKind::Added,
                    "    fn captures_pin_the_scale() {",
                ))
                .child(diff_line(theme, DiffKind::Context, "    }")),
        )
}

/// The 24px status bar, the same segments the shell's own bar renders.
fn status_bar(theme: &Theme) -> impl IntoElement {
    div()
        .id("shell-status-bar")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme.space_2()))
        .w_full()
        .h(px(24.0))
        .flex_shrink_0()
        .px(px(theme.space_3()))
        .bg(theme.window_bg())
        .text_size(px(theme.font_ui_secondary()))
        .text_color(theme.token_text_dim())
        .child(
            StatusBar::new()
                .flex_1()
                .h_full()
                .px(px(0.0))
                .left(
                    StatusPill::from_state(SessionState::Running, theme, 0)
                        .word("")
                        .aria_label("Working")
                        .role(Role::Image)
                        .id("shell-status-dot"),
                )
                .left("2 working · 1 host")
                .left("3 panes")
                .right("usage unavailable locally"),
        )
        .child(format!("Orion {}", env!("CARGO_PKG_VERSION")))
}

/// The capture theme: the shipped defaults for `mode`, asserted rather than
/// assumed.
///
/// `Preferences::default()` is Comfortable density with no `uiFontSize`
/// override, which makes [`Theme::ui_scale`] `14 / 14 = 1.0` and
/// [`Theme::density_scale`] `1.0`. Both multiply spacing and font tokens, so a
/// capture taken at another value would not compare with this one.
fn pinned_theme(mode: ThemeMode) -> Theme {
    let theme = Theme::for_preferences(mode, Density::Comfortable, None);
    assert_eq!(theme.mode, mode, "the capture theme is the requested mode");
    assert_eq!(
        theme.ui_scale(),
        1.0,
        "the interface scale is pinned to 1.0"
    );
    assert_eq!(
        theme.density_scale(),
        1.0,
        "the density scale is pinned to 1.0 (Comfortable)"
    );
    assert_eq!(theme.text_size(), 14.0, "the body is 14 logical px");
    assert_eq!(
        theme.row_height(),
        32.0,
        "a comfortable row is 32 logical px"
    );
    assert_eq!(theme.panel_padding(), 16.0);
    theme
}

/// A task the harness has already run to completion.
///
/// `open_window` opens asynchronously; `run_until_parked` has run the request
/// by the time this is called, so a pending task here means the harness
/// forgot that step rather than that the window is slow.
fn ready<T: 'static>(task: Task<T>) -> T {
    use std::future::Future as _;

    let mut task = std::pin::pin!(task);
    match task
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("the task has not finished; run the executor first"),
    }
}

/// Renders one frame of the view `build` constructs in `mode` at `logical`
/// size and returns the window to capture from.
fn render<V: Render + 'static>(
    mode: ThemeMode,
    logical: (f32, f32),
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> (AnyWindowHandle, HeadlessAppContext) {
    // The kit's asset source, so components that draw icons find them.
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_text_system(),
        Arc::new(gpui_kit::assets::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    // `init` installs the kit's theme and globals; `sync_gpui_kit` then
    // rewrites the tokens Orion owns, exactly as the application does at
    // startup. Without the second call the panel paints kit defaults.
    cx.update(|app| {
        gpui_kit::init(app);
        // `sync_gpui_kit` skips its work when a process-wide key already
        // matches, and that key outlives one headless context while the kit
        // theme does not. Installing the *other* mode first makes the final
        // sync unconditional, so a capture never inherits another capture's
        // palette.
        let other = match mode {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        };
        Theme::set_current(Theme::for_mode(other, Density::Comfortable));
        crate::theme::sync_gpui_kit(app);
        Theme::set_current(pinned_theme(mode));
        crate::theme::sync_gpui_kit(app);
        assert_eq!(Theme::current().ui_scale(), 1.0);
    });

    let (width, height) = logical;
    let opening = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
                    Default::default(),
                    gpui_kit::size(px(width), px(height)),
                ))),
                focus: false,
                show: false,
                ..Default::default()
            },
            cx,
            build,
        )
    });
    cx.run_until_parked();
    let (handle, _) = ready(opening).expect("the headless window opens");

    // Draw once so the window holds a scene to rasterise, after proving the
    // geometry the capture is read against: the logical window size, the 2x
    // device scale factor and the rem every kit size is relative to.
    //
    // The rem is not gpui's 16px default: `gpui_kit::open_window` wraps the
    // view in the kit `Root`, and `Root` copies the kit theme's font size into
    // `Window::set_rem_size`. `sync_gpui_kit` sets that font size from
    // `Theme::text_size` (14 logical px at the pinned scale), so 14 is the
    // value every `rems(..)` in a kit component resolves against here.
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.scale_factor(),
            DEVICE_SCALE,
            "the capture is read in device pixels at 2x"
        );
        assert_eq!(f32::from(window.bounds().size.width), width);
        assert_eq!(f32::from(window.bounds().size.height), height);
        assert_eq!(
            window.rem_size(),
            px(Theme::current().text_size()),
            "kit sizes are rem-relative; the rem is the pinned body size"
        );
        window.render_frame(cx);
        // The frame must have been painted with the pinned capture theme. The
        // real app re-applies preferences during render (`OrionApp::render`);
        // its fake runtime answers with the pinned preferences, so the palette
        // stays put instead of falling back to the defaults or disk.
        let theme = Theme::current();
        assert_eq!(
            theme.mode, mode,
            "the frame was painted in {:?}, not the requested {mode:?} capture theme",
            theme.mode
        );
        assert_eq!(
            theme.ui_scale(),
            1.0,
            "the frame kept the interface scale pinned to 1.0"
        );
        assert_eq!(
            theme.density_scale(),
            1.0,
            "the frame kept the density scale pinned to 1.0"
        );
    })
    .expect("the window renders a frame");
    (handle, cx)
}

/// One written capture: where it went, its device-pixel size, its PNG size
/// and a hash of its pixels.
struct Capture {
    path: PathBuf,
    size: (u32, u32),
    png_bytes: usize,
    rgba_hash: u64,
}

/// FNV-1a over the raw RGBA bytes: a short, stable fingerprint of the frame,
/// printed so two runs can be compared without diffing images.
fn rgba_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Captures one scene in one theme and writes it to [`OUT_DIR`] as
/// `name-<theme>.png`.
fn capture<V: Render + 'static>(
    mode: ThemeMode,
    name: &str,
    logical: (f32, f32),
    view: impl FnOnce() -> V + 'static,
) -> Capture {
    capture_with(mode, name, logical, move |_: &mut Window, cx: &mut App| {
        cx.new(|_| view())
    })
}

/// As [`capture`], for a view whose constructor needs the window and app (the
/// real [`OrionApp`]).
fn capture_with<V: Render + 'static>(
    mode: ThemeMode,
    name: &str,
    logical: (f32, f32),
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Capture {
    let (handle, mut cx) = render(mode, logical, build);
    let image = cx
        .capture_screenshot(handle)
        .expect("the headless renderer reads the frame back");
    let size = image.dimensions();
    let expected = (
        (logical.0 * DEVICE_SCALE) as u32,
        (logical.1 * DEVICE_SCALE) as u32,
    );
    assert_eq!(
        size,
        expected,
        "{name}-{} is not the logical window at {DEVICE_SCALE}x",
        mode.as_wire()
    );
    let rgba_hash = rgba_hash(image.as_raw());

    let dir = Path::new(OUT_DIR);
    std::fs::create_dir_all(dir).expect("the capture directory is writable");
    let path = dir.join(format!("{name}-{}.png", mode.as_wire()));
    image.save(&path).expect("the PNG is written");
    let png_bytes = std::fs::metadata(&path)
        .expect("the PNG exists after saving")
        .len() as usize;

    println!(
        "{}: {}x{} device px ({}x{} logical at {DEVICE_SCALE}x), {png_bytes} bytes, rgba fnv1a64 {rgba_hash:016x}",
        path.display(),
        size.0,
        size.1,
        logical.0,
        logical.1,
    );
    Capture {
        path,
        size,
        png_bytes,
        rgba_hash,
    }
}

/// Asserts a dark/light pair is the same size and is not the same pixels, and
/// that both files are real, painted PNGs.
fn assert_pair(dark: &Capture, light: &Capture) {
    assert_eq!(
        dark.size, light.size,
        "a before/after pair must have identical dimensions"
    );
    assert_ne!(
        dark.rgba_hash, light.rgba_hash,
        "the two themes must not render the same pixels"
    );
    for capture in [dark, light] {
        let bytes = std::fs::read(&capture.path)
            .unwrap_or_else(|e| panic!("{}: {e}", capture.path.display()));
        assert!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "{} is not a PNG",
            capture.path.display()
        );
        // A blank frame compresses to almost nothing; a painted one does not.
        assert!(
            capture.png_bytes > 1024,
            "{} is {} bytes, which is too small to hold a painted frame",
            capture.path.display(),
            capture.png_bytes
        );
    }
}

/// The fake runtime the app capture runs on: the shell tests' own fixture for
/// the session snapshot, machines, transcript and git status, with
/// `GET /api/preferences` answering the pinned capture preferences.
fn app_runtime(mode: ThemeMode) -> Arc<dyn Runtime> {
    Arc::new(capture_fixture(mode))
}

/// The fixture every app capture starts from, with the capture theme pinned.
fn capture_fixture(mode: ThemeMode) -> ShellFixture {
    let prefs = Preferences {
        theme: mode,
        ..Preferences::default()
    };
    assert_eq!(
        prefs.density,
        Density::Comfortable,
        "the app capture pins Comfortable density"
    );
    assert_eq!(
        prefs.ui_font_size, None,
        "the app capture pins no body-size override"
    );
    ShellFixture::new().with_settings(prefs.settings_value())
}

/// The runtime of the populated app capture: the same fixture, with one pane
/// attached and a transcript holding a prompt, prose and a tool call. Without
/// a live pane the shell keeps its placeholder views; with one, the real chat
/// view fetches the transcript and draws turns.
fn populated_app_runtime(mode: ThemeMode) -> Arc<dyn Runtime> {
    Arc::new(
        capture_fixture(mode)
            .with_snapshot(timeless_shell_snapshot())
            .with_conversation(populated_conversation())
            .with_attached_pane("p1"),
    )
}

/// Captures the real [`OrionApp`] opened around the fake runtime in `mode`
/// at [`APP`]. `with_test_runtime` is the test-only seam onto
/// `OrionApp::with_runtime`: it never connects to or starts the daemon, and
/// the fake answers the preference read with the pinned theme, so the app
/// renders from memory and not a saved document.
fn capture_app(mode: ThemeMode, name: &str) -> Capture {
    capture_with(mode, name, APP, move |window, cx| {
        let runtime = app_runtime(mode);
        cx.new(|cx| OrionApp::with_test_runtime(window, cx, runtime, None))
    })
}

/// As [`capture_app`], around the populated fixture: one attached pane whose
/// transcript the real chat view draws.
fn capture_populated_app(mode: ThemeMode, name: &str) -> Capture {
    capture_with(mode, name, APP, move |window, cx| {
        let runtime = populated_app_runtime(mode);
        cx.new(|cx| OrionApp::with_test_runtime(window, cx, runtime, None))
    })
}

// One test, every scene: `Theme::current()` is process-wide, so two tests
// running in parallel could each capture the other's palette.
#[::core::prelude::v1::test]
fn every_scene_renders_in_both_themes() {
    let dark = capture(ThemeMode::Dark, "empty-state", WINDOW, || EmptyStateSample);
    let light = capture(ThemeMode::Light, "empty-state", WINDOW, || EmptyStateSample);
    assert_pair(&dark, &light);

    let dark = capture(ThemeMode::Dark, "stress-narrow", NARROW, || {
        NarrowStressSample
    });
    let light = capture(ThemeMode::Light, "stress-narrow", NARROW, || {
        NarrowStressSample
    });
    assert_pair(&dark, &light);

    let dark = capture(ThemeMode::Dark, "shell-window", SHELL, || ShellSample);
    let light = capture(ThemeMode::Light, "shell-window", SHELL, || ShellSample);
    assert_pair(&dark, &light);

    let dark = capture_app(ThemeMode::Dark, "app-window");
    let light = capture_app(ThemeMode::Light, "app-window");
    assert_pair(&dark, &light);

    let dark = capture_populated_app(ThemeMode::Dark, "app-window-populated");
    let light = capture_populated_app(ThemeMode::Light, "app-window-populated");
    assert_pair(&dark, &light);
}
