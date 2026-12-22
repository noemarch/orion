//! Review pane: the right-hand PR/diff column (Herd-reference layout).
//!
//! The pane is a presentation over the same [`ChangesView`] the Changes lens
//! renders: it owns no repository state of its own. A header names the
//! comparison, a toolbar carries the real line totals, the tab strip lists
//! every changed file, and the body draws the selected file's patch as a
//! two-column grid (old line no, old code, new line no, new code).
//!
//! [`build_rows`] is the pure seam: it takes the classified patch lines and
//! pairs context lines on both sides, leaving an added line on the new side
//! and a deleted line on the old side. The renderer only styles what that
//! function decides, so the row geometry is testable without a window.

use crate::diff_view::{
    diff_gutter, diff_line_numbers, no_counts_label, status_mark, ChangesView, DiffLine, PatchKind,
};
use crate::files_entities::{RepoDiffFile, RepoDiffFileList, RepoDiffFilePatch, RepoDiffScope};
use crate::theme::{Theme, TOUCH_TARGET_PX};
use crate::widgets::{EmptyState, Panel};
use gpui_kit::base::component_traits::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::{
    div, px, Context, ElementId, Entity, Render, Rgba, ScrollHandle, Subscription, Window,
};
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Tokenised patch rows together with the source they were built from, so a
/// hash collision cannot make one patch render another patch's rows.
type RowsCache = Option<(u64, String, Arc<Vec<ReviewRow>>)>;

/// A chrome band (header, toolbar): the 44px touch target plus one spacing
/// step, so the band hugs its controls on the shared 4px scale.
fn band_height(theme: &Theme) -> f32 {
    TOUCH_TARGET_PX + theme.space_1()
}

/// The file-tab strip: a band plus the tab row's own content.
fn tabs_height(theme: &Theme) -> f32 {
    band_height(theme) + theme.space_5()
}

/// One code row: mono text at its line height, snapped to the spacing scale.
fn code_row_height(theme: &Theme) -> f32 {
    theme.space_4() + theme.space_1()
}

/// Upper bound for one review tab: the review column's 320px minimum, so a
/// single tab never outgrows the column at 1280x800 with the sidebar shown.
/// This is a physical layout bound, not a density-scaled metric.
const TAB_MAX_WIDTH: f32 = 320.0;

/// Below this card width the two-column grid leaves each code cell too narrow
/// to read (a few characters and an ellipsis), so the body draws one unified
/// column instead: one line-number gutter and the code takes the rest. Above
/// it the old/new grid stays, because a wide column reads better paired.
pub const SPLIT_DIFF_MIN_WIDTH: f32 = 560.0;

/// How the review card lays a patch out at the width it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLayout {
    /// Old and new side by side: two gutters, two code cells.
    Split,
    /// One line-number gutter and one code cell.
    Unified,
}

impl DiffLayout {
    /// The layout for a card of `card_width` logical px. A width of zero means
    /// the parent has not measured the column yet: keep the split, the layout
    /// the pane has always drawn, until a real width says otherwise.
    pub fn for_width(card_width: f32) -> Self {
        if card_width > 0.0 && card_width < SPLIT_DIFF_MIN_WIDTH {
            Self::Unified
        } else {
            Self::Split
        }
    }
}

/// Plain-language explanation for a patch the server could not supply.
pub fn patch_unavailable_message(reason: Option<&str>) -> &'static str {
    match reason {
        Some("binary") => "Binary file",
        Some("too_large") => "This file is too large to show a diff.",
        Some("unmerged") => "This file has unresolved merge conflicts.",
        Some("unsupported") => "This file type isn't supported for diffing.",
        _ => "No changes",
    }
}

/// The tab the body follows: the patch's own file when the Changes lens moved
/// the selection, otherwise the tab the reader last chose.
fn active_index(
    patch: Option<&RepoDiffFilePatch>,
    files: &[RepoDiffFile],
    selected: usize,
) -> Option<usize> {
    patch
        .and_then(|patch| files.iter().position(|file| file.path == patch.file.path))
        .or_else(|| (selected < files.len()).then_some(selected))
}

struct PatchLoad<'a> {
    pending: bool,
    error: Option<&'a str>,
}

/// What one rendered row means to the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// Unchanged on both sides.
    Context,
    /// Present on the new side alone.
    Add,
    /// Present on the old side alone.
    Delete,
    /// A `@@` hunk header: a full-width strip, not a grid row.
    Hunk,
}

/// One two-column diff row: `old_*` is the left half, `new_*` the right.
///
/// Added lines leave `old_no`/`old_text` empty; deleted lines leave
/// `new_no`/`new_text` empty; context lines fill both sides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRow {
    pub old_no: Option<usize>,
    pub old_text: String,
    pub new_no: Option<usize>,
    pub new_text: String,
    pub kind: RowKind,
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Pair classified patch lines into the review grid's rows.
///
/// Git headers (`diff --git`, `index`, …) are dropped: the card above already
/// names the file. Hunk headers are kept as their own row so the body renders
/// them in place; every other line lands on the side its number belongs to.
pub fn build_rows(lines: &[DiffLine]) -> Vec<ReviewRow> {
    let mut rows = Vec::new();
    for line in lines {
        match line.kind {
            PatchKind::Header => {}
            PatchKind::Hunk => rows.push(ReviewRow {
                old_no: None,
                old_text: line.text.clone(),
                new_no: None,
                new_text: String::new(),
                kind: RowKind::Hunk,
            }),
            PatchKind::Context => {
                let text = strip_marker(&line.text, ' ');
                rows.push(ReviewRow {
                    old_no: line.old_no.map(|number| number as usize),
                    old_text: text.clone(),
                    new_no: line.new_no.map(|number| number as usize),
                    new_text: text,
                    kind: RowKind::Context,
                });
            }
            PatchKind::Add => rows.push(ReviewRow {
                old_no: None,
                old_text: String::new(),
                new_no: line.new_no.map(|number| number as usize),
                new_text: strip_marker(&line.text, '+'),
                kind: RowKind::Add,
            }),
            PatchKind::Delete => rows.push(ReviewRow {
                old_no: line.old_no.map(|number| number as usize),
                old_text: strip_marker(&line.text, '-'),
                new_no: None,
                new_text: String::new(),
                kind: RowKind::Delete,
            }),
        }
    }
    rows
}

