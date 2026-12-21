//! Header, tab strip and column chrome.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::shell_model::{lens_segment_state, RightColumnMode, LENS_ORDER};
use crate::theme::{Theme, ICON_SIZE_PX, MARK_SIZE_PX, TOUCH_TARGET_PX};
use crate::widgets::{Segment, Segmented};

use super::{Lens, OrionApp};

impl OrionApp {
    fn render_window_controls(window: &Window, theme: &Theme) -> impl IntoElement {
        let muted = theme.token_text_muted();
        let hover_bg = theme.hover_bg();
        let hover_fg = theme.text_primary();
        let close_hover_bg = theme.close_hover_bg();
        let close_hover_fg = theme.close_hover_fg();
        let maximized = window.is_maximized();
        let maximize_icon = if maximized {
            IconName::WindowRestore
        } else {
            IconName::WindowMaximize
        };
        let maximize_label = if maximized {
            "Restore window"
        } else {
            "Maximize window"
        };

        div()
            .flex()
            .flex_row()
            .h_full()
            .flex_shrink_0()
            .child(
                div()
                    .id("window-minimize")
                    .w(px(46.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Min)
                    .aria_label("Minimize window")
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child(Icon::new(IconName::WindowMinimize).size(px(ICON_SIZE_PX))),
            )
            .child(
                div()
                    .id("window-maximize")
                    .w(px(46.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Max)
                    .aria_label(maximize_label)
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child(Icon::new(maximize_icon).size(px(ICON_SIZE_PX))),
            )
            .child(
                div()
                    .id("window-close")
                    .w(px(46.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Close)
                    .aria_label("Close window")
                    .text_color(muted)
                    .hover(move |s| s.bg(close_hover_bg).text_color(close_hover_fg))
                    .child(Icon::new(IconName::WindowClose).size(px(ICON_SIZE_PX))),
            )
    }
}

impl OrionApp {
    pub(super) fn render_header(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::current();
        // The header is always mounted, so this is the one restore affordance
        // that survives a collapsed sidebar even when no tab is rendered.
        let sidebar_toggle_label = if self.sidebar_open {
            "Hide sidebar"
        } else {
            "Show sidebar"
        };
        Toolbar::new("app-header")
            .h(px(32.0))
            .w_full()
            .px(px(theme.space_3()))
            .gap(px(theme.space_3()))
            .bg(theme.window_bg())
            .content(
                Button::new("header-sidebar-toggle")
                    .ghost()
                    .xsmall()
                    .icon(IconName::PanelLeft)
                    .tooltip(sidebar_toggle_label)
                    .accessibility_label(sidebar_toggle_label)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
            .content(
                div()
                    .id("header-drag-title")
                    .window_control_area(WindowControlArea::Drag)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .text_size(px(theme.font_title()))
                    .text_color(theme.text_primary())
                    .child("Orion"),
            )
            .content(Self::render_window_controls(window, &theme))
    }
}

impl OrionApp {
    /// The segmented lens switcher in the tab strip: three named segments in
    /// `LENS_ORDER`, the current lens selected (painted and exposed on the
    /// segment's own button, never colour alone). Clicking a segment takes the
    /// same `set_lens` path as the overflow menu's View items; the segments are
    /// ordinary tab stops.
    fn render_lens_segments(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (chat, terminal, changes) = lens_segment_state(self.current_lens());
        let selected = [chat, terminal, changes];
        let mut segments = Segmented::new("lens-segments").aria_label("Lens");
        for (index, lens) in LENS_ORDER.iter().enumerate() {
            let lens = *lens;
            let id = match lens {
                Lens::Chat => "lens-segment-chat",
                Lens::Terminal => "lens-segment-terminal",
                Lens::Changes => "lens-segment-changes",
            };
            segments = segments.segment(
                Segment::new(id, lens.label())
                    .selected(selected[index])
                    .tooltip("Lens — Ctrl+Tab next, Ctrl+Shift+Tab previous")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_lens_from_menu(lens, cx);
                    })),
            );
        }
        segments.into_any_element()
    }
}

impl OrionApp {
    /// The right column's mode switch: three named segments, the current
    /// mode selected (painted and exposed on the segment's own button). Each
    /// names its mode, so the reader never has to click through the cycle to
    /// discover one.
    pub(super) fn render_right_column_modes(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let mut modes = Segmented::new("right-column-modes").aria_label("Right column mode");
        for mode in [
            RightColumnMode::Review,
            RightColumnMode::Transcript,
            RightColumnMode::SourceControl,
        ] {
            let is_selected = mode == self.right_column_mode;
            let id = match mode {
                RightColumnMode::Review => "right-column-mode-review",
                RightColumnMode::Transcript => "right-column-mode-transcript",
                RightColumnMode::SourceControl => "right-column-mode-source-control",
            };
            modes = modes.segment(
                Segment::new(id, mode.label())
                    .selected(is_selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.right_column_mode = mode;
                        cx.notify();
                    })),
            );
        }
        modes.into_any_element()
    }
}

