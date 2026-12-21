//! The global status bar, with its usage readout and refresh affordance.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::Sizable;
use gpui_kit::prelude::StatefulInteractiveElement;
use gpui_kit::*;

use crate::theme::{Theme, TOUCH_TARGET_PX};
use crate::widgets::StatusPill;
use orion_core::session_state::SessionState;

use super::usage::{usage_percent, USAGE_BAR_WIDTH_PX};
use super::OrionApp;

impl OrionApp {
    /// Clear the cached usage figures and re-run the existing refresh path,
    /// which re-issues the same usage read. Shared by the refresh button and
    /// the taller hit container wrapped around it in the status bar.
    fn invalidate_cached_usage(&mut self, cx: &mut Context<Self>) {
        self.cached_usage = None;
        self.cached_usage_aria = None;
        self.cached_usage_windows = None;
        self.cached_usage_quota_percent = None;
        self.refresh_shell_cache(cx);
        cx.notify();
    }
}

impl OrionApp {
    pub(super) fn render_global_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        let state = if self.cached_working_agents > 0 {
            SessionState::Running
        } else {
            SessionState::Idle
        };
        let hosts = match self.cached_host_count {
            Some(count) => format!("{count} host"),
            None => "hosts unavailable".to_string(),
        };
        let counts = if self.cached_session_available {
            format!("{} working · {hosts}", self.cached_working_agents)
        } else {
            "status unavailable locally".to_string()
        };
        let panes = if self.cached_session_available {
            format!("{} panes", self.cached_pane_count)
        } else {
            "panes unavailable".to_string()
        };
        let branches = match self.cached_branch_count {
            1 => "1 branch".to_string(),
            count => format!("{count} branches"),
        };
        let usage_text = self
            .cached_usage
            .clone()
            .unwrap_or_else(|| "usage unavailable locally".to_string());
        let usage_aria = self
            .cached_usage_aria
            .clone()
            .unwrap_or_else(|| "usage unavailable locally".to_string());
        // The tiny quota bar exists only in the quota arm: the percent is
        // set solely from parsed quota windows, so token answers (Claude,
        // OpenCode) never grow one.
        let usage_bar = self.cached_usage_quota_percent.map(|used| {
            let fill = (used.clamp(0.0, 100.0) / 100.0 * f64::from(USAGE_BAR_WIDTH_PX)) as f32;
            div()
                .id("global-status-usage-bar")
                .test_support()
                .aria_label(format!("{}% used", usage_percent(used)))
                .w(px(USAGE_BAR_WIDTH_PX))
                .h(px(4.0))
                .flex_none()
                .rounded_full()
                .bg(theme.border_subtle())
                .child(
                    div()
                        .w(px(fill))
                        .h_full()
                        .rounded_full()
                        .bg(theme.token_text_muted()),
                )
        });
        // The two status groups are the kit StatusBar's left and right regions.
        // The refresh affordance stays outside the bar: StatusBar's regions clip
        // their content, and the transparent 44px hit area has to overflow the
        // 24px bar to meet the touch target without growing it.
        let mut bar = StatusBar::new()
            .flex_1()
            .h_full()
            // The row below owns the horizontal inset; the bar must not add its
            // own padding on top of it.
            .px(px(0.0))
            .bg(theme.window_bg())
            .text_size(px(theme.font_ui_secondary()))
            .text_color(theme.token_text_dim())
            .left(
                StatusPill::from_state(state, &theme, 0)
                    .word("")
                    .aria_label(crate::session_status::badge_word(state))
                    .role(gpui_kit::Role::Image)
                    .id("global-status-dot"),
            )
            .left(
                div()
                    .id("global-status-counts")
                    .test_support()
                    .aria_label(counts.clone())
                    .child(counts),
            )
            .left(
                div()
                    .id("global-status-panes")
                    .test_support()
                    .aria_label(panes.clone())
                    .child(panes),
            );
        if self.cached_branch_count > 0 {
            bar = bar.left(
                div()
                    .id("global-status-branches")
                    .test_support()
                    .aria_label(branches.clone())
                    .child(branches),
            );
        }
        if let Some(usage_bar) = usage_bar {
            bar = bar.right(usage_bar);
        }
        let bar = bar.right(
            div()
                .id("global-status-cost")
                .test_support()
                .aria_label(usage_aria)
                .child(usage_text),
        );

        div()
            .id("global-status-bar")
            .test_support()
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
            .child(bar)
            .child(
                // The bar is 24px tall, so the refresh glyph's own hit area
                // is 24px — below the 44px touch target. The button keeps
                // its 24px visual size; a transparent 44px-tall container
                // centred on it carries the same refresh action, so the
                // clickable bounds meet TOUCH_TARGET_PX without growing the
                // bar. The container overflows only vertically (10px above
                // and below the bar, the button's own 24px width), so it
                // cannot steal clicks from the horizontally adjacent status
                // segments, and no ancestor clips it: GPUI masks children
                // only when overflow is not visible, and neither this bar
                // nor the root sets overflow. This mirrors the splitter hit
                // areas in `diff_view`/`files_view`.
                div()
                    .relative()
                    .w(px(24.0))
                    .h(px(24.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("global-status-refresh-hit-area")
                            .test_support()
                            .absolute()
                            .top(px(-(TOUCH_TARGET_PX - 24.0) / 2.0))
                            .left_0()
                            .w(px(24.0))
                            .h(px(TOUCH_TARGET_PX))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _, _, cx| cx.stop_propagation()),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.invalidate_cached_usage(cx);
                                // Keep the click from also reaching whatever
                                // owns the strip above the bar.
                                cx.stop_propagation();
                            }))
                            .child(
                                Button::new("global-status-refresh")
                                    .icon(IconName::RefreshCw)
                                    .ghost()
                                    .xsmall()
                                    .h(px(24.0))
                                    .min_h(px(24.0))
                                    .min_w(px(24.0))
                                    .accessibility_label("Refresh usage")
                                    .tooltip("Refresh usage")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.invalidate_cached_usage(cx);
                                        // The hit container carries the same
                                        // action for clicks in its overflow
                                        // strips; stop here so a click on the
                                        // glyph itself refreshes only once.
                                        cx.stop_propagation();
                                    })),
                            ),
                    ),
            )
            .child(format!("Orion {}", env!("CARGO_PKG_VERSION")))
    }
}
