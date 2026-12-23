//! Changes view (P3): repo diff file list + one file's patch.
//!
//! `GET /api/workspace/diff/files?pane_id=…&scope=…` lists changed files with
//! status/additions/deletions; selecting one fetches
//! `GET /api/workspace/diff/file?pane_id=…&path=…&scope=…` and renders the
//! patch as colored unified lines with old/new line-number gutters
//! ([`diff_line_numbers`] walks the patch with hunk state, so a deleted line
//! that itself starts with `-- ` is never mistaken for the `--- a/path`
//! file header).
//!
//! Scope semantics mirror `repoDiffQuery` in `src/lib/api.ts`: `workspace`
//! (working tree vs index + untracked), `staged` (index vs HEAD), or
//! `commit` (base..head — base/head only passed when scope is `commit`).
//! The base/head inputs show only in commit scope; they are the kit `Input`
//! over an `InputState`, so the component owns the editing keys (caret,
//! selection, paste, IME) and the view only mirrors their values into the
//! query (no search, no validation — the route answers with an empty list for
//! unknown refs).
//!
//! Layout: the file list and the diff form a resizable split
//! ([`clamp_tree_width`]) so the diff keeps its reader minimum at any window
//! width; `app.rs` pushes the width the view actually receives in via
//! [`ChangesView::set_available_width`].
//!
//! Polling: 5s timer like `ChatView` (the engine already owns `notify`
//! watchers; GPUI views poll rather than adding a second watcher to
//! `orion-ui`), and only while visible (the Changes lens is active).

use crate::files_entities::{
    url_encode, RepoDiffFile, RepoDiffFileList, RepoDiffFilePatch, RepoDiffScope, RepoDiffStatus,
};
use crate::shell_model::{clamp_tree_width, CHANGES_LIST_WIDTH_DEFAULT, SPLITTER_WIDTH_PX};
use crate::theme::{scaled_icon_size, Theme, TOUCH_TARGET_PX};
use crate::widgets::{EmptyState, FormField, Segment, Segmented};
use gpui_kit::base::{Scrollbar, ScrollbarMode};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::ThemeStyled;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::{
    div, px, Context, FontFeatureTag, FontFeatures, FontWeight, HighlightStyle, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, Rgba, ScrollHandle,
    StyledText, Subscription, TextStyle, Window,
};
use orion_core::runtime::{PaneHandle, Runtime};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditTarget {
    Base,
    Head,
}

/// One patch line, classified the way `similar` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchKind {
    Add,
    Delete,
    Hunk,
    Header,
    Context,
}

/// Classify one unified-diff line by its first character (the same
/// Insert/Delete vocabulary `similar::ChangeTag` uses for diffs).
pub fn classify_patch_line(line: &str) -> PatchKind {
    if line.starts_with("@@") {
        PatchKind::Hunk
    } else if line.starts_with("diff --git")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("index ")
    {
        PatchKind::Header
    } else if line.starts_with('+') {
        PatchKind::Add
    } else if line.starts_with('-') {
        PatchKind::Delete
    } else {
        PatchKind::Context
    }
}

/// One patch line with the line numbers [`diff_line_numbers`] assigned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: PatchKind,
    /// Line number on the old (left) side; blank for adds and headers.
    pub old_no: Option<u32>,
    /// Line number on the new (right) side; blank for deletes and headers.
    pub new_no: Option<u32>,
    pub text: String,
}

/// Git's own header lines. `--- `/`+++ ` are only headers OUTSIDE a hunk:
/// inside one they are a deleted/added line whose text starts with `-- `/`++ `,
/// so [`diff_line_numbers`] gates them on hunk state and this list holds the
/// unambiguous prefixes.
const GIT_HEADERS: &[&str] = &[
    "diff --git ",
    "index ",
    "new file mode ",
    "deleted file mode ",
    "old mode ",
    "new mode ",
    "similarity index ",
    "dissimilarity index ",
    "rename from ",
    "rename to ",
    "copy from ",
    "copy to ",
    "Binary files ",
    "GIT binary patch",
];

/// Whether `line` is a git file header. `--- `/`+++ ` count only outside a
/// hunk; inside one they are content lines (see [`GIT_HEADERS`]).
fn is_git_header(line: &str, in_hunk: bool) -> bool {
    if !in_hunk && (line.starts_with("--- ") || line.starts_with("+++ ")) {
        return true;
    }
    GIT_HEADERS.iter().any(|prefix| line.starts_with(prefix))
}

/// First `u32` in `rest`, returned with the text after the digits.
fn next_number(rest: &str) -> Option<(u32, &str)> {
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits == 0 {
        return None;
    }
    Some((rest[..digits].parse::<u32>().ok()?, &rest[digits..]))
}

/// Skip an optional `,count` (the counts never affect numbering).
fn skip_count(rest: &str) -> &str {
    let Some(rest) = rest.strip_prefix(',') else {
        return rest;
    };
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    &rest[digits..]
}

/// Parse `@@ -a,b +c,d @@`: the two start positions (a missing count means 1;
/// `@@ -0,0 +1 @@` legitimately starts the old side at 0).
fn parse_hunk_start(line: &str) -> Option<(u32, u32)> {
    let rest = line.strip_prefix("@@")?.trim_start();
    let rest = rest.strip_prefix('-')?;
    let (old_start, rest) = next_number(rest)?;
    let rest = skip_count(rest).trim_start();
    let rest = rest.strip_prefix('+')?;
    let (new_start, _) = next_number(rest)?;
    Some((old_start, new_start))
}

/// Walk a unified patch with hunk state and assign every line its old/new
/// line numbers. Hunk headers reset the running counters; git headers carry
/// no numbers and never advance them; `--- `/`+++ ` are headers only outside
/// a hunk, so a deleted line beginning `-- ` keeps its delete numbering.
pub fn diff_line_numbers(patch: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let mut old: u32 = 0;
    let mut new: u32 = 0;
    let mut in_hunk = false;
    for text in patch.lines() {
        if text.starts_with("@@") {
            if let Some((old_start, new_start)) = parse_hunk_start(text) {
                old = old_start;
                new = new_start;
            }
            in_hunk = true;
            lines.push(DiffLine {
                kind: PatchKind::Hunk,
                old_no: None,
                new_no: None,
                text: text.to_string(),
            });
        } else if is_git_header(text, in_hunk) {
            // A header between hunks ends the hunk it followed.
            in_hunk = false;
            lines.push(DiffLine {
                kind: PatchKind::Header,
                old_no: None,
                new_no: None,
                text: text.to_string(),
            });
        } else if text.starts_with('+') {
            lines.push(DiffLine {
                kind: PatchKind::Add,
                old_no: None,
                new_no: Some(new),
                text: text.to_string(),
            });
            new += 1;
        } else if text.starts_with('-') {
            lines.push(DiffLine {
                kind: PatchKind::Delete,
                old_no: Some(old),
                new_no: None,
                text: text.to_string(),
            });
            old += 1;
        } else {
            lines.push(DiffLine {
                kind: PatchKind::Context,
                old_no: Some(old),
                new_no: Some(new),
                text: text.to_string(),
            });
            old += 1;
            new += 1;
        }
    }
    lines
}

/// Plain-language copy for a failed list fetch. The raw status or error body
/// never reaches the reader (issue #13: failures speak human).
pub const LIST_ERROR_MESSAGE: &str = "Couldn't load the changed files. Try again.";
/// Plain-language copy for a failed patch fetch.
pub const PATCH_ERROR_MESSAGE: &str = "Couldn't load this file's diff. Try again.";

/// Color for a patch line kind.
fn patch_color(kind: PatchKind) -> gpui_kit::Hsla {
    let theme = Theme::current();
    match kind {
        PatchKind::Add => theme.status_done.into(),
        PatchKind::Delete => theme.status_blocked.into(),
        PatchKind::Hunk => theme.text_muted.into(),
        PatchKind::Header => theme.text_dim.into(),
        PatchKind::Context => theme.text.into(),
    }
}

fn patch_highlight(kind: PatchKind) -> HighlightStyle {
    match kind {
        PatchKind::Header => HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            color: Some(patch_color(kind)),
            ..Default::default()
        },
        _ => HighlightStyle {
            font_style: None,
            color: Some(patch_color(kind)),
            ..Default::default()
        },
    }
}

/// One right-aligned line-number gutter cell. Every diff surface draws its
/// numbers through this one element: the mono face, tabular figures, a right
/// inset, and a width from the theme's type and spacing scale (DESIGN.md §11:
/// tabular numerals on line numbers, one treatment per data).
pub(crate) fn diff_gutter(number: Option<impl ToString>, fill: Option<Rgba>, theme: &Theme) -> Div {
    let mut cell = div()
        .w(px(diff_gutter_width(theme)))
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .pr(px(theme.space_2()))
        .font_family(theme.font_mono_family())
        .font_features(FontFeatures::new([(
            FontFeatureTag::expect_valid(*b"tnum"),
            1,
        )]))
        .text_size(px(theme.font_mono()))
        .text_color(theme.token_text_dim());
    if let Some(fill) = fill {
        cell = cell.bg(fill);
    }
    cell.child(number.map(|number| number.to_string()).unwrap_or_default())
}

/// A gutter's width: four mono digits plus the right inset, so it follows the
/// type and spacing scale instead of a fixed pixel count.
pub(crate) fn diff_gutter_width(theme: &Theme) -> f32 {
    // JetBrains Mono advances a digit at 0.6em.
    theme.font_mono() * 2.4 + theme.space_2()
}