/// The code text without its one-character unified-diff marker.
fn strip_marker(text: &str, marker: char) -> String {
    text.strip_prefix(marker).unwrap_or(text).to_string()
}

/// The last path segment: a tab shows the file's name, the card its full path.
fn file_basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Shorten a commit hash for display; a ref name passes through unchanged.
fn short_ref(reference: &str) -> &str {
    if reference.len() > 7 && reference.chars().all(|c| c.is_ascii_hexdigit()) {
        &reference[..7]
    } else {
        reference
    }
}

/// The header's comparison text, from real data only: the compared commits
/// when the scope names them, otherwise the checked-out branch.
fn header_label(list: Option<&RepoDiffFileList>, base: Option<&str>, head: Option<&str>) -> String {
    if let (Some(base), Some(head)) = (base, head) {
        return format!("{} vs {}", short_ref(base), short_ref(head));
    }
    match list {
        Some(list) => {
            if let Some(branch) = list.repository.branch.as_deref() {
                branch.to_string()
            } else if list.repository.detached {
                "Detached HEAD".to_string()
            } else if list.repository.unborn {
                "No commits yet".to_string()
            } else {
                "No branch".to_string()
            }
        }
        None => "No repository".to_string(),
    }
}

/// Sum the real additions and deletions in the changed-file list. `None` when
/// no file carried counts (a binary-only change), so the toolbar stays silent
/// instead of claiming `+0 -0`.
fn line_totals(files: &[RepoDiffFile]) -> Option<(u64, u64)> {
    let mut known = false;
    let mut added = 0;
    let mut deleted = 0;
    for file in files {
        if let Some(count) = file.additions {
            added += count;
            known = true;
        }
        if let Some(count) = file.deletions {
            deleted += count;
            known = true;
        }
    }
    known.then_some((added, deleted))
}

/// The toolbar's scope chip label, read from what the list says it compared.
fn scope_label(list: Option<&RepoDiffFileList>) -> &'static str {
    match list.and_then(|list| list.scope.as_deref()) {
        Some("staged") => "Staged changes",
        Some("commit") => "Commit changes",
        _ => "All changes",
    }
}

/// The review column: one [`ChangesView`]'s data, laid out as a PR/diff pane.
pub struct ReviewPane {
    /// The view that owns the repository data this pane presents.
    changes: Entity<ChangesView>,
    /// The tab the reader last chose; `render` prefers the patch's own file
    /// when the Changes lens moved the selection instead.
    selected: usize,
    scroll: ScrollHandle,
    /// Re-render when the Changes view answers a fetch or changes selection.
    _changes_subscription: Subscription,
    /// The one patch on screen, tokenised once until its text changes. The
    /// source is kept beside the hash so a collision cannot show a wrong diff.
    rows_cache: RefCell<RowsCache>,
    /// Width the parent gave this column (px); `app.rs` pushes it in each
    /// render so the card can choose a readable diff layout. Zero until then.
    available_width: f32,
}

