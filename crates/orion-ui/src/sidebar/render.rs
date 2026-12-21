//! The [`Render`] impl: assembles the chrome, the virtualized row list and the
//! empty state, and prunes stale menu/hover mirrors before painting.

use super::model::{sidebar_inset, RowTarget, TreeRow, HEADER_ROW_PX, PANE_ROW_PX};
use super::SidebarEvent;
use super::WorkspaceSidebar;
use crate::shell_model::ShellLayout;
use crate::theme::{Theme, TOUCH_TARGET_PX};
use crate::widgets::{EmptyState, Panel};
use gpui_kit::assets::IconName;
use gpui_kit::base::v_virtual_list;
use gpui_kit::component::{button::Button, button::ButtonVariants, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::test::TestSupportExt;
use gpui_kit::*;
use gpui_kit::{div, px, size, Context, IntoElement, KeyDownEvent, Render, Styled, Window};
use std::rc::Rc;

impl Render for WorkspaceSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        let rail = ShellLayout::for_width(f32::from(window.bounds().size.width)).rail;
        let query = self.search_input.read(cx).value().to_string();
        let rows = self.visible_rows(&query);
        // Prune stale mirrors whose row left the tree (collapse,
        // filter, snapshot removal). The popover unmounts silently
        // in that case and `on_open_change` never fires, so a stale
        // `open_menu` would resurrect the menu on re-expansion.
        if self
            .open_menu
            .as_ref()
            .is_some_and(|target| !Self::target_in_rows(&rows, target))
        {
            self.open_menu = None;
        }
        if self
            .hovered_row
            .as_ref()
            .is_some_and(|target| !Self::target_in_rows(&rows, target))
        {
            self.hovered_row = None;
        }
        let cursor = self
            .cursor
            .clone()
            .filter(|cursor| rows.iter().any(|row| Self::row_target(row).0 == *cursor));
        let empty = rows.is_empty();
        let searching = !query.trim().is_empty();
        let sizes = Rc::new(
            rows.iter()
                .map(|row| match row {
                    TreeRow::ProjectHeader { .. } => size(px(0.0), px(HEADER_ROW_PX)),
                    TreeRow::Thread { .. } => size(px(0.0), px(PANE_ROW_PX)),
                    TreeRow::Header { .. } => size(px(0.0), px(HEADER_ROW_PX)),
                    TreeRow::Pane { .. } => size(px(0.0), px(PANE_ROW_PX)),
                })
                .collect::<Vec<_>>(),
        );
        let tree = div()
            .id("sidebar-tree-viewport")
            .test_support()
            .flex_1()
            .min_h(px(0.0))
            // The empty state comes before the list: the virtual list fills
            // the viewport's height even when it has no rows, so a row after
            // it would sit below the visible region.
            .when(empty, |el| {
                el.child(
                    EmptyState::new(
                        if rail {
                            String::new()
                        } else if searching {
                            "No panes match that search.".to_string()
                        } else {
                            "No workspaces yet — open a workspace to begin.".to_string()
                        },
                        "",
                    )
                    .id("sidebar-empty")
                    .test_support()
                    .when(searching && !rail, |el| {
                        el.aria_label("No panes match that search.")
                    })
                    .flex_none()
                    .items_start()
                    .justify_start()
                    .text_left()
                    .gap(px(theme.space_2()))
                    .p(px(0.0))
                    .px(px(sidebar_inset(&theme)))
                    .py(px(theme.space_2()))
                    .text_color(theme.text_faint)
                    .when(searching, |el| {
                        el.action(
                            Button::new("sidebar-empty-clear")
                                .ghost()
                                .label("Clear")
                                .min_h(px(TOUCH_TARGET_PX))
                                .min_w(px(TOUCH_TARGET_PX))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.clear_search(window, cx);
                                })),
                        )
                    }),
                )
            })
            .child(
                v_virtual_list(
                    cx.entity(),
                    "sidebar-tree",
                    sizes,
                    move |this, range, window, cx| {
                        // Silent-unmount robustness for the virtualized
                        // range: a row that scrolls out of the rendered
                        // range unmounts its popover silently (no
                        // `on_open_change`), leaving a stale mirror that
                        // would resurrect when the row scrolls back.
                        // Clear the mirrors for rows outside this range.
                        // Skipped for empty ranges and for gpui-base's
                        // `0..1` measure probe (`VirtualList::measure_item`
                        // renders a single off-screen item to measure
                        // it), which must never prune a live mirror.
                        let is_measure_probe = range.start == 0 && range.end == 1;
                        if !range.is_empty() && !is_measure_probe {
                            let in_range = |target: &RowTarget| {
                                rows.iter()
                                    .position(|row| {
                                        Self::row_menu_target(row).as_ref() == Some(target)
                                    })
                                    .is_some_and(|ix| range.contains(&ix))
                            };
                            if this.open_menu.as_ref().is_some_and(|t| !in_range(t)) {
                                this.open_menu = None;
                            }
                            if this.hovered_row.as_ref().is_some_and(|t| !in_range(t)) {
                                this.hovered_row = None;
                            }
                        }
                        range
                            .filter_map(|ix| rows.get(ix))
                            .map(|row| {
                                this.render_tree_row(row, cursor.as_ref(), rail, &theme, window, cx)
                                    .into_any_element()
                            })
                            .collect()
                    },
                )
                .track_scroll(&self.scroll),
            );

        Panel::new("workspace-sidebar")
            .test_support()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_tree_key(event, window, cx);
            }))
            .size_full()
            .child(self.render_runtime_status(rail, &theme))
            .child(self.render_search_row(rail, &theme, &query, cx))
            .child(
                div()
                    .id("sidebar-projects-header")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(HEADER_ROW_PX))
                    .flex_shrink_0()
                    .px(px(sidebar_inset(&theme)))
                    // Same header hairline as the conversation's tab strip:
                    // every column header ends in one rule.
                    .border_b_1()
                    .border_color(theme.border)
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_muted())
                    .child(if rail {
                        String::new()
                    } else {
                        "Projects".to_string()
                    })
                    .when(!rail, |el| {
                        el.child(
                            Button::new("sidebar-new-workspace")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Plus).size(theme.scaled_icon_size()))
                                .tooltip("New workspace")
                                .accessibility_label("New workspace")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(SidebarEvent::NewWorkspace);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(tree)
            .child(self.render_bottom_bar(cx))
    }
}
