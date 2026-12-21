use super::parsers::worked_line;
use super::{ChatView, MAX_RECENT_TURNS, ROW_GAP};

use crate::chat_entities::{recent_turns, ChatPart, ChatRole, ChatTurn};
use crate::chat_model::format_timestamp;
use crate::theme::Theme;
use gpui_kit::*;
use gpui_kit::{div, px, Context, IntoElement};
use orion_core::engine::composer::Attachment;

impl ChatView {
    pub(super) fn render_turns(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        // `recent_turns` borrows only the visible slice. Rendering needs no
        // mutable access to `self` (row ids live in a `Cell`), so the borrowed
        // turns stay borrowed for the whole loop instead of cloning up to 200
        // whole turns every frame.
        let turns = recent_turns(self.model.turns(), MAX_RECENT_TURNS);
        let total = self.model.turns().len();
        // The work-duration line belongs to the agent's latest word. The
        // pane's start is one value for the whole session, so repeating it on
        // every older turn would read as several different durations for one
        // stretch of work: it goes on the newest agent turn only.
        let mut latest_agent_index: Option<usize> = None;
        for (offset, turn) in turns.iter().enumerate() {
            if turn.role == ChatRole::Assistant {
                latest_agent_index = Some(total - turns.len() + offset);
            }
        }
        let theme = Theme::current();
        let mut column = div()
            .id("chat-turns")
            .flex()
            .flex_col()
            .gap(px(theme.space_3()))
            .p_3();
        if total > MAX_RECENT_TURNS {
            column = column.child(
                div()
                    .id("chat-turn-cap-note")
                    .debug_selector(|| "chat-turn-cap-note".to_string())
                    .test_support()
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_dim())
                    .aria_label(format!("Showing last {MAX_RECENT_TURNS} of {total} turns"))
                    .child(format!("Showing last {MAX_RECENT_TURNS} of {total} turns")),
            );
        }
        for (offset, turn) in turns.iter().enumerate() {
            let index = total - turns.len() + offset;
            let show_worked_for = Some(index) == latest_agent_index;
            column = column.child(self.render_turn(index, turn, show_worked_for, cx));
        }
        column.into_any_element()
    }

    /// The text of a user turn: the prompt the agent received. The ledger
    /// joins its row to the turn by this text.
    fn turn_text(turn: &ChatTurn) -> String {
        let mut text = String::new();
        for part in &turn.parts {
            if let ChatPart::Text {
                text: part_text, ..
            } = part
            {
                text.push_str(part_text);
            }
        }
        text
    }

    /// The chips a user turn carried, drawn as one quiet row under the role
    /// line. Files and folders are paths; thread, project and model chips are
    /// references. Nothing here is fetched or uploaded.
    fn render_chip_row(&self, chips: &[Attachment], theme: Theme) -> gpui_kit::AnyElement {
        let mut row = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-chips".to_string())
            .test_support()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(theme.space_2()));
        for chip in chips {
            let label = if chip.label.is_empty() {
                chip.path
                    .as_deref()
                    .map(|path| {
                        std::path::Path::new(path)
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.to_string())
                    })
                    .unwrap_or_else(|| "reference".to_string())
            } else {
                chip.label.clone()
            };
            row = row.child(
                div()
                    .id(self.next_row_id())
                    .flex()
                    .items_center()
                    .h(px(24.0))
                    .px(px(theme.space_2()))
                    .rounded(px(theme.radius_card()))
                    .bg(theme.block_output_bg())
                    .border_1()
                    .border_color(theme.border_subtle())
                    .text_size(px(theme.font_ui_caption()))
                    .text_color(theme.token_text_muted())
                    .child(label),
            );
        }
        row.into_any_element()
    }

    fn render_turn(
        &self,
        index: usize,
        turn: &ChatTurn,
        show_worked_for: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::current();
        let is_user = turn.role == ChatRole::User;
        // The reader's prompts are tinted rounded blocks; the agent's prose
        // sits straight on the panel with no card of its own.
        let mut card = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-turn".to_string())
            .flex()
            .flex_col()
            .gap(px(ROW_GAP));
        if is_user {
            card = card
                .rounded(px(theme.radius_card()))
                .bg(theme.block_prompt_bg())
                .p(px(theme.space_4()));
        } else {
            card = card.py(px(theme.space_1()));
        }

        // The role and the time it happened: a turn without them is a rumour.
        // Both sides of the transcript share one author line, so the column
        // reads the same for the reader's prompt and the agent's reply. The
        // prompt pill also keeps the pair in its accessible name.
        let stamp = format_timestamp(turn.ts.as_deref().or(turn.end_ts.as_deref()));
        let role_label = if is_user {
            "You".to_string()
        } else {
            self.agent_label()
        };
        let mut author = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-author".to_string())
            .test_support()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .text_size(px(theme.font_ui_caption()))
            .text_color(theme.token_text_dim())
            .child(div().min_w(px(0.0)).truncate().child(role_label.clone()));
        if !stamp.is_empty() {
            author = author.child(stamp.clone());
        }
        card = card.child(author);
        if is_user {
            let aria = if stamp.is_empty() {
                role_label
            } else {
                format!("{role_label} · {stamp}")
            };
            card = card.aria_label(aria);
        }

        // A user turn keeps the chips it carried: the ledger row is joined by
        // the prompt text, so an older turn still shows them after a restart.
        if is_user {
            let text = Self::turn_text(turn);
            if let Some(chips) = self.model.attachment_row(&text) {
                if !chips.is_empty() {
                    card = card.child(self.render_chip_row(&chips, theme));
                }
            }
        }

        // The time the pane has worked, from the pane's own start: the one
        // line that says how long the agent's work has run. It sits under the
        // agent's newest turn and names the duration, or says plainly that the
        // start time is unavailable.
        if show_worked_for && !is_user {
            let line = worked_line(self.started_at.as_deref(), self.now());
            card = card.child(
                div()
                    .id(self.next_row_id())
                    .debug_selector(|| "chat-worked".to_string())
                    .test_support()
                    .text_size(px(theme.font_ui_caption()))
                    .text_color(theme.token_text_dim())
                    .aria_label(line.clone())
                    .child(line),
            );
        }

        for (part_index, part) in turn.parts.iter().enumerate() {
            card = card.child(self.render_part(index, part_index, part, cx));
        }
        card
    }
}