impl ReviewPane {
    /// Build the pane over the shared Changes view.
    pub fn new(changes: Entity<ChangesView>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&changes, |_pane, _changes, cx| cx.notify());
        Self {
            changes,
            selected: 0,
            scroll: ScrollHandle::new(),
            _changes_subscription: subscription,
            rows_cache: RefCell::new(None),
            available_width: 0.0,
        }
    }

    /// The width the parent gave this column (px); `app.rs` pushes it in during
    /// its own render so the diff card can pick a layout that fits.
    pub fn set_available_width(&mut self, width: f32) {
        self.available_width = width;
    }

    /// The layout the diff card draws at this column's width: the column minus
    /// the body's own horizontal padding and the card's hairline borders.
    fn diff_layout(&self, theme: &Theme) -> DiffLayout {
        let card_width = (self.available_width - 2.0 * theme.space_5() - 2.0).max(0.0);
        DiffLayout::for_width(card_width)
    }

    /// Ask the Changes view for fresh list and patch data.
    fn reanalyze(&mut self, cx: &mut Context<Self>) {
        self.changes.update(cx, |view, view_cx| {
            view.retry_now(view_cx);
            view_cx.notify();
        });
        cx.notify();
    }

    /// Select one changed file, the same selection a click in the file list
    /// makes, so the body follows the tab.
    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index;
        self.changes.update(cx, |view, view_cx| {
            view.select_file_now(index, view_cx);
            view_cx.notify();
        });
        cx.notify();
    }

    fn render_header(&self, label: String, theme: &Theme) -> impl IntoElement {
        div()
            .id("review-header")
            .debug_selector(|| "review-header".to_string())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .h(px(band_height(theme)))
            .flex_shrink_0()
            .px(px(theme.space_5()))
            .border_b_1()
            .border_color(theme.border_subtle())
            .text_size(px(theme.font_ui_body()))
            .text_color(theme.text_primary())
            .child(
                Icon::new(IconName::FileText)
                    .small()
                    .text_color(theme.token_text_dim()),
            )
            .child(div().min_w(px(0.0)).truncate().child(label))
    }

    fn render_toolbar(
        &self,
        list: Option<&RepoDiffFileList>,
        files: &[RepoDiffFile],
        theme: &Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut row = Toolbar::new("review-toolbar")
            .h(px(band_height(theme)))
            .gap(px(theme.space_2()))
            .px(px(theme.space_5()))
            .text_size(px(theme.font_ui_secondary()))
            .text_color(theme.text_primary())
            .content(
                Button::new("review-scope")
                    .secondary()
                    .small()
                    .label(scope_label(list))
                    .icon(IconName::ChevronDown)
                    .disabled(true)
                    .tooltip("Scope is set by the repository comparison"),
            );

        if let Some((added, deleted)) = line_totals(files) {
            let totals = div()
                .id("review-totals")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme.space_2()))
                .child(
                    div()
                        .text_color(theme.token_diff_add_text())
                        .child(format!("+{added}")),
                )
                .child(
                    div()
                        .text_color(theme.diff_remove_text())
                        .child(format!("-{deleted}")),
                );
            row = row.content(totals);
        }

        row.content(div().flex_1())
            .content(
                Button::new("review-reanalyze")
                    .secondary()
                    .small()
                    .label("Re-analyze")
                    .icon(IconName::RefreshCw)
                    .on_click(cx.listener(|this, _, _, cx| this.reanalyze(cx))),
            )
            .content(
                Button::new("review-settings")
                    .tooltip("Review settings are not available in this build")
                    .accessibility_label("Review settings, unavailable")
                    .secondary()
                    .small()
                    .disabled(true)
                    .icon(IconName::Settings),
            )
    }

    fn render_tabs(
        &self,
        files: &[RepoDiffFile],
        active: Option<usize>,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        // The TabBar owns its own horizontal scroll and, with `menu`, an
        // overflow menu for the files that do not fit. A visible scrollbar
        // here read as a stray underline under the file row.
        let strip = div()
            .id("review-tabs")
            .debug_selector(|| "review-tabs".to_string())
            .flex()
            .flex_row()
            .flex_nowrap()
            .items_stretch()
            .h(px(tabs_height(theme)))
            .min_w_0()
            .flex_shrink_0()
            .border_b_1()
            .border_color(theme.border_subtle());

        strip.child(
            TabBar::new("review-tab-bar")
                .flex_shrink_0()
                .menu(true)
                .max_width(px(TAB_MAX_WIDTH))
                .bg(theme.panel_bg())
                .when_some(active, |bar, active| bar.selected_index(active))
                .children(files.iter().enumerate().map(|(index, file)| {
                    let stats = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(theme.space_2()))
                        .font_family(theme.font_mono_family())
                        .text_size(px(theme.font_mono()))
                        .text_color(theme.token_text_dim());
                    let stats = match (file.additions, file.deletions) {
                        (Some(added), Some(deleted)) => stats
                            .child(
                                div()
                                    .text_color(theme.token_diff_add_text())
                                    .child(format!("+{added}")),
                            )
                            .child(
                                div()
                                    .text_color(theme.diff_remove_text())
                                    .child(format!("-{deleted}")),
                            ),
                        _ => stats.child(no_counts_label(file)),
                    };

                    Tab::new()
                        .debug_selector(|| "review-tab".to_string())
                        .prefix(Icon::new(IconName::FileText).small())
                        .label(file_basename(&file.path).to_string())
                        .suffix(stats)
                        .on_click(cx.listener(move |this, _, _, cx| this.select(index, cx)))
                })),
        )
    }

    fn render_row(
        &self,
        path: &str,
        sequence: usize,
        row: &ReviewRow,
        unified: bool,
        theme: &Theme,
    ) -> impl IntoElement {
        let line_key = row
            .new_no
            .or(row.old_no)
            .map(|number| number.to_string())
            .unwrap_or_else(|| format!("hunk-{sequence}"));
        let side = match row.kind {
            RowKind::Add => "add",
            RowKind::Delete => "del",
            RowKind::Context => "ctx",
            RowKind::Hunk => "hunk",
        };
        let id = ElementId::Name(format!("review-row:{path}:{side}:{line_key}").into());

        match row.kind {
            RowKind::Hunk => div()
                .id(id)
                .w_full()
                .px(px(theme.space_3()))
                .py(px(theme.space_1()))
                .bg(theme.token_diff_hunk_bg())
                .border_t_1()
                .border_b_1()
                .border_color(theme.border_subtle())
                .font_family(theme.font_mono_family())
                .text_size(px(theme.font_mono()))
                .text_color(theme.token_text_muted())
                .truncate()
                .child(row.old_text.clone()),
            kind => {
                if unified {
                    // One column: the number that line is filed under on the
                    // side it belongs to (a context line is both), then the
                    // code taking every remaining pixel. The old/new pair is
                    // never repeated here because there is only one gutter.
                    let (number, gutter_fill, code_fill, color, text) = match kind {
                        RowKind::Add => (
                            row.new_no,
                            theme.diff_add_bg(),
                            Some(theme.diff_add_bg()),
                            theme.token_diff_add_text(),
                            format!("+ {}", row.new_text),
                        ),
                        RowKind::Delete => (
                            row.old_no,
                            theme.diff_remove_bg(),
                            Some(theme.diff_remove_bg()),
                            theme.diff_remove_text(),
                            format!("- {}", row.old_text),
                        ),
                        _ => (
                            row.new_no.or(row.old_no),
                            theme.panel_bg(),
                            None,
                            theme.text_primary(),
                            row.old_text.clone(),
                        ),
                    };
                    return div()
                        .id(id)
                        .flex()
                        .flex_row()
                        .w_full()
                        .child(gutter_cell(number, gutter_fill, false, theme))
                        .child(code_cell(text, code_fill, color, false, theme));
                }
                let added = kind == RowKind::Add;
                let deleted = kind == RowKind::Delete;
                let old_gutter_fill = if deleted {
                    theme.diff_remove_bg()
                } else {
                    theme.panel_bg()
                };
                let new_gutter_fill = if added {
                    theme.diff_add_bg()
                } else {
                    theme.panel_bg()
                };
                let old_fill = if deleted {
                    Some(theme.diff_remove_bg())
                } else if added {
                    Some(theme.panel_bg())
                } else {
                    None
                };
                let new_fill = if added {
                    Some(theme.diff_add_bg())
                } else if deleted {
                    Some(theme.panel_bg())
                } else {
                    None
                };
                let old_color = if deleted {
                    theme.diff_remove_text()
                } else if added {
                    theme.token_text_dim()
                } else {
                    theme.text_primary()
                };
                let new_color = if added {
                    theme.token_diff_add_text()
                } else if deleted {
                    theme.token_text_dim()
                } else {
                    theme.text_primary()
                };
                let old_text = if deleted {
                    format!("- {}", row.old_text)
                } else {
                    row.old_text.clone()
                };
                let new_text = if added {
                    format!("+ {}", row.new_text)
                } else {
                    row.new_text.clone()
                };

                div()
                    .id(id)
                    .flex()
                    .flex_row()
                    .w_full()
                    .child(gutter_cell(row.old_no, old_gutter_fill, false, theme))
                    .child(code_cell(old_text, old_fill, old_color, false, theme))
                    .child(gutter_cell(row.new_no, new_gutter_fill, true, theme))
                    .child(code_cell(new_text, new_fill, new_color, true, theme))
            }
        }
    }

    fn render_body(
        &self,
        list: Option<&RepoDiffFileList>,
        patch: Option<&RepoDiffFilePatch>,
        scope: RepoDiffScope,
        load: PatchLoad<'_>,
        unified: bool,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let files: &[RepoDiffFile] = list.map(|list| list.files.as_slice()).unwrap_or(&[]);
        let active = active_index(patch, files, self.selected);
        let mut content = div()
            .id("review-body-content")
            .flex()
            .flex_col()
            .px(px(theme.space_5()))
            .pt(px(theme.space_5() + theme.space_1()))
            .pb(px(theme.space_5() + theme.space_5() + theme.space_3()));

        let title = patch.map(|patch| patch.file.path.clone()).or_else(|| {
            active
                .and_then(|index| files.get(index))
                .map(|f| f.path.clone())
        });

        match (&title, list) {
            (Some(path), _) => {
                content = content.child(
                    div()
                        .id("review-title")
                        .debug_selector(|| "review-title".to_string())
                        .text_size(px(theme.font_title_lg()))
                        .text_color(theme.text_primary())
                        .child(path.clone()),
                );
            }
            (None, Some(_)) => {
                let copy = match scope {
                    RepoDiffScope::Commit => "Nothing changed between these commits.",
                    RepoDiffScope::Staged => "Nothing staged — the index matches HEAD.",
                    RepoDiffScope::Workspace => "Nothing changed — the working tree is clean.",
                };
                content = content.child(
                    EmptyState::new(copy, "")
                        .id("review-empty")
                        .debug_selector(|| "review-empty".to_string())
                        .flex_none()
                        .items_start()
                        .justify_start()
                        .text_left()
                        .gap(px(theme.space_1()))
                        .p(px(0.0))
                        .text_color(theme.token_text_muted()),
                );
                return content;
            }
            (None, None) => {
                content = content.child(
                    EmptyState::new("No changed files yet.", "")
                        .id("review-empty")
                        .debug_selector(|| "review-empty".to_string())
                        .flex_none()
                        .items_start()
                        .justify_start()
                        .text_left()
                        .gap(px(theme.space_1()))
                        .p(px(0.0))
                        .text_color(theme.token_text_muted()),
                );
                return content;
            }
        }

        let Some(patch) = patch else {
            if load.pending {
                content = content.child(
                    div()
                        .id("review-loading")
                        .debug_selector(|| "review-loading".to_string())
                        .mt(px(theme.space_5()))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(theme.space_2()))
                        .child(Spinner::new().small())
                        .child(
                            div()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.token_text_muted())
                                .child("Loading patch…"),
                        ),
                );
                return content;
            }
            if let Some(message) = load.error {
                content = content.child(
                    div()
                        .id("review-error")
                        .debug_selector(|| "review-error".to_string())
                        .mt(px(theme.space_5()))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(theme.space_2()))
                        .child(
                            div()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.diff_remove_text())
                                .child(message.to_string()),
                        )
                        .child(
                            Button::new("review-retry")
                                .debug_selector(|| "review-retry".to_string())
                                .secondary()
                                .compact()
                                .label("Retry")
                                .on_click(cx.listener(|this, _, _, cx| this.reanalyze(cx))),
                        ),
                );
                return content;
            }
            content = content.child(
                EmptyState::new("Select a file to see its patch.", "")
                    .id("review-select-file")
                    .debug_selector(|| "review-select-file".to_string())
                    .flex_none()
                    .items_start()
                    .justify_start()
                    .text_left()
                    .gap(px(theme.space_1()))
                    .p(px(0.0))
                    .mt(px(theme.space_5()))
                    .text_color(theme.token_text_muted()),
            );
            return content;
        };

        let file = &patch.file;
        let mut head = div()
            .id("review-file-head")
            .debug_selector(|| "review-file-head".to_string())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .h(px(theme.space_5() + theme.space_3()))
            .px(px(theme.space_3()))
            .bg(theme.selected_bg())
            .font_family(theme.font_mono_family())
            .text_size(px(theme.font_ui_secondary()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(theme.text_primary())
                    .child(file.path.clone()),
            );
        let mut stats = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .flex_shrink_0();
        match (file.additions, file.deletions) {
            (Some(added), Some(deleted)) => {
                stats = stats
                    .child(
                        div()
                            .text_color(theme.token_diff_add_text())
                            .child(format!("+{added}")),
                    )
                    .child(
                        div()
                            .text_color(theme.diff_remove_text())
                            .child(format!("-{deleted}")),
                    );
            }
            _ => {
                if file.binary == Some(true) {
                    stats = stats.child("binary");
                }
            }
        }
        head = head.child(stats).child(status_mark(file.status, theme));

        let mut card = div()
            .id(ElementId::Name(format!("review-card:{}", file.path).into()))
            .flex()
            .flex_col()
            .w_full()
            .min_w(px(0.0))
            .mt(px(theme.space_5()))
            .border_1()
            .border_color(theme.border_subtle())
            .rounded(px(theme.radius_card()))
            .overflow_hidden()
            .child(head);

        if let Some(text) = patch.patch_text() {
            let key = text_hash(text);
            let rows = {
                let mut cache = self.rows_cache.borrow_mut();
                let hit = match cache.as_ref() {
                    Some((cached_key, source, rows)) if *cached_key == key && source == text => {
                        Some(Arc::clone(rows))
                    }
                    _ => None,
                };
                if let Some(rows) = hit {
                    rows
                } else {
                    let rows = Arc::new(build_rows(&diff_line_numbers(text)));
                    *cache = Some((key, text.to_string(), Arc::clone(&rows)));
                    rows
                }
            };
            let mut grid = div()
                .id("review-grid")
                .debug_selector(move || {
                    if unified {
                        "review-grid-unified".to_string()
                    } else {
                        "review-grid-split".to_string()
                    }
                })
                .flex()
                .flex_col();
            for (sequence, row) in rows.iter().enumerate() {
                grid = grid.child(self.render_row(&file.path, sequence, row, unified, theme));
            }
            card = card.child(grid);
        } else {
            let message = patch_unavailable_message(patch.unavailable.as_deref());
            card = card.child(
                div()
                    .id("review-unavailable")
                    .debug_selector(|| "review-unavailable".to_string())
                    .px(px(theme.space_3()))
                    .py(px(theme.space_3()))
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_muted())
                    .child(message),
            );
        }

        content.child(card)
    }
}

