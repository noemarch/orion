use crate::markdown::{
    block_style, list_item_parts, opens_in_browser, parse_markdown, spans, BlockKind, MarkdownLine,
    TextSpan,
};
use crate::theme::{Theme, CHAT_INLINE_CODE_RATIO, CHAT_LINE_HEIGHT};
use crate::tool_card::{DiffLine, MAX_TOOL_CHARS};
use gpui_kit::component::link::Link;
use gpui_kit::*;
use gpui_kit::{div, px, FontStyle, FontWeight, IntoElement, StyledText, TextStyle};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// How many distinct prose blocks keep their parsed form in memory. A long
/// session streams thousands of parts; the cap keeps the cache bounded.
const MARKDOWN_CACHE_CAP: usize = 256;

/// Parsed markdown, shared so a render can drop the cache borrow at once.
pub(super) type ParsedBlocks = Arc<Vec<MarkdownLine>>;

/// Content-keyed parse cache with a bounded LRU. The key is a hash of the
/// source; the source is kept alongside so a hash collision cannot show the
/// wrong prose.
#[derive(Default)]
pub(super) struct MarkdownCache {
    entries: HashMap<u64, (String, ParsedBlocks)>,
    lru: VecDeque<u64>,
}

impl MarkdownCache {
    pub(super) fn get_or_parse(&mut self, text: &str) -> ParsedBlocks {
        let key = text_hash(text);
        let hit = match self.entries.get_mut(&key) {
            Some(entry) if entry.0 == text => Some(Arc::clone(&entry.1)),
            _ => None,
        };
        if let Some(blocks) = hit {
            self.touch(key);
            return blocks;
        }
        let blocks = Arc::new(parse_markdown(text));
        if self
            .entries
            .insert(key, (text.to_string(), Arc::clone(&blocks)))
            .is_none()
        {
            self.lru.push_back(key);
        }
        while self.lru.len() > MARKDOWN_CACHE_CAP {
            if let Some(old) = self.lru.pop_front() {
                self.entries.remove(&old);
            }
        }
        blocks
    }

