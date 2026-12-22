//! Row painting: status marks, and the project/thread/workspace/pane rows
//! with their focus rings and inline editors.

use super::model::{
    header_count, tree_indent, RowTarget, TreeCursor, TreeRow, HEADER_ROW_PX, PANE_ROW_PX,
};
use super::SidebarEvent;
use super::WorkspaceSidebar;
use crate::session_status;
use crate::theme::{Theme, ICON_SIZE_PX, MARK_SIZE_PX, TOUCH_TARGET_PX};
use crate::widgets::{ListRow, StatusPill};
use gpui_kit::assets::IconName;
use gpui_kit::component::{button::Button, button::ButtonVariants, Icon, ThemeStyled};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::test::TestSupportExt;
use gpui_kit::*;
use gpui_kit::{div, px, Context, IntoElement, Styled, Window};
use orion_core::protocol::AgentStatus;
use orion_core::session_state::SessionState;
use serde_json::Value;

/// One letter that stands for a project in the 64px rail: the first
/// non-space character of its name, upper-cased. Two projects sharing an
/// initial still differ by the tooltip that names each.
fn project_initial(label: &str) -> String {
    label
        .chars()
        .find(|c| !c.is_whitespace())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "•".to_string())
}

impl WorkspaceSidebar {
    fn status_indicator(
        &self,
        pane_id: &str,
        status: AgentStatus,
        theme: &Theme,
    ) -> gpui_kit::AnyElement {
        let state = session_status::state_of(status);
        let mut pill = StatusPill::from_state(state, theme, self.pulse_phase)
            .word("")
            .aria_label(session_status::badge_word(state))
            .role(gpui_kit::Role::Image)
            .id(format!("sidebar-pane-{pane_id}-status"))
            .test_support()
            .size(px(MARK_SIZE_PX));
        // A settled pane stays muted: its dot marks presence, not a result.
        if !state.is_working() {
            pill = pill.tone(theme.status_idle);
        }
        pill.into_any_element()
    }

    fn aggregate_indicator(
        &self,
        workspace_id: &str,
        state: session_status::RowState,
        theme: &Theme,
    ) -> gpui_kit::AnyElement {
        match state {
            session_status::RowState::Working => {
                StatusPill::from_state(SessionState::Running, theme, self.pulse_phase)
                    .word("")
                    .aria_label("Project working")
                    .role(gpui_kit::Role::Image)
                    .id(format!("sidebar-workspace-{workspace_id}-state-status"))
                    .test_support()
                    .into_any_element()
            }
            session_status::RowState::Idle => {
                StatusPill::from_state(SessionState::Idle, theme, self.pulse_phase)
                    .word("")
                    .aria_label("Project idle")
                    .role(gpui_kit::Role::Image)
                    .id(format!("sidebar-workspace-{workspace_id}-state-status"))
                    .test_support()
                    .into_any_element()
            }
            session_status::RowState::None => div().into_any_element(),
            session_status::RowState::Offline => Icon::new(IconName::TriangleAlert)
                .size(px(ICON_SIZE_PX))
                .text_color(theme.warning_amber)
                .into_any_element(),
        }
    }

    /// The rail's one glyph for a row: a single mark that opens the same thing
    /// the row would, names the item in a tooltip, and carries its state in the
    /// accessible description. The 64px rail has no room for a chevron, a
    /// label or an overflow menu, so none of them are drawn there at all.
    #[allow(clippy::too_many_arguments)]
    fn rail_glyph(
        &self,
        id: String,
        label: String,
        description: String,
        icon: Option<IconName>,
        initial: Option<String>,
        row_height: f32,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let theme = Theme::current();
        let tooltip = if description.is_empty() {
            label.clone()
        } else {
            format!("{label} · {description}")
        };
        let mut button = Button::new(id)
            .ghost()
            .accessibility_label(label)
            .tooltip(tooltip)
            .h(px(row_height))
            .min_h(px(row_height))
            .min_w(px(TOUCH_TARGET_PX))
            .on_click(on_click);
        if let Some(icon) = icon {
            button = button.icon(
                Icon::new(icon)
                    .size(px(ICON_SIZE_PX))
                    .text_color(theme.token_text_muted()),
            );
        } else if let Some(initial) = initial {
            button = button.label(initial);
        }
        button
    }

