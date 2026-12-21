use super::{ChatEvent, ChatView, ROW_GAP};

use crate::chat_entities::delegated_terminals;
use crate::session_status;
use crate::terminal_tree::status_token;
use crate::theme::{Theme, TOUCH_TARGET_PX};
use crate::tool_card::{
    clipped_output, lines_with_paths, tool_object, tool_verb, DiffLine, ToolCard, ToolStatus,
    MAX_FILE_LINKS,
};
use crate::widgets::StatusPill;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Icon;
use gpui_kit::*;
use gpui_kit::{div, px, Context, IntoElement, StyledText, TextStyle};

impl ChatView {
    /// A tool call: a row that folds away, with its work inside.
    pub(super) fn render_tool_row(
        &self,
        turn_index: usize,
        part_index: usize,
        card: &ToolCard,
        lines: &[DiffLine],
        diff_clipped: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = Theme::current();
        let open = self.model.is_tool_open(turn_index, part_index);
        let failed = card.status == ToolStatus::Failed;

        let mut row = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-tool".to_string())
            .test_support()
            .aria_label(card.name.clone())
            .flex()
            .flex_col()
            .gap(px(theme.space_1()))
            .rounded(px(theme.radius_card()))
            .bg(theme.block_output_bg())
            .p(px(theme.space_3()));

        // The header: caret, verb, object (DESIGN.md §5). A shell call shows
        // the command it ran, with the `$` a reader expects, instead of the
        // summary's paraphrase of it.
        let verb = tool_verb(&card.name);
        let object = tool_object(&card.summary, &card.name);
        let is_shell_call = matches!(card.name.as_str(), "Bash" | "BashOutput");
        let command = if is_shell_call {
            card.input
                .lines()
                .next()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('{') && !line.starts_with('['))
                .map(|line| format!("$ {line}"))
                .unwrap_or(object)
        } else {
            object
        };
        let tool_header_name = format!("Toggle tool {}", card.name);
        row = row.child(
            Button::new(self.next_row_id())
                .debug_selector(|| "chat-tool-header".to_string())
                .text()
                .w_full()
                .p_0()
                .h_auto()
                .min_h(px(TOUCH_TARGET_PX))
                .accessibility_label(tool_header_name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.toggle_tool(turn_index, part_index);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .w_full()
                        .min_w(px(0.0))
                        .gap(px(ROW_GAP))
                        .child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .text_color(theme.token_text_dim()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(theme.font_ui_body()))
                                .text_color(if failed {
                                    theme.indicator_blocked
                                } else {
                                    theme.token_text_dim()
                                })
                                .child(match verb {
                                    Some(verb) => verb.to_string(),
                                    None => card.name.clone(),
                                }),
                        )
                        .child(
                            // The object takes the middle and ellipsizes: a
                            // long path must not push the verb off the left
                            // edge or the status off the right one.
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme.font_ui_caption()))
                                .font_family(theme.font_mono_family())
                                .text_color(if failed {
                                    theme.indicator_blocked
                                } else {
                                    theme.text_primary()
                                })
                                .child(command),
                        )
                        .child(
                            // Dot plus word, never colour alone: green for
                            // done, ruby for failed (the P1 DONE/ERROR pair).
                            div()
                                .flex_none()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(theme.space_1()))
                                .child(div().size(px(8.0)).rounded_full().flex_none().bg(
                                    if failed {
                                        theme.indicator_blocked
                                    } else {
                                        theme.status_done
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(theme.font_ui_caption()))
                                        .text_color(if failed {
                                            theme.indicator_blocked
                                        } else {
                                            theme.token_text_dim()
                                        })
                                        .child(card.status.as_word()),
                                ),
                        ),
                ),
        );

        if open {
            // Under the verb, the tool's own id names the row (DESIGN.md §5).
            row = row.child(
                div()
                    .id(self.next_row_id())
                    .text_size(px(theme.font_ui_caption()))
                    .font_family(theme.font_mono_family())
                    .text_color(theme.token_text_dim())
                    .truncate()
                    .child(card.name.clone()),
            );
            if !card.input.is_empty() {
                let (input, clipped) = clipped_output(&card.input);
                row = row.child(self.render_tool_text(&input, theme, cx));
                if clipped {
                    // The Terminal Lens holds the output, not the arguments.
                    row = row.child(
                        div()
                            .id(self.next_row_id())
                            .text_size(px(theme.font_ui_caption()))
                            .text_color(theme.token_text_dim())
                            .child("The arguments are longer than the chat shows."),
                    );
                }
            }
            if card.arguments_omitted {
                row = row.child(
                    div()
                        .id(self.next_row_id())
                        .text_size(px(theme.font_ui_caption()))
                        .text_color(theme.token_text_dim())
                        .child("Arguments omitted (too large for the transcript page)."),
                );
            }
            if !lines.is_empty() {
                row = row.child(self.render_diff(lines, theme));
                if diff_clipped {
                    row = row.child(self.render_terminal_path(cx));
                }
            } else {
                let (output, clipped) = clipped_output(&card.output);
                if !output.is_empty() {
                    row = row.child(self.render_tool_text(&output, theme, cx));
                }
                if clipped {
                    // The rest of the output is in the Terminal Lens.
                    row = row.child(self.render_terminal_path(cx));
                }
            }
            if failed && card.output.is_empty() {
                row = row.child(
                    div()
                        .id(self.next_row_id())
                        .text_size(px(theme.font_ui_caption()))
                        .text_color(theme.indicator_blocked)
                        .child("This tool call failed."),
                );
            }
        }
        row.into_any_element()
    }

    /// A tool's input or output: mono, line by line, with its file paths as
    /// controls inside the line they sit on.
    fn render_tool_text(
        &self,
        text: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let text_style = TextStyle {
            color: crate::theme::hsla(theme.text_primary()),
            font_size: px(theme.chat_code_size()).into(),
            font_family: theme.font_mono_family().into(),
            ..Default::default()
        };
        let mut block = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-tool-output".to_string())
            .flex()
            .flex_col()
            .rounded(px(theme.radius_sm()))
            .px_2()
            .py_1()
            // A long line stays inside the panel; the whole output is in the
            // Terminal Lens.
            .overflow_x_hidden();

        let mut links = 0usize;
        for line in lines_with_paths(text) {
            // A long line stays inside the panel with a visible ellipsis, not a
            // silent cut: the row and every run in it may shrink below their
            // text's min-content width, and the runs inherit the row's
            // nowrap/ellipsis. The whole output is still in the Terminal Lens.
            let mut row = div()
                .id(self.next_row_id())
                .flex()
                .flex_row()
                .w_full()
                .min_w(px(0.0))
                .truncate()
                .overflow_hidden();
            let mut cursor = 0;
            // The link budget is for the whole card, not for one line.
            let budget = MAX_FILE_LINKS.saturating_sub(links);
            for (range, path) in line.paths.iter().take(budget) {
                if range.start > cursor {
                    if let Some(before) = line.text.get(cursor..range.start) {
                        row = row.child(
                            div().min_w(px(0.0)).child(
                                StyledText::new(before.to_string())
                                    .with_default_highlights(&text_style, Vec::new()),
                            ),
                        );
                    }
                }
                // The path is an in-app control, not a link to an external
                // resource: it keeps the code accent and the button's own
                // hover, without the underline that promises a browser.
                let target = path.clone();
                row = row.child(
                    Button::new(format!("chat-file-path-{}", self.next_row_id()))
                        .debug_selector(|| "chat-file-path".to_string())
                        .label(path.clone())
                        .text()
                        .min_w(px(0.0))
                        .text_color(theme.code_accent())
                        .on_click(cx.listener(move |_this, _, _, cx| {
                            cx.emit(ChatEvent::OpenFile(target.clone()));
                            cx.notify();
                        })),
                );
                links += 1;
                cursor = range.end;
            }
            if let Some(rest) = line.text.get(cursor..) {
                if !rest.is_empty() {
                    row = row.child(
                        div().min_w(px(0.0)).child(
                            StyledText::new(rest.to_string())
                                .with_default_highlights(&text_style, Vec::new()),
                        ),
                    );
                }
            }
            block = block.child(row);
        }
        block.into_any_element()
    }

    /// An edit diff: the added lines in `--syntax-inserted`, the deleted ones
    /// in `--syntax-deleted`, with the context between them.
    fn render_diff(&self, lines: &[DiffLine], theme: Theme) -> gpui_kit::AnyElement {
        let mut block = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-diff".to_string())
            .flex()
            .flex_col()
            .rounded(px(theme.radius_sm()))
            .bg(theme.surface_raised_2)
            .px_2()
            .py_1();
        for line in lines {
            let color = match line {
                DiffLine::Added(_) => theme.diff_add,
                DiffLine::Removed(_) => theme.diff_del,
                DiffLine::Context(_) => theme.text_muted,
            };
            let text_style = TextStyle {
                color: crate::theme::hsla(color),
                font_size: px(theme.chat_code_size()).into(),
                font_family: theme.font_mono_family().into(),
                ..Default::default()
            };
            block = block.child(
                div()
                    .id(self.next_row_id())
                    .flex()
                    .flex_row()
                    .gap(px(ROW_GAP))
                    .child(
                        StyledText::new(line.sign().to_string())
                            .with_default_highlights(&text_style, Vec::new()),
                    )
                    .child(
                        StyledText::new(line.text().to_string())
                            .with_default_highlights(&text_style, Vec::new()),
                    ),
            );
        }
        block.into_any_element()
    }

    /// The path to the whole output: the Terminal Lens has it.
    fn render_terminal_path(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let _theme = Theme::current();
        Button::new("chat-terminal-path")
            .debug_selector(|| "chat-terminal-path".to_string())
            .label("View full in Terminal")
            .text()
            .h(px(TOUCH_TARGET_PX))
            .on_click(cx.listener(|_this, _, _, cx| {
                cx.emit(ChatEvent::ShowTerminal);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The terminals this pane's agent started, as compact cards under the
    /// conversation.
    ///
    /// A delegation is not a transcript turn — the agent's own record does not
    /// carry it — so the cards sit after the last turn under a label that says
    /// whose they are. The status badge follows the sidebar's rule exactly: a
    /// terminal that has not reported shows no badge, and the shell does not
    /// guess one from the screen.
    pub(super) fn render_terminal_cards(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let terminals = self.terminals.as_ref()?;
        let rows = delegated_terminals(terminals, &self.pane_id);
        if rows.is_empty() {
            return None;
        }
        let theme = Theme::current();
        let mut section = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-terminals".to_string())
            .flex()
            .flex_col()
            .font_family(theme.font_mono_family())
            .gap(px(theme.space_1()))
            .px_3()
            .pb_3()
            .child(
                div()
                    .text_size(px(theme.font_ui_caption()))
                    .text_color(theme.text_dim)
                    .child("Terminals this agent started"),
            );
        for row in rows {
            let id = row.id.clone();
            let selector_id = id.clone();
            let label = row
                .name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| row.id.clone());
            let accessible_name = format!("Open terminal {}", label);
            let token = status_token(row.status.as_deref());
            // The card is a tool row in another guise: the same panel, the
            // same padding, the same 44px header row (DESIGN.md §5).
            let mut header = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(ROW_GAP))
                .min_h(px(TOUCH_TARGET_PX))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.text)
                        .child(label),
                );
            if let Some(token) = token {
                header = header.child(
                    StatusPill::from_state(session_status::state_from_wire(Some(token)), &theme, 0)
                        .word(token)
                        .debug_selector(|| "chat-terminal-badge".to_string()),
                );
            }
            let button_id = format!("chat-terminal-card-button-{selector_id}");
            let card = div()
                .id(self.next_row_id())
                .debug_selector(move || format!("chat-terminal-card-{selector_id}"))
                .flex()
                .flex_col()
                .gap(px(theme.space_1()))
                .rounded(px(theme.radius_sm()))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_soft)
                .p_2()
                .child(
                    Button::new(button_id)
                        .ghost()
                        .w_full()
                        .p_0()
                        .h_auto()
                        .accessibility_label(accessible_name)
                        .child(header)
                        .on_click(cx.listener(move |_this, _, _, cx| {
                            cx.emit(ChatEvent::FocusTerminal { id: id.clone() });
                            cx.notify();
                        })),
                );
            section = section.child(card);
        }
        Some(section.into_any_element())
    }
}
