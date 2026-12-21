//! Sidebar chrome around the tree: the persistent runtime status region,
//! the search row and the bottom bar.

use super::model::sidebar_inset;
use super::SidebarEvent;
use super::WorkspaceSidebar;
use crate::theme::{Theme, ICON_SIZE_PX, TOUCH_TARGET_PX};
use crate::widgets::FormField;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{button::Button, button::ButtonVariants, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::test::TestSupportExt;
use gpui_kit::*;
use gpui_kit::{div, px, Context, IntoElement, KeyDownEvent, Styled};

impl WorkspaceSidebar {
    /// The runtime status live region, mounted directly above the search row
    /// for the sidebar's whole lifetime. The app's full-width header owns the
    /// window title and the sidebar toggle, so the sidebar carries no titlebar
    /// of its own (Orca anatomy: one title row, then Search).
    ///
    /// The region is persistent and swaps its content: it keeps
    /// `Role::Status` mounted whether or not the runtime is reachable, is an
    /// empty zero-footprint node while online, and holds the offline warning
    /// while unreachable. Screen readers announce changes to an
    /// already-mounted live region, so persistence is what makes the offline
    /// state reliably spoken. The region carries the "Runtime offline" label
    /// only while offline.
    pub(super) fn render_runtime_status(&self, rail: bool, theme: &Theme) -> impl IntoElement {
        div()
            .id("sidebar-runtime-status")
            .test_support()
            .flex_shrink_0()
            .role(gpui_kit::Role::Status)
            .when(!self.runtime_online, |el| {
                el.aria_label("Runtime offline")
                    .child(self.render_offline_warning(rail, theme))
            })
    }

    /// The offline warning content inside the persistent runtime status
    /// region: the alert icon and, outside the rail, the word "Offline".
    fn render_offline_warning(&self, rail: bool, theme: &Theme) -> impl IntoElement {
        div()
            .id("sidebar-offline-warning")
            .test_support()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_1()))
            .flex_shrink_0()
            .px(px(sidebar_inset(theme)))
            .py(px(theme.space_2()))
            .text_size(px(theme.font_ui_secondary()))
            .text_color(theme.warning_amber)
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(ICON_SIZE_PX))
                    .text_color(theme.warning_amber),
            )
            .when(!rail, |el| el.child("Offline"))
    }

    pub(super) fn render_search_row(
        &self,
        rail: bool,
        theme: &Theme,
        query: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let searching = !query.trim().is_empty();
        div()
            .id("sidebar-search")
            .test_support()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .h(px(TOUCH_TARGET_PX))
            .flex_shrink_0()
            .px(px(sidebar_inset(theme)))
            .child(
                Icon::new(IconName::Search)
                    .size(theme.scaled_icon_size())
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .id("sidebar-search-input")
                    .test_support()
                    .flex_1()
                    .min_w(px(0.0))
                    .when(!rail, |el| {
                        el.child(
                            FormField::label("").control(Input::new(&self.search_input).w_full()),
                        )
                    })
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key.to_lowercase() == "escape" {
                            // An open row menu holds focus and owns Escape;
                            // reaching the search input means no menu is up.
                            this.clear_search(window, cx);
                        }
                    })),
            )
            .when(!rail && searching, |el| {
                el.child(
                    Button::new("sidebar-search-clear")
                        .ghost()
                        .icon(IconName::X)
                        .tooltip("Clear search")
                        .min_h(px(TOUCH_TARGET_PX))
                        .min_w(px(TOUCH_TARGET_PX))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_search(window, cx);
                        })),
                )
            })
    }

    pub(super) fn render_bottom_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        Toolbar::new("sidebar-bottom-bar")
            .h(px(40.0))
            .gap(px(theme.space_1()))
            .px(px(sidebar_inset(&theme)))
            .content(
                Button::new("sidebar-settings")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Settings).size(theme.scaled_icon_size()))
                    .tooltip("Settings")
                    .accessibility_label("Settings")
                    .min_h(px(TOUCH_TARGET_PX))
                    .min_w(px(TOUCH_TARGET_PX))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let opener = window
                            .focused(cx)
                            .or_else(|| Some(this.focus_handle.clone()));
                        cx.emit(SidebarEvent::OpenSettings(opener));
                        cx.notify();
                    })),
            )
            .content(div().flex_1())
    }
}
