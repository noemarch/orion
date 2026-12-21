use super::parsers::source_label;
use super::{ChatView, FocusWanted};

use crate::chat_model::at_bottom;
use crate::session_status;
use crate::theme::{Theme, TOUCH_TARGET_PX};
use crate::widgets::{Panel, StatusPill};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit::{div, px, Context, IntoElement, Render, ScrollEvent, Window};

/// The chat's one status line: the source, the turn count, and the agent's
/// status when one is reported, joined by the middle dot. An unreported status
/// is absent, never an empty segment between separators.
pub(super) fn status_line(source: &str, count: usize, status: &str) -> String {
    let mut parts = vec![source.to_string(), format!("{count} turns")];
    if !status.is_empty() {
        parts.push(status.to_string());
    }
    parts.join(" · ")
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.row_seq.set(0);
        let theme = Theme::current();

        // Where the reader is: the follow rule follows the scroll position,
        // so a scrollbar drag pins the view just like the wheel does.
        let offset = f32::from(self.scroll_handle.offset().y);
        let max_offset = f32::from(self.scroll_handle.max_offset().y);
        self.model.sync_scroll(offset, max_offset);

        let mut root = Panel::new("chat-view")
            .debug_selector(|| "chat-view".to_string())
            .track_focus(&self.focus_handle)
            .size_full()
            .text_color(theme.text)
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                let delta = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                let offset = f32::from(this.scroll_handle.offset().y);
                let max_offset = f32::from(this.scroll_handle.max_offset().y);
                // Scrolling up pins the view; the scroll position itself says
                // when the reader is back at the bottom.
                this.model.on_scroll(delta, at_bottom(offset, max_offset));
                cx.notify();
            }))
            .child(self.render_status_bar());

        // A failed read says so in plain language and offers a Retry.
        if let Some(message) = self.model.failure().map(str::to_string) {
            root = root.child(self.render_failure(&message, cx));
        }

        let content: gpui_kit::AnyElement = if self.model.is_loading() {
            self.render_loading()
        } else if self.model.is_empty() {
            self.render_empty()
        } else {
            self.render_turns(cx)
        };

        // The terminals the agent started sit under the conversation: they are
        // not transcript turns, so they follow the last turn instead of
        // pretending to be one.
        let mut scroll_body = div().flex().flex_col().child(content);
        if let Some(cards) = self.render_terminal_cards(cx) {
            scroll_body = scroll_body.child(cards);
        }

        // One scroll owner: this panel shrinks inside the chat column
        // (`min_h(0)` beats the flex item's auto minimum) and is the only
        // element with `overflow_y_scroll` + `track_scroll`. `scroll_body`
        // and the turn column are plain flex columns, never scrollers, so
        // there is no nested same-direction scroll to fight the handle.
        let list = div()
            .id("chat-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .child(scroll_body);

        // New turns follow the bottom only while the reader is there.
        if self.model.follows_bottom() {
            self.scroll_handle.scroll_to_bottom();
        }

        // `list` keeps its id/track_scroll/overflow; the relative wrapper is
        // its flex slot and anchors the Jump-to-latest overlay.
        let mut scroll_area = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(list);
        if !self.model.follows_bottom() && !self.model.is_loading() && !self.model.is_empty() {
            scroll_area = scroll_area.child(
                div()
                    .id("chat-jump-to-latest")
                    .debug_selector(|| "chat-jump-to-latest".to_string())
                    .test_support()
                    .absolute()
                    .bottom(px(theme.space_3()))
                    .right(px(theme.space_3()))
                    .child(
                        Button::new("chat-jump-to-latest-button")
                            .label("Jump to latest")
                            .accessibility_label("Jump to latest")
                            .tooltip("Jump to latest")
                            .h(px(TOUCH_TARGET_PX))
                            .min_h(px(TOUCH_TARGET_PX))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let max_offset = f32::from(this.scroll_handle.max_offset().y);
                                this.model.sync_scroll(-max_offset, max_offset);
                                this.scroll_handle.scroll_to_bottom();
                                cx.notify();
                            })),
                    ),
            );
        }
        root = root.child(scroll_area);

        // The agent's menu blocks the conversation while it waits for an answer.
        let prompt_card = self.sync_prompt_card(cx);
        if let Some(card) = &prompt_card {
            root = root.child(
                div()
                    .id("chat-prompt-slot")
                    .debug_selector(|| "chat-prompt-slot".to_string())
                    .flex()
                    .flex_col()
                    .font_family(theme.font_mono_family())
                    .px_3()
                    .pb_2()
                    .child(card.clone()),
            );
        }

        // A transcript column reads the conversation but cannot drive it: no
        // composer, and therefore no stop control. The center chat keeps both.
        // Its one footer line names the pane's real access mode — the label
        // the shared poll already applied to this view's composer — and says
        // nothing while no mode has been reported.
        if self.read_only {
            let access_label = self.composer.read(cx).model().access_button_label();
            if access_label != "Access mode unavailable" {
                root = root.child(
                    div()
                        .id("chat-transcript-access-footer")
                        .debug_selector(|| "chat-transcript-access-footer".to_string())
                        .test_support()
                        .px_3()
                        .py_1()
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_dim())
                        .child(access_label),
                );
            }
        }
        if !self.read_only {
            if let Some(panel) = self.render_queue(cx) {
                root = root.child(panel);
            }
            root = root.child(
                div()
                    .id("chat-composer-slot")
                    .debug_selector(|| "chat-composer-slot".to_string())
                    .flex()
                    .justify_center()
                    .w_full()
                    .child(self.composer.clone()),
            );
        }

        // The focus follows the conversation: the card when the agent asks, the
        // composer's box when it is the reader's turn again. A read-only lens
        // has no composer on screen to take the focus.
        match self.focus_wanted {
            FocusWanted::Prompt => {
                if let Some(card) = &prompt_card {
                    let handle = card.read(cx).focus_handle().clone();
                    handle.focus(window, cx);
                }
            }
            FocusWanted::Composer if !self.read_only => {
                let handle = self.composer.read(cx).focus_handle().clone();
                handle.focus(window, cx);
            }
            FocusWanted::Composer | FocusWanted::None => {}
        }
        self.focus_wanted = FocusWanted::None;

        root
    }
}