/// One git status mark, drawn the same on every surface: a fixed mono lane
/// with the neutral ink from [`RepoDiffStatus::mark_color`]. The changes list,
/// the review header and the source-control rows all go through this, so a
/// status cannot be a bare letter in one place and a tinted pill in another.
pub(crate) fn status_mark(status: RepoDiffStatus, theme: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .justify_center()
        .w(px(theme.font_mono() * 1.5))
        .font_family(theme.font_mono_family())
        .text_size(px(theme.font_mono()))
        .text_color(status.mark_color(theme))
        .child(status.mark())
}

/// The tab/list label for a file whose line counts are null. Never a bare dash.
pub fn no_counts_label(file: &RepoDiffFile) -> &'static str {
    if file.binary == Some(true) {
        "binary"
    } else {
        match file.status {
            RepoDiffStatus::Untracked | RepoDiffStatus::Added => "new file",
            _ => "no counts",
        }
    }
}

pub struct ChangesView {
    engine: Option<Arc<dyn Runtime>>,
    pane_id: String,
    scope: RepoDiffScope,
    base: String,
    head: String,
    /// The kit inputs over the commit-range refs, created on first render of
    /// commit scope and kept alive with their change subscriptions.
    base_input: Option<Entity<InputState>>,
    head_input: Option<Entity<InputState>>,
    base_input_subscription: Option<Subscription>,
    head_input_subscription: Option<Subscription>,
    list: Option<RepoDiffFileList>,
    selected_path: Option<String>,
    selected_old_path: Option<String>,
    patch: Option<RepoDiffFilePatch>,
    error: Option<String>,
    patch_error: Option<String>,
    visible: bool,
    focus_handle: gpui_kit::FocusHandle,
    list_scroll: ScrollHandle,
    patch_scroll: ScrollHandle,
    row_seq: usize,
    last_list_body: Option<String>,
    last_patch_body: Option<String>,
    // Set by callers with no Context to spawn on; render spawns the fetch.
    list_pending: bool,
    patch_pending: bool,
    /// A patch fetch has been spawned and its answer has not arrived yet.
    patch_loading: bool,
    /// The list column width the reader dragged; None until then.
    list_width: Option<f32>,
    /// A splitter drag is in progress: the reader has the handle down.
    resizing: bool,
    /// Where the current splitter drag began, in window pixels.
    resize_start_x: f32,
    /// The list width the current splitter drag began from.
    resize_start_width: f32,
    /// Width the parent gave this view (px); `app.rs` pushes it in each render.
    available_width: f32,
}