/// One right-aligned line-number cell: the shared diff gutter, at one code
/// row's height, with the cell edge the two-column grid needs.
fn gutter_cell(number: Option<usize>, fill: Rgba, edge: bool, theme: &Theme) -> impl IntoElement {
    let mut cell = diff_gutter(number, Some(fill), theme).h(px(code_row_height(theme)));
    if edge {
        cell = cell.border_l_1().border_color(theme.border_subtle());
    }
    cell
}

/// One code cell: the left half is the old file, the right half the new one.
fn code_cell(
    text: String,
    fill: Option<Rgba>,
    color: Rgba,
    edge: bool,
    theme: &Theme,
) -> impl IntoElement {
    let mut cell = div()
        .flex_1()
        .min_w(px(0.0))
        .h(px(code_row_height(theme)))
        .flex()
        .flex_row()
        .items_center()
        .px(px(theme.space_2()))
        .font_family(theme.font_mono_family())
        .text_size(px(theme.font_mono()))
        .text_color(color)
        // The column is narrower than any real code line: cut it with an
        // ellipsis instead of hiding the tail behind a hard edge.
        .truncate();
    if let Some(fill) = fill {
        cell = cell.bg(fill);
    }
    if edge {
        cell = cell.border_l_1().border_color(theme.border_subtle());
    }
    // The cell's own truncate needs a shrinkable child to cut: the text is
    // that child, so the tail ends in an ellipsis instead of a hard edge.
    cell.child(div().min_w(px(0.0)).truncate().child(text))
}