impl OrionApp {
    /// The focused workspace's tabs, above the lens content (TabStrip
    /// behavior): clicking a tab focuses its first pane.
    pub(super) fn render_tab_strip(
        &self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::current();
        let (tabs, ws_id, ws_agent) = {
            let workspaces = &self.cached_workspaces;
            let focused = workspaces
                .iter()
                .find(|w| w.focused)
                .or_else(|| workspaces.first());
            match focused {
                Some(ws) => {
                    let tabs = if self.cached_tabs_workspace_id.as_deref() == Some(ws.id.as_str()) {
                        self.cached_tabs.clone()
                    } else {
                        self.workspace_sidebar
                            .update(cx, |view, _cx| view.tabs(&ws.id))
                    };
                    (tabs, ws.id.clone(), ws.agent.clone())
                }
                None => (Vec::new(), String::new(), String::new()),
            }
        };
        let app = cx.entity();
        let ws_id_for_new = ws_id.clone();
        let ws_agent_for_new = ws_agent.clone();
        let next_tab_number = tabs.iter().map(|tab| tab.number).max().unwrap_or(0) + 1;
        let new_tab_label = format!("Tab {next_tab_number}");
        let selected_index = tabs
            .iter()
            .position(|tab| tab.focused)
            .unwrap_or(usize::MAX);
        let active = tabs.iter().find(|tab| tab.focused).or_else(|| tabs.first());
        let active_id = active.map(|tab| tab.id.clone()).unwrap_or_default();
        let active_label = active.map(|tab| tab.label.clone()).unwrap_or_default();
        // Per-tab commands for the tab bar's context menu. The hover buttons
        // stay a pointer shortcut; this menu is the keyboard and non-hover path
        // (Shift+F10 while focus is inside the strip, or a right click).
        let tab_commands: Vec<(String, String, Option<String>)> = tabs
            .iter()
            .map(|tab| {
                (
                    tab.id.clone(),
                    tab.label.clone(),
                    tab.active_pane
                        .clone()
                        .or_else(|| tab.pane_ids.first().cloned()),
                )
            })
            .collect();
        // Underline, not the default filled tab: the lens switcher beside it
        // is a segmented pill, and two filled pill controls in one strip read
        // as the same class. The tab is navigation; the segments are a mode.
        TabBar::new("tab-strip")
            .underline()
            .bg(theme.surface_panel)
            .px_3()
            .py_1()
            .h(px(TOUCH_TARGET_PX))
            .selected_index(selected_index)
            .context_menu({
                let app = app.clone();
                move |ix, menu, _, _| {
                    let Some((tab_id, label, pane_id)) = tab_commands.get(ix).cloned() else {
                        return menu;
                    };
                    let rename_app = app.clone();
                    let split_app = app.clone();
                    let close_app = app.clone();
                    let rename_id = tab_id.clone();
                    let close_id = tab_id.clone();
                    menu.item(
                        PopupMenuItem::new("Rename tab").on_click(move |_, window, cx| {
                            rename_app.update(cx, |this, cx| {
                                this.rename_tab_by_id(rename_id.clone(), label.clone(), window, cx)
                            });
                        }),
                    )
                    .item(PopupMenuItem::new("Split pane").on_click(move |_, _, cx| {
                        split_app.update(cx, |this, cx| this.split_pane_by_id(pane_id.clone(), cx));
                    }))
                    .item(
                        PopupMenuItem::new("Close tab").on_click(move |_, window, cx| {
                            close_app.update(cx, |this, cx| {
                                this.close_tab_by_id(close_id.clone(), window, cx)
                            });
                        }),
                    )
                }
            })
            .children(tabs.iter().map(|tab| {
                let pane_id = tab
                    .active_pane
                    .clone()
                    .or_else(|| tab.pane_ids.first().cloned());
                let tab_id = tab.id.clone();
                let split_pane_id = pane_id.clone();
                let close_id = tab_id.clone();
                let context_id = tab_id.clone();
                let context_label = tab.label.clone();
                let group = format!("tab-row-{tab_id}");
                let close_group = group.clone();
                let editing = self
                    .editing_tab
                    .as_ref()
                    .filter(|(id, _)| id == &tab_id)
                    .map(|(_, input)| input.clone());
                let label = if editing.is_some() {
                    String::new()
                } else {
                    tab.label.clone()
                };
                let kit_tab = Tab::new()
                    .group(group)
                    .label(label)
                    .when(editing.is_some(), |tab| tab.aria_label("Rename tab"))
                    .text_size(px(theme.font_ui_secondary()))
                    .suffix(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .when_some(editing.clone(), |row, input| {
                                row.child(
                                    div()
                                        .id(format!("tab-rename-{tab_id}"))
                                        .test_support()
                                        .w(px(180.0))
                                        .on_key_down(cx.listener(
                                            |this, ev: &gpui_kit::KeyDownEvent, window, cx| {
                                                if ev.keystroke.key == "escape" {
                                                    this.cancel_tab_rename(window, cx);
                                                } else if ev.keystroke.key == "enter" {
                                                    this.commit_tab_rename(cx);
                                                }
                                            },
                                        ))
                                        .child(Input::new(&input).small().w_full()),
                                )
                            })
                            .child(
                                Button::new(format!("tab-edit-{tab_id}"))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Pencil).size(px(MARK_SIZE_PX)))
                                    .tooltip("Rename tab")
                                    .accessibility_label("Rename tab")
                                    .invisible()
                                    .group_hover(close_group.clone(), |style| style.visible())
                                    .on_click({
                                        let id = context_id.clone();
                                        let label = context_label.clone();
                                        cx.listener(move |this, _, window, cx| {
                                            this.rename_tab_by_id(
                                                id.clone(),
                                                label.clone(),
                                                window,
                                                cx,
                                            );
                                        })
                                    }),
                            )
                            .child(
                                Button::new(format!("tab-split-{tab_id}"))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Columns2).size(px(MARK_SIZE_PX)))
                                    .tooltip("Split pane")
                                    .accessibility_label("Split pane")
                                    .invisible()
                                    .group_hover(close_group.clone(), |style| style.visible())
                                    .on_click({
                                        let pane_id = split_pane_id.clone();
                                        cx.listener(move |this, _, _, cx| {
                                            this.split_pane_by_id(pane_id.clone(), cx);
                                        })
                                    }),
                            )
                            .child(
                                Button::new(format!("tab-close-{tab_id}"))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::X).size(px(MARK_SIZE_PX)))
                                    .tooltip("Close tab")
                                    .accessibility_label("Close tab")
                                    .when(!tab.focused, |button| {
                                        button
                                            .invisible()
                                            .group_hover(close_group.clone(), |style| {
                                                style.visible()
                                            })
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_tab_by_id(close_id.clone(), window, cx);
                                    })),
                            ),
                    );
                if let Some(pane_id) = pane_id.filter(|_| editing.is_none()) {
                    kit_tab.on_click(cx.listener(move |this, _, _, cx| {
                        let sidebar = this.workspace_sidebar.clone();
                        sidebar.update(cx, |view, cx| view.focus_pane_async(&pane_id, cx));
                        cx.notify();
                    }))
                } else {
                    kit_tab
                }
            }))
            .suffix(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(self.render_lens_segments(cx))
                    .child(
                        Button::new("tab-new-terminal")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Plus).size(px(MARK_SIZE_PX)))
                            .tooltip("New terminal")
                            .accessibility_label("New terminal")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_terminal(window, cx);
                            })),
                    )
                    .child(
                        Button::new("tab-more")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Ellipsis).size(px(MARK_SIZE_PX)))
                            .tooltip("Pane and view actions")
                            .accessibility_label("Pane and view actions")
                            .dropdown_menu({
                                let app = app.clone();
                                let ws_id = ws_id_for_new.clone();
                                let ws_agent = ws_agent_for_new.clone();
                                let new_tab_label = new_tab_label.clone();
                                let active_id = active_id.clone();
                                let active_label = active_label.clone();
                                move |menu, _, _| {
                                    let app = app.clone();
                                    let ws_id = ws_id.clone();
                                    let ws_agent = ws_agent.clone();
                                    let new_tab_label = new_tab_label.clone();
                                    let active_id = active_id.clone();
                                    let active_label = active_label.clone();
                                    let rename_id = active_id.clone();
                                    let close_tab_id = active_id.clone();
                                    let zoom_app = app.clone();
                                    let split_app = app.clone();
                                    let close_pane_app = app.clone();
                                    let rename_app = app.clone();
                                    let close_tab_app = app.clone();
                                    let chat_app = app.clone();
                                    let terminal_app = app.clone();
                                    let changes_app = app.clone();
                                    let review_app = app.clone();
                                    let toggle_app = app.clone();
                                    let sidebar_app = app;
                                    menu.item(PopupMenuItem::new("New tab").on_click(
                                        move |_, _, cx| {
                                            zoom_app.update(cx, |this, cx| {
                                                this.create_tab(
                                                    ws_id.clone(),
                                                    ws_agent.clone(),
                                                    new_tab_label.clone(),
                                                    cx,
                                                )
                                            });
                                        },
                                    ))
                                    .separator()
                                    .item(PopupMenuItem::new("Zoom pane").on_click(
                                        move |_, _, cx| {
                                            split_app
                                                .update(cx, |this, cx| this.zoom_focused_pane(cx));
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Split pane").on_click(
                                        move |_, _, cx| {
                                            close_pane_app
                                                .update(cx, |this, cx| this.split_focused_pane(cx));
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Close pane").on_click(
                                        move |_, window, cx| {
                                            rename_app.update(cx, |this, cx| {
                                                this.close_focused_pane(window, cx)
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Rename tab").on_click(
                                        move |_, window, cx| {
                                            chat_app.update(cx, |this, cx| {
                                                this.rename_tab_by_id(
                                                    rename_id.clone(),
                                                    active_label.clone(),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Close tab").on_click(
                                        move |_, window, cx| {
                                            close_tab_app.update(cx, |this, cx| {
                                                this.close_tab_by_id(
                                                    close_tab_id.clone(),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        },
                                    ))
                                    .separator()
                                    .item(PopupMenuItem::label("View"))
                                    .item(PopupMenuItem::new("Chat").on_click(move |_, _, cx| {
                                        terminal_app.update(cx, |this, cx| {
                                            this.set_lens_from_menu(Lens::Chat, cx)
                                        });
                                    }))
                                    .item(PopupMenuItem::new("Terminal").on_click(
                                        move |_, _, cx| {
                                            changes_app.update(cx, |this, cx| {
                                                this.set_lens_from_menu(Lens::Terminal, cx)
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Changes").on_click(
                                        move |_, _, cx| {
                                            review_app.update(cx, |this, cx| {
                                                this.set_lens_from_menu(Lens::Changes, cx)
                                            });
                                        },
                                    ))
                                    .separator()
                                    .item(PopupMenuItem::new("Toggle review column").on_click(
                                        move |_, _, cx| {
                                            toggle_app
                                                .update(cx, |this, cx| this.toggle_review(cx));
                                        },
                                    ))
                                    .item(
                                        PopupMenuItem::new("Toggle sidebar").on_click(
                                            move |_, _, cx| {
                                                sidebar_app
                                                    .update(cx, |this, cx| this.toggle_sidebar(cx));
                                            },
                                        ),
                                    )
                                }
                            }),
                    ),
            )
    }
}
