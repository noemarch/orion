//! The shell's frame: one render method that lays out the columns and lenses.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::prelude::{FluentBuilder, StatefulInteractiveElement};
use gpui_kit::*;

use crate::settings::KeyBarExtras;
use crate::shell_model::{
    cycle_lens, effective_conversation_width, panel_row_chrome, reference_layout_in,
    review_column_visible_for_terminal, sidebar_visible, RightColumnMode, ShellLayout,
    FILES_SURFACE_WIDTH_WIDE, TREE_WIDTH_DEFAULT,
};
use crate::sidebar::{focus_search, FocusSidebarSearch};
use crate::theme::{Theme, TOUCH_TARGET_PX};
use crate::widgets::{EmptyState, Panel};

use super::{Lens, NextLens, OrionApp, PreviousLens, ToggleReviewColumn, ToggleSidebar};

impl Render for OrionApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(windows)]
        if self.snapshot_activate {
            self.snapshot_activate = false;
            window.activate_window();
        }
        let window_w = f32::from(window.bounds().size.width);
        let layout = ShellLayout::for_width_with_preference(
            window_w,
            self.settings.read(cx).prefs(cx).sidebar_width,
        );
        let sidebar_w = layout.sidebar_width_px;

        // Shell state is cached from session events (see `refresh_shell_cache`);
        // the frame path only reads it. Panes that left the Session do not keep
        // a lens choice alive.
        self.lens_book.retain_panes(&self.cached_live_panes);
        if let Some(pane_id) = self.focused_pane.clone() {
            // Attaching does blocking socket round-trips (pane_by_id,
            // pane.attach, status poller). Never run those inside render:
            // defer to a one-shot foreground task. The guard keeps this to a
            // single task per focus change; attach_pane also no-ops when the
            // pane is already attached.
            if self.attached_pane.as_deref() != Some(pane_id.as_str()) {
                cx.spawn(async move |this: WeakEntity<Self>, cx| {
                    let _ = this.update(cx, |this, cx| this.attach_pane(cx, &pane_id));
                })
                .detach();
            }
            // The terminal's placeholder names the agent: "Starting Claude
            // Code… (2.4s)" says far more than a blank grid.
            let agent_label = self.cached_agent_label.clone();
            self.terminal_pane
                .update(cx, |view, _cx| view.set_agent_label(&agent_label));
        }

        // The Changes lens' 5s polls run only while it is active; views are
        // preserved between lens switches (entities stay mounted above).
        let prefs = self.settings.update(cx, |view, cx| view.prefs(cx));
        if self.last_render_prefs.as_ref() != Some(&prefs) {
            Theme::set_current(Theme::for_preferences(
                prefs.theme,
                prefs.density,
                prefs.ui_font_size,
            ));
            crate::theme::sync_gpui_kit(cx);
            self.last_render_prefs = Some(prefs.clone());
        }
        let extras = KeyBarExtras::from_preferences(&prefs);
        self.terminal_pane
            .update(cx, |view, _cx| view.set_key_bar_extras(extras));
        // The terminal's font: the family the reader configured, measured by
        // the terminal itself.
        let terminal_font = prefs.terminal_font.clone();
        let terminal_font_size = prefs.terminal_font_size;
        self.terminal_pane.update(cx, |view, _cx| {
            view.set_font_family(&terminal_font);
            view.set_font_size(terminal_font_size);
        });
        let has_workspaces = self.cached_has_workspaces;
        let split_panes = &self.cached_split_panes;
        // The split canvas always shows the pane the main canvas is not:
        // otherwise focusing the second pane paints it twice.
        let split_second = if split_panes.len() >= 2 {
            split_panes
                .iter()
                .find(|pane_id| Some(pane_id.as_str()) != self.focused_pane.as_deref())
                .cloned()
                .or_else(|| split_panes.get(1).cloned())
        } else {
            None
        };
        if split_second.is_none() {
            // The split is gone: its attachment and its pump go with it.
            self.detach_split_pane();
        }
        let split_changes_active = split_second
            .as_deref()
            .is_some_and(|pane_id| self.lens_book.lens_for(Some(pane_id)) == Lens::Changes);
        self.split_file_tree
            .update(cx, |view, cx| view.set_visible(cx, split_changes_active));
        self.split_changes_view
            .update(cx, |view, _cx| view.set_visible(split_changes_active));
        let split_chat_active = split_second
            .as_deref()
            .is_some_and(|pane_id| self.lens_book.lens_for(Some(pane_id)) == Lens::Chat);
        self.split_chat_view
            .update(cx, |view, cx| view.set_visible(cx, split_chat_active));

        // The reference layout needs the window width and the split state, so
        // the lens visibility is decided here rather than before the split is
        // resolved. The review column reads the same Changes view as the
        // classic lens, so that view polls in either mode.
        // The panel row's own padding and gaps come out of the columns; the
        // reference split has to know that room is already spent or the
        // review column renders under its readable minimum.
        let reference = reference_layout_in(window_w, panel_row_chrome(&Theme::current()));
        let shell_terminal_active = self.current_lens() == Lens::Terminal
            && self
                .focused_pane
                .as_deref()
                .is_some_and(|pane_id| self.cached_shell_panes.iter().any(|id| id == pane_id));
        let review_visible = review_column_visible_for_terminal(
            self.review_open,
            reference.collapse_review,
            has_workspaces,
            split_second.is_some(),
            shell_terminal_active,
        );
        let changes_active = self.current_lens() == Lens::Changes;
        self.file_tree
            .update(cx, |view, cx| view.set_visible(cx, changes_active));
        self.changes_view.update(cx, |view, _cx| {
            view.set_visible(changes_active || review_visible)
        });
        // The Chat lens reads the agent's whole transcript on its poll, so it
        // only reads it while it is the lens on screen. In the three-panel
        // layout the Changes lens keeps the conversation in the middle column,
        // so the chat is on screen there too and must keep polling.
        let chat_active = self.current_lens() == Lens::Chat;
        let chat_on_screen = chat_active || (review_visible && changes_active);
        self.chat_view
            .update(cx, |view, cx| view.set_visible(cx, chat_on_screen));
        let transcript_on_screen =
            review_visible && self.right_column_mode == RightColumnMode::Transcript;
        self.transcript_view
            .update(cx, |view, cx| view.set_visible(cx, transcript_on_screen));

        let lens_body = if review_visible {
            // The review column owns the diff here; the middle column keeps
            // the conversation, or the live terminal, as its lens.
            match self.current_lens() {
                Lens::Terminal => div()
                    .id("main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.terminal_pane.clone()),
                Lens::Chat | Lens::Changes => div()
                    .id("main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.chat_view.clone()),
            }
        } else if !has_workspaces {
            div()
                .id("main-content")
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    EmptyState::new("No workspace open", "Open a workspace to begin.")
                        .flex_none()
                        .gap(px(Theme::current().space_2()))
                        .action(
                            Button::new("empty-new-workspace")
                                .label("New Workspace")
                                .primary()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let opener = window.focused(cx);
                                    this.open_new_workspace(cx, opener);
                                    cx.notify();
                                })),
                        ),
                )
        } else {
            let inner = match self.current_lens() {
                Lens::Chat => div()
                    .id("main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.chat_view.clone()),
                Lens::Terminal => div()
                    .id("main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.terminal_pane.clone()),
                Lens::Changes => {
                    // This lens is two surfaces: Files (tree, splitter, reader)
                    // and Changes (list, splitter, diff). Wide they sit side by
                    // side with a fixed Files column so the diff keeps readable
                    // width; narrow they stack, so neither surface is hidden
                    // and each keeps its own inner split. Each view is told the
                    // width its surface really receives so its splitter clamps
                    // against real room.
                    let mut main_room =
                        (window_w - sidebar_w - panel_row_chrome(&Theme::current())).max(0.0);
                    if split_second.is_some() {
                        // The split canvas shows a second pane beside this one;
                        // each half gets half the main column.
                        main_room /= 2.0;
                    }
                    // In the classic layout both surfaces are cramped. Files
                    // takes at most its design width and at most 52% of the
                    // room, so the diff reader keeps the larger share instead
                    // of being the narrowest column. With nothing open in the
                    // Files reader it is folded away, so Files asks only for
                    // its tree and the diff gets the rest.
                    let files_reader_open = self.file_tree.read(cx).reader_has_file(cx);
                    let files_room = if layout.rail {
                        main_room
                    } else if files_reader_open {
                        FILES_SURFACE_WIDTH_WIDE.min(main_room * 0.52)
                    } else {
                        TREE_WIDTH_DEFAULT.min(main_room * 0.52)
                    };
                    let changes_room = if layout.rail {
                        main_room
                    } else {
                        main_room - files_room
                    };
                    self.file_tree
                        .update(cx, |view, _cx| view.set_available_width(files_room));
                    self.changes_view
                        .update(cx, |view, _cx| view.set_available_width(changes_room));
                    // The diff column auto-selects the first changed file. The
                    // Files reader does not claim nothing is open while the
                    // review column is showing one: its empty state is
                    // suppressed, and comes back when there is nothing to show.
                    let diff_showing = self.changes_view.read(cx).selected_path().is_some();
                    self.file_tree
                        .update(cx, |view, cx| view.set_review_has_file(diff_showing, cx));
                    let files_surface = div()
                        .id("changes-left")
                        .flex()
                        .flex_col()
                        .min_w(px(0.0))
                        .child(self.file_tree.clone());
                    let changes_surface = div()
                        .id("changes-right")
                        .flex()
                        .flex_col()
                        .min_w(px(0.0))
                        .child(self.changes_view.clone());
                    let canvas = div().id("main-content").flex().flex_1();
                    if layout.rail {
                        canvas
                            .flex_col()
                            .child(files_surface.flex_1().min_h(px(0.0)))
                            .child(changes_surface.flex_1().min_h(px(0.0)))
                    } else {
                        canvas
                            .flex_row()
                            .child(
                                files_surface
                                    .w(px(files_room))
                                    .min_w(px(0.0))
                                    .flex_shrink_0(),
                            )
                            .child(changes_surface.flex_1())
                    }
                }
            };
            if let Some(second_id) = split_second.clone() {
                // The split's own lenses, its own attachment and its own pump.
                self.attach_split_pane(cx, &second_id);
                let second_body = match self.lens_book.lens_for(Some(second_id.as_str())) {
                    Lens::Chat => div()
                        .id("pane-split-second-chat")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(self.split_chat_view.clone()),
                    Lens::Terminal => div()
                        .id("pane-split-second-terminal")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(self.split_terminal_pane.clone()),
                    Lens::Changes => {
                        // Same two-surface layout as the main canvas, inside
                        // this half of the split, with the half's width pushed
                        // to both views.
                        let split_room =
                            (window_w - sidebar_w - panel_row_chrome(&Theme::current())).max(0.0)
                                / 2.0;
                        // Same width rule as the main canvas: the empty Files
                        // reader folds away, so Files asks only for its tree.
                        let files_reader_open = self.split_file_tree.read(cx).reader_has_file(cx);
                        let files_room = if layout.rail {
                            split_room
                        } else if files_reader_open {
                            FILES_SURFACE_WIDTH_WIDE.min(split_room * 0.52)
                        } else {
                            TREE_WIDTH_DEFAULT.min(split_room * 0.52)
                        };
                        let changes_room = if layout.rail {
                            split_room
                        } else {
                            split_room - files_room
                        };
                        self.split_file_tree
                            .update(cx, |view, _cx| view.set_available_width(files_room));
                        self.split_changes_view
                            .update(cx, |view, _cx| view.set_available_width(changes_room));
                        // Same coherence as the main canvas: the diff's
                        // auto-selection suppresses this surface's empty copy.
                        let diff_showing =
                            self.split_changes_view.read(cx).selected_path().is_some();
                        self.split_file_tree
                            .update(cx, |view, cx| view.set_review_has_file(diff_showing, cx));
                        let files_surface = div()
                            .id("split-changes-left")
                            .flex()
                            .flex_col()
                            .min_w(px(0.0))
                            .child(self.split_file_tree.clone());
                        let changes_surface = div()
                            .id("split-changes-right")
                            .flex()
                            .flex_col()
                            .min_w(px(0.0))
                            .child(self.split_changes_view.clone());
                        let canvas = div().id("pane-split-second-changes").flex().flex_1();
                        if layout.rail {
                            canvas
                                .flex_col()
                                .child(files_surface.flex_1().min_h(px(0.0)))
                                .child(changes_surface.flex_1().min_h(px(0.0)))
                        } else {
                            canvas
                                .flex_row()
                                .child(
                                    files_surface
                                        .w(px(files_room))
                                        .min_w(px(0.0))
                                        .flex_shrink_0(),
                                )
                                .child(changes_surface.flex_1())
                        }
                    }
                };
                div()
                    .id("pane-split-canvas")
                    .flex()
                    .flex_row()
                    .flex_1()
                    .child(inner)
                    .child(second_body)
            } else {
                inner
            }
        };
        let notice = self.notice.clone();
        let theme = Theme::current();
        let mut panels = div()
            .id("app-panels")
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0))
            .p(px(theme.space_2()))
            .gap(px(theme.panel_gap()));

        if review_visible {
            // Three persistent columns: sessions, conversation, review. The
            // middle column keeps the same header and the same live lens views;
            // the mode switcher lives in the review column's header and the
            // status bar spans the root below all three columns.
            panels = panels
                .children(sidebar_visible(self.sidebar_open).then(|| {
                    Panel::new("sidebar")
                        .w(px(reference.sidebar_w))
                        .min_w(px(0.0))
                        .flex_shrink_0()
                        .body(self.workspace_sidebar.clone())
                        .into_any_element()
                }))
                .child(
                    Panel::new("conversation-column")
                        .w(px(effective_conversation_width(
                            &reference,
                            shell_terminal_active,
                        )))
                        .flex_shrink_0()
                        .min_w(px(0.0))
                        .children(
                            has_workspaces
                                .then(|| self.render_tab_strip(window, cx).into_any_element()),
                        )
                        .children(notice.map(|message| {
                            div()
                                .id("command-notice")
                                .px_3()
                                .py_1()
                                .border_t_1()
                                .border_color(theme.border_subtle())
                                .bg(theme.surface_panel)
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.notice)
                                .child(message)
                                .into_any_element()
                        }))
                        .body(lens_body),
                )
                .child(
                    Panel::new("review-column")
                        .test_support()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .id("right-column-header")
                                .flex()
                                .flex_row()
                                .items_center()
                                .h(px(TOUCH_TARGET_PX))
                                .flex_shrink_0()
                                .px(px(theme.space_2()))
                                // The conversation's tab strip ends in a
                                // hairline; every column header carries the
                                // same rule so the three read as one row.
                                .border_b_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .id("right-column-mode-control")
                                        .test_support()
                                        .aria_label("right column mode")
                                        .h(px(TOUCH_TARGET_PX))
                                        .min_w(px(TOUCH_TARGET_PX))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .child(self.render_right_column_modes(cx)),
                                )
                                .when(
                                    self.right_column_mode == RightColumnMode::Transcript,
                                    |el| {
                                        // The transcript names its agent and model
                                        // from the same snapshot cache as the chat;
                                        // an unreported model says so, never a guess.
                                        let agent = self.cached_agent_label.clone();
                                        let model = self
                                            .cached_agent_model
                                            .as_deref()
                                            .unwrap_or("model unavailable");
                                        let accessible = format!("{agent} · {model}");
                                        el.child(
                                            div()
                                                .id("right-column-transcript-header")
                                                .test_support()
                                                .aria_label(accessible)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme.font_ui_secondary()))
                                                .text_color(theme.token_text_muted())
                                                // At the column's width the three
                                                // mode segments leave room for
                                                // one short label: the model
                                                // would truncate to "mod…",
                                                // so only the agent is drawn
                                                // and the full pair stays in
                                                // the accessible name.
                                                .child(agent),
                                        )
                                    },
                                ),
                        )
                        .child({
                            // The diff card chooses a readable layout from the
                            // column's real width, not the window's: the
                            // reference split already took the sidebar, the
                            // conversation and the row chrome off it.
                            let review_room = reference.review_w
                                + if sidebar_visible(self.sidebar_open) {
                                    0.0
                                } else {
                                    reference.sidebar_w
                                };
                            self.review_pane
                                .update(cx, |view, _cx| view.set_available_width(review_room));
                            match self.right_column_mode {
                                RightColumnMode::Review => {
                                    self.review_pane.clone().into_any_element()
                                }
                                RightColumnMode::Transcript => {
                                    self.transcript_view.clone().into_any_element()
                                }
                                RightColumnMode::SourceControl => {
                                    self.source_control.clone().into_any_element()
                                }
                            }
                        }),
                );
        } else {
            // The classic two-column shell, unchanged: narrow windows and
            // split panes keep the full three-lens canvas.
            panels = panels
                .children(sidebar_visible(self.sidebar_open).then(|| {
                    Panel::new("sidebar")
                        .w(px(sidebar_w))
                        .min_w(px(0.0))
                        .body(self.workspace_sidebar.clone())
                        .into_any_element()
                }))
                .child(
                    Panel::new("main-column")
                        .flex_1()
                        .min_w(px(0.0))
                        .children(
                            has_workspaces
                                .then(|| self.render_tab_strip(window, cx).into_any_element()),
                        )
                        .children(notice.map(|message| {
                            div()
                                .id("command-notice")
                                .px_3()
                                .py_1()
                                // The notice is one plain line under a hairline on
                                // the column's own background: without a surface it
                                // shows the window's black.
                                .border_t_1()
                                .border_color(theme.border_subtle())
                                .bg(theme.surface_panel)
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.notice)
                                .child(message)
                                .into_any_element()
                        }))
                        .body(lens_body),
                );
        }

        let root = div()
            .id("app")
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.window_bg())
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &FocusSidebarSearch, window, cx| {
                let focused = window.focused(cx);
                let text_entry = [
                    this.terminal_pane.read(cx).focus_handle().clone(),
                    this.split_terminal_pane.read(cx).focus_handle().clone(),
                    this.chat_view.read(cx).composer_focus(cx),
                    this.split_chat_view.read(cx).composer_focus(cx),
                ];
                let in_modal = this.any_modal_open(cx);
                if in_modal
                    || text_entry
                        .iter()
                        .any(|handle| focused.as_ref() == Some(handle))
                    || this
                        .chat_view
                        .read(cx)
                        .prompt_card_focus(cx)
                        .is_some_and(|handle| focused.as_ref() == Some(&handle))
                {
                    cx.stop_propagation();
                    return;
                }
                focus_search(&this.workspace_sidebar, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextLens, _, cx| {
                if this.any_modal_open(cx) {
                    cx.stop_propagation();
                    return;
                }
                let next = cycle_lens(this.current_lens(), true);
                this.set_lens_from_menu(next, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousLens, _, cx| {
                if this.any_modal_open(cx) {
                    cx.stop_propagation();
                    return;
                }
                let previous = cycle_lens(this.current_lens(), false);
                this.set_lens_from_menu(previous, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleReviewColumn, _, cx| {
                if this.any_modal_open(cx) {
                    cx.stop_propagation();
                    return;
                }
                this.toggle_review(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                if this.any_modal_open(cx) {
                    cx.stop_propagation();
                    return;
                }
                this.toggle_sidebar(cx);
            }))
            .child(
                div()
                    .id("app-titlebar")
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .bg(theme.window_bg())
                    .child(self.render_header(window, cx)),
            )
            .child(panels)
            .child(self.render_global_status_bar(cx))
            .child(if self.settings.update(cx, |view, _cx| view.is_open()) {
                div()
                    .id("modal-host")
                    .absolute()
                    .inset_0()
                    .child(self.settings.clone())
            } else {
                div().id("no-modal")
            })
            .child(
                if self.new_workspace.update(cx, |view, _cx| view.is_open()) {
                    div()
                        .id("new-workspace-host")
                        .absolute()
                        .inset_0()
                        .child(self.new_workspace.clone())
                } else {
                    div().id("no-new-workspace-modal")
                },
            )
            .child(
                if self.shell_picker.update(cx, |view, _cx| view.is_open()) {
                    div()
                        .id("shell-picker-host")
                        .absolute()
                        .inset_0()
                        .child(self.shell_picker.clone())
                } else {
                    div().id("no-shell-picker-modal")
                },
            );
        root
    }
}
