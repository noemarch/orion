//! Row actions: collapse state, hover/menu mirrors, inline rename, close and
//! create, plus the row controls that trigger them.

use super::model::{RowTarget, TreeRow};
use super::SidebarEvent;
use super::WorkspaceSidebar;
use crate::session_status;
use crate::theme::TOUCH_TARGET_PX;
use crate::widgets::FormField;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{button::Button, button::ButtonVariants, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::test::TestSupportExt;
use gpui_kit::*;
use gpui_kit::{div, px, Context, IntoElement, KeyDownEvent, Styled, Window};
use orion_core::protocol::AgentStatus;
use serde_json::json;

impl WorkspaceSidebar {
    pub(super) fn apply_workspace_collapsed(&mut self, id: &str, collapsed: bool) -> bool {
        if self.collapsed_workspaces.contains(id) == collapsed {
            return false;
        }
        if collapsed {
            self.collapsed_workspaces.insert(id.to_string());
        } else {
            self.collapsed_workspaces.remove(id);
        }
        true
    }

    pub(super) fn toggle_workspace(&mut self, id: &str, cx: &mut Context<Self>) {
        let collapsed = !self.collapsed_workspaces.contains(id);
        if self.apply_workspace_collapsed(id, collapsed) {
            cx.notify();
        }
    }

    fn row_info(&self, target: &RowTarget, query: &str) -> Option<(String, AgentStatus)> {
        let rows = self.visible_rows(query);
        rows.iter().find_map(|row| match (target, row) {
            (RowTarget::Pane(id), TreeRow::Pane { agent, .. }) if id == &agent.pane_id => {
                Some((agent.title.clone(), agent.status))
            }
            (RowTarget::Workspace(id), TreeRow::Header { workspace, .. })
                if id == &workspace.id =>
            {
                Some((workspace.label.clone(), workspace.status))
            }
            _ => None,
        })
    }

    pub(super) fn set_hovered(
        &mut self,
        target: &RowTarget,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let next = hovered.then(|| target.clone());
        if self.hovered_row != next {
            self.hovered_row = next;
            cx.notify();
        }
    }

    pub(super) fn open_rename(
        &mut self,
        target: RowTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.search_input.read(cx).value().to_string();
        let title = self
            .row_info(&target, &query)
            .map(|(title, _)| title)
            .unwrap_or_default();
        self.rename_input.update(cx, |input, cx| {
            input.set_value(title, window, cx);
            input.select_all(window, cx);
        });
        self.inline_edit = Some(target);
        self.open_menu = None;
        self.rename_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.inline_edit = None;
        self.open_menu = None;
        cx.notify();
    }

    pub(super) fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.inline_edit.take() else {
            return;
        };
        let label = self.rename_input.read(cx).value().trim().to_string();
        if !label.is_empty() {
            match &target {
                RowTarget::Pane(id) => {
                    self.http(
                        "POST",
                        "/api/pane/rename",
                        &json!({ "pane_id": id, "label": label }),
                    );
                    cx.emit(SidebarEvent::PaneRenamed(id.clone()));
                }
                RowTarget::Workspace(id) => {
                    self.http(
                        "POST",
                        "/api/workspace/rename",
                        &json!({ "workspace_id": id, "label": label }),
                    );
                    cx.emit(SidebarEvent::WorkspaceRenamed(id.clone()));
                }
            }
            self.refresh();
        }
        self.open_menu = None;
        cx.notify();
    }

    fn perform_close(&mut self, target: &RowTarget, cx: &mut Context<Self>) {
        match target {
            RowTarget::Pane(id) => {
                self.http("POST", "/api/pane/close", &json!({ "pane_id": id }));
                self.refresh();
                cx.emit(SidebarEvent::PaneClosed(id.clone()));
            }
            RowTarget::Workspace(id) => {
                self.http(
                    "POST",
                    "/api/workspace/close",
                    &json!({ "workspace_id": id }),
                );
                self.refresh();
                cx.emit(SidebarEvent::CloseWorkspace(id.clone()));
            }
        }
        cx.notify();
    }

    pub(super) fn request_close(
        &mut self,
        target: RowTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.search_input.read(cx).value().to_string();
        let (label, status) = self
            .row_info(&target, &query)
            .unwrap_or((String::new(), AgentStatus::Unknown));
        let running = session_status::state_of(status).is_working();
        self.open_menu = None;
        if !running {
            self.perform_close(&target, cx);
            return;
        }
        let entity = cx.entity();
        let pane = matches!(target, RowTarget::Pane(_));
        let title = if pane {
            "Close running agent?".to_string()
        } else {
            "Close running session?".to_string()
        };
        let description = if pane {
            "The agent is still running. Closing it will terminate it.".to_string()
        } else {
            format!("{label} is still running. Closing it will terminate the agent.")
        };
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let target = target.clone();
            let title = title.clone();
            let description = description.clone();
            alert
                .title(title)
                .description(description)
                .confirm()
                .ok_text("Close")
                .on_ok(move |_, _, app| {
                    entity.update(app, |this, cx| this.perform_close(&target, cx));
                    true
                })
        });
        cx.notify();
    }

    fn create_pane(&mut self, workspace_id: &str, cx: &mut Context<Self>) {
        let workspaces = self.workspaces();
        let workspace = if workspace_id.is_empty() {
            workspaces
                .iter()
                .find(|workspace| workspace.focused)
                .or_else(|| workspaces.first())
        } else {
            workspaces
                .iter()
                .find(|workspace| workspace.id == workspace_id)
        };
        let Some(workspace) = workspace.cloned() else {
            return;
        };
        let next = self
            .tabs(&workspace.id)
            .iter()
            .map(|tab| tab.number)
            .max()
            .unwrap_or(0)
            + 1;
        self.http(
            "POST",
            "/api/tab/create",
            &json!({
                "workspace_id": workspace.id,
                "agent": { "kind": workspace.agent },
                "label": format!("Tab {next}"),
            }),
        );
        self.refresh();
        cx.emit(SidebarEvent::PaneCreated(workspace.id.clone()));
        cx.notify();
    }

    pub(super) fn rename_field(&self, id: &str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(format!("{id}-rename-input"))
            .test_support()
            .flex_1()
            .min_w(px(0.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    this.cancel_rename(cx);
                } else if ev.keystroke.key == "enter" {
                    this.commit_rename(cx);
                }
            }))
            .child(FormField::label("").control(Input::new(&self.rename_input).w_full()))
    }

    pub(super) fn render_row_controls(
        &self,
        target: &RowTarget,
        row_height: f32,
        scale: f32,
        reveal: bool,
        // The icon rail: one row menu only. A close button beside it would
        // overflow the 64px rail, and the chevron already lives in the menu.
        compact: bool,
        status: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let prefix = match target {
            RowTarget::Pane(id) => format!("sidebar-pane-{id}"),
            RowTarget::Workspace(id) => format!("sidebar-workspace-{id}"),
        };
        let hovered = self.hovered_row.as_ref() == Some(target);
        let menu_open = self.open_menu.as_ref() == Some(target);
        let revealed = hovered || menu_open || reveal;
        let workspace_id_for_menu = match target {
            RowTarget::Workspace(id) => Some(id.clone()),
            RowTarget::Pane(_) => None,
        };
        let entity = cx.entity();
        // The framework popover owns the menu's open state; the row mirrors it
        // so an open menu keeps the row controls revealed.
        let mirror_target = target.clone();
        div()
            .absolute()
            .right_0()
            .top_0()
            .h(px(row_height))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0 * scale))
            .child(
                div().when(!revealed, |el| el.invisible()).child(
                    Button::new(format!("{prefix}-menu"))
                        .ghost()
                        .accessibility_label("Actions")
                        .icon(IconName::Ellipsis)
                        .tooltip(status.unwrap_or_else(|| "Actions".to_string()))
                        .h(px(row_height))
                        .min_h(px(row_height))
                        // The rail has room for one control; give the menu a
                        // narrow lane so it clears the state dot and brand.
                        .min_w(px(if compact { 24.0 } else { TOUCH_TARGET_PX }))
                        // Framework limitation (pinned gpui-component 1.0.0,
                        // `menu/popup_menu.rs`): `PopupMenuItem` has no
                        // `Styled` impl and no size/min-height setter, so
                        // each popup item's height is owned by the
                        // framework (its theme menu metrics), not by this
                        // row. The trigger and close buttons keep their
                        // own row-height sizing; do not try to size the
                        // items through the trigger.
                        .dropdown_menu({
                            let target = target.clone();
                            let entity = entity.clone();
                            let workspace_id = workspace_id_for_menu;
                            move |menu, _, _| {
                                let menu = match workspace_id.clone() {
                                    Some(id) => {
                                        let entity = entity.clone();
                                        menu.item(PopupMenuItem::new("New terminal here").on_click(
                                            move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.create_pane(&id, cx);
                                                    this.open_menu = None;
                                                    cx.notify();
                                                });
                                            },
                                        ))
                                    }
                                    None => menu,
                                };
                                menu.item(PopupMenuItem::new("Rename").on_click({
                                    let target = target.clone();
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.open_rename(target.clone(), window, cx)
                                        });
                                    }
                                }))
                                .item(
                                    PopupMenuItem::new("Close").on_click({
                                        let target = target.clone();
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.request_close(target.clone(), window, cx)
                                            });
                                        }
                                    }),
                                )
                            }
                        })
                        .on_open_change(move |open, _, cx| {
                            let next = open.then(|| mirror_target.clone());
                            entity.update(cx, |this, cx| {
                                if this.open_menu != next {
                                    this.open_menu = next;
                                    cx.notify();
                                }
                            });
                        }),
                ),
            )
            .when(!compact, |el| {
                el.child(
                    div().when(!revealed, |el| el.invisible()).child(
                        Button::new(format!("{prefix}-close"))
                            .ghost()
                            .icon(IconName::X)
                            .tooltip("Close")
                            .h(px(row_height))
                            .min_h(px(row_height))
                            .min_w(px(TOUCH_TARGET_PX))
                            .on_click(cx.listener({
                                let target = target.clone();
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.request_close(target.clone(), window, cx);
                                }
                            })),
                    ),
                )
            })
    }
}