    fn touch(&mut self, key: u64) {
        if let Some(position) = self.lru.iter().position(|&k| k == key) {
            if let Some(key) = self.lru.remove(position) {
                self.lru.push_back(key);
            }
        }
    }
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// The diff lines a card shows, and whether the rest is in the Terminal Lens.
pub(super) fn bounded_lines(lines: &[DiffLine]) -> (Vec<DiffLine>, bool) {
    let mut used = 0usize;
    let mut kept = Vec::new();
    for line in lines {
        used += line.text().len() + 1;
        if used > MAX_TOOL_CHARS {
            return (kept, true);
        }
        kept.push(line.clone());
    }
    (kept, false)
}

/// The chat reading size from the design table: `Theme::chat_prose_size()`
/// (15px comfortable / 14px compact, DESIGN.md §Scale). Prose inherits the
/// UI sans; mono is pinned by inline-code/code/tool/diff elements themselves.
pub(super) fn chat_prose_px(theme: Theme) -> f32 {
    theme.chat_prose_size()
}

/// The text style of one span: the Quiet Slate type scale, plus the span's own
/// character (inline code, a link, bold, italic).
fn span_style(base: &TextStyle, span: &TextSpan, theme: Theme, inline_code_size: f32) -> TextStyle {
    let mut style = base.clone();
    if span.code {
        style.font_family = theme.font_mono_family().into();
        // Inline code is `0.87em` of its line (DESIGN.md §Faces).
        style.font_size = px(inline_code_size).into();
        style.background_color = Some(theme.inline_code_bg.into());
        style.color = theme.code_accent().into();
    }
    if span.link && span.target.as_deref().is_some_and(opens_in_browser) {
        style.color = theme.link_blue.into();
        style.underline = Some(gpui_kit::UnderlineStyle {
            thickness: px(1.0),
            ..Default::default()
        });
    }
    if span.bold {
        style.font_weight = FontWeight::BOLD;
    }
    if span.italic {
        style.font_style = FontStyle::Italic;
    }
    style
}

/// One markdown line as a row of the Quiet Slate type scale.
pub(super) fn render_markdown_line(
    line: &MarkdownLine,
    theme: Theme,
    row_seq: &mut usize,
    thinking: bool,
) -> impl IntoElement {
    let style = block_style(&line.style);
    let scale = theme.density_scale();
    // The reading scale (DESIGN.md §Scale): prose in the UI sans at
    // `Theme::chat_prose_size()` (15px comfortable / 14px compact), a code
    // block on `--fs-sm`, headings on `--fs-xl`/`--fs-lg` so they stay bold
    // and larger than prose. No font family is pinned here, so prose
    // inherits the UI sans; inline code, code blocks, tool rows and diffs
    // pin the mono face themselves.
    let size = match &line.style {
        BlockKind::Heading(level) => theme.chat_heading_size(*level),
        BlockKind::Code => theme.chat_code_size(),
        _ => chat_prose_px(theme),
    };
    let mut base = TextStyle {
        color: crate::theme::hsla(if thinking {
            theme.text_faint
        } else if style.quote {
            theme.text_dim
        } else if style.bold {
            theme.text_strong
        } else {
            theme.text
        }),
        font_size: px(size).into(),
        line_height: gpui_kit::relative(CHAT_LINE_HEIGHT),
        ..Default::default()
    };
    if thinking {
        base.font_style = FontStyle::Italic;
    }
    if style.bold {
        base.font_weight = FontWeight::BOLD;
    }

    // A list item draws its own bullet; the marker is not part of the prose.
    let (text, shift) = if line.style.list_depth().is_some() {
        let (body, shift) = list_item_parts(&line.text);
        (body.to_string(), shift)
    } else {
        (line.text.clone(), 0)
    };

    let selector = match line.style {
        BlockKind::Heading(_) => "chat-heading",
        BlockKind::ListItem(_) => "chat-list-item",
        _ => "",
    }
    .to_string();
    let mut row = div()
        .flex()
        .flex_row()
        .items_start()
        .debug_selector(move || selector.clone());
    if style.indent > 0.0 {
        row = row.pl(px(style.indent * scale));
    }
    if style.quote {
        row = row
            .border_l_2()
            .border_color(theme.border_strong)
            .pl(px(style.indent * scale + 8.0));
    }
    if line.style.list_depth().is_some() {
        row = row.child(
            div()
                .text_color(if thinking {
                    theme.text_faint
                } else {
                    theme.text_dim
                })
                .text_size(px(size))
                .child("• "),
        );
    }

    // The spans are the line's own runs: inline code, links, bold, italic.
    for span in spans(line) {
        let start = span.range.start.saturating_sub(shift);
        let end = span.range.end.saturating_sub(shift);
        let Some(slice) = text.get(start..end) else {
            continue;
        };
        if slice.is_empty() {
            continue;
        }
        let span_style = span_style(&base, &span, theme, size * CHAT_INLINE_CODE_RATIO);
        *row_seq += 1;
        let styled =
            StyledText::new(slice.to_string()).with_default_highlights(&span_style, Vec::new());
        // A text run measures its whole unwrapped line as its minimum width,
        // so a flex item left at `min-width: auto` never shrinks below it and
        // the prose overflows a narrow column instead of wrapping. Zero lets
        // the run take the row's real width and wrap there.
        let mut element = div()
            .id(*row_seq)
            .min_w(px(0.0))
            .debug_selector(|| "chat-text-run".to_string());
        // A web link opens in the browser; anything else stays in the app.
        if let Some(target) = span
            .target
            .as_deref()
            .filter(|target| opens_in_browser(target))
        {
            let target = target.to_string();
            element = element.debug_selector(|| "chat-link".to_string()).child(
                Link::new(*row_seq)
                    .child(styled)
                    .on_click(move |_, _window, app| app.open_url(&target)),
            );
        } else {
            element = element.child(styled);
        }
        row = row.child(element);
    }
    row
}

/// A fenced code block: one quiet panel, mono lines, no syntax colours.
pub(super) fn render_code_block(lines: &[MarkdownLine], theme: Theme) -> impl IntoElement {
    let text_style = TextStyle {
        color: crate::theme::hsla(theme.text),
        font_size: px(theme.chat_code_size()).into(),
        font_family: theme.font_mono_family().into(),
        line_height: gpui_kit::relative(CHAT_LINE_HEIGHT),
        ..Default::default()
    };
    let mut block = div()
        .flex()
        .flex_col()
        .rounded(px(theme.radius_sm()))
        .bg(theme.surface_raised)
        .px_2()
        .py_1()
        .debug_selector(|| "chat-code-block".to_string());
    for line in lines {
        block = block.child(
            StyledText::new(line.text.clone()).with_default_highlights(&text_style, Vec::new()),
        );
    }
    block
}

/// A horizontal rule: a quiet line, not three dashes.
pub(super) fn render_rule(theme: Theme) -> impl IntoElement {
    div()
        .h(px(1.0))
        .w_full()
        .mt_1()
        .mb_1()
        .bg(theme.border_soft)
}