impl Render for ReviewPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        // Borrow the shared Changes data for this frame instead of cloning the
        // whole patch and file list on every repaint.
        let changes = self.changes.read(cx);
        let list = changes.file_list();
        let patch = changes.current_patch();
        let pending = changes.patch_pending();
        let error = changes.patch_error();
        let base = changes.base();
        let head = changes.head();
        let scope = changes.scope();
        let files: &[RepoDiffFile] = list.map(|list| list.files.as_slice()).unwrap_or(&[]);
        let active = active_index(patch, files, self.selected);
        let label = header_label(list, base, head);
        let layout = self.diff_layout(&theme);
        let unified = layout == DiffLayout::Unified;

        Panel::new("review-pane")
            .debug_selector(|| "review-pane".to_string())
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .text_color(theme.text)
            .child(self.render_header(label, &theme))
            .child(self.render_toolbar(list, files, &theme, cx))
            .child(self.render_tabs(files, active, &theme, cx))
            .child(
                div()
                    .id("review-body")
                    .debug_selector(|| "review-body".to_string())
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(self.render_body(
                        list,
                        patch,
                        scope,
                        PatchLoad { pending, error },
                        unified,
                        &theme,
                        cx,
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_entities::RepoDiffStatus;

    fn rows(patch: &str) -> Vec<ReviewRow> {
        build_rows(&diff_line_numbers(patch))
    }

    #[::core::prelude::v1::test]
    fn context_lines_fill_both_sides() {
        let rows = rows("@@ -1,2 +1,2 @@\n same\n next\n");
        assert_eq!(rows.len(), 3, "one hunk header and two context rows");
        assert_eq!(rows[0].kind, RowKind::Hunk);
        assert_eq!(rows[0].old_text, "@@ -1,2 +1,2 @@");
        assert_eq!(
            rows[1],
            ReviewRow {
                old_no: Some(1),
                old_text: "same".to_string(),
                new_no: Some(1),
                new_text: "same".to_string(),
                kind: RowKind::Context,
            }
        );
        assert_eq!(rows[2].old_no, Some(2));
        assert_eq!(rows[2].new_no, Some(2));
    }

    #[::core::prelude::v1::test]
    fn added_lines_land_on_the_new_side_only() {
        let rows = rows("@@ -1 +1,2 @@\n context\n+added\n");
        let added = &rows[2];
        assert_eq!(added.kind, RowKind::Add);
        assert_eq!(added.old_no, None);
        assert_eq!(added.old_text, "");
        assert_eq!(added.new_no, Some(2));
        assert_eq!(added.new_text, "added");
        assert_eq!(rows[1].kind, RowKind::Context);
    }

    #[::core::prelude::v1::test]
    fn deleted_lines_land_on_the_old_side_only() {
        let rows = rows("@@ -1,2 +1 @@\n context\n-removed\n");
        let deleted = &rows[2];
        assert_eq!(deleted.kind, RowKind::Delete);
        assert_eq!(deleted.old_no, Some(2));
        assert_eq!(deleted.old_text, "removed");
        assert_eq!(deleted.new_no, None);
        assert_eq!(deleted.new_text, "");
    }

    #[::core::prelude::v1::test]
    fn a_mixed_hunk_keeps_order_and_numbers_and_drops_git_headers() {
        let rows = rows(concat!(
            "diff --git a/x b/x\n",
            "index 111..222 100644\n",
            "--- a/x\n",
            "+++ b/x\n",
            "@@ -1,3 +1,3 @@\n",
            " a\n",
            "-b\n",
            "+B\n",
            " c\n",
        ));
        assert_eq!(rows.len(), 5, "git headers are dropped");
        assert_eq!(
            rows[0],
            ReviewRow {
                old_no: None,
                old_text: "@@ -1,3 +1,3 @@".to_string(),
                new_no: None,
                new_text: String::new(),
                kind: RowKind::Hunk,
            }
        );
        assert_eq!(
            rows[1],
            ReviewRow {
                old_no: Some(1),
                old_text: "a".to_string(),
                new_no: Some(1),
                new_text: "a".to_string(),
                kind: RowKind::Context,
            }
        );
        assert_eq!(
            rows[2],
            ReviewRow {
                old_no: Some(2),
                old_text: "b".to_string(),
                new_no: None,
                new_text: String::new(),
                kind: RowKind::Delete,
            }
        );
        assert_eq!(
            rows[3],
            ReviewRow {
                old_no: None,
                old_text: String::new(),
                new_no: Some(2),
                new_text: "B".to_string(),
                kind: RowKind::Add,
            }
        );
        assert_eq!(
            rows[4],
            ReviewRow {
                old_no: Some(3),
                old_text: "c".to_string(),
                new_no: Some(3),
                new_text: "c".to_string(),
                kind: RowKind::Context,
            }
        );
    }

    #[::core::prelude::v1::test]
    fn tab_headers_use_the_basename_and_real_totals() {
        assert_eq!(file_basename("packages/cli/src/index.ts"), "index.ts");
        assert_eq!(file_basename("index.ts"), "index.ts");

        let list = RepoDiffFileList::parse(&serde_json::json!({
            "repository": {
                "root": "/r", "branch": "main", "head": "abc",
                "detached": false, "unborn": false,
            },
            "scope": "workspace",
            "files": [
                {"path": "a.rs", "old_path": null, "status": "modified",
                 "additions": 3, "deletions": 1, "binary": null},
                {"path": "b.png", "old_path": null, "status": "added",
                 "additions": null, "deletions": null, "binary": true},
            ],
            "total": 2, "truncated": false,
        }))
        .expect("parse");
        assert_eq!(header_label(Some(&list), None, None), "main");
        assert_eq!(
            header_label(Some(&list), Some("abc1234def"), Some("9876543abc")),
            "abc1234 vs 9876543"
        );
        assert_eq!(line_totals(&list.files), Some((3, 1)));
        assert_eq!(scope_label(Some(&list)), "All changes");
    }

    fn one_file_list() -> RepoDiffFileList {
        RepoDiffFileList::parse(&serde_json::json!({
            "repository": {
                "root": "/r", "branch": "main", "head": "abc",
                "detached": false, "unborn": false,
            },
            "scope": "workspace",
            "files": [
                {"path": "lib.rs", "old_path": null, "status": "modified",
                 "additions": 1, "deletions": 0, "binary": null},
            ],
            "total": 1, "truncated": false,
        }))
        .expect("parse")
    }

    fn binary_patch() -> RepoDiffFilePatch {
        RepoDiffFilePatch::parse(&serde_json::json!({
            "repository": {
                "root": "/r", "branch": "main", "head": "abc",
                "detached": false, "unborn": false,
            },
            "scope": "workspace",
            "file": {
                "path": "logo.png", "old_path": null, "status": "added",
                "additions": null, "deletions": null, "binary": true,
            },
            "patch": null,
            "unavailable": "binary",
            "truncated": false,
        }))
        .expect("parse")
    }

    fn text_patch() -> RepoDiffFilePatch {
        RepoDiffFilePatch::parse(&serde_json::json!({
            "repository": {
                "root": "/r", "branch": "main", "head": "abc",
                "detached": false, "unborn": false,
            },
            "scope": "workspace",
            "file": {
                "path": "lib.rs", "old_path": null, "status": "modified",
                "additions": 1, "deletions": 1, "binary": null,
            },
            "patch": "@@ -1,2 +1,2 @@\n-old line\n+new line\n same line\n",
            "unavailable": null,
            "truncated": false,
        }))
        .expect("parse")
    }

    #[::core::prelude::v1::test]
    fn a_narrow_card_switches_the_diff_to_one_unified_column() {
        assert_eq!(DiffLayout::for_width(0.0), DiffLayout::Split);
        assert_eq!(
            DiffLayout::for_width(SPLIT_DIFF_MIN_WIDTH - 1.0),
            DiffLayout::Unified
        );
        assert_eq!(
            DiffLayout::for_width(SPLIT_DIFF_MIN_WIDTH),
            DiffLayout::Split
        );
        assert_eq!(DiffLayout::for_width(1200.0), DiffLayout::Split);
    }

    #[::core::prelude::v1::test]
    fn review_states_unavailable_reasons_map_to_sentences() {
        assert_eq!(patch_unavailable_message(Some("binary")), "Binary file");
        assert_eq!(
            patch_unavailable_message(Some("too_large")),
            "This file is too large to show a diff."
        );
        assert_eq!(
            patch_unavailable_message(Some("unmerged")),
            "This file has unresolved merge conflicts."
        );
        assert_eq!(
            patch_unavailable_message(Some("unsupported")),
            "This file type isn't supported for diffing."
        );
        assert_eq!(patch_unavailable_message(None), "No changes");
    }

    #[::core::prelude::v1::test]
    fn review_states_untracked_and_unknown_counts_have_labels() {
        let untracked = RepoDiffFile {
            path: "sprites.rs".to_string(),
            old_path: None,
            status: RepoDiffStatus::Untracked,
            additions: None,
            deletions: None,
            binary: None,
        };
        assert_eq!(no_counts_label(&untracked), "new file");
        let unknown = RepoDiffFile {
            status: RepoDiffStatus::Unknown,
            ..untracked.clone()
        };
        assert_eq!(no_counts_label(&unknown), "no counts");
        let binary = RepoDiffFile {
            binary: Some(true),
            ..untracked
        };
        assert_eq!(no_counts_label(&binary), "binary");
    }

    crate::orion_test!(
        fn review_states_tab_select_starts_fetch_before_render(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let changes = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                changes.update(app, |v, _cx| v.apply_list(one_file_list()));
            });
            let pane = cx.update(|_window, app| app.new(|cx| ReviewPane::new(changes.clone(), cx)));
            cx.update(|_window, app| {
                pane.update(app, |p, cx| p.select(0, cx));
            });
            cx.update(|_window, app| {
                assert!(
                    changes.read(app).patch_pending(),
                    "selecting a tab starts the patch fetch before any render"
                );
            });
        }
    );

    crate::orion_test!(
        fn review_states_pending_shows_spinner(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let changes = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                changes.update(app, |v, cx| {
                    v.apply_list(one_file_list());
                    v.select_file_now(0, cx);
                });
            });
            let pane = cx.update(|_window, app| app.new(|cx| ReviewPane::new(changes.clone(), cx)));
            cx.draw(
                point(px(0.), px(0.)),
                size(px(1280.), px(800.)),
                |_, _cx| pane.clone().into_any_element(),
            );
            assert!(
                cx.debug_bounds("review-loading").is_some(),
                "a spinner is shown while the patch is pending"
            );
        }
    );

    crate::orion_test!(
        fn review_states_binary_patch_shows_explanation(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let changes = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                changes.update(app, |v, _cx| {
                    v.apply_list(one_file_list());
                    v.apply_patch(binary_patch());
                });
            });
            let pane = cx.update(|_window, app| app.new(|cx| ReviewPane::new(changes.clone(), cx)));
            cx.draw(
                point(px(0.), px(0.)),
                size(px(1280.), px(800.)),
                |_, _cx| pane.clone().into_any_element(),
            );
            assert!(
                cx.debug_bounds("review-unavailable").is_some(),
                "a binary patch explains itself instead of showing a bare dash"
            );
        }
    );

    crate::orion_test!(
        fn review_states_error_shows_retry(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let changes = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                changes.update(app, |v, cx| {
                    v.apply_list(one_file_list());
                    v.select_file_now(0, cx);
                    v.fail_patch("boom".to_string());
                });
            });
            let pane = cx.update(|_window, app| app.new(|cx| ReviewPane::new(changes.clone(), cx)));
            cx.draw(
                point(px(0.), px(0.)),
                size(px(1280.), px(800.)),
                |_, _cx| pane.clone().into_any_element(),
            );
            assert!(
                cx.debug_bounds("review-error").is_some(),
                "the failure is on screen"
            );
            let bounds = cx.debug_bounds("review-retry").expect("the Retry");
            assert!(bounds.size.width > px(0.), "the button has a real hitbox");
            cx.update(|_window, app| {
                pane.update(app, |pane, cx| pane.reanalyze(cx));
                assert_eq!(
                    changes.read(app).patch_error(),
                    None,
                    "Retry cleared the failure"
                );
                assert!(
                    changes.read(app).patch_pending(),
                    "Retry requested a fresh fetch"
                );
            });
        }
    );

    crate::orion_test!(
        fn review_states_narrow_column_draws_one_unified_column(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let changes = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                changes.update(app, |v, _cx| {
                    v.apply_list(one_file_list());
                    v.apply_patch(text_patch());
                });
            });
            let pane = cx.update(|_window, app| app.new(|cx| ReviewPane::new(changes, cx)));
            cx.draw(point(px(0.), px(0.)), size(px(320.), px(800.)), |_, cx| {
                // The real review column at the 320px floor, minus the
                // body padding the card sits inside.
                pane.update(cx, |pane, _| pane.set_available_width(320.0));
                pane.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("review-grid-unified").is_some(),
                "a narrow column draws one gutter and one full-width code cell"
            );

            cx.draw(point(px(0.), px(0.)), size(px(1280.), px(800.)), |_, cx| {
                pane.update(cx, |pane, _| pane.set_available_width(900.0));
                pane.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("review-grid-split").is_some(),
                "a wide column keeps the old/new grid"
            );
        }
    );

    crate::orion_test!(
        fn no_patch_without_a_fetch_does_not_claim_no_changes(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let changes = cx.update(|_window, app| app.new(ChangesView::new));
            let pane = cx.update(|_window, app| app.new(|cx| ReviewPane::new(changes.clone(), cx)));
            let list = one_file_list();
            cx.draw(point(px(0.), px(0.)), size(px(1280.), px(800.)), |_, cx| {
                pane.update(cx, |p, cx| {
                    p.render_body(
                        Some(&list),
                        None,
                        RepoDiffScope::Workspace,
                        PatchLoad {
                            pending: false,
                            error: None,
                        },
                        false,
                        &Theme::current(),
                        cx,
                    )
                    .into_any_element()
                })
            });
            assert!(
                cx.debug_bounds("review-select-file").is_some(),
                "a file with no requested patch asks the reader to select one"
            );
            assert!(
                cx.debug_bounds("review-no-patch").is_none(),
                "the pane never claims 'No changes' without a patch fetch"
            );
        }
    );

    crate::orion_test!(
        fn eight_file_tabs_scroll_inside_the_review_column(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};

            let files = serde_json::json!([
                {"path": "Cargo.lock", "old_path": null, "status": "modified", "additions": 3, "deletions": 1, "binary": null},
                {"path": "Cargo.toml", "old_path": null, "status": "modified", "additions": 5, "deletions": 2, "binary": null},
                {"path": "README.md", "old_path": null, "status": "modified", "additions": 1, "deletions": 0, "binary": null},
                {"path": "build.rs", "old_path": null, "status": "modified", "additions": 7, "deletions": 3, "binary": null},
                {"path": "src/main.rs", "old_path": null, "status": "modified", "additions": 2, "deletions": 1, "binary": null},
                {"path": "src/lib.rs", "old_path": null, "status": "modified", "additions": 9, "deletions": 4, "binary": null},
                {"path": "tests/ui.rs", "old_path": null, "status": "modified", "additions": 6, "deletions": 0, "binary": null},
                {"path": "docs/adr/0001.md", "old_path": null, "status": "modified", "additions": 4, "deletions": 2, "binary": null},
            ]);
            let list = RepoDiffFileList::parse(&serde_json::json!({
                "repository": {
                    "root": "/r", "branch": "main", "head": "abc",
                    "detached": false, "unborn": false,
                },
                "scope": "workspace",
                "files": files,
                "total": 8, "truncated": false,
            }))
            .expect("parse");
            assert_eq!(list.files.len(), 8);

            let cx = cx.add_empty_window();
            let changes = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                changes.update(app, |view, _cx| view.apply_list(list));
            });
            let pane = cx.update(|_window, app| app.new(|cx| ReviewPane::new(changes.clone(), cx)));

            let layout = crate::shell_model::reference_layout(1400.0);
            cx.draw(
                point(px(0.), px(0.)),
                size(px(1400.), px(800.)),
                |_, _cx| {
                    div()
                        .size_full()
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .id("sidebar")
                                .h_full()
                                .w(px(layout.sidebar_w))
                                .min_w(px(0.0))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .id("conversation-column")
                                .h_full()
                                .w(px(layout.conversation_w))
                                .min_w(px(0.0))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .id("review-column")
                                .h_full()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(pane.clone()),
                        )
                },
            );

            let window_width = px(1400.0);
            let pane_bounds = cx.debug_bounds("review-pane").expect("review pane");
            let strip = cx.debug_bounds("review-tabs").expect("tab strip");
            let last_tab = cx.debug_bounds("review-tab").expect("last file tab");
            println!(
                "GEOMETRY window={:?} pane=[{:?}..{:?}] strip=[{:?}..{:?}] last_tab=[{:?}..{:?}]",
                window_width,
                pane_bounds.left(),
                pane_bounds.right(),
                strip.left(),
                strip.right(),
                last_tab.left(),
                last_tab.right(),
            );

            assert!(
                pane_bounds.right() <= window_width,
                "the review pane must stay inside the window"
            );
            assert!(
                last_tab.right() > pane_bounds.right(),
                "eight fixed-width tabs must overflow the pane, not widen it"
            );

            println!(
                "GEOMETRY pane.top={:?} strip.top={:?} strip_width={:?}",
                pane_bounds.top(),
                strip.top(),
                strip.size.width,
            );
            assert!(
                strip.size.width <= pane_bounds.size.width,
                "the tab strip stays inside the column; the TabBar scrolls its own row"
            );
            assert!(
                cx.debug_bounds("scrollbar-overlay").is_none(),
                "the file row overflows through its menu, not a stray scrollbar"
            );

            let narrow_layout = crate::shell_model::reference_layout(1260.0);
            cx.draw(
                point(px(0.), px(0.)),
                size(px(1260.), px(800.)),
                |_, _cx| {
                    div()
                        .size_full()
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .id("sidebar")
                                .h_full()
                                .w(px(narrow_layout.sidebar_w))
                                .min_w(px(0.0))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .id("conversation-column")
                                .h_full()
                                .w(px(narrow_layout.conversation_w))
                                .min_w(px(0.0))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .id("review-column")
                                .h_full()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(pane.clone()),
                        )
                },
            );
            let narrow_window = px(1260.0);
            let narrow_pane = cx
                .debug_bounds("review-pane")
                .expect("review pane when narrow");
            let narrow_strip = cx
                .debug_bounds("review-tabs")
                .expect("tab strip when narrow");
            println!(
                "GEOMETRY narrow window={:?} pane=[{:?}..{:?}] strip=[{:?}..{:?}]",
                narrow_window,
                narrow_pane.left(),
                narrow_pane.right(),
                narrow_strip.left(),
                narrow_strip.right(),
            );
            assert!(
                narrow_pane.right() <= narrow_window,
                "the review pane must stay inside the narrower window"
            );
            assert!(
                narrow_strip.left() >= narrow_pane.left(),
                "the tab strip must start inside the pane when narrow"
            );
        }
    );
}
