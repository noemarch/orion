use super::markdown::{bounded_lines, render_code_block, render_markdown_line, render_rule};
use super::ChatView;

use crate::chat_entities::ChatPart;
use crate::theme::{Theme, TOUCH_TARGET_PX};
use crate::tool_card::{part_card, PartCard};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::*;
use gpui_kit::{div, px, Context, IntoElement};

impl ChatView {
    /// Markdown prose, in the Quiet Slate type scale. `thinking` paints the
    /// body of a thinking row in faint italic mono instead of ordinary prose.
    /// The parse is content-keyed and reused until `text` changes.
    fn render_text_block(
        &self,
        text: &str,
        theme: Theme,
        row_seq: &mut usize,
        thinking: bool,
    ) -> Vec<gpui_kit::AnyElement> {
        let lines = self.markdown_cache.borrow_mut().get_or_parse(text);
        let mut blocks: Vec<gpui_kit::AnyElement> = Vec::new();
        let mut index = 0;
        while index < lines.len() {
            let line = &lines[index];
            if line.style.is_code() {
                // A fenced block is one panel, not one panel per line.
                let start = index;
                while index < lines.len() && lines[index].style.is_code() {
                    index += 1;
                }
                blocks.push(render_code_block(&lines[start..index], theme).into_any_element());
                continue;
            }
            if line.style.is_rule() {
                blocks.push(render_rule(theme).into_any_element());
            } else {
                blocks
                    .push(render_markdown_line(line, theme, row_seq, thinking).into_any_element());
            }
            index += 1;
        }
        blocks
    }
}

impl ChatView {
    /// Prose: the markdown of one part, in the Quiet Slate scale.
    fn render_prose(&self, text: &str, theme: Theme) -> gpui_kit::AnyElement {
        let mut column = div().id(self.next_row_id()).flex().flex_col();
        let mut row_seq = self.row_seq.get();
        for line in self.render_text_block(text, theme, &mut row_seq, false) {
            column = column.child(line);
        }
        self.row_seq.set(row_seq);
        column.into_any_element()
    }

    pub(super) fn render_part(
        &self,
        turn_index: usize,
        part_index: usize,
        part: &ChatPart,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = Theme::current();
        match part_card(part) {
            PartCard::Text { text } => self.render_prose(&text, theme),
            PartCard::Thinking { text } => {
                let open = self.model.is_thinking_open(turn_index, part_index);
                let mut folded = div()
                    .id(self.next_row_id())
                    .flex()
                    .flex_col()
                    .gap(px(theme.space_1()));
                folded = folded.child(
                    Button::new(format!("chat-thinking-{turn_index}-{part_index}"))
                        .debug_selector(|| "chat-thinking".to_string())
                        .label(if open {
                            "Thinking (collapse)"
                        } else {
                            "Thinking (expand)"
                        })
                        .text()
                        .h(px(TOUCH_TARGET_PX))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.toggle_thinking(turn_index, part_index);
                            cx.notify();
                        })),
                );
                if open {
                    let mut body = div()
                        .id(self.next_row_id())
                        .debug_selector(|| "chat-thinking-body".to_string())
                        .px_2()
                        .py_1();
                    let mut row_seq = self.row_seq.get();
                    for line in self.render_text_block(&text, theme, &mut row_seq, true) {
                        body = body.child(line);
                    }
                    self.row_seq.set(row_seq);
                    folded = folded.child(body);
                }
                folded.into_any_element()
            }
            PartCard::Tool(card) => {
                self.render_tool_row(turn_index, part_index, &card, &[], false, cx)
            }
            PartCard::Diff { card, lines } => {
                let (lines, clipped) = bounded_lines(&lines);
                self.render_tool_row(turn_index, part_index, &card, &lines, clipped, cx)
            }
            PartCard::Notice { text, source } => {
                let source = source.unwrap_or_default();
                div()
                    .id(self.next_row_id())
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.notice)
                    .child(if source.is_empty() {
                        text
                    } else {
                        format!("[{source}] {text}")
                    })
                    .into_any_element()
            }
            PartCard::Compact { text } => div()
                .id(self.next_row_id())
                .text_size(px(theme.font_ui_secondary()))
                .text_color(theme.text_dim)
                .child(format!("Compacted: {text}"))
                .into_any_element(),
            PartCard::Other | PartCard::Unknown => self.render_other_part(part, theme),
        }
    }

    /// The parts this shell does not draw as a card of their own: background
    /// tasks, skills, images.
    fn render_other_part(&self, part: &ChatPart, theme: Theme) -> gpui_kit::AnyElement {
        match part {
            ChatPart::TaskResult { tasks } => {
                let mut column = div().id(self.next_row_id()).flex().flex_col().gap(px(2.0));
                for task in tasks {
                    column = column.child(
                        div()
                            .id(self.next_row_id())
                            .text_size(px(theme.font_ui_secondary()))
                            .child(format!(
                                "Task {} [{}]: {}",
                                task.title, task.status, task.result
                            )),
                    );
                }
                column.into_any_element()
            }
            ChatPart::Skill { skill } => div()
                .id(self.next_row_id())
                .text_size(px(theme.font_ui_secondary()))
                .text_color(theme.text_dim)
                .child(format!(
                    "Skill {} ({}/{})",
                    skill.name, skill.evidence, skill.status
                ))
                .into_any_element(),
            ChatPart::Image {
                media_type,
                image_ref,
            } => div()
                .id(self.next_row_id())
                .text_size(px(theme.font_ui_secondary()))
                .child(format!("Image ({media_type}) \u{2014} {image_ref}"))
                .into_any_element(),
            _ => div()
                .id(self.next_row_id())
                .text_size(px(theme.font_ui_secondary()))
                .text_color(theme.text_dim)
                .child("(unsupported part)")
                .into_any_element(),
        }
    }
}