    pub(super) fn render_tree_row(
        &self,
        row: &TreeRow,
        cursor: Option<&TreeCursor>,
        rail: bool,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let scale = theme.density_scale();
        match row {
            TreeRow::ProjectHeader {
                project_id,
                label,
                collapsed,
                thread_count,
            } => {
                let cursor_here = cursor == Some(&TreeCursor::Project(project_id.clone()));
                let focused = self.focus_handle.is_focused(window) && cursor_here;
                let chevron = if *collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                };
                ListRow::new(format!("sidebar-project-{project_id}"))
                    .test_support()
                    .h(px(HEADER_ROW_PX))
                    .min_h(px(HEADER_ROW_PX))
                    .role(gpui_kit::Role::TreeItem)
                    .aria_expanded(!collapsed)
                    .aria_label(label.clone())
                    .when(cursor_here, |el| el.aria_active_descendant())
                    .selected(focused)
                    .when(rail, |el| el.justify_center().px(px(0.0)))
                    .when(!rail, |el| {
                        el.gap(px(theme.space_2()))
                            .pl(px(tree_indent(theme, 0)))
                            .pr(px(theme.space_2()))
                            .on_click(cx.listener({
                                let id = project_id.clone();
                                move |this, _, _, cx| {
                                    if this.search_input.read(cx).value().trim().is_empty() {
                                        this.toggle_workspace(&id, cx);
                                    }
                                }
                            }))
                    })
                    .when(rail, |el| {
                        el.child(self.rail_glyph(
                            format!("sidebar-project-{project_id}-rail"),
                            label.clone(),
                            format!("{thread_count} threads"),
                            None,
                            Some(project_initial(label)),
                            HEADER_ROW_PX,
                            cx.listener({
                                let id = project_id.clone();
                                move |this, _, _, cx| {
                                    if this.search_input.read(cx).value().trim().is_empty() {
                                        this.toggle_workspace(&id, cx);
                                    }
                                }
                            }),
                        ))
                    })
                    .when(!rail, |el| {
                        el.child(
                            Icon::new(chevron)
                                .size(px(12.0))
                                .text_color(theme.token_text_muted()),
                        )
                        .child(
                            div()
                                .id(format!("sidebar-project-{project_id}-label"))
                                .test_support()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.text_dim)
                                .child(label.clone()),
                        )
                        .child(
                            div()
                                .id(format!("sidebar-project-{project_id}-count"))
                                .test_support()
                                .aria_label(format!("{thread_count} threads"))
                                .flex_none()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.token_text_muted())
                                .child(thread_count.to_string()),
                        )
                    })
            }
            TreeRow::Thread {
                thread,
                brand,
                state,
                status_line,
                model_line,
            } => {
                let selected = thread.pane_id.as_deref().is_some_and(|pane_id| {
                    self.snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.get("focused_pane_id"))
                        .and_then(Value::as_str)
                        == Some(pane_id)
                });
                let cursor_here = cursor == Some(&TreeCursor::Thread(thread.id.clone()));
                let focused = self.focus_handle.is_focused(window) && cursor_here;
                let pane_id = thread.pane_id.clone();
                ListRow::new(format!("sidebar-thread-{}", thread.id))
                    .test_support()
                    .role(gpui_kit::Role::Row)
                    .aria_selected(selected)
                    .aria_label(thread.label.clone())
                    .when(!status_line.is_empty(), |el| {
                        el.aria_description(status_line.clone())
                    })
                    .when(cursor_here, |el| el.aria_active_descendant())
                    .h(px(PANE_ROW_PX))
                    .min_h(px(PANE_ROW_PX))
                    .flex_col()
                    .items_start()
                    .justify_center()
                    .gap(px(theme.space_1()))
                    .px(px(tree_indent(theme, if rail { 0 } else { 1 })))
                    .selected(selected)
                    .when(focused, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-thread-{}-focus-ring", thread.id))
                                .test_support()
                                .absolute()
                                .inset(px(2.0))
                                .rounded(px(theme.radius_sm()))
                                .flex_none()
                                .focus_ring_style(window, cx),
                        )
                    })
                    .when(!rail, |el| {
                        el.on_click(cx.listener({
                            let pane_id = pane_id.clone();
                            move |this, _, _, cx| {
                                if let Some(pane_id) = pane_id.clone() {
                                    this.focus_pane_async(&pane_id, cx);
                                    cx.emit(SidebarEvent::PaneFocused(pane_id));
                                }
                                cx.notify();
                            }
                        }))
                    })
                    .when(rail, |el| {
                        el.items_center().justify_center().child(self.rail_glyph(
                            format!("sidebar-thread-{}-rail", thread.id),
                            thread.label.clone(),
                            status_line.clone(),
                            Some(*brand),
                            None,
                            PANE_ROW_PX,
                            cx.listener({
                                let pane_id = pane_id.clone();
                                move |this, _, _, cx| {
                                    if let Some(pane_id) = pane_id.clone() {
                                        this.focus_pane_async(&pane_id, cx);
                                        cx.emit(SidebarEvent::PaneFocused(pane_id));
                                    }
                                    cx.notify();
                                }
                            }),
                        ))
                    })
                    .when(!rail, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(theme.space_2()))
                                .w_full()
                                .child(
                                    div()
                                        .id(format!("sidebar-thread-{}-state", thread.id))
                                        .test_support()
                                        .w(px(MARK_SIZE_PX))
                                        .flex_none()
                                        .flex()
                                        .justify_center()
                                        .child(match state {
                                            session_status::RowState::Working
                                            | session_status::RowState::Idle => self
                                                .status_indicator(&thread.id, thread.status, theme),
                                            session_status::RowState::None => {
                                                div().into_any_element()
                                            }
                                            session_status::RowState::Offline => {
                                                Icon::new(IconName::TriangleAlert)
                                                    .size(px(ICON_SIZE_PX))
                                                    .text_color(theme.warning_amber)
                                                    .into_any_element()
                                            }
                                        }),
                                )
                                .child(
                                    div()
                                        .id(format!("sidebar-thread-{}-brand", thread.id))
                                        .test_support()
                                        .aria_label(
                                            thread
                                                .agent
                                                .clone()
                                                .unwrap_or_else(|| "Agent".to_string()),
                                        )
                                        .child(
                                            Icon::new(*brand)
                                                .size(px(ICON_SIZE_PX))
                                                .text_color(theme.token_text_muted()),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(format!("sidebar-thread-{}-title", thread.id))
                                        .test_support()
                                        .aria_label(thread.label.clone())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(px(theme.font_ui_body()))
                                        .text_color(theme.text_primary())
                                        .child(if rail {
                                            String::new()
                                        } else {
                                            thread.label.clone()
                                        }),
                                )
                                .child(
                                    div()
                                        .id(format!("sidebar-thread-{}-model", thread.id))
                                        .test_support()
                                        .aria_label(model_line.clone())
                                        .flex_none()
                                        .truncate()
                                        .text_size(px(theme.font_ui_secondary()))
                                        .text_color(theme.token_text_muted())
                                        .child(if rail {
                                            String::new()
                                        } else {
                                            model_line.clone()
                                        }),
                                ),
                        )
                    })
                    .when(!status_line.is_empty() && !rail, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-thread-{}-location", thread.id))
                                .test_support()
                                .truncate()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.token_text_muted())
                                .child(status_line.clone()),
                        )
                    })
            }
            TreeRow::Header {
                workspace,
                collapsed,
                state,
                working,
                agent_count,
            } => {
                let id = workspace.id.clone();
                let editing = self.inline_edit.as_ref() == Some(&RowTarget::Workspace(id.clone()));
                let cursor_here = cursor == Some(&TreeCursor::Header(id.clone()));
                let focused = self.focus_handle.is_focused(window) && cursor_here;
                let chevron = if *collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                };
                let count = header_count(*working, *agent_count);
                ListRow::new(format!("sidebar-workspace-{}", workspace.id))
                    .test_support()
                    .h(px(HEADER_ROW_PX))
                    .min_h(px(HEADER_ROW_PX))
                    .role(gpui_kit::Role::TreeItem)
                    .aria_expanded(!collapsed)
                    .aria_label(workspace.label.clone())
                    .aria_selected(workspace.focused)
                    .when(cursor_here, |el| el.aria_active_descendant())
                    .selected(workspace.focused)
                    .when(focused, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-workspace-{id}-focus-ring"))
                                .test_support()
                                .absolute()
                                .inset(px(2.0))
                                .rounded(px(theme.radius_sm()))
                                .flex_none()
                                .focus_ring_style(window, cx),
                        )
                    })
                    .when(rail, |el| el.justify_center().px(px(0.0)))
                    .when(!rail, |el| {
                        el.on_hover(cx.listener({
                            let target = RowTarget::Workspace(id.clone());
                            move |this, hovered: &bool, _, cx| {
                                this.set_hovered(&target, *hovered, cx);
                            }
                        }))
                        .gap(px(theme.space_2()))
                        .pl(px(tree_indent(theme, 0)))
                        .pr(px(2.0 * TOUCH_TARGET_PX + theme.space_1()))
                        .on_click(cx.listener({
                            let id = id.clone();
                            move |this, _, _, cx| {
                                if this.search_input.read(cx).value().trim().is_empty() {
                                    this.toggle_workspace(&id, cx);
                                }
                            }
                        }))
                    })
                    .when(rail, |el| {
                        el.child(self.rail_glyph(
                            format!("sidebar-workspace-{}-rail", workspace.id),
                            workspace.label.clone(),
                            count.clone(),
                            Some(IconName::Folder),
                            None,
                            HEADER_ROW_PX,
                            cx.listener({
                                let id = id.clone();
                                move |this, _, _, cx| {
                                    if this.search_input.read(cx).value().trim().is_empty() {
                                        this.toggle_workspace(&id, cx);
                                    }
                                }
                            }),
                        ))
                    })
                    .when(!rail, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-workspace-{}-state", workspace.id))
                                .test_support()
                                .w(px(MARK_SIZE_PX))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .child(self.aggregate_indicator(&workspace.id, *state, theme)),
                        )
                        .child(
                            Icon::new(chevron)
                                .size(px(12.0))
                                .text_color(theme.token_text_muted()),
                        )
                        .when(!editing, |el| {
                            el.child(
                                div()
                                    .id(format!("sidebar-workspace-{}-label", workspace.id))
                                    .test_support()
                                    .aria_label(workspace.label.clone())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme.font_ui_secondary()))
                                    .text_color(theme.text_primary())
                                    .child(workspace.label.clone()),
                            )
                        })
                        .when(editing, |el| {
                            el.child(self.rename_field(&format!("sidebar-workspace-{id}"), cx))
                        })
                        .child(
                            div()
                                .id(format!("sidebar-workspace-{}-count", workspace.id))
                                .test_support()
                                .aria_label(if count.is_empty() {
                                    String::new()
                                } else {
                                    format!("{count} working agents")
                                })
                                .flex_none()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.token_text_muted())
                                .child(count),
                        )
                        .child(self.render_row_controls(
                            &RowTarget::Workspace(id.clone()),
                            HEADER_ROW_PX,
                            scale,
                            focused,
                            rail,
                            None,
                            cx,
                        ))
                    })
            }
            TreeRow::Pane {
                agent,
                brand,
                state,
                status_line,
                model_line,
                display_name,
            } => {
                let pane_id = agent.pane_id.clone();
                let editing = self.inline_edit.as_ref() == Some(&RowTarget::Pane(pane_id.clone()));
                let needs_input = matches!(agent.status, AgentStatus::Blocked);
                let selected = agent.selected;
                let cursor_here =
                    matches!(cursor, Some(TreeCursor::Pane(id)) if id == &agent.pane_id);
                let row_title = if agent.title.is_empty() {
                    display_name.clone()
                } else {
                    agent.title.clone()
                };
                let focused = self.focus_handle.is_focused(window)
                    && match cursor {
                        Some(TreeCursor::Pane(id)) => id == &agent.pane_id,
                        Some(TreeCursor::Project(_))
                        | Some(TreeCursor::Thread(_))
                        | Some(TreeCursor::Header(_)) => false,
                        None => selected,
                    };
                let keyboard_reveal = self.focus_handle.is_focused(window)
                    && matches!(cursor, Some(TreeCursor::Pane(id)) if id == &agent.pane_id);
                ListRow::new(format!("sidebar-pane-{}", agent.pane_id))
                    .test_support()
                    .when(!rail, |el| {
                        el.on_hover(cx.listener({
                            let target = RowTarget::Pane(pane_id.clone());
                            move |this, hovered: &bool, _, cx| {
                                this.set_hovered(&target, *hovered, cx);
                            }
                        }))
                    })
                    .role(gpui_kit::Role::Row)
                    .aria_selected(selected)
                    .aria_label(row_title.clone())
                    .when(!status_line.is_empty(), |el| {
                        el.aria_description(status_line.clone())
                    })
                    .when(cursor_here, |el| el.aria_active_descendant())
                    .h(px(PANE_ROW_PX))
                    .min_h(px(PANE_ROW_PX))
                    .flex_col()
                    .items_start()
                    .justify_center()
                    .gap(px(theme.space_1()))
                    .px(px(tree_indent(theme, if rail { 0 } else { 1 })))
                    .selected(selected)
                    .when(focused, |el| {
                        el.child(
                            div()
                                .id(format!("sidebar-pane-{}-focus-ring", agent.pane_id))
                                .test_support()
                                .absolute()
                                .inset(px(2.0))
                                .rounded(px(theme.radius_sm()))
                                .flex_none()
                                .focus_ring_style(window, cx),
                        )
                    })
                    .when(!rail, |el| {
                        el.on_click(cx.listener({
                            let pane_id = pane_id.clone();
                            move |this, _, _, cx| {
                                this.focus_pane_async(&pane_id, cx);
                                cx.emit(SidebarEvent::PaneFocused(pane_id.clone()));
                                cx.notify();
                            }
                        }))
                    })
                    .when(rail, |el| {
                        el.items_center().justify_center().child(self.rail_glyph(
                            format!("sidebar-pane-{}-rail", agent.pane_id),
                            row_title.clone(),
                            status_line.clone(),
                            Some(*brand),
                            None,
                            PANE_ROW_PX,
                            cx.listener({
                                let pane_id = pane_id.clone();
                                move |this, _, _, cx| {
                                    this.focus_pane_async(&pane_id, cx);
                                    cx.emit(SidebarEvent::PaneFocused(pane_id.clone()));
                                    cx.notify();
                                }
                            }),
                        ))
                    })
                    .when(!rail, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(theme.space_2()))
                                .pr(px(96.0 * scale))
                                .w_full()
                                .child(
                                    div()
                                        .id(format!("sidebar-pane-{}-state", agent.pane_id))
                                        .test_support()
                                        .w(px(MARK_SIZE_PX))
                                        .flex_none()
                                        .flex()
                                        .justify_center()
                                        .child(match state {
                                            session_status::RowState::Working
                                            | session_status::RowState::Idle => self
                                                .status_indicator(
                                                    &agent.pane_id,
                                                    agent.status,
                                                    theme,
                                                ),
                                            session_status::RowState::None => {
                                                div().into_any_element()
                                            }
                                            session_status::RowState::Offline => {
                                                Icon::new(IconName::TriangleAlert)
                                                    .size(px(ICON_SIZE_PX))
                                                    .text_color(theme.warning_amber)
                                                    .into_any_element()
                                            }
                                        }),
                                )
                                .child(
                                    div()
                                        .id(format!("sidebar-pane-{}-brand", agent.pane_id))
                                        .test_support()
                                        .aria_label(agent.agent_name.clone())
                                        .child(
                                            Icon::new(*brand)
                                                .size(px(ICON_SIZE_PX))
                                                .text_color(theme.token_text_muted()),
                                        ),
                                )
                                .when(!editing, |el| {
                                    el.child(
                                        div()
                                            .id(format!("sidebar-pane-{}-title", agent.pane_id))
                                            .test_support()
                                            .aria_label(agent.title.clone())
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme.font_ui_body()))
                                            .text_color(theme.text_primary())
                                            .child(if rail {
                                                String::new()
                                            } else {
                                                display_name.clone()
                                            }),
                                    )
                                })
                                .child(
                                    div()
                                        .id(format!("sidebar-pane-{}-model", agent.pane_id))
                                        .test_support()
                                        .aria_label(model_line.clone())
                                        .flex_none()
                                        .truncate()
                                        .text_size(px(theme.font_ui_secondary()))
                                        .text_color(theme.token_text_muted())
                                        .child(if rail {
                                            String::new()
                                        } else {
                                            model_line.clone()
                                        }),
                                )
                                .when(editing, |el| {
                                    el.child(
                                        self.rename_field(&format!("sidebar-pane-{pane_id}"), cx),
                                    )
                                })
                                .when(needs_input, |el| {
                                    el.child(
                                        StatusPill::from_state(SessionState::NeedsInput, theme, 0)
                                            .id(format!("sidebar-pane-{}-badge", agent.pane_id))
                                            .test_support(),
                                    )
                                })
                                .child(self.render_row_controls(
                                    &RowTarget::Pane(pane_id.clone()),
                                    TOUCH_TARGET_PX,
                                    scale,
                                    keyboard_reveal || rail,
                                    rail,
                                    Some(if status_line.is_empty() {
                                        "Session".to_string()
                                    } else {
                                        status_line.clone()
                                    }),
                                    cx,
                                )),
                        )
                    })
            }
        }
    }
}