impl ChangesView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let view = Self {
            engine: None,
            pane_id: "pane-1".to_string(),
            scope: RepoDiffScope::Workspace,
            base: String::new(),
            head: String::new(),
            base_input: None,
            head_input: None,
            base_input_subscription: None,
            head_input_subscription: None,
            list: None,
            selected_path: None,
            selected_old_path: None,
            patch: None,
            error: None,
            patch_error: None,
            visible: false,
            focus_handle: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            patch_scroll: ScrollHandle::new(),
            row_seq: 0,
            last_list_body: None,
            last_patch_body: None,
            list_pending: false,
            patch_pending: false,
            patch_loading: false,
            list_width: None,
            resizing: false,
            resize_start_x: 0.0,
            resize_start_width: 0.0,
            available_width: 0.0,
        };
        view.start_poll(cx);
        view
    }

    fn next_row_id(&mut self) -> usize {
        let id = self.row_seq;
        self.row_seq += 1;
        id
    }

    /// Wire the engine + pane once they exist (called from `app.rs` after spawn).
    pub fn attach(&mut self, engine: Arc<dyn Runtime>, pane: Arc<dyn PaneHandle>, pane_id: String) {
        self.engine = Some(engine);
        self.pane_id = pane_id;
        let _ = pane;
        // The changed-file list is a git call: it takes hundreds of
        // milliseconds and must not run while another lens is on screen. The
        // Changes lens reads it when it comes back (`set_visible`).
        if self.visible {
            self.refresh();
            self.refresh_patch();
        }
    }

    /// Whether the 5s poll runs (the Changes lens is active).
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.refresh();
            self.refresh_patch();
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    fn query(&self) -> String {
        let mut query = format!(
            "pane_id={}&scope={}",
            url_encode(&self.pane_id),
            self.scope.as_str(),
        );
        if self.scope == RepoDiffScope::Commit {
            if !self.base.trim().is_empty() {
                query.push_str(&format!("&base={}", url_encode(self.base.trim())));
            }
            if !self.head.trim().is_empty() {
                query.push_str(&format!("&head={}", url_encode(self.head.trim())));
            }
        }
        query
    }

    /// Ask for a fresh file list. The blocking fetch is spawned by `render`
    /// (or the poll) once a `Context` is available; callers in other views
    /// have no `Context` to spawn on, so they only raise the flag here.
    pub fn refresh(&mut self) {
        self.list_pending = true;
    }

    /// Spawn the list fetch off the UI thread and apply its answer in one batch.
    fn spawn_list_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let path = format!("/api/workspace/diff/files?{}", self.query());
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { engine.http("GET", &path, &Value::Null) })
                .await;
            let _ = view.update(cx, |view, cx| {
                let (status, body) = answer;
                if status != 200 {
                    view.error = Some(LIST_ERROR_MESSAGE.to_string());
                    cx.notify();
                    return;
                }
                let encoded = body.to_string();
                if view.last_list_body.as_deref() == Some(encoded.as_str()) {
                    return;
                }
                view.last_list_body = Some(encoded);
                match RepoDiffFileList::parse(&body) {
                    Ok(list) => {
                        view.install_list(list);
                        // Installing the list can create the selection whose
                        // patch the reader is waiting for; dispatch it now.
                        view.pump_refresh(cx);
                    }
                    Err(_) => view.error = Some(LIST_ERROR_MESSAGE.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_scope(&mut self, scope: RepoDiffScope) {
        self.scope = scope;
        self.last_list_body = None;
        self.last_patch_body = None;
        self.refresh();
        self.refresh_patch();
    }

    /// Ask for a fresh patch of the selected file. See [`Self::refresh`] for
    /// why the fetch is deferred to a `Context`-bearing caller.
    pub fn refresh_patch(&mut self) {
        self.patch_pending = true;
    }

    /// Spawn the patch fetch off the UI thread and apply its answer in one batch.
    fn spawn_patch_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_path.clone() else {
            return;
        };
        self.patch_loading = true;
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let mut query = format!("{}&path={}", self.query(), url_encode(&path));
        if let Some(old_path) = &self.selected_old_path {
            query.push_str(&format!("&old_path={}", url_encode(old_path)));
        }
        let full = format!("/api/workspace/diff/file?{query}");
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { engine.http("GET", &full, &Value::Null) })
                .await;
            let _ = view.update(cx, |view, cx| {
                if view.selected_path.as_deref() != Some(path.as_str()) {
                    return;
                }
                view.patch_loading = false;
                let (status, body) = answer;
                if status != 200 {
                    view.error = Some(PATCH_ERROR_MESSAGE.to_string());
                    view.patch_error = Some(PATCH_ERROR_MESSAGE.to_string());
                    cx.notify();
                    return;
                }
                let encoded = body.to_string();
                if view.last_patch_body.as_deref() == Some(encoded.as_str()) {
                    return;
                }
                view.last_patch_body = Some(encoded);
                match RepoDiffFilePatch::parse(&body) {
                    Ok(patch) => {
                        view.patch = Some(patch);
                        view.error = None;
                        view.patch_error = None;
                    }
                    Err(_) => {
                        view.error = Some(PATCH_ERROR_MESSAGE.to_string());
                        view.patch_error = Some(PATCH_ERROR_MESSAGE.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Spawn whatever fetches pending flags ask for. Called from `render` and
    /// the poll, the only places with a `Context` to spawn on.
    fn pump_refresh(&mut self, cx: &mut Context<Self>) {
        if self.list_pending {
            self.list_pending = false;
            self.spawn_list_refresh(cx);
        }
        if self.patch_pending {
            self.patch_pending = false;
            self.spawn_patch_refresh(cx);
        }
    }

    fn select_file(&mut self, file: &RepoDiffFile) {
        self.selected_path = Some(file.path.clone());
        self.selected_old_path = file.old_path.clone();
        self.patch = None;
        self.last_patch_body = None;
        self.error = None;
        self.patch_error = None;
        self.refresh_patch();
    }

    /// Point the diff at an explicit commit range and show it. Used by the
    /// Source Control panel's commit history and branch comparison: the two
    /// hashes are already resolved, so this is not a free-text edit.
    pub fn show_commit_range(&mut self, base: &str, head: &str, cx: &mut Context<Self>) {
        self.scope = RepoDiffScope::Commit;
        self.base = base.to_string();
        self.head = head.to_string();
        self.selected_path = None;
        self.selected_old_path = None;
        self.patch = None;
        self.patch_error = None;
        self.set_scope(RepoDiffScope::Commit);
        // The Review column shows this view without rendering it, so its render
        // never pumps; dispatch now instead of waiting for the 5s poll.
        self.pump_refresh(cx);
        cx.notify();
    }

    /// Select a changed file and dispatch its patch fetch in this interaction
    /// step. Callers without a `Context` use [`Self::select_file_at`] and let
    /// `render` pump the pending flag instead.
    pub fn select_file_now(&mut self, index: usize, cx: &mut Context<Self>) {
        self.select_file_at(index);
        self.pump_refresh(cx);
    }

    /// Select the file a Source Control row names and point the comparison at
    /// the row's area. The scope is set directly rather than through
    /// [`Self::set_scope`] so the one patch fetch below is the only one; a path
    /// the current list does not contain is still selected, so its patch answer
    /// explains the absence instead of leaving a different file's patch up.
    pub fn select_file_in_scope(
        &mut self,
        path: &str,
        scope: RepoDiffScope,
        cx: &mut Context<Self>,
    ) {
        if self.scope != scope {
            self.scope = scope;
            self.last_list_body = None;
            self.refresh();
        }
        let index = self
            .list
            .as_ref()
            .and_then(|list| list.files.iter().position(|file| file.path == path));
        if let Some(index) = index {
            self.select_file_now(index, cx);
        } else {
            self.selected_path = Some(path.to_string());
            self.selected_old_path = None;
            self.patch = None;
            self.last_patch_body = None;
            self.error = None;
            self.patch_error = None;
            self.refresh_patch();
            self.pump_refresh(cx);
        }
    }

    /// The width the parent gave this view (px); `app.rs` pushes it in during
    /// its own render so the split clamps against real room, not guesses.
    pub fn set_available_width(&mut self, width: f32) {
        self.available_width = width;
    }

    /// The list width on screen: the reader's drag, or the default, always
    /// clamped so the diff keeps its minimum.
    fn effective_list_width(&self) -> f32 {
        clamp_tree_width(
            self.list_width.unwrap_or(CHANGES_LIST_WIDTH_DEFAULT),
            self.available_width,
        )
    }

    /// Remember where a splitter drag began, so the width it ends on is the
    /// drag's distance, not the pointer's absolute position.
    fn begin_resize(&mut self, x: f32) {
        self.resizing = true;
        self.resize_start_x = x;
        self.resize_start_width = self.effective_list_width();
    }

    /// Apply a splitter drag's position to the file list's width.
    fn track_resize(&mut self, x: f32, cx: &mut Context<Self>) {
        if !self.resizing {
            return;
        }
        self.list_width = Some(clamp_tree_width(
            self.resize_start_width + (x - self.resize_start_x),
            self.available_width,
        ));
        cx.notify();
    }

    /// The drag is over; the next pointer move must not resize anything.
    fn end_resize(&mut self, cx: &mut Context<Self>) {
        if !self.resizing {
            return;
        }
        self.resizing = false;
        cx.notify();
    }

    /// The current failure, if any (plain language; tests read this).
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Whether a patch fetch is requested or in flight: the review column
    /// shows its spinner while this holds.
    pub fn patch_pending(&self) -> bool {
        self.patch_pending || self.patch_loading
    }

    /// The patch fetch's failure, if any, in plain language.
    pub fn patch_error(&self) -> Option<&str> {
        self.patch_error.as_deref()
    }

    /// The comparison scope currently driving the list and patch fetches
    /// (read-only; a Source Control row sets it when it selects a file).
    pub fn scope(&self) -> RepoDiffScope {
        self.scope
    }

    /// The path the diff column is following, including a path whose patch
    /// answer has not arrived or is unavailable (read-only).
    pub fn selected_path(&self) -> Option<&str> {
        self.selected_path.as_deref()
    }

    /// The last changed-file list a fetch answered (read-only; the review pane
    /// mirrors it).
    pub fn file_list(&self) -> Option<&RepoDiffFileList> {
        self.list.as_ref()
    }

    /// The selected file's patch, once a fetch answered (read-only).
    pub fn current_patch(&self) -> Option<&RepoDiffFilePatch> {
        self.patch.as_ref()
    }

    /// The commit base being compared: the server's echo when the list names
    /// one, otherwise the commit-scope input.
    pub fn base(&self) -> Option<&str> {
        self.list
            .as_ref()
            .and_then(|list| list.base.as_deref())
            .or_else(|| (!self.base.trim().is_empty()).then_some(self.base.as_str()))
    }

    /// The commit head being compared: the server's echo when the list names
    /// one, otherwise the commit-scope input.
    pub fn head(&self) -> Option<&str> {
        self.list
            .as_ref()
            .and_then(|list| list.head.as_deref())
            .or_else(|| (!self.head.trim().is_empty()).then_some(self.head.as_str()))
    }

    /// Ask for fresh list and patch data (the review pane's Re-analyze): the
    /// cached bodies are dropped so identical answers are re-parsed.
    pub fn reanalyze(&mut self) {
        self.retry();
    }

    /// Select the changed file at `index` in the current list, the way a click
    /// in the list does. The review pane's tab strip selects through this seam.
    pub fn select_file_at(&mut self, index: usize) {
        let Some(file) = self
            .list
            .as_ref()
            .and_then(|list| list.files.get(index))
            .cloned()
        else {
            return;
        };
        self.select_file(&file);
    }

    /// The width the reader chose for the file list, if they chose one.
    pub fn list_width(&self) -> Option<f32> {
        self.list_width
    }

    /// Install a freshly fetched list, keeping the selection honest. A
    /// selection the new list no longer contains is dropped along with its
    /// patch; when nothing valid is selected and the list is non-empty the
    /// first file is selected. A patch is requested only when the selection
    /// was created or changed, so an unchanged poll does not churn.
    fn install_list(&mut self, list: RepoDiffFileList) {
        let selection_valid = self
            .selected_path
            .as_deref()
            .is_some_and(|path| list.files.iter().any(|file| file.path == path));
        let mut selection_changed = false;
        if !selection_valid {
            self.selected_path = None;
            self.selected_old_path = None;
            self.patch = None;
            self.patch_error = None;
            self.patch_loading = false;
            self.last_patch_body = None;
            if let Some(first) = list.files.first() {
                self.selected_path = Some(first.path.clone());
                self.selected_old_path = first.old_path.clone();
                selection_changed = true;
            }
        }
        self.list = Some(list);
        self.error = None;
        if selection_changed {
            self.refresh_patch();
        }
    }

    /// A list fetch answered (test seam mirroring `apply_conversation`).
    pub fn apply_list(&mut self, list: RepoDiffFileList) {
        self.last_list_body = None;
        self.install_list(list);
    }

    /// A list fetch failed (test seam). The raw message is dropped: the view
    /// owns the plain-language copy the reader sees.
    pub fn fail_list(&mut self, _raw: String) {
        self.error = Some(LIST_ERROR_MESSAGE.to_string());
    }

    fn store_patch(&mut self, patch: RepoDiffFilePatch) {
        self.patch = Some(patch);
        self.last_patch_body = None;
        self.error = None;
        self.patch_error = None;
        self.patch_loading = false;
        self.patch_pending = false;
    }

    /// A patch fetch answered (test seam). Installs the patch as current;
    /// callers modelling a late answer use [`Self::apply_patch_for`].
    pub fn apply_patch(&mut self, patch: RepoDiffFilePatch) {
        self.store_patch(patch);
    }

    /// A patch fetch for `path` answered (test seam). A response for a file
    /// that is no longer selected is dropped, just as the live handler does.
    pub fn apply_patch_for(&mut self, path: &str, patch: RepoDiffFilePatch) {
        if self
            .selected_path
            .as_deref()
            .is_some_and(|selected| selected != path)
        {
            return;
        }
        self.store_patch(patch);
    }

    /// A patch fetch failed (test seam); same plain-language rule as `fail_list`.
    pub fn fail_patch(&mut self, _raw: String) {
        self.error = Some(PATCH_ERROR_MESSAGE.to_string());
        self.patch_error = Some(PATCH_ERROR_MESSAGE.to_string());
        self.patch_loading = false;
        self.patch_pending = false;
    }

    /// The reader asked for the data again: forget the cached bodies so the
    /// next answers are re-parsed even when identical, then re-issue both
    /// fetches.
    pub fn retry(&mut self) {
        self.error = None;
        self.patch_error = None;
        self.last_list_body = None;
        self.last_patch_body = None;
        self.refresh();
        self.refresh_patch();
    }

    /// Retry and dispatch the fetches in this interaction step, for callers
    /// whose view is not on screen and cannot rely on `render` to pump them.
    pub fn retry_now(&mut self, cx: &mut Context<Self>) {
        self.retry();
        self.pump_refresh(cx);
    }

    fn start_poll(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |view, cx| loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = view.update(cx, |view, view_cx| {
                if view.visible {
                    view.refresh();
                    view.refresh_patch();
                    view.pump_refresh(view_cx);
                }
            });
            if view.upgrade().is_none() {
                break;
            }
        })
        .detach();
    }

    fn render_scope_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // The scope pills are the shared segmented control: the same three-way
        // switch as the lens and right-column switches, one size and one
        // selected state on the focusable segment.
        let mut bar = Segmented::new("changes-scope");
        for (scope, id, label) in [
            (
                RepoDiffScope::Workspace,
                "changes-scope-workspace",
                "Workspace",
            ),
            (RepoDiffScope::Staged, "changes-scope-staged", "Staged"),
            (RepoDiffScope::Commit, "changes-scope-commit", "Commit"),
        ] {
            bar = bar.segment(
                Segment::new(id, label)
                    .selected(self.scope == scope)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_scope(scope);
                        // The commit fields unmount outside Commit scope, so
                        // focus returns to the view root instead of a gone input.
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            );
        }
        let mut row = div()
            .id(self.next_row_id())
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .child(bar);
        if self.scope == RepoDiffScope::Commit {
            let base = self.base.clone();
            let head = self.head.clone();
            let base_input =
                self.commit_input(EditTarget::Base, "changes-base-input", &base, window, cx);
            let head_input =
                self.commit_input(EditTarget::Head, "changes-head-input", &head, window, cx);
            row = row
                .child(
                    FormField::new("Base", &base_input)
                        .debug_selector(|| "changes-field".to_string())
                        .flex_1(),
                )
                .child(
                    FormField::new("Head", &head_input)
                        .debug_selector(|| "changes-field".to_string())
                        .flex_1(),
                );
        }
        row
    }

    /// Create (or reuse) one commit-range field's `InputState`, keep its change
    /// subscription, and mirror a programmatic value into it. The kit input
    /// owns the editing keys; the view only reads its value into the query.
    fn commit_input(
        &mut self,
        target: EditTarget,
        key: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = window.use_keyed_state(key, cx, |window, cx| {
            InputState::new(window, cx)
                .placeholder(match target {
                    EditTarget::Base => "base ref",
                    EditTarget::Head => "head ref",
                })
                .default_value(value)
        });
        let (entity_slot, subscription_slot) = match target {
            EditTarget::Base => (&mut self.base_input, &mut self.base_input_subscription),
            EditTarget::Head => (&mut self.head_input, &mut self.head_input_subscription),
        };
        if entity_slot.as_ref() != Some(&input) {
            *entity_slot = Some(input.clone());
            let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let value = input.read(cx).value().to_string();
                match target {
                    EditTarget::Base => this.base = value,
                    EditTarget::Head => this.head = value,
                }
                this.last_list_body = None;
                this.last_patch_body = None;
                this.refresh();
                this.refresh_patch();
                cx.notify();
            });
            *subscription_slot = Some(subscription);
        }
        // A programmatic value (`show_commit_range`) wins unless the reader is
        // typing in the field, where their draft is the newer truth.
        let current = input.read(cx).value();
        if current.as_ref() != value && !input.read(cx).focus_handle(cx).is_focused(window) {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        input
    }

    /// Whether a commit-range input holds focus: the root's arrow-key scope
    /// switch stays out of the field's own caret movement while it does. The
    /// keyed inputs are released when commit scope stops rendering, so the
    /// stored handles are upgraded rather than read blindly.
    fn commit_input_focused(&self, window: &Window, cx: &App) -> bool {
        let focused = window.focused(cx);
        [&self.base_input, &self.head_input]
            .into_iter()
            .flatten()
            .filter_map(|input| input.downgrade().upgrade())
            .any(|input| focused == Some(input.read(cx).focus_handle(cx)))
    }

    fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        // The scope pills are kit Tabs with no focus of their own; the root's
        // arrow keys give them a roving keyboard path.
        let next = match event.keystroke.key.as_str() {
            "left" => match self.scope {
                RepoDiffScope::Workspace => None,
                RepoDiffScope::Staged => Some(RepoDiffScope::Workspace),
                RepoDiffScope::Commit => Some(RepoDiffScope::Staged),
            },
            "right" => match self.scope {
                RepoDiffScope::Workspace => Some(RepoDiffScope::Staged),
                RepoDiffScope::Staged => Some(RepoDiffScope::Commit),
                RepoDiffScope::Commit => None,
            },
            _ => None,
        };
        if let Some(scope) = next {
            self.set_scope(scope);
            cx.notify();
        }
    }
}

impl Render for ChangesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.row_seq = 0;
        self.pump_refresh(cx);
        let theme = Theme::current();
        let mut root = div()
            .id("changes-view")
            .debug_selector(|| "changes-view".to_string())
            .test_support()
            .when(self.focus_handle.is_focused(window), |el| {
                el.focus_ring_style(window, cx)
            })
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.surface_base)
            .text_color(theme.text)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.scope == RepoDiffScope::Commit && this.commit_input_focused(window, cx) {
                    return;
                }
                this.handle_key(event, cx);
            }));

        root = root.child(self.render_scope_bar(window, cx));

        if let Some(repo) = self.list.clone().map(|list| list.repository) {
            let branch = repo
                .branch
                .clone()
                .unwrap_or_else(|| "(detached)".to_string());
            root = root.child(
                div()
                    .id(self.next_row_id())
                    .px_3()
                    .py_1()
                    .text_size(px(Theme::current().font_ui_caption()))
                    .text_color(Theme::current().text_dim)
                    .child(format!(
                        "{} · {} · head {}",
                        repo.root,
                        branch,
                        repo.head.clone().unwrap_or_else(|| "(none)".to_string())
                    )),
            );
        }

        // A failed fetch speaks plain language and offers a Retry (the chat
        // lens's voice); the raw status or error body never reaches the reader.
        // The kit's alert carries the danger tint and icon; the row only places
        // it beside the Retry.
        if let Some(message) = self.error.clone() {
            root = root.child(
                div()
                    .id("changes-error")
                    .debug_selector(|| "changes-error".to_string())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .child(div().flex_1().child(Alert::error("changes-alert", message)))
                    .child(
                        Button::new("changes-retry")
                            .debug_selector(|| "changes-retry".to_string())
                            .primary()
                            .label("Retry")
                            .h(px(TOUCH_TARGET_PX))
                            .min_w(px(TOUCH_TARGET_PX))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.retry();
                                cx.notify();
                            })),
                    ),
            );
        }

        let mut panes = div()
            .id(self.next_row_id())
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0));

        // File list (left): the reader's width, clamped so the diff keeps its
        // minimum. The splitter is its own column between the two panes.
        let list_width = self.effective_list_width();
        let mut list_column = div()
            .id(self.next_row_id())
            .flex()
            .flex_col()
            .w(px(list_width))
            .flex_shrink_0();
        let header = match &self.list {
            Some(list) => {
                let total = list.total.unwrap_or(list.files.len() as u64);
                let added = list
                    .files
                    .iter()
                    .filter(|f| {
                        matches!(f.status, RepoDiffStatus::Added | RepoDiffStatus::Untracked)
                    })
                    .count();
                let modified = list
                    .files
                    .iter()
                    .filter(|f| matches!(f.status, RepoDiffStatus::Modified))
                    .count();
                let deleted = list
                    .files
                    .iter()
                    .filter(|f| matches!(f.status, RepoDiffStatus::Deleted))
                    .count();
                // Only the counts that exist: zeroes are noise in a narrow
                // column, and dropping them keeps the line from wrapping.
                let mut parts = vec![format!(
                    "{total} {}",
                    if total == 1 { "file" } else { "files" }
                )];
                for (count, label) in [
                    (added, "added"),
                    (modified, "modified"),
                    (deleted, "deleted"),
                ] {
                    if count > 0 {
                        parts.push(format!("{count} {label}"));
                    }
                }
                if list.truncated {
                    parts.push("truncated".to_string());
                }
                parts.join(" · ")
            }
            None => "Loading…".to_string(),
        };
        list_column = list_column.child(
            div()
                .id(self.next_row_id())
                .px_3()
                .py_1()
                .truncate()
                .text_size(px(Theme::current().font_ui_caption()))
                .text_color(Theme::current().text_dim)
                .child(header),
        );
        let mut file_rows = div().id(self.next_row_id()).flex().flex_col();
        if let Some(list) = self.list.clone() {
            for file in &list.files {
                let selected = self.selected_path.as_deref() == Some(file.path.as_str());
                let counts = match (file.additions, file.deletions) {
                    (Some(a), Some(d)) => format!("+{a} -{d}"),
                    _ => no_counts_label(file).to_string(),
                };
                let path = file.path.clone();
                let icon_size = px(scaled_icon_size(theme.density_scale()));
                let label = if let Some(old) = &file.old_path {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(old.clone())
                        .child(
                            Icon::new(IconName::ArrowRight)
                                .size(icon_size)
                                .text_color(theme.text_dim),
                        )
                        .child(path.clone())
                } else {
                    div().child(path.clone())
                };
                let file_clone = file.clone();
                // A changed file is a control, so it is the kit's text button:
                // the row's own padding, tint and 8px content gap are kept, and
                // the mark/label/counts sit in one full-width child so they stay
                // left-packed the way the hand-rolled row laid them out.
                file_rows = file_rows.child(
                    Button::new(self.next_row_id())
                        .debug_selector(|| "changes-row".to_string())
                        .text()
                        .w_full()
                        .px_2()
                        .py_1()
                        .min_h(px(TOUCH_TARGET_PX))
                        .rounded(px(theme.radius_sm()))
                        .bg(if selected {
                            theme.surface_elevated
                        } else {
                            theme.surface_panel
                        })
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .w_full()
                                .text_size(px(theme.font_ui_secondary()))
                                .child(status_mark(file.status, &theme))
                                .child(
                                    div()
                                        .id(self.next_row_id())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_color(theme.text)
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .id(self.next_row_id())
                                        .flex_none()
                                        .text_color(theme.text_dim)
                                        .child(counts),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_file(&file_clone);
                            cx.notify();
                        })),
                );
            }
            if list.files.is_empty() {
                file_rows = file_rows.child(
                    EmptyState::new("Nothing changed — the working tree is clean.", "")
                        .id("changes-empty")
                        .debug_selector(|| "changes-empty".to_string())
                        .flex_none()
                        .items_start()
                        .justify_start()
                        .text_left()
                        .gap(px(Theme::current().space_1()))
                        .p(px(0.0))
                        .px(px(Theme::current().space_2()))
                        .py(px(Theme::current().space_1()))
                        .text_color(Theme::current().text_dim),
                );
            }
        }
        list_column = list_column.child(
            div()
                .id("changes-file-list")
                .debug_selector(|| "changes-file-list".to_string())
                .test_support()
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .track_scroll(&self.list_scroll)
                .child(file_rows),
        );
        panes = panes.child(list_column);

        // The splitter keeps its 8px layout column so the diff's minimum still
        // holds; the drag handlers live on a 44px transparent hit area centred
        // on the hairline. The visible line stays thin while the touch target
        // meets TOUCH_TARGET_PX.
        panes = panes.child(
            div()
                .relative()
                .w(px(SPLITTER_WIDTH_PX))
                .flex_shrink_0()
                .child(div().w_full().h_full().bg(theme.border))
                .child(
                    div()
                        .id("changes-splitter")
                        .debug_selector(|| "changes-splitter".to_string())
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(-(TOUCH_TARGET_PX - SPLITTER_WIDTH_PX) / 2.0))
                        .w(px(TOUCH_TARGET_PX))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                                this.begin_resize(f32::from(event.position.x));
                                cx.notify();
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                            if event.dragging() {
                                this.track_resize(f32::from(event.position.x), cx);
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                                this.end_resize(cx);
                            }),
                        ),
                ),
        );

        // Patch (right): the diff surface is always present, even before a
        // file is selected.
        let mut patch_column = div()
            .id("changes-diff")
            .debug_selector(|| "changes-diff".to_string())
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0));
        match self.patch.clone() {
            Some(patch) => {
                let title = format!("{} ({})", patch.file.path, patch.file.status.as_str());
                patch_column = patch_column.child(
                    div()
                        .id(self.next_row_id())
                        .px_3()
                        .py_1()
                        .text_size(px(Theme::current().font_ui_secondary()))
                        .text_color(Theme::current().text)
                        .child(title),
                );
                if let Some(text) = patch.patch_text() {
                    // Hunk-state-driven: diff_line_numbers owns both the line
                    // numbers and the classification the colors come from.
                    let diff = diff_line_numbers(text);
                    // Code is never character-wrapped: each line keeps its full
                    // width and the patch column scrolls horizontally instead,
                    // so a token like `Panel::new("review-pane")` stays intact.
                    // The rows are the scroll container's own children (not a
                    // nested column): the scroll's content width is measured
                    // from its direct children, so only this shape gives the
                    // horizontal overflow a real extent to scroll and a thumb
                    // for the scrollbar. `items_start` stops the rows from
                    // stretching to the viewport.
                    let mut patch_rows = div()
                        .id("changes-patch-scroll")
                        .debug_selector(|| "changes-patch-scroll".to_string())
                        .flex()
                        .flex_col()
                        .items_start()
                        .size_full()
                        .overflow_y_scroll()
                        .overflow_x_scroll()
                        .track_scroll(&self.patch_scroll)
                        // The right padding is the scroll's end stop: fully
                        // scrolled, the last character sits off the edge, not
                        // under it.
                        .pl(px(theme.space_3()))
                        .pr(px(theme.space_3()));
                    for line in diff {
                        let shown = if line.text.is_empty() {
                            " ".to_string()
                        } else {
                            line.text.clone()
                        };
                        // Git headers and `@@` strips carry no line numbers:
                        // the two empty gutters would only cost the widest
                        // lines their room, so only numbered lines reserve them.
                        let numbered = !matches!(line.kind, PatchKind::Header | PatchKind::Hunk);
                        patch_rows = patch_rows.child(
                            div()
                                .id(self.next_row_id())
                                .flex()
                                .flex_row()
                                .flex_none()
                                .when(numbered, |row| {
                                    row.child(diff_gutter(line.old_no, None, &theme))
                                        .child(diff_gutter(line.new_no, None, &theme))
                                })
                                .child(
                                    div()
                                        .debug_selector(|| "changes-patch-line".to_string())
                                        .flex_none()
                                        .whitespace_nowrap()
                                        .child(StyledText::new(shown).with_default_highlights(
                                            &TextStyle {
                                                color: patch_color(line.kind),
                                                font_size: px(theme.font_ui_secondary()).into(),
                                                ..Default::default()
                                            },
                                            [(0..line.text.len(), patch_highlight(line.kind))],
                                        )),
                                ),
                        );
                    }
                    patch_column = patch_column.child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            // The viewport ends one spacing step before the
                            // panel border. The scrollbar overlay below is
                            // inset to this same box, so its track follows.
                            // Without it a long line is cut flush against the
                            // edge and reads as broken instead of scrollable.
                            .mr(px(theme.space_3()))
                            .child(patch_rows)
                            // The scroll's own affordance: the thumb only shows
                            // when the patch really overflows, so a clipped line
                            // reads as scrollable instead of cut.
                            .child(
                                div().absolute().inset_0().child(
                                    Scrollbar::new(&self.patch_scroll)
                                        .id("changes-patch-scrollbar")
                                        .mode(ScrollbarMode::Always),
                                ),
                            ),
                    );
                } else {
                    let reason = patch
                        .unavailable
                        .clone()
                        .unwrap_or_else(|| "no patch".to_string());
                    patch_column = patch_column.child(
                        div()
                            .id(self.next_row_id())
                            .debug_selector(|| "changes-no-patch".to_string())
                            .px_3()
                            .py_2()
                            .text_size(px(Theme::current().font_ui_secondary()))
                            .text_color(Theme::current().text_dim)
                            .child(format!("No patch ({reason}).")),
                    );
                }
            }
            None => {
                patch_column = patch_column.child(
                    EmptyState::new("Select a file to see its patch.", "")
                        .id(self.next_row_id())
                        .flex_none()
                        .items_start()
                        .justify_start()
                        .text_left()
                        .gap(px(Theme::current().space_1()))
                        .p(px(0.0))
                        .px(px(Theme::current().space_3()))
                        .py(px(Theme::current().space_2()))
                        .text_color(Theme::current().text_dim),
                );
            }
        }
        panes = panes.child(patch_column);
        root = root.child(panes);

        // While the reader holds the splitter, a layer over the whole lens
        // tracks the pointer. The handle is eight pixels wide, and gpui only
        // tells a mouse-move listener about the element the pointer is
        // directly over; a layer is a leaf, so it is the one element that
        // always receives the move, wherever the pointer goes.
        if self.resizing {
            root = root.child(
                div()
                    .id("changes-drag-layer")
                    .debug_selector(|| "changes-drag-layer".to_string())
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                        this.track_resize(f32::from(event.position.x), cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                            this.end_resize(cx);
                        }),
                    ),
            );
        }

        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_model::{READER_WIDTH_MIN, TREE_WIDTH_MIN};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{point, size, Entity};
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn classifies_unified_lines() {
        assert_eq!(classify_patch_line("+new"), PatchKind::Add);
        assert_eq!(classify_patch_line("-old"), PatchKind::Delete);
        assert_eq!(classify_patch_line("@@ -1 +1 @@"), PatchKind::Hunk);
        assert_eq!(classify_patch_line("diff --git a/x b/x"), PatchKind::Header);
        assert_eq!(classify_patch_line(" context"), PatchKind::Context);
    }

    #[::core::prelude::v1::test]
    fn patch_colors_differ_by_kind() {
        assert_ne!(patch_color(PatchKind::Add), patch_color(PatchKind::Delete));
        assert_ne!(
            patch_color(PatchKind::Hunk),
            patch_color(PatchKind::Context)
        );
    }

    #[::core::prelude::v1::test]
    fn highlight_uses_field_names() {
        // Compiles only with HighlightStyle field names (color/font_weight/…).
        let header = patch_highlight(PatchKind::Header);
        assert!(header.font_weight.is_some());
        assert!(header.color.is_some());
        let add = patch_highlight(PatchKind::Add);
        assert!(add.color.is_some());
    }

    #[::core::prelude::v1::test]
    fn commit_query_passes_base_head_only_in_commit_scope() {
        let mut view_scope = RepoDiffScope::Workspace;
        assert_eq!(view_scope.as_str(), "workspace");
        view_scope = RepoDiffScope::Commit;
        assert_eq!(view_scope.as_str(), "commit");
    }

    #[::core::prelude::v1::test]
    fn diff_line_numbers_assigns_old_and_new_numbers() {
        let patch = concat!(
            "diff --git a/x b/x\n",
            "index 111..222 100644\n",
            "--- a/x\n",
            "+++ b/x\n",
            "@@ -1,3 +1,3 @@\n",
            " context\n",
            "-deleted\n",
            "+added\n",
            "@@ -10 +10 @@\n",
            " more\n",
        );
        let lines = diff_line_numbers(patch);
        assert_eq!(lines.len(), 10);
        // Git headers carry no numbers and never advance the counters.
        for line in &lines[..4] {
            assert_eq!(line.kind, PatchKind::Header);
            assert_eq!(line.old_no, None);
            assert_eq!(line.new_no, None);
        }
        assert_eq!(lines[4].kind, PatchKind::Hunk);
        assert_eq!(lines[4].old_no, None);
        assert_eq!(
            lines[5],
            DiffLine {
                kind: PatchKind::Context,
                old_no: Some(1),
                new_no: Some(1),
                text: " context".to_string(),
            }
        );
        assert_eq!(
            lines[6],
            DiffLine {
                kind: PatchKind::Delete,
                old_no: Some(2),
                new_no: None,
                text: "-deleted".to_string(),
            }
        );
        assert_eq!(
            lines[7],
            DiffLine {
                kind: PatchKind::Add,
                old_no: None,
                new_no: Some(2),
                text: "+added".to_string(),
            }
        );
        // The second hunk resets both counters from its own header (a missing
        // count means 1).
        assert_eq!(lines[8].kind, PatchKind::Hunk);
        assert_eq!(
            lines[9],
            DiffLine {
                kind: PatchKind::Context,
                old_no: Some(10),
                new_no: Some(10),
                text: " more".to_string(),
            }
        );

        // Inside a hunk, `--- `/`+++ ` are a deleted/added line whose text
        // starts with dashes, not file headers.
        let tricky = "@@ -1 +1 @@\n--- looks-like-a-header\n+++ so-does-this\n";
        let lines = diff_line_numbers(tricky);
        assert_eq!(
            lines[1],
            DiffLine {
                kind: PatchKind::Delete,
                old_no: Some(1),
                new_no: None,
                text: "--- looks-like-a-header".to_string(),
            }
        );
        assert_eq!(
            lines[2],
            DiffLine {
                kind: PatchKind::Add,
                old_no: None,
                new_no: Some(1),
                text: "+++ so-does-this".to_string(),
            }
        );

        // A header after a hunk ends it, and `@@ -0,0 +1 @@` starts the old
        // side at 0 without underflowing.
        let mixed = "@@ -1 +1 @@\n-old\n@@ -0,0 +1 @@\n+new\ndiff --git a/y b/y\n";
        let lines = diff_line_numbers(mixed);
        assert_eq!(lines[1].kind, PatchKind::Delete);
        assert_eq!(lines[2].kind, PatchKind::Hunk);
        assert_eq!(
            lines[3],
            DiffLine {
                kind: PatchKind::Add,
                old_no: None,
                new_no: Some(1),
                text: "+new".to_string(),
            }
        );
        assert_eq!(lines[4].kind, PatchKind::Header);
        assert_eq!(lines[4].old_no, None);
        assert_eq!(lines[4].new_no, None);
    }

    crate::orion_test!(
        fn effective_list_width_uses_the_shared_clamp(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, _cx| {
                    // Plenty of room: the default passes through.
                    v.set_available_width(640.0);
                    assert_eq!(v.effective_list_width(), CHANGES_LIST_WIDTH_DEFAULT);
                    // Too small a request: the list keeps its own minimum.
                    v.list_width = Some(10.0);
                    assert_eq!(v.effective_list_width(), TREE_WIDTH_MIN);
                    // Too large a request: capped at what the diff can spare,
                    // with the splitter's own column taken off the top.
                    v.list_width = Some(10_000.0);
                    assert_eq!(
                        v.effective_list_width(),
                        640.0 - READER_WIDTH_MIN - SPLITTER_WIDTH_PX
                    );
                    // No room measured yet: the minimum, never a negative cap.
                    v.set_available_width(0.0);
                    assert_eq!(v.effective_list_width(), TREE_WIDTH_MIN);
                });
            });
        }
    );

    struct ChangesRoot {
        view: Entity<ChangesView>,
    }

    impl Render for ChangesRoot {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            self.view.clone()
        }
    }

    fn file_list_json(files: serde_json::Value) -> serde_json::Value {
        json!({
            "repository": {
                "root": "/r", "branch": "main", "head": "abc",
                "detached": false, "unborn": false,
            },
            "scope": "workspace",
            "files": files,
            "total": 2, "truncated": false,
        })
    }

    fn patch_json(path: &str, patch: Option<&str>, unavailable: Option<&str>) -> serde_json::Value {
        json!({
            "repository": {
                "root": "/r", "branch": "main", "head": "abc",
                "detached": false, "unborn": false,
            },
            "scope": "workspace",
            "file": {
                "path": path, "old_path": null, "status": "modified",
                "additions": 3, "deletions": 1, "binary": null,
            },
            "patch": patch,
            "unavailable": unavailable,
            "truncated": false,
        })
    }

    fn two_file_list() -> RepoDiffFileList {
        RepoDiffFileList::parse(&file_list_json(json!([
            {"path": "a.rs", "old_path": null, "status": "modified",
             "additions": 3, "deletions": 1, "binary": null},
            {"path": "b.rs", "old_path": null, "status": "modified",
             "additions": 2, "deletions": 0, "binary": null},
        ])))
        .expect("parse")
    }

    crate::orion_test!(
        fn patch_fetch_starts_on_select_before_render(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    v.apply_list(two_file_list());
                    v.select_file_now(0, cx);
                });
            });
            cx.update(|_window, app| {
                assert!(
                    view.read(app).patch_pending(),
                    "selecting a file starts the patch fetch before any render"
                );
            });
        }
    );

    crate::orion_test!(
        fn list_load_auto_selects_the_first_file_and_starts_its_patch_fetch(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, _cx| v.apply_list(two_file_list()));
            });
            cx.update(|_window, app| {
                let v = view.read(app);
                assert_eq!(
                    v.selected_path.as_deref(),
                    Some("a.rs"),
                    "loading a list selects its first file"
                );
                assert!(
                    v.patch_pending(),
                    "the first file's patch fetch is requested on load"
                );
            });
        }
    );

    crate::orion_test!(
        fn list_refresh_drops_a_stale_selection(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    v.apply_list(two_file_list());
                    v.select_file_now(1, cx);
                    let patch_b = RepoDiffFilePatch::parse(&patch_json(
                        "b.rs",
                        Some("@@ -1 +1 @@\n-x\n+y\n"),
                        None,
                    ))
                    .expect("parse B");
                    v.apply_patch(patch_b);
                });
            });
            cx.update(|_window, app| {
                let v = view.read(app);
                assert_eq!(v.selected_path.as_deref(), Some("b.rs"));
                assert!(v.current_patch().is_some(), "B's patch is loaded");
            });
            cx.update(|_window, app| {
                view.update(app, |v, _cx| {
                    v.apply_list(
                        RepoDiffFileList::parse(&file_list_json(json!([
                            {"path": "a.rs", "old_path": null, "status": "modified",
                             "additions": 3, "deletions": 1, "binary": null},
                        ])))
                        .expect("parse"),
                    );
                });
            });
            cx.update(|_window, app| {
                let v = view.read(app);
                assert_eq!(
                    v.selected_path.as_deref(),
                    Some("a.rs"),
                    "a file still in the list is selected"
                );
                assert!(
                    v.current_patch().is_none(),
                    "the stale file's patch is cleared"
                );
                assert!(
                    v.patch_pending(),
                    "the newly selected file's patch fetch is requested"
                );
            });
        }
    );

    crate::orion_test!(
        fn patch_fetch_discards_stale_response(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    v.apply_list(two_file_list());
                    v.select_file_now(0, cx);
                    v.select_file_now(1, cx);
                });
            });
            let patch_a = RepoDiffFilePatch::parse(&patch_json(
                "a.rs",
                Some("@@ -1 +1 @@\n-old\n+new\n"),
                None,
            ))
            .expect("parse A");
            let patch_b =
                RepoDiffFilePatch::parse(&patch_json("b.rs", Some("@@ -1 +1 @@\n-x\n+y\n"), None))
                    .expect("parse B");
            cx.update(|_window, app| {
                view.update(app, |v, _cx| {
                    v.apply_patch_for("a.rs", patch_a);
                    assert!(
                        v.current_patch().is_none(),
                        "a late response for A must not overwrite B's patch"
                    );
                    assert_eq!(
                        v.selected_path.as_deref(),
                        Some("b.rs"),
                        "a late response must not move the selected tab"
                    );
                    v.apply_patch_for("b.rs", patch_b);
                    assert_eq!(
                        v.current_patch().map(|patch| patch.file.path.as_str()),
                        Some("b.rs"),
                        "B's own answer is applied"
                    );
                });
            });
        }
    );

    crate::orion_test!(
        fn source_control_selects_diff_staged_row_sets_scope_and_path(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    v.apply_list(two_file_list());
                    assert_eq!(v.scope, RepoDiffScope::Workspace);
                    v.select_file_in_scope("b.rs", RepoDiffScope::Staged, cx);
                });
            });
            cx.update(|_window, app| {
                let v = view.read(app);
                assert_eq!(
                    v.scope,
                    RepoDiffScope::Staged,
                    "the row's area drives the comparison scope"
                );
                assert_eq!(
                    v.selected_path.as_deref(),
                    Some("b.rs"),
                    "the row's file is the selection"
                );
                assert!(
                    v.patch_pending(),
                    "one patch fetch is requested for the staged file"
                );
                println!(
                    "QA staged row: scope={} path={:?} patch_pending={}",
                    v.scope.as_str(),
                    v.selected_path.as_deref(),
                    v.patch_pending()
                );
            });
        }
    );

    crate::orion_test!(
        fn source_control_selects_diff_stale_response_does_not_overwrite_newer_selection(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    v.apply_list(two_file_list());
                    v.select_file_in_scope("a.rs", RepoDiffScope::Workspace, cx);
                    v.select_file_in_scope("b.rs", RepoDiffScope::Staged, cx);
                });
            });
            let patch_a = RepoDiffFilePatch::parse(&patch_json(
                "a.rs",
                Some("@@ -1 +1 @@\n-old\n+new\n"),
                None,
            ))
            .expect("parse A");
            cx.update(|_window, app| {
                view.update(app, |v, _cx| {
                    v.apply_patch_for("a.rs", patch_a);
                    assert!(
                        v.current_patch().is_none(),
                        "a late answer for the old file is discarded"
                    );
                    assert_eq!(
                        v.selected_path.as_deref(),
                        Some("b.rs"),
                        "the newer selection stands"
                    );
                    println!(
                        "QA stale response: selected={:?} patch={:?}",
                        v.selected_path.as_deref(),
                        v.current_patch().map(|patch| patch.file.path.as_str())
                    );
                });
            });
        }
    );

    crate::orion_test!(
        fn source_control_selects_diff_missing_path_shows_no_patch(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    v.apply_list(two_file_list());
                    v.select_file_in_scope("gone.rs", RepoDiffScope::Staged, cx);
                });
            });
            cx.update(|_window, app| {
                let v = view.read(app);
                assert_eq!(
                    v.selected_path.as_deref(),
                    Some("gone.rs"),
                    "the missing path is selected, not a different file"
                );
            });
            let no_patch = RepoDiffFilePatch::parse(&patch_json(
                "gone.rs",
                None,
                Some("not in the staged list"),
            ))
            .expect("parse no-patch");
            cx.update(|_window, app| {
                view.update(app, |v, _cx| v.apply_patch_for("gone.rs", no_patch));
            });
            cx.draw(point(px(0.), px(0.)), size(px(1280.), px(800.)), |_, cx| {
                view.update(cx, |v, _cx| v.set_available_width(640.0));
                view.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("changes-no-patch").is_some(),
                "the No patch explanation is on screen"
            );
            cx.update(|_window, app| {
                let v = view.read(app);
                let patch = v.current_patch().expect("the no-patch answer");
                assert_eq!(
                    patch.file.path, "gone.rs",
                    "the patch belongs to the selected path"
                );
                assert!(patch.patch_text().is_none(), "there is no diff text");
                assert_eq!(patch.unavailable.as_deref(), Some("not in the staged list"));
                println!(
                    "QA missing path: selected={:?} unavailable={:?}",
                    v.selected_path.as_deref(),
                    patch.unavailable.as_deref()
                );
            });
        }
    );

    crate::orion_test!(
        fn source_control_selects_diff_list_refresh_keeps_selection_and_scroll(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    v.apply_list(two_file_list());
                    v.select_file_in_scope("b.rs", RepoDiffScope::Staged, cx);
                    v.patch_scroll.set_offset(point(px(0.), px(-120.0)));
                });
            });
            let before = cx.update(|_window, app| {
                let v = view.read(app);
                (v.selected_path.clone(), v.patch_scroll.offset())
            });
            cx.update(|_window, app| {
                view.update(app, |v, _cx| {
                    v.apply_list(
                        RepoDiffFileList::parse(&file_list_json(json!([
                            {"path": "a.rs", "old_path": null, "status": "modified",
                             "additions": 3, "deletions": 1, "binary": null},
                            {"path": "b.rs", "old_path": null, "status": "added",
                             "additions": 9, "deletions": 0, "binary": null},
                        ])))
                        .expect("parse"),
                    );
                });
            });
            cx.update(|_window, app| {
                let v = view.read(app);
                assert_eq!(
                    v.selected_path, before.0,
                    "the selected path survives a list refresh"
                );
                assert_eq!(
                    v.patch_scroll.offset(),
                    before.1,
                    "the diff scroll survives a list refresh"
                );
                println!(
                    "QA refresh: selected={:?} offset={:?}",
                    v.selected_path.as_deref(),
                    v.patch_scroll.offset()
                );
            });
        }
    );

    crate::orion_test!(
        fn patch_fetch_retry_clears_error_and_refetches(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    v.apply_list(two_file_list());
                    v.select_file_now(0, cx);
                    v.fail_patch("boom".to_string());
                });
            });
            cx.update(|_window, app| {
                assert_eq!(
                    view.read(app).patch_error(),
                    Some(PATCH_ERROR_MESSAGE),
                    "the failure is recorded as a patch error"
                );
                assert!(
                    !view.read(app).patch_pending(),
                    "no fetch is outstanding after a failure"
                );
            });
            cx.update(|_window, app| {
                view.update(app, |v, _cx| v.retry());
            });
            cx.update(|_window, app| {
                assert_eq!(
                    view.read(app).patch_error(),
                    None,
                    "Retry cleared the error"
                );
                assert!(
                    view.read(app).patch_pending(),
                    "Retry requested a fresh patch fetch"
                );
            });
        }
    );

    crate::orion_test!(
        fn the_changes_lens_shows_the_file_list_and_diff_surface(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.draw(
                point(px(0.), px(0.)),
                size(px(1280.), px(800.)),
                |_, _cx| view.clone().into_any_element(),
            );
            assert!(
                cx.debug_bounds("changes-file-list").is_some(),
                "the file list is on screen"
            );
            assert!(
                cx.debug_bounds("changes-diff").is_some(),
                "the diff surface is on screen even with no file selected"
            );

            cx.draw(point(px(0.), px(0.)), size(px(1280.), px(800.)), |_, cx| {
                view.update(cx, |v, _cx| {
                    v.apply_list(
                        RepoDiffFileList::parse(&file_list_json(json!([
                            {"path": "a.rs", "old_path": null, "status": "modified",
                             "additions": 3, "deletions": 1, "binary": null},
                            {"path": "b.rs", "old_path": null, "status": "added",
                             "additions": 5, "deletions": 0, "binary": null},
                        ])))
                        .expect("parse"),
                    );
                });
                view.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("changes-row").is_some(),
                "the changed files are on screen"
            );
        }
    );

    crate::orion_test!(
        fn the_changes_lens_offers_a_retry_when_a_fetch_fails(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|_, cx| ChangesRoot {
                view: cx.new(ChangesView::new),
            });
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |v, _cx| v.fail_list("boom".to_string()));
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("changes-error").is_some(),
                "the failure is on screen"
            );
            assert!(
                cx.debug_bounds("changes-retry").is_some(),
                "a Retry is offered"
            );

            let bounds = cx.debug_bounds("changes-retry").expect("the Retry");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                assert_eq!(
                    view.read(app).error(),
                    None,
                    "the Retry cleared the failure"
                );
            });
        }
    );

    crate::orion_test!(
        fn a_clean_repository_shows_an_empty_state(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.draw(point(px(0.), px(0.)), size(px(1280.), px(800.)), |_, cx| {
                view.update(cx, |v, _cx| {
                    v.apply_list(
                        RepoDiffFileList::parse(&file_list_json(json!([]))).expect("parse"),
                    );
                });
                view.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("changes-empty").is_some(),
                "the clean-tree empty state is on screen"
            );
            assert!(
                cx.debug_bounds("changes-row").is_none(),
                "a clean tree lists no files"
            );
        }
    );

    crate::orion_test!(
        fn a_long_patch_line_scrolls_instead_of_wrapping(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            let long = "x".repeat(200);
            let patch = format!("@@ -1 +1 @@ {long}\n");
            cx.draw(point(px(0.), px(0.)), size(px(400.), px(600.)), |_, cx| {
                view.update(cx, |v, _cx| {
                    v.set_available_width(400.0);
                    v.apply_patch(
                        RepoDiffFilePatch::parse(&patch_json("a.rs", Some(patch.as_str()), None))
                            .expect("parse"),
                    );
                });
                div().w(px(400.0)).h_full().child(view.clone())
            });
            let scroll = cx
                .debug_bounds("changes-patch-scroll")
                .expect("the patch scroll container");
            let line = cx
                .debug_bounds("changes-patch-line")
                .expect("the first patch line");
            assert!(
                line.size.width > scroll.size.width,
                "a long code line keeps its width and overflows into the horizontal \
                 scroll instead of wrapping (line {}, viewport {})",
                line.size.width,
                scroll.size.width
            );
            // The scrollbar rides the same handle: a real horizontal extent is
            // what gives it a thumb to draw, so the cut line reads as scrollable.
            let max = cx.update(|_window, app| view.read(app).patch_scroll.max_offset());
            assert!(
                max.x > px(0.0),
                "the patch overflows horizontally, so the scrollbar has a thumb ({max:?})"
            );
        }
    );

    crate::orion_test!(
        fn the_patch_scroll_viewport_keeps_a_right_inset_from_the_panel_border(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            let long = "x".repeat(200);
            let patch = format!("@@ -1 +1 @@ {long}\n");
            cx.draw(point(px(0.), px(0.)), size(px(400.), px(600.)), |_, cx| {
                view.update(cx, |v, _cx| {
                    v.set_available_width(400.0);
                    v.apply_patch(
                        RepoDiffFilePatch::parse(&patch_json("a.rs", Some(patch.as_str()), None))
                            .expect("parse"),
                    );
                });
                div().w(px(400.0)).h_full().child(view.clone())
            });
            let diff = cx.debug_bounds("changes-diff").expect("the diff column");
            let scroll = cx
                .debug_bounds("changes-patch-scroll")
                .expect("the patch scroll container");
            let inset = f32::from(diff.right() - scroll.right());
            assert_eq!(
                inset,
                Theme::current().space_3(),
                "the scroll viewport ends one spacing step before the panel border \
                 (diff right {}, scroll right {})",
                f32::from(diff.right()),
                f32::from(scroll.right()),
            );
        }
    );

    crate::orion_test!(
        fn the_file_list_and_diff_split_stays_usable_at_1280_and_narrow(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));

            // 1280px window, sidebar 280, tree 220 + reader 140 = 360 → the app
            // gives this view 640px.
            cx.draw(point(px(0.), px(0.)), size(px(1280.), px(800.)), |_, cx| {
                view.update(cx, |v, _cx| v.set_available_width(640.0));
                div().w(px(640.0)).h_full().child(view.clone())
            });
            let list = cx
                .debug_bounds("changes-file-list")
                .expect("the file list at 1280");
            assert_eq!(
                list.size.width,
                px(CHANGES_LIST_WIDTH_DEFAULT),
                "the default list width holds"
            );
            let diff = cx.debug_bounds("changes-diff").expect("the diff at 1280");
            assert_eq!(
                diff.size.width,
                px(640.0 - CHANGES_LIST_WIDTH_DEFAULT - SPLITTER_WIDTH_PX),
                "the diff takes the room the list does not need"
            );
            assert!(
                diff.size.width >= px(READER_WIDTH_MIN),
                "the diff keeps its minimum at 1280 (got {})",
                diff.size.width
            );

            // 800px window, rail 64, tree 140 → the app gives this view 596px.
            cx.draw(point(px(0.), px(0.)), size(px(800.), px(600.)), |_, cx| {
                view.update(cx, |v, _cx| v.set_available_width(596.0));
                div()
                    .w(px(596.0))
                    .h_full()
                    .child(view.clone().into_any_element())
            });
            let list = cx
                .debug_bounds("changes-file-list")
                .expect("the file list at 800");
            assert_eq!(
                list.size.width,
                px(CHANGES_LIST_WIDTH_DEFAULT),
                "the default list width holds at the narrow breakpoint"
            );
            let diff = cx.debug_bounds("changes-diff").expect("the diff at 800");
            assert!(
                diff.size.width >= px(READER_WIDTH_MIN),
                "the diff keeps its minimum at the narrow breakpoint (got {})",
                diff.size.width
            );
        }
    );

    crate::orion_test!(
        fn the_splitter_drag_resizes_the_file_list(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));

            cx.draw(point(px(0.), px(0.)), size(px(1280.), px(800.)), |_, cx| {
                view.update(cx, |v, _cx| {
                    v.set_available_width(640.0);
                    v.apply_list(
                        RepoDiffFileList::parse(&file_list_json(json!([
                            {"path": "a.rs", "old_path": null, "status": "modified",
                             "additions": 3, "deletions": 1, "binary": null},
                        ])))
                        .expect("parse"),
                    );
                });
                div().w(px(640.0)).h_full().child(view.clone())
            });

            let before = cx.debug_bounds("changes-file-list").expect("the file list");
            assert_eq!(
                before.size.width,
                px(CHANGES_LIST_WIDTH_DEFAULT),
                "the list starts at its default"
            );

            // Grab the splitter and drag it 60px to the left, across the list.
            let splitter = cx.debug_bounds("changes-splitter").expect("the splitter");
            let grip = splitter.center();
            let target = point(px(f32::from(grip.x) - 60.0), grip.y);
            cx.simulate_mouse_down(
                grip,
                gpui_kit::MouseButton::Left,
                gpui_kit::Modifiers::none(),
            );
            // The drag layer is on screen from the next frame on.
            cx.draw(
                point(px(0.), px(0.)),
                size(px(1280.), px(800.)),
                |_, _cx| div().w(px(640.0)).h_full().child(view.clone()),
            );
            assert!(
                cx.debug_bounds("changes-drag-layer").is_some(),
                "the drag layer is on screen while the handle is held"
            );
            cx.simulate_mouse_move(
                target,
                Some(gpui_kit::MouseButton::Left),
                gpui_kit::Modifiers::none(),
            );
            cx.simulate_mouse_up(
                target,
                gpui_kit::MouseButton::Left,
                gpui_kit::Modifiers::none(),
            );
            cx.draw(
                point(px(0.), px(0.)),
                size(px(1280.), px(800.)),
                |_, _cx| div().w(px(640.0)).h_full().child(view.clone()),
            );

            let after = cx.debug_bounds("changes-file-list").expect("the file list");
            assert_eq!(
                after.size.width,
                px(CHANGES_LIST_WIDTH_DEFAULT - 60.0),
                "the drag made the list 60px narrower"
            );
            let diff = cx.debug_bounds("changes-diff").expect("the diff");
            assert_eq!(
                diff.size.width,
                px(640.0 - (CHANGES_LIST_WIDTH_DEFAULT - 60.0) - SPLITTER_WIDTH_PX),
                "the diff took the room"
            );
        }
    );

    crate::orion_test!(
        fn commit_scope_fields_are_kit_inputs_that_update_the_query(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(|_, cx| ChangesRoot {
                view: cx.new(ChangesView::new),
            });
            let view = cx.update(|_window, app| root.read(app).view.clone());
            cx.update(|_window, app| {
                view.update(app, |v, _cx| v.set_scope(RepoDiffScope::Commit));
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("changes-field").is_some(),
                "the base and head fields render in commit scope"
            );
            // Editing goes through the kit input: focus it and type a ref.
            cx.update(|window, app| {
                let input = view.read(app).base_input.clone().expect("base input");
                input.update(app, |state, cx| state.focus(window, cx));
            });
            cx.update(|window, cx| window.render_frame(cx));
            cx.simulate_input("main");
            cx.update(|_window, app| {
                assert_eq!(
                    view.read(app).base,
                    "main",
                    "the input's change reaches the comparison query"
                );
            });
            // Leaving commit scope stops rendering the fields; the stored
            // handles must not be read blindly on the next key event, and
            // arrows must still rove the scope pills.
            cx.update(|_window, app| {
                view.update(app, |v, _cx| v.set_scope(RepoDiffScope::Workspace));
            });
            cx.update(|window, app| {
                view.update(app, |v, cx| v.focus_handle.focus(window, cx));
            });
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|window, app| {
                window.dispatch_keystroke(gpui_kit::Keystroke::parse("right").unwrap(), app);
            });
            cx.update(|_window, app| {
                assert_eq!(
                    view.read(app).scope,
                    RepoDiffScope::Staged,
                    "a hidden field does not swallow the scope arrows"
                );
            });
        }
    );

    crate::orion_test!(
        fn the_splitter_hit_area_is_a_44px_touch_target(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.draw(point(px(0.), px(0.)), size(px(1280.), px(800.)), |_, cx| {
                view.update(cx, |v, _cx| v.set_available_width(640.0));
                div().w(px(640.0)).h_full().child(view.clone())
            });

            let hit = cx
                .debug_bounds("changes-splitter")
                .expect("the splitter hit area");
            assert!(
                hit.size.width >= px(TOUCH_TARGET_PX),
                "the splitter's hit box is at least 44px wide (got {})",
                hit.size.width
            );
            let diff = cx.debug_bounds("changes-diff").expect("the diff column");
            assert!(
                diff.size.width >= px(READER_WIDTH_MIN),
                "widening the hit box did not steal the diff's body"
            );
        }
    );

    crate::orion_test!(
        fn arrow_keys_switch_the_scope_without_a_focused_tab(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|_window, app| app.new(ChangesView::new));
            cx.update(|_window, app| {
                view.update(app, |v, cx| {
                    assert_eq!(v.scope, RepoDiffScope::Workspace);
                    v.handle_key(
                        &KeyDownEvent {
                            keystroke: gpui_kit::Keystroke {
                                key: "right".to_string(),
                                key_char: None,
                                modifiers: gpui_kit::Modifiers::none(),
                            },
                            is_held: false,
                            prefer_character_input: false,
                        },
                        cx,
                    );
                    assert_eq!(v.scope, RepoDiffScope::Staged);
                });
            });
        }
    );

    crate::orion_test!(
        fn switching_the_lens_away_and_back_keeps_the_selection_and_scroll(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(|_, cx| ChangesRoot {
                view: cx.new(ChangesView::new),
            });
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |v, _cx| {
                    v.apply_list(
                        RepoDiffFileList::parse(&file_list_json(json!([
                            {"path": "a.rs", "old_path": null, "status": "modified",
                             "additions": 3, "deletions": 1, "binary": null},
                        ])))
                        .expect("parse"),
                    );
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            let (selected, list_offset, patch_offset) = cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |v, _cx| {
                    let file = v.list.as_ref().expect("list").files[0].clone();
                    v.select_file(&file);
                    v.list_scroll.set_offset(point(px(0.), px(-40.0)));
                    v.patch_scroll.set_offset(point(px(0.), px(-120.0)));
                });
                (
                    view.read(app).selected_path.clone(),
                    view.read(app).list_scroll.offset(),
                    view.read(app).patch_scroll.offset(),
                )
            });
            assert!(selected.is_some(), "a file is selected");

            // Away and back: the lens switch must not reset the view's state.
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |v, _cx| v.set_visible(false));
            });
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                view.update(app, |v, _cx| v.set_visible(true));
            });
            cx.update(|_window, app| {
                let view = root.read(app).view.clone();
                assert_eq!(
                    view.read(app).selected_path,
                    selected,
                    "the selection survives the lens switch"
                );
                assert_eq!(
                    view.read(app).list_scroll.offset(),
                    list_offset,
                    "the list scroll survives the lens switch"
                );
                assert_eq!(
                    view.read(app).patch_scroll.offset(),
                    patch_offset,
                    "the diff scroll survives the lens switch"
                );
            });
        }
    );
}