impl ChatView {
    fn render_status_bar(&self) -> impl IntoElement {
        let theme = Theme::current();
        let source = if self.model.is_loading() {
            "loading…".to_string()
        } else {
            source_label(self.model.source()).to_string()
        };
        let count = self.model.turns().len();
        let state = self
            .seam
            .as_ref()
            .map(|seam| session_status::state_of(seam.status()));
        let status = state
            .map(|state| session_status::badge_word(state).to_string())
            .unwrap_or_default();
        // Only the parts that are known: an unreported status is absent, not
        // an empty segment between separators.
        let status_label = status_line(&source, count, &status);
        div()
            .id("chat-status")
            .aria_label(status_label)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .h(px(theme.row_height()))
            .px_3()
            .text_size(px(theme.font_ui_secondary()))
            .text_color(theme.token_text_dim())
            .child(format!("{source} · {count} turns"))
            // The state word keeps the shell's one state indicator beside it:
            // the RUN token is the same dot the sidebar and status bar paint,
            // never a plain muted word.
            .when_some(state, |el, state| {
                el.child(
                    StatusPill::from_state(state, &theme, 0)
                        .word(session_status::badge_word(state)),
                )
            })
            .test_support()
    }

    /// The loading state: a skeleton of the turns that are on their way.
    fn render_loading(&self) -> gpui_kit::AnyElement {
        let theme = Theme::current();
        let mut column = div()
            .id("chat-loading")
            .debug_selector(|| "chat-loading".to_string())
            .flex()
            .flex_col()
            .gap(px(theme.space_3()))
            .p_3();
        for width in [220.0, 320.0, 180.0] {
            // The designed width, but never wider than the column: in the narrow
            // right column a fixed 320 bar ran to the panel edge with no right
            // inset. Capping at the available width keeps the same 12px inset
            // the center column shows.
            column = column.child(
                Skeleton::new()
                    .h(px(theme.space_3()))
                    .w(px(width))
                    .max_w_full(),
            );
        }
        column.into_any_element()
    }

    /// The empty state: the transcript is readable and holds no turns.
    fn render_empty(&self) -> gpui_kit::AnyElement {
        let _theme = Theme::current();
        div()
            .id("chat-empty")
            .debug_selector(|| "chat-empty".to_string())
            .child(
                Empty::new().header(
                    EmptyHeader::new()
                        .title(EmptyTitle::new().child("No conversation yet."))
                        .description(EmptyDescription::new().child(
                            "This agent has not written a transcript. The terminal lens shows its live output.",
                        )),
                ),
            )
            .into_any_element()
    }

    /// The failed state: a plain-language message and a Retry.
    fn render_failure(&self, message: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        div()
            .id("chat-error")
            .debug_selector(|| "chat-error".to_string())
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(theme.space_3()))
            .px_3()
            .py_2()
            .bg(theme.danger_tint)
            .child(Alert::error("chat-error-message", message.to_string()))
            .child(
                div()
                    .id("chat-retry")
                    .debug_selector(|| "chat-retry".to_string())
                    .flex()
                    .child(
                        Button::new("chat-retry")
                            .label("Try again")
                            .primary()
                            .h(px(TOUCH_TARGET_PX))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.retry(cx);
                                cx.notify();
                            })),
                    ),
            )
    }
}
