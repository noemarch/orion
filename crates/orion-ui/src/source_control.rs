//! Source Control column: the right-hand panel that shows git status and
//! performs git actions through explicit clicks only.
//!
//! The panel observes the shared [`ChangesView`] for repository identity and
//! row selection, but it does not start or own a second diff poll. Its own
//! `GET /api/git/status` is pumped from `render` (or an explicit `attach`,
//! `refresh`, `reconnect` or `Retry`), always on the background executor.
//!
//! No connection lifecycle moment sends a POST. Every mutation goes through
//! [`SourceControl::post`], which is called only from an `on_click` handler;
//! the Message draft is held locally in an `InputState` and is never
//! dispatched by a refresh.

use crate::diff_view::ChangesView;
use crate::files_entities::{url_encode, RepoDiffRepository, RepoDiffScope};
use crate::source_control_entities::{
    count_label, primary_action, BranchCompare, CommitHistory, PrimaryAction, PullRequestView,
    SourceControlArea, SourceControlState, SourceControlStatus,
};
use crate::theme::{Theme, TOUCH_TARGET_PX};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Disableable;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::{div, px, App, Context, Entity, Render, Subscription, Window};
use orion_core::runtime::Runtime;
use serde_json::{json, Value};
use std::sync::Arc;

const STATUS_ERROR: &str = "Couldn't check the repository status.";

/// The branch half of the header. An unborn repository has no commit to name,
/// so it says that instead of claiming a detached HEAD.
fn header_branch(repo: &RepoDiffRepository) -> String {
    if repo.unborn {
        return "(no commits yet)".to_string();
    }
    match repo.branch.as_deref().filter(|branch| !branch.is_empty()) {
        Some(branch) => branch.to_string(),
        None => "(detached)".to_string(),
    }
}

/// A root short enough for the narrow column. A long absolute path collapses to
/// its last segment so the branch and short HEAD stay readable at 300px; short
/// roots such as `/repo` are left exactly as the repository reports them.
fn display_root(root: &str) -> &str {
    if root.chars().count() <= 20 {
        return root;
    }
    let trimmed = root.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())
        .unwrap_or(root)
}

/// `root · branch · short-head`; the hash appears only after the first commit.
fn header_identity(repo: &RepoDiffRepository) -> String {
    let branch = header_branch(repo);
    match repo.head.as_deref().filter(|head| !head.is_empty()) {
        Some(head) => {
            let short = head.chars().take(7).collect::<String>();
            format!("{} · {} · {}", display_root(&repo.root), branch, short)
        }
        None => format!("{} · {}", display_root(&repo.root), branch),
    }
}

/// A commit hash shortened for the narrow column; never splits a character.
fn short_hash(hash: &str) -> String {
    hash.chars().take(7).collect()
}

/// The unavailable sentence. Raw git stderr is accurate but reads like a crash,
/// so a tool-shaped failure is replaced with one plain sentence; copy that is
/// already plain, such as `No repository`, passes through untouched.
fn unavailable_message(copy: &str) -> &str {
    let tool_shaped =
        copy.contains("git status") || copy.contains("fatal:") || copy.contains("failed:");
    if tool_shaped {
        "Source Control could not read this repository."
    } else {
        copy
    }
}

/// The identity line only when the read produced a real repository. A status
/// that failed outside a work tree falls back to `root = cwd` with no head, so
/// showing it would claim `(no commits yet)` for a directory with no repository.
fn header_identity_or_none(status: &SourceControlStatus) -> Option<String> {
    let head = status
        .repository
        .head
        .as_deref()
        .is_some_and(|head| !head.is_empty());
    if status.has_repository() || head {
        Some(header_identity(&status.repository))
    } else {
        None
    }
}
const ACTION_ERROR: &str = "That change could not be made.";
const PR_DRAFT_ERROR: &str = "Add a base branch, a title and a body first.";
const HISTORY_ERROR: &str = "Couldn't read the commit history.";
const COMPARE_ERROR: &str = "Couldn't compare with that base branch.";
const PR_ERROR: &str = "Couldn't load the pull request.";
/// How many commits the panel asks for. The server caps at 100; the panel
/// shows the newest 20, enough to orient without turning the column into a log.
const HISTORY_LIMIT: usize = 20;

/// The explicit Create PR values the reader typed. No field is derived from
/// the repository, so `gh pr create` only ever receives words the reader wrote.
#[derive(Clone, Copy, Default, PartialEq)]
struct PrDraft<'a> {
    base: &'a str,
    title: &'a str,
    body: &'a str,
}

impl PrDraft<'_> {
    fn ready(&self) -> bool {
        !self.base.trim().is_empty()
            && !self.title.trim().is_empty()
            && !self.body.trim().is_empty()
    }
}

/// The one wire request for a primary action. `None` means there is nothing
/// the reader asked to send: no POST is fabricated from a missing action or an
/// incomplete PR draft.
fn action_request(
    action: PrimaryAction,
    pane_id: &str,
    message: &str,
    pr: PrDraft<'_>,
) -> Option<(&'static str, Value)> {
    let base = json!({ "pane_id": pane_id });
    match action {
        PrimaryAction::StageAll => Some(("/api/git/stage-all", base)),
        PrimaryAction::Commit => Some((
            "/api/git/commit",
            json!({ "pane_id": pane_id, "message": message }),
        )),
        PrimaryAction::Push => Some(("/api/git/push", base)),
        PrimaryAction::Pull => Some(("/api/git/pull", base)),
        PrimaryAction::Sync => Some(("/api/git/sync", base)),
        PrimaryAction::CreatePr if pr.ready() => Some((
            "/api/git/create-pr",
            json!({
                "pane_id": pane_id,
                "base": pr.base,
                "title": pr.title,
                "body": pr.body,
            }),
        )),
        PrimaryAction::CreatePr => None,
        PrimaryAction::None => None,
    }
}

/// A click on a changed row selected it in the shared diff view. The shell
/// shows the diff by switching the right column to Review.
pub enum SourceControlEvent {
    RevealDiff,
}

impl gpui_kit::EventEmitter<SourceControlEvent> for SourceControl {}

/// The Source Control right-column entity.
pub struct SourceControl {
    changes: Entity<ChangesView>,
    engine: Option<Arc<dyn Runtime>>,
    pane_id: String,
    status: Option<SourceControlStatus>,
    error: Option<String>,
    /// A status GET is wanted. Set by attach/reconnect/refresh/Retry, cleared
    /// when the fetch is spawned. Never carries a mutation.
    pending: bool,
    /// A status GET is in flight.
    loading: bool,
    last_body: Option<String>,
    /// The user's words. Kept in local input state; only an explicit Commit
    /// click reads them, and no lifecycle event ever sends them.
    message: Entity<InputState>,
    /// The user's words for Create PR: base branch, title and body. Held in
    /// local input state like the commit draft, so only an explicit click reads
    /// them and no lifecycle event ever sends them.
    base: Entity<InputState>,
    pr_title: Entity<InputState>,
    pr_body: Entity<InputState>,
    /// The base branch named for a branch comparison. It is a read, never a
    /// mutation, and only the Compare click reads it.
    compare_base: Entity<InputState>,
    /// The newest commits the server returned, for the commit list.
    history: Option<CommitHistory>,
    history_error: Option<String>,
    history_pending: bool,
    history_loading: bool,
    last_history_body: Option<String>,
    /// How the checked-out branch sits against the base the reader named.
    compare: Option<BranchCompare>,
    compare_error: Option<String>,
    compare_pending: bool,
    compare_loading: bool,
    /// Set by the Compare click so a successful answer also shows its diff;
    /// a background refresh of an existing compare does not steal the column.
    compare_apply: bool,
    last_compare_body: Option<String>,
    /// The read-only PR view. `pr_url` is a link the Create PR answer named
    /// before the full view arrived, so the link is visible either way.
    pr: Option<PullRequestView>,
    pr_url: Option<String>,
    pr_error: Option<String>,
    pr_pending: bool,
    pr_loading: bool,
    last_pr_body: Option<String>,
    _message_subscription: Subscription,
    _changes_subscription: Subscription,
    _pr_subscriptions: Vec<Subscription>,
}

impl SourceControl {
    pub fn new(changes: Entity<ChangesView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message"));
        let message_subscription = cx.subscribe(
            &message,
            |_this, _input: Entity<InputState>, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let changes_subscription = cx.observe(&changes, |_panel, _changes, cx| cx.notify());
        let base = cx.new(|cx| InputState::new(window, cx).placeholder("Base branch"));
        let pr_title = cx.new(|cx| InputState::new(window, cx).placeholder("PR title"));
        let pr_body = cx.new(|cx| InputState::new(window, cx).placeholder("PR body"));
        let compare_base =
            cx.new(|cx| InputState::new(window, cx).placeholder("Compare with base"));
        let base_subscription = cx.subscribe(
            &base,
            |_this, _input: Entity<InputState>, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let compare_subscription = cx.subscribe(
            &compare_base,
            |_this, _input: Entity<InputState>, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let title_subscription = cx.subscribe(
            &pr_title,
            |_this, _input: Entity<InputState>, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let body_subscription = cx.subscribe(
            &pr_body,
            |_this, _input: Entity<InputState>, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        Self {
            changes,
            engine: None,
            pane_id: "pane-1".to_string(),
            status: None,
            error: None,
            pending: false,
            loading: false,
            last_body: None,
            message,
            base,
            pr_title,
            pr_body,
            compare_base,
            history: None,
            history_error: None,
            history_pending: false,
            history_loading: false,
            last_history_body: None,
            compare: None,
            compare_error: None,
            compare_pending: false,
            compare_loading: false,
            compare_apply: false,
            last_compare_body: None,
            pr: None,
            pr_url: None,
            pr_error: None,
            pr_pending: false,
            pr_loading: false,
            last_pr_body: None,
            _message_subscription: message_subscription,
            _changes_subscription: changes_subscription,
            _pr_subscriptions: vec![
                base_subscription,
                title_subscription,
                body_subscription,
                compare_subscription,
            ],
        }
    }

    /// Wire the runtime and pane. This issues a status GET at most; no POST,
    /// and no dispatch of the draft the reader may already have typed.
    pub fn attach(&mut self, cx: &mut Context<Self>, engine: Arc<dyn Runtime>, pane_id: String) {
        self.engine = Some(engine);
        self.pane_id = pane_id;
        self.refresh(cx);
    }

    /// Ask for fresh status and commit history. Two GETs only; the draft stays
    /// where the reader put it and no git action runs.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pending = true;
        self.history_pending = true;
        self.pump_refresh(cx);
        self.pump_history(cx);
    }

    /// A socket came back. It is the same non-mutating refresh as `refresh`.
    pub fn reconnect(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
    }

    /// Spawn the status GET off the UI thread and apply its answer in one
    /// batch. There is no timer here: the existing ChangesView owns diff
    /// polling, and this panel only asks when a lifecycle or a click asks it to.
    fn pump_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.pending || self.loading {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.pending = false;
        self.loading = true;
        let path = format!("/api/git/status?pane_id={}", url_encode(&self.pane_id));
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { engine.http("GET", &path, &Value::Null) })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.loading = false;
                let (code, body) = answer;
                if code != 200 {
                    view.error = Some(STATUS_ERROR.to_string());
                    cx.notify();
                    return;
                }
                let encoded = body.to_string();
                if view.last_body.as_deref() == Some(encoded.as_str()) {
                    view.error = None;
                    cx.notify();
                    return;
                }
                view.last_body = Some(encoded);
                match SourceControlStatus::parse(&body) {
                    Ok(status) => {
                        view.status = Some(status);
                        view.error = None;
                    }
                    Err(_) => view.error = Some(STATUS_ERROR.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Spawn the commit-history GET. It is a local `git log`; the panel asks
    /// for it on attach and after an action, never on a timer.
    fn pump_history(&mut self, cx: &mut Context<Self>) {
        if !self.history_pending || self.history_loading {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.history_pending = false;
        self.history_loading = true;
        let path = format!(
            "/api/git/history?pane_id={}&limit={HISTORY_LIMIT}",
            url_encode(&self.pane_id)
        );
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { engine.http("GET", &path, &Value::Null) })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.history_loading = false;
                let (code, body) = answer;
                if code != 200 {
                    view.history_error = Some(HISTORY_ERROR.to_string());
                    cx.notify();
                    return;
                }
                let encoded = body.to_string();
                if view.last_history_body.as_deref() == Some(encoded.as_str()) {
                    view.history_error = None;
                    cx.notify();
                    return;
                }
                view.last_history_body = Some(encoded);
                match CommitHistory::parse(&body) {
                    Ok(history) => {
                        view.history = Some(history);
                        view.history_error = None;
                    }
                    Err(_) => view.history_error = Some(HISTORY_ERROR.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Spawn the branch-comparison GET. The answer is applied to the diff only
    /// when the reader clicked Compare; a refresh keeps the current view.
    fn pump_compare(&mut self, cx: &mut Context<Self>) {
        if !self.compare_pending || self.compare_loading {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.compare_pending = false;
        self.compare_loading = true;
        let base = self.compare_base.read(cx).value().trim().to_string();
        let mut path = format!("/api/git/compare?pane_id={}", url_encode(&self.pane_id));
        if !base.is_empty() {
            path.push_str(&format!("&base={}", url_encode(&base)));
        }
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { engine.http("GET", &path, &Value::Null) })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.compare_loading = false;
                let (code, body) = answer;
                if code != 200 {
                    view.compare_error = Some(COMPARE_ERROR.to_string());
                    view.compare_apply = false;
                    cx.notify();
                    return;
                }
                let encoded = body.to_string();
                if view.last_compare_body.as_deref() == Some(encoded.as_str()) {
                    view.compare_error = None;
                    cx.notify();
                    return;
                }
                view.last_compare_body = Some(encoded);
                match BranchCompare::parse(&body) {
                    Ok(compare) => {
                        view.compare_error = compare.unavailable.clone();
                        if view.compare_apply {
                            view.compare_apply = false;
                            if let (Some(merge_base), Some(head)) =
                                (compare.merge_base.clone(), compare.head_sha.clone())
                            {
                                view.changes.update(cx, |changes, cx| {
                                    changes.show_commit_range(&merge_base, &head, cx);
                                });
                                cx.emit(SourceControlEvent::RevealDiff);
                            }
                        }
                        view.compare = Some(compare);
                    }
                    Err(_) => view.compare_error = Some(COMPARE_ERROR.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Spawn the read-only PR GET. This reaches GitHub through `gh`, so it only
    /// runs when the reader clicked Load PR (or Create PR just succeeded).
    fn pump_pr(&mut self, cx: &mut Context<Self>) {
        if !self.pr_pending || self.pr_loading {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.pr_pending = false;
        self.pr_loading = true;
        let path = format!("/api/git/pr?pane_id={}", url_encode(&self.pane_id));
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { engine.http("GET", &path, &Value::Null) })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.pr_loading = false;
                let (code, body) = answer;
                if code != 200 {
                    view.pr_error = Some(PR_ERROR.to_string());
                    cx.notify();
                    return;
                }
                let encoded = body.to_string();
                if view.last_pr_body.as_deref() == Some(encoded.as_str()) {
                    view.pr_error = None;
                    cx.notify();
                    return;
                }
                view.last_pr_body = Some(encoded);
                match PullRequestView::parse(&body) {
                    Ok(pr) => {
                        if !pr.url.is_empty() {
                            view.pr_url = Some(pr.url.clone());
                        }
                        view.pr = Some(pr);
                        view.pr_error = None;
                    }
                    Err(_) => view.pr_error = Some(PR_ERROR.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.pending = true;
        self.pump_refresh(cx);
    }

    /// The only mutation seam. Called from click handlers and nowhere else.
    fn post(&mut self, path: &'static str, body: Value, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let creates_pr = path == "/api/git/create-pr";
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { engine.http("POST", path, &body) })
                .await;
            let _ = view.update(cx, |view, cx| {
                let (code, body) = answer;
                if code == 200 {
                    if creates_pr {
                        if let Some(url) = body.get("url").and_then(Value::as_str) {
                            view.pr_url = Some(url.to_string());
                            // The reader already asked GitHub to create it; reading
                            // it back is the same explicit action, not a timer.
                            view.pr_pending = true;
                            view.pump_pr(cx);
                        }
                    }
                    view.error = None;
                    view.refresh(cx);
                } else {
                    // No refresh: a successful GET would clear this failure copy.
                    view.error = Some(ACTION_ERROR.to_string());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Select a changed row in the shared Changes view, pointing the diff at
    /// the row's own side of the index. Staged rows switch to the staged
    /// comparison; unstaged and untracked rows use the workspace comparison.
    /// An unknown area is left alone rather than guessing a scope.
    fn select(&mut self, path: String, area: SourceControlArea, cx: &mut Context<Self>) {
        let scope = match area {
            SourceControlArea::Staged => RepoDiffScope::Staged,
            SourceControlArea::Unstaged | SourceControlArea::Untracked => RepoDiffScope::Workspace,
            SourceControlArea::Unknown => return,
        };
        self.changes.update(cx, |view, cx| {
            view.select_file_in_scope(&path, scope, cx);
            cx.notify();
        });
        cx.emit(SourceControlEvent::RevealDiff);
        cx.notify();
    }

    /// Show one commit as a two-commit diff. `sha^` names its first parent;
    /// the history list has already resolved the hash, so no ref is parsed here.
    fn select_commit(&mut self, sha: String, cx: &mut Context<Self>) {
        if sha.is_empty() {
            return;
        }
        let base = format!("{sha}^");
        self.changes.update(cx, |view, cx| {
            view.show_commit_range(&base, &sha, cx);
        });
        cx.emit(SourceControlEvent::RevealDiff);
        cx.notify();
    }

    /// Ask for the branch comparison the reader named and, on success, show its
    /// diff. An empty base is an explicit local error, never a guessed branch.
    fn compare_now(&mut self, cx: &mut Context<Self>) {
        if self.compare_base.read(cx).value().trim().is_empty() {
            self.compare_error = Some("Type a base branch first.".to_string());
            cx.notify();
            return;
        }
        self.compare_error = None;
        self.compare_pending = true;
        self.compare_apply = true;
        self.pump_compare(cx);
        cx.notify();
    }

    /// Read the current branch's pull request. This is the only PR read, and it
    /// is always an explicit click; no lifecycle event reaches GitHub.
    fn load_pr(&mut self, cx: &mut Context<Self>) {
        self.pr_error = None;
        self.pr_pending = true;
        self.pump_pr(cx);
        cx.notify();
    }

    /// The words currently in the Message box. Exposed for tests and for the
    /// mount that preserves the draft across mode switches.
    pub fn message(&self, cx: &App) -> String {
        self.message.read(cx).value().to_string()
    }

    /// Focus the Message input so typing lands in the draft.
    pub fn focus_message(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.message.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// The three explicit Create PR values, byte-for-byte as typed.
    fn pr_values(&self, cx: &App) -> (String, String, String) {
        (
            self.base.read(cx).value().to_string(),
            self.pr_title.read(cx).value().to_string(),
            self.pr_body.read(cx).value().to_string(),
        )
    }

    /// The Create PR request, or `None` while the reader has not typed a base,
    /// title and body. A blank field never becomes an empty `gh` argument.
    fn pr_request(&self, cx: &App) -> Option<(&'static str, Value)> {
        let (base, title, body) = self.pr_values(cx);
        action_request(
            PrimaryAction::CreatePr,
            &self.pane_id,
            "",
            PrDraft {
                base: &base,
                title: &title,
                body: &body,
            },
        )
    }

    /// The last parsed status, for the mount's preservation and QA.
    pub fn status(&self) -> Option<&SourceControlStatus> {
        self.status.as_ref()
    }

    /// The failure copy, if the last fetch or action failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The primary action the current status and draft call for.
    pub fn primary_action(&self, cx: &App) -> PrimaryAction {
        let status = self.status.clone().unwrap_or_default();
        primary_action(&SourceControlState {
            status,
            message: self.message(cx),
        })
    }

    fn render_header(&self, identity: Option<String>, theme: &Theme) -> impl IntoElement {
        div()
            .id("source-control-header")
            .debug_selector(|| "source-control-header".to_string())
            .flex()
            .flex_col()
            .gap(px(theme.space_1()))
            .px(px(theme.space_4()))
            .pt(px(theme.space_4()))
            .pb(px(theme.space_3()))
            .border_b_1()
            .border_color(theme.border_subtle())
            .child(
                div()
                    .text_size(px(theme.font_ui_body()))
                    .text_color(theme.text_primary())
                    .child("Source Control"),
            )
            .when_some(identity, |header, identity| {
                header.child(
                    div()
                        .id("source-control-identity")
                        .debug_selector(|| "source-control-identity".to_string())
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_muted())
                        .child(identity),
                )
            })
    }

    fn render_create_pr(
        &self,
        theme: &Theme,
        pr_ready: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let selector = if pr_ready {
            "source-control-create-pr"
        } else {
            "source-control-create-pr-blocked"
        };
        div()
            .id("source-control-create-pr-row")
            .px(px(theme.space_4()))
            .pt(px(theme.space_3()))
            .child(
                Button::new(selector)
                    .debug_selector(move || selector.to_string())
                    .primary()
                    .label("Create PR")
                    .disabled(!pr_ready)
                    .h(px(TOUCH_TARGET_PX))
                    .min_h(px(TOUCH_TARGET_PX))
                    .w_full()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !matches!(this.primary_action(cx), PrimaryAction::CreatePr) {
                            return;
                        }
                        match this.pr_request(cx) {
                            Some((path, body)) => this.post(path, body, cx),
                            None => this.error = Some(PR_DRAFT_ERROR.to_string()),
                        }
                        cx.notify();
                    })),
            )
    }

    /// The three explicit Create PR values. They appear only while the
    /// repository state calls for Create PR, so the panel keeps its normal
    /// height for every other action.
    fn render_pr_fields(&self, theme: &Theme) -> impl IntoElement {
        let field = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap(px(theme.space_1()))
                .child(
                    div()
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_muted())
                        .child(label),
                )
                .child(Input::new(input))
        };
        div()
            .id("source-control-pr-fields")
            .debug_selector(|| "source-control-pr-fields".to_string())
            .flex()
            .flex_col()
            .gap(px(theme.space_2()))
            .px(px(theme.space_4()))
            .pt(px(theme.space_2()))
            .child(field("Base branch", &self.base))
            .child(field("PR title", &self.pr_title))
            .child(field("PR body", &self.pr_body))
    }

    fn render_message(&self, theme: &Theme) -> impl IntoElement {
        div()
            .id("source-control-message")
            .debug_selector(|| "source-control-message".to_string())
            .flex()
            .flex_col()
            .gap(px(theme.space_2()))
            .px(px(theme.space_4()))
            .pt(px(theme.space_3()))
            .min_h(px(TOUCH_TARGET_PX))
            .child(
                div()
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_muted())
                    .child("Message"),
            )
            .child(Input::new(&self.message))
    }

    fn render_actions(
        &self,
        action: PrimaryAction,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut row = div()
            .id("source-control-actions")
            .debug_selector(|| "source-control-actions".to_string())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .px(px(theme.space_4()))
            .pt(px(theme.space_3()))
            .child(
                Button::new("source-control-stage-all")
                    .debug_selector(|| "source-control-stage-all".to_string())
                    .secondary()
                    .label("Stage All")
                    .h(px(TOUCH_TARGET_PX))
                    .min_h(px(TOUCH_TARGET_PX))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let (path, body) = action_request(
                            PrimaryAction::StageAll,
                            &this.pane_id,
                            "",
                            PrDraft::default(),
                        )
                        .expect("stage-all has a request");
                        this.post(path, body, cx);
                        cx.notify();
                    })),
            );
        // Stage All already owns that action; the primary slot shows the next
        // step the state calls for (Commit/Push/Pull/Sync/Create PR).
        if !matches!(action, PrimaryAction::None | PrimaryAction::StageAll) {
            row = row.child(
                Button::new("source-control-primary")
                    .debug_selector(|| "source-control-primary".to_string())
                    .primary()
                    .label(action.label())
                    .h(px(TOUCH_TARGET_PX))
                    .min_h(px(TOUCH_TARGET_PX))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let action = this.primary_action(cx);
                        let (base, title, body) = this.pr_values(cx);
                        match action_request(
                            action,
                            &this.pane_id,
                            &this.message(cx),
                            PrDraft {
                                base: &base,
                                title: &title,
                                body: &body,
                            },
                        ) {
                            Some((path, request)) => this.post(path, request, cx),
                            None if matches!(action, PrimaryAction::CreatePr) => {
                                this.error = Some(PR_DRAFT_ERROR.to_string());
                            }
                            None => {}
                        }
                        cx.notify();
                    })),
            );
        }
        row
    }

    fn render_error(&self, message: &str, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("source-control-error")
            .debug_selector(|| "source-control-error".to_string())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .px(px(theme.space_4()))
            .py(px(theme.space_3()))
            .child(
                div()
                    .flex_1()
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.diff_remove_text())
                    .child(message.to_string()),
            )
            .child(
                Button::new("source-control-retry")
                    .debug_selector(|| "source-control-retry".to_string())
                    .secondary()
                    .label("Retry")
                    .h(px(TOUCH_TARGET_PX))
                    .min_h(px(TOUCH_TARGET_PX))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.retry(cx);
                        cx.notify();
                    })),
            )
    }

    fn render_pr(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let pr = self.pr.clone();
        let link = pr
            .as_ref()
            .map(|pr| pr.url.clone())
            .filter(|url| !url.is_empty())
            .or_else(|| self.pr_url.clone());
        let error = self.pr_error.clone();
        let loading = self.pr_loading;
        let has_pr = pr.is_some();
        let mut section = div()
            .id("source-control-pr-section")
            .debug_selector(|| "source-control-pr-section".to_string())
            .flex()
            .flex_col()
            .gap(px(theme.space_1()))
            .px(px(theme.space_4()))
            .pt(px(theme.space_3()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0 * theme.density_scale()))
                            .text_color(theme.token_text_dim())
                            .child("PULL REQUEST"),
                    )
                    .child(
                        Button::new("source-control-load-pr")
                            .debug_selector(|| "source-control-load-pr".to_string())
                            .secondary()
                            .label(if has_pr { "Reload PR" } else { "Load PR" })
                            .disabled(loading)
                            .h(px(TOUCH_TARGET_PX))
                            .min_h(px(TOUCH_TARGET_PX))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_pr(cx);
                                cx.notify();
                            })),
                    ),
            );
        if loading {
            section = section.child(
                div()
                    .id("source-control-pr-pending")
                    .debug_selector(|| "source-control-pr-pending".to_string())
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_muted())
                    .child("Reading the pull request…"),
            );
        }
        if let Some(url) = link {
            let target = url.clone();
            section = section.child(
                Button::new("source-control-pr-link")
                    .debug_selector(|| "source-control-pr-link".to_string())
                    .text()
                    .w_full()
                    .min_h(px(TOUCH_TARGET_PX))
                    .px(px(theme.space_2()))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme.font_ui_secondary()))
                            .text_color(theme.token_accent())
                            .child(url),
                    )
                    .on_click(move |_, _window, app| app.open_url(&target)),
            );
        }
        if let Some(pr) = pr {
            section = section
                .child(
                    div()
                        .id("source-control-pr-state")
                        .debug_selector(|| "source-control-pr-state".to_string())
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(if pr.state.eq_ignore_ascii_case("open") {
                            theme.token_accent()
                        } else {
                            theme.token_text_muted()
                        })
                        .child(pr.state_label()),
                )
                .child(
                    div()
                        .id("source-control-pr-title")
                        .debug_selector(|| "source-control-pr-title".to_string())
                        .w_full()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme.font_ui_body()))
                        .text_color(theme.text_primary())
                        .child(if pr.title.is_empty() {
                            "(untitled pull request)".to_string()
                        } else {
                            pr.title.clone()
                        }),
                )
                .child(
                    div()
                        .id("source-control-pr-branches")
                        .debug_selector(|| "source-control-pr-branches".to_string())
                        .w_full()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_muted())
                        .child(format!("{} · by {}", pr.branches(), pr.author)),
                )
                .child(
                    div()
                        .id("source-control-pr-checks")
                        .debug_selector(|| "source-control-pr-checks".to_string())
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_muted())
                        .child(format!(
                            "{} · {} comments",
                            pr.checks_label(),
                            pr.comments.len()
                        )),
                );
            if !pr.body.is_empty() {
                let body = if pr.body.chars().count() > 600 {
                    format!("{}…", pr.body.chars().take(600).collect::<String>())
                } else {
                    pr.body.clone()
                };
                section = section.child(
                    div()
                        .id("source-control-pr-body")
                        .debug_selector(|| "source-control-pr-body".to_string())
                        .w_full()
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_muted())
                        .child(body),
                );
            }
        }
        if let Some(message) = error {
            section = section.child(
                div()
                    .id("source-control-pr-error")
                    .debug_selector(|| "source-control-pr-error".to_string())
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.diff_remove_text())
                    .child(message),
            );
        }
        section
    }

    fn render_compare(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let compare = self.compare.clone();
        let error = self.compare_error.clone();
        let loading = self.compare_loading;
        let mut section = div()
            .id("source-control-compare")
            .debug_selector(|| "source-control-compare".to_string())
            .flex()
            .flex_col()
            .gap(px(theme.space_1()))
            .px(px(theme.space_4()))
            .pt(px(theme.space_3()))
            .child(
                div()
                    .text_size(px(11.0 * theme.density_scale()))
                    .text_color(theme.token_text_dim())
                    .child("COMPARE WITH BASE"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(theme.space_2()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(Input::new(&self.compare_base)),
                    )
                    .child(
                        Button::new("source-control-compare-button")
                            .debug_selector(|| "source-control-compare-button".to_string())
                            .secondary()
                            .label("Compare")
                            .disabled(loading)
                            .h(px(TOUCH_TARGET_PX))
                            .min_h(px(TOUCH_TARGET_PX))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.compare_now(cx);
                                cx.notify();
                            })),
                    ),
            );
        if loading {
            section = section.child(
                div()
                    .id("source-control-compare-pending")
                    .debug_selector(|| "source-control-compare-pending".to_string())
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_muted())
                    .child("Comparing branches…"),
            );
        }
        if let Some(compare) = compare {
            let base = compare.base.clone().unwrap_or_else(|| "base".to_string());
            let merge = compare
                .merge_base
                .as_deref()
                .map(short_hash)
                .unwrap_or_else(|| "no merge base".to_string());
            section = section.child(
                div()
                    .id("source-control-compare-summary")
                    .debug_selector(|| "source-control-compare-summary".to_string())
                    .flex()
                    .flex_col()
                    .gap(px(theme.space_1()))
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme.font_ui_secondary()))
                            .text_color(theme.text_primary())
                            .child(format!("{base} ← {}", compare.summary())),
                    )
                    .child(
                        div()
                            .text_size(px(theme.font_ui_secondary()))
                            .text_color(theme.token_text_muted())
                            .child(format!("merge base {merge}")),
                    ),
            );
        }
        if let Some(message) = error {
            section = section.child(
                div()
                    .id("source-control-compare-error")
                    .debug_selector(|| "source-control-compare-error".to_string())
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.diff_remove_text())
                    .child(message),
            );
        }
        section
    }

    fn render_commits(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let history = self.history.clone();
        let error = self.history_error.clone();
        let mut section = div()
            .id("source-control-commits")
            .debug_selector(|| "source-control-commits".to_string())
            .flex()
            .flex_col()
            .gap(px(theme.space_1()))
            .px(px(theme.space_3()))
            .pt(px(theme.space_3()))
            .child(
                div()
                    .px(px(theme.space_1()))
                    .pb(px(theme.space_1()))
                    .text_size(px(11.0 * theme.density_scale()))
                    .text_color(theme.token_text_dim())
                    .child("COMMITS"),
            );
        if let Some(history) = history {
            if let Some(reason) = history.unavailable_copy() {
                section = section.child(
                    div()
                        .px(px(theme.space_1()))
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_muted())
                        .child(reason.to_string()),
                );
            } else if history.commits.is_empty() {
                section = section.child(
                    div()
                        .id("source-control-commits-empty")
                        .debug_selector(|| "source-control-commits-empty".to_string())
                        .px(px(theme.space_1()))
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_muted())
                        .child("No commits yet."),
                );
            } else {
                for commit in history.commits.iter().take(10) {
                    let sha = commit.sha.clone();
                    let short = commit.short_sha().to_string();
                    let debug = format!("source-control-commit:{sha}");
                    let subject = if commit.subject.is_empty() {
                        "(no subject)".to_string()
                    } else {
                        commit.subject.clone()
                    };
                    let date = commit.date.chars().take(10).collect::<String>();
                    let meta = if date.is_empty() {
                        commit.author.clone()
                    } else {
                        format!("{} · {date}", commit.author)
                    };
                    section = section.child(
                        Button::new(ElementId::Name(
                            format!("source-control-commit:{sha}").into(),
                        ))
                        .debug_selector(move || debug.clone())
                        .text()
                        .w_full()
                        .min_h(px(TOUCH_TARGET_PX))
                        .px(px(theme.space_2()))
                        .rounded_md()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .w_full()
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme.space_2()))
                                        .child(
                                            div()
                                                .font_family("JetBrains Mono")
                                                .text_size(px(theme.font_mono()))
                                                .text_color(theme.token_text_muted())
                                                .child(short),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme.font_ui_secondary()))
                                                .text_color(theme.text_primary())
                                                .child(subject),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(px(theme.font_ui_secondary()))
                                        .text_color(theme.token_text_muted())
                                        .child(meta),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_commit(sha.clone(), cx);
                            cx.notify();
                        })),
                    );
                }
                if history.truncated {
                    section = section.child(
                        div()
                            .px(px(theme.space_1()))
                            .text_size(px(theme.font_ui_secondary()))
                            .text_color(theme.token_text_muted())
                            .child(format!(
                                "Newest {} of {}",
                                history.commits.len(),
                                history.total.unwrap_or(history.commits.len() as u64)
                            )),
                    );
                }
            }
        }
        if let Some(message) = error {
            section = section.child(
                div()
                    .id("source-control-commits-error")
                    .debug_selector(|| "source-control-commits-error".to_string())
                    .px(px(theme.space_1()))
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.diff_remove_text())
                    .child(message),
            );
        }
        section
    }

    fn render_rows(
        &self,
        status: &SourceControlStatus,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut list = div()
            .id("source-control-changes")
            .debug_selector(|| "source-control-changes".to_string())
            .flex()
            .flex_col()
            .px(px(theme.space_3()))
            .child(
                div()
                    .id("source-control-changes-heading")
                    .px(px(theme.space_1()))
                    .pt(px(theme.space_3()))
                    .pb(px(theme.space_2()))
                    .text_size(px(11.0 * theme.density_scale()))
                    .text_color(theme.token_text_dim())
                    .child("CHANGES"),
            );
        for entry in &status.entries {
            let path = entry.path.clone();
            let area = entry.area;
            let mark = entry.status.mark();
            let mark_color = entry.status.mark_color(theme);
            let counts = count_label(entry);
            let selected = self.changes.read(cx).selected_path() == Some(path.as_str());
            list = list.child(
                Button::new(ElementId::Name(
                    format!("source-control-row:{}", entry.path).into(),
                ))
                .debug_selector(move || {
                    if selected {
                        "source-control-row-selected".to_string()
                    } else {
                        "source-control-row".to_string()
                    }
                })
                .text()
                .w_full()
                .min_h(px(TOUCH_TARGET_PX))
                .px(px(theme.space_2()))
                .rounded_md()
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
                        .gap(px(theme.space_2()))
                        .w_full()
                        .text_size(px(theme.font_ui_secondary()))
                        .child(
                            div()
                                .w(px(14.0))
                                .text_color(mark_color)
                                .child(mark.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_color(theme.text_primary())
                                .child(path.clone()),
                        )
                        .child(
                            div()
                                .font_family("JetBrains Mono")
                                .text_size(px(theme.font_mono()))
                                .text_color(theme.token_text_muted())
                                .child(counts),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select(path.clone(), area, cx);
                    cx.notify();
                })),
            );
        }
        list
    }
}

impl Render for SourceControl {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pump_refresh(cx);
        self.pump_history(cx);
        self.pump_compare(cx);
        self.pump_pr(cx);
        let theme = Theme::current();
        let status = self.status.clone().unwrap_or_default();
        let identity = header_identity_or_none(&status);
        let state = SourceControlState {
            status: status.clone(),
            message: self.message(cx),
        };
        let action = primary_action(&state);
        let pr_ready = matches!(action, PrimaryAction::CreatePr);
        let error = self.error.clone();
        let pending = self.loading || (self.pending && self.status.is_none());

        div()
            .id("source-control")
            .debug_selector(|| "source-control".to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .overflow_hidden()
            .bg(theme.panel_bg())
            .rounded(px(theme.radius_panel()))
            .text_color(theme.text_primary())
            .child(self.render_header(identity, &theme))
            .child(self.render_create_pr(&theme, pr_ready, cx))
            .when(pr_ready, |panel| panel.child(self.render_pr_fields(&theme)))
            .child(self.render_message(&theme))
            .child(self.render_actions(action, &theme, cx))
            .child(
                div()
                    .id("source-control-body")
                    .debug_selector(|| "source-control-body".to_string())
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .when_some(error.clone(), |body, message| {
                        body.child(self.render_error(&message, &theme, cx))
                    })
                    .when(pending && error.is_none(), |body| {
                        body.child(
                            div()
                                .id("source-control-pending")
                                .debug_selector(|| "source-control-pending".to_string())
                                .px(px(theme.space_4()))
                                .py(px(theme.space_3()))
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.token_text_muted())
                                .child("Checking repository status…"),
                        )
                    })
                    .when(
                        error.is_none() && !pending && status.unavailable_copy().is_some(),
                        |body| {
                            let copy = status
                                .unavailable_copy()
                                .unwrap_or("Source control is unavailable.")
                                .to_string();
                            let sentence = unavailable_message(&copy).to_string();
                            body.child(
                                div()
                                    .id("source-control-unavailable")
                                    .debug_selector(|| "source-control-unavailable".to_string())
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .gap(px(theme.space_2()))
                                    .px(px(theme.space_4()))
                                    .py(px(theme.space_3()))
                                    .child(
                                        div()
                                            .id("source-control-unavailable-copy")
                                            .debug_selector(|| {
                                                "source-control-unavailable-copy".to_string()
                                            })
                                            .w_full()
                                            .min_w(px(0.0))
                                            .text_size(px(theme.font_ui_secondary()))
                                            .text_color(theme.token_text_muted())
                                            .child(sentence),
                                    )
                                    .child(
                                        Button::new("source-control-unavailable-retry")
                                            .debug_selector(|| {
                                                "source-control-unavailable-retry".to_string()
                                            })
                                            .secondary()
                                            .label("Retry")
                                            .h(px(TOUCH_TARGET_PX))
                                            .min_h(px(TOUCH_TARGET_PX))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.retry(cx);
                                                cx.notify();
                                            })),
                                    ),
                            )
                        },
                    )
                    .when(
                        error.is_none() && !pending && status.has_repository(),
                        |body| {
                            body.child(self.render_pr(&theme, cx))
                                .child(self.render_compare(&theme, cx))
                                .child(self.render_commits(&theme, cx))
                        },
                    )
                    .when(
                        error.is_none()
                            && !pending
                            && status.unavailable_copy().is_none()
                            && status.entries.is_empty(),
                        |body| {
                            body.child(
                                div()
                                    .id("source-control-empty")
                                    .debug_selector(|| "source-control-empty".to_string())
                                    .px(px(theme.space_4()))
                                    .py(px(theme.space_3()))
                                    .text_size(px(theme.font_ui_secondary()))
                                    .text_color(theme.token_text_muted())
                                    .child("No changed files — the working tree is clean."),
                            )
                        },
                    )
                    .when(
                        error.is_none() && !pending && !status.entries.is_empty(),
                        |body| body.child(self.render_rows(&status, &theme, cx)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_entities::{RepoDiffScope, RepoDiffStatus};
    use crate::source_control_entities::{ActionResult, SourceControlEntry};
    use gpui_kit::test::TestWindowExt;
    use orion_core::runtime::{FrameSink, PaneHandle};
    use serde_json::json;
    use std::sync::Mutex;

    type FixtureCall = (String, String, Value);
    type FixtureCalls = Arc<Mutex<Vec<FixtureCall>>>;
    type Fixture<'a> = (
        &'a mut gpui_kit::VisualTestContext,
        Entity<SourceControlRoot>,
        FixtureCalls,
    );

    struct FixtureRuntime {
        status_code: u16,
        status_body: Value,
        history_body: Value,
        compare_body: Value,
        pr_body: Value,
        post_code: u16,
        calls: Arc<Mutex<Vec<FixtureCall>>>,
    }

    /// The terminal surface the fixture never uses: the diff reads only need a
    /// runtime, not a live pane.
    struct FixturePane;

    impl PaneHandle for FixturePane {
        fn id(&self) -> &str {
            "p1"
        }

        fn cwd(&self) -> &std::path::Path {
            std::path::Path::new(".")
        }

        fn write(&self, _data: &str) -> orion_core::error::Result<()> {
            Ok(())
        }

        fn keys(&self, _keys: &[String]) -> orion_core::error::Result<()> {
            Ok(())
        }

        fn interrupt(&self) -> orion_core::error::Result<()> {
            Ok(())
        }

        fn resize(&self, _cols: u16, _rows: u16) -> orion_core::error::Result<()> {
            Ok(())
        }

        fn clear(&self) {}

        fn status(&self) -> orion_core::protocol::AgentStatus {
            orion_core::protocol::AgentStatus::Idle
        }

        fn prompt(&self) -> Option<orion_core::prompt::DetectedPrompt> {
            None
        }

        fn attach(
            &self,
            _connection: &str,
            _sink: FrameSink,
            _role: orion_core::engine::pane::Role,
            _cols: u16,
            _rows: u16,
            _keep_size: bool,
        ) -> orion_core::error::Result<()> {
            Ok(())
        }

        fn detach(&self, _connection: &str) {}

        fn detach_all(&self, _connection: &str) {}
    }

    impl Runtime for FixtureRuntime {
        fn identity(&self) -> Value {
            json!({ "version": "fixture", "protocol": 1 })
        }

        fn http(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
            self.calls.lock().expect("calls lock").push((
                method.to_string(),
                path.to_string(),
                body.clone(),
            ));
            if method == "GET" && path.starts_with("/api/git/status") {
                return if self.status_code == 200 {
                    (200, self.status_body.clone())
                } else {
                    (self.status_code, Value::Null)
                };
            }
            if method == "GET" && path.starts_with("/api/git/history") {
                return (200, self.history_body.clone());
            }
            if method == "GET" && path.starts_with("/api/git/compare") {
                return (200, self.compare_body.clone());
            }
            if method == "GET" && path.starts_with("/api/git/pr") {
                return (200, self.pr_body.clone());
            }
            if method == "POST" && path.starts_with("/api/git/") {
                return (self.post_code, json!({ "ok": self.post_code == 200 }));
            }
            (200, Value::Null)
        }

        fn pane_by_id(&self, _pane_id: &str) -> Option<Arc<dyn PaneHandle>> {
            None
        }

        fn connect(&self, _sink: FrameSink) -> String {
            "fixture".to_string()
        }

        fn send_to(&self, _connection: &str, _frame: Value) {}

        fn disconnect(&self, _connection: &str) {}

        fn dispatch_from(
            &self,
            _connection: Option<&str>,
            _request: &Value,
        ) -> Result<Option<Value>, String> {
            Ok(None)
        }

        fn snapshot_value(&self) -> Value {
            Value::Null
        }

        fn restore(&self) {}
    }

    struct SourceControlRoot {
        view: Entity<SourceControl>,
    }

    impl Render for SourceControlRoot {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            self.view.clone()
        }
    }

    fn entry(path: &str, area: &str, letter: &str, added: Value, deleted: Value) -> Value {
        json!({
            "path": path,
            "old_path": null,
            "status": letter,
            "area": area,
            "added": added,
            "deleted": deleted,
            "binary": null,
        })
    }

    fn status_payload(entries: Value) -> Value {
        json!({
            "repository": {
                "root": "/repo",
                "branch": "main",
                "head": "abc123",
                "detached": false,
                "unborn": false,
            },
            "entries": entries,
            "upstream": "origin/main",
            "ahead": 0,
            "behind": 0,
            "total": entries.as_array().map_or(0, Vec::len),
            "truncated": false,
            "unavailable": null,
            "limits": {
                "max_files": 2000,
                "max_list_bytes": 1048576,
                "max_patch_bytes": 262144,
            },
        })
    }

    fn fixture(
        cx: &mut gpui_kit::TestAppContext,
        status_code: u16,
        entries: Value,
        post_code: u16,
    ) -> Fixture<'_> {
        fixture_with_status(cx, status_code, status_payload(entries), post_code)
    }

    fn fixture_with_status(
        cx: &mut gpui_kit::TestAppContext,
        status_code: u16,
        status_body: Value,
        post_code: u16,
    ) -> Fixture<'_> {
        let repository = status_body
            .get("repository")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let history_body = json!({
            "repository": repository,
            "commits": [],
            "total": 0,
            "truncated": false,
            "unavailable": null,
            "limits": { "max_commits": 100 },
        });
        fixture_with_git(
            cx,
            status_code,
            status_body,
            post_code,
            history_body,
            Value::Null,
            Value::Null,
        )
    }

    fn fixture_with_git(
        cx: &mut gpui_kit::TestAppContext,
        status_code: u16,
        status_body: Value,
        post_code: u16,
        history_body: Value,
        compare_body: Value,
        pr_body: Value,
    ) -> Fixture<'_> {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let runtime: Arc<dyn Runtime> = Arc::new(FixtureRuntime {
            status_code,
            status_body,
            history_body,
            compare_body,
            pr_body,
            post_code,
            calls: calls.clone(),
        });
        let changes_runtime = runtime.clone();
        let (root, cx) = cx.add_window_view(|window, cx| {
            let changes = cx.new(ChangesView::new);
            changes.update(cx, |view, _cx| {
                view.attach(
                    changes_runtime.clone(),
                    Arc::new(FixturePane),
                    "p1".to_string(),
                );
            });
            let view = cx.new(|panel_cx| SourceControl::new(changes.clone(), window, panel_cx));
            SourceControlRoot { view }
        });
        cx.update(|_window, app| {
            let panel = root.read(app).view.clone();
            panel.update(app, |panel, cx| panel.attach(cx, runtime, "p1".to_string()));
        });
        cx.run_until_parked();
        cx.update(|window, app| window.render_frame(app));
        (cx, root, calls)
    }

    fn posts(calls: &Arc<Mutex<Vec<FixtureCall>>>) -> Vec<String> {
        calls
            .lock()
            .expect("calls lock")
            .iter()
            .filter(|(method, _, _)| method == "POST")
            .map(|(_, path, _)| path.clone())
            .collect()
    }

    fn gets(calls: &Arc<Mutex<Vec<FixtureCall>>>) -> Vec<String> {
        calls
            .lock()
            .expect("calls lock")
            .iter()
            .filter(|(method, _, _)| method == "GET")
            .map(|(_, path, _)| path.clone())
            .collect()
    }

    /// Every POST body the panel sent, in order, for observable-contract checks.
    fn post_bodies(calls: &Arc<Mutex<Vec<FixtureCall>>>) -> Vec<Value> {
        calls
            .lock()
            .expect("calls lock")
            .iter()
            .filter(|(method, _, _)| method == "POST")
            .map(|(_, _, body)| body.clone())
            .collect()
    }

    /// Type the three explicit PR values into the panel's own inputs.
    fn fill_pr(
        cx: &mut gpui_kit::VisualTestContext,
        root: &Entity<SourceControlRoot>,
        base: &str,
        title: &str,
        body: &str,
    ) {
        cx.update(|window, app| {
            let panel = root.read(app).view.clone();
            panel.update(app, |panel, cx| {
                panel
                    .base
                    .update(cx, |input, cx| input.set_value(base, window, cx));
                panel
                    .pr_title
                    .update(cx, |input, cx| input.set_value(title, window, cx));
                panel
                    .pr_body
                    .update(cx, |input, cx| input.set_value(body, window, cx));
            });
        });
        cx.run_until_parked();
        cx.update(|window, app| window.render_frame(app));
    }

    crate::orion_test!(
        fn the_source_control_column_renders_real_rows_and_counts(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let entries = json!([
                entry("src/a.rs", "unstaged", "M", json!(3), json!(1)),
                entry("src/b.rs", "staged", "A", json!(5), json!(0)),
            ]);
            let (cx, _root, calls) = fixture(cx, 200, entries.clone(), 200);

            for selector in [
                "source-control",
                "source-control-message",
                "source-control-stage-all",
                "source-control-create-pr-blocked",
                "source-control-identity",
                "source-control-row",
            ] {
                assert!(
                    cx.debug_bounds(selector).is_some(),
                    "missing stable selector {selector}"
                );
            }
            assert!(
                cx.debug_bounds("source-control-empty").is_none(),
                "a dirty tree is not an empty state"
            );
            let parsed = SourceControlStatus::parse(&status_payload(entries)).expect("parse");
            assert_eq!(parsed.entries.len(), 2);
            assert_eq!(parsed.entries[0].status, RepoDiffStatus::Modified);
            assert_eq!(parsed.entries[0].status.mark(), "M");
            assert_eq!(count_label(&parsed.entries[0]), "+3 -1");
            assert_eq!(parsed.entries[1].status, RepoDiffStatus::Added);
            assert_eq!(parsed.entries[1].status.mark(), "A");
            assert_eq!(count_label(&parsed.entries[1]), "+5 -0");
            println!(
                "QA rows: {} / {} marks={}{} counts={} / {}",
                parsed.entries[0].path,
                parsed.entries[1].path,
                parsed.entries[0].status.mark(),
                parsed.entries[1].status.mark(),
                count_label(&parsed.entries[0]),
                count_label(&parsed.entries[1]),
            );
            assert_eq!(posts(&calls).len(), 0, "rendering issues no POST");
        }
    );

    crate::orion_test!(
        fn clicking_stage_all_posts_exactly_once(cx: &mut gpui_kit::TestAppContext) {
            let entries = json!([entry("src/a.rs", "unstaged", "M", json!(3), json!(1))]);
            let (cx, _root, calls) = fixture(cx, 200, entries, 200);
            let bounds = cx
                .debug_bounds("source-control-stage-all")
                .expect("the Stage All button");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            let sent = posts(&calls);
            println!("QA Stage All POSTs: {sent:?}");
            assert_eq!(
                sent,
                vec!["/api/git/stage-all".to_string()],
                "one click sends exactly one stage-all POST"
            );
        }
    );

    crate::orion_test!(
        fn source_control_header_shows_the_short_head_and_names_an_unborn_repository(
            _cx: &mut gpui_kit::TestAppContext,
        ) {
            let repo = |branch: Option<&str>, head: Option<&str>, detached: bool, unborn: bool| {
                RepoDiffRepository {
                    root: "/repo".to_string(),
                    branch: branch.map(str::to_string),
                    head: head.map(str::to_string),
                    detached,
                    unborn,
                }
            };

            let synced = repo(Some("main"), Some("abc1234def5678"), false, false);
            let synced_text = header_identity(&synced);
            assert_eq!(synced_text, "/repo · main · abc1234");
            assert!(
                !synced_text.contains("abc1234def5678"),
                "the header shows a short HEAD, not the full hash"
            );

            let unborn = repo(None, None, false, true);
            let unborn_text = header_identity(&unborn);
            assert_eq!(unborn_text, "/repo · (no commits yet)");
            assert!(
                !unborn_text.contains("(detached)"),
                "an unborn repository is not a detached HEAD"
            );

            let detached = repo(None, Some("deadbeefcafe"), true, false);
            assert_eq!(header_identity(&detached), "/repo · (detached) · deadbee");

            let no_head = repo(Some("main"), None, false, false);
            assert_eq!(header_identity(&no_head), "/repo · main");
        }
    );

    crate::orion_test!(
        fn source_control_header_omits_identity(cx: &mut gpui_kit::TestAppContext) {
            let parse = |value: Value| SourceControlStatus::parse(&value).expect("status");

            let outside = parse(json!({
                "repository": {"root": "C:/tmp/plain", "branch": null, "head": null,
                               "detached": true, "unborn": true},
                "entries": [],
                "unavailable": "git status . failed: fatal: not a git repository .",
            }));
            assert_eq!(header_identity_or_none(&outside), None);

            let no_repository = parse(json!({
                "repository": {"root": "", "branch": null, "head": null,
                               "detached": false, "unborn": false},
                "entries": [],
                "unavailable": "No repository",
            }));
            assert_eq!(header_identity_or_none(&no_repository), None);

            let unborn = parse(json!({
                "repository": {"root": "/repo", "branch": "main", "head": null,
                               "detached": false, "unborn": true},
                "entries": [],
                "unavailable": null,
            }));
            assert_eq!(
                header_identity_or_none(&unborn),
                Some("/repo · (no commits yet)".to_string())
            );

            let partial = parse(json!({
                "repository": {"root": "/repo", "branch": "main", "head": "abc1234def",
                               "detached": false, "unborn": false},
                "entries": [],
                "unavailable": "No upstream configured",
            }));
            assert_eq!(
                header_identity_or_none(&partial),
                Some("/repo · main · abc1234".to_string()),
                "a real repository keeps its identity even when counts are unavailable"
            );

            let (cx, _root, _calls) = fixture_with_status(
                cx,
                200,
                json!({
                    "repository": {"root": "", "branch": null, "head": null,
                                   "detached": false, "unborn": false},
                    "entries": [], "total": 0, "truncated": false,
                    "unavailable": "No repository",
                }),
                200,
            );
            assert!(
                cx.debug_bounds("source-control").is_some(),
                "the panel itself still renders"
            );
            assert!(
                cx.debug_bounds("source-control-identity").is_none(),
                "a missing repository shows no identity line"
            );
        }
    );

    crate::orion_test!(
        fn source_control_create_pr_is_ready_only_on_a_clean_synced_branch(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (cx, root, calls) = fixture(cx, 200, json!([]), 200);
            assert!(
                cx.debug_bounds("source-control-create-pr").is_some(),
                "a clean synced branch offers Create PR"
            );
            assert!(
                cx.debug_bounds("source-control-create-pr-blocked")
                    .is_none(),
                "the ready control is not marked blocked"
            );
            assert!(
                cx.debug_bounds("source-control-pr-fields").is_some(),
                "the explicit PR fields show while Create PR is the action"
            );
            fill_pr(cx, &root, "main", "Add the panel", "It ships.");
            let bounds = cx
                .debug_bounds("source-control-create-pr")
                .expect("the Create PR control");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            assert_eq!(
                posts(&calls),
                vec!["/api/git/create-pr".to_string()],
                "one click on a ready control sends exactly one create-pr POST"
            );
            assert_eq!(
                post_bodies(&calls),
                vec![json!({
                    "pane_id": "p1",
                    "base": "main",
                    "title": "Add the panel",
                    "body": "It ships.",
                })],
                "the wire body carries the three explicit values and nothing invented"
            );
            println!("QA create_pr ready: one POST with explicit base/title/body");
        }
    );

    crate::orion_test!(
        fn source_control_create_pr_without_its_fields_sends_nothing(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            // Clean and synced, so the control is ready by repository state, but
            // the reader has typed nothing: no blank `gh` argument is invented.
            let (cx, root, calls) = fixture(cx, 200, json!([]), 200);
            let bounds = cx
                .debug_bounds("source-control-create-pr")
                .expect("the Create PR control");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            assert_eq!(
                posts(&calls).len(),
                0,
                "an incomplete PR draft sends no request"
            );
            cx.update(|_window, app| {
                let panel = root.read(app).view.clone();
                assert_eq!(
                    panel.read(app).error(),
                    Some("Add a base branch, a title and a body first."),
                    "the reader is told which fields are missing"
                );
            });
            println!("QA create_pr blank draft: 0 POSTs, plain field copy");
        }
    );

    crate::orion_test!(
        fn source_control_create_pr_is_blocked_when_the_branch_is_not_synced(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let entries = json!([entry("src/a.rs", "unstaged", "M", json!(3), json!(1))]);
            let (cx, _root, calls) = fixture(cx, 200, entries, 200);
            assert!(
                cx.debug_bounds("source-control-create-pr-blocked")
                    .is_some(),
                "a dirty branch marks Create PR blocked"
            );
            assert!(
                cx.debug_bounds("source-control-create-pr").is_none(),
                "the blocked control is not exposed as ready"
            );
            let bounds = cx
                .debug_bounds("source-control-create-pr-blocked")
                .expect("the blocked Create PR control");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            assert_eq!(
                posts(&calls).len(),
                0,
                "a blocked control sends no create-pr POST"
            );
        }
    );

    crate::orion_test!(
        fn source_control_create_pr_is_blocked_in_every_unready_state(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            for (name, body) in [
                (
                    "unborn",
                    json!({
                        "repository": {"root": "/repo", "branch": null, "head": null,
                                       "detached": true, "unborn": true},
                        "entries": [], "upstream": null, "ahead": null, "behind": null,
                        "total": 0, "truncated": false, "unavailable": null,
                        "limits": {"max_files": 2000, "max_list_bytes": 1048576,
                                   "max_patch_bytes": 262144},
                    }),
                ),
                (
                    "unavailable",
                    json!({
                        "repository": {"root": "", "branch": null, "head": null,
                                       "detached": false, "unborn": false},
                        "entries": [], "upstream": null, "ahead": null, "behind": null,
                        "total": 0, "truncated": false, "unavailable": "No repository",
                        "limits": {"max_files": 2000, "max_list_bytes": 1048576,
                                   "max_patch_bytes": 262144},
                    }),
                ),
                (
                    "missing-upstream",
                    json!({
                        "repository": {"root": "/repo", "branch": "main", "head": "abc1234",
                                       "detached": false, "unborn": false},
                        "entries": [], "upstream": null, "ahead": null, "behind": null,
                        "total": 0, "truncated": false, "unavailable": null,
                        "limits": {"max_files": 2000, "max_list_bytes": 1048576,
                                   "max_patch_bytes": 262144},
                    }),
                ),
                (
                    "diverged",
                    json!({
                        "repository": {"root": "/repo", "branch": "main", "head": "abc1234",
                                       "detached": false, "unborn": false},
                        "entries": [], "upstream": "origin/main", "ahead": 1, "behind": 1,
                        "total": 0, "truncated": false, "unavailable": null,
                        "limits": {"max_files": 2000, "max_list_bytes": 1048576,
                                   "max_patch_bytes": 262144},
                    }),
                ),
            ] {
                let (cx, _root, calls) = fixture_with_status(cx, 200, body, 200);
                assert!(
                    cx.debug_bounds("source-control-create-pr-blocked")
                        .is_some(),
                    "{name}: Create PR is blocked"
                );
                assert!(
                    cx.debug_bounds("source-control-create-pr").is_none(),
                    "{name}: no ready control is fabricated"
                );
                assert!(
                    cx.debug_bounds("source-control-pr-fields").is_none(),
                    "{name}: no PR fields for a blocked state"
                );
                if let Some(bounds) = cx.debug_bounds("source-control-create-pr-blocked") {
                    cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
                    cx.run_until_parked();
                    cx.update(|window, app| window.render_frame(app));
                }
                assert_eq!(
                    posts(&calls).len(),
                    0,
                    "{name}: a blocked control sends nothing"
                );
                println!("QA create_pr blocked: {name}");
            }
        }
    );

    crate::orion_test!(
        fn a_failed_status_fetch_shows_error_and_retry_and_keeps_the_draft(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (cx, root, calls) = fixture(cx, 500, json!([]), 200);
            cx.update(|window, app| {
                let panel = root.read(app).view.clone();
                panel.update(app, |panel, cx| {
                    panel.message.update(cx, |input, cx| {
                        input.set_value("fix parsing  ", window, cx);
                    });
                    cx.notify();
                });
            });
            cx.update(|window, app| window.render_frame(app));

            assert!(
                cx.debug_bounds("source-control-error").is_some(),
                "a failed fetch has a plain-language error state"
            );
            assert!(
                cx.debug_bounds("source-control-retry").is_some(),
                "a failed fetch still offers Retry"
            );
            cx.update(|_window, app| {
                let panel = root.read(app).view.clone();
                assert_eq!(
                    panel.read(app).error(),
                    Some("Couldn't check the repository status."),
                    "the reader sees plain language, not a status code"
                );
                assert_eq!(
                    panel.read(app).message(app),
                    "fix parsing  ",
                    "the draft is byte-identical after a failure"
                );
            });
            assert_eq!(posts(&calls).len(), 0, "a failed GET sent no POST");
        }
    );

    crate::orion_test!(
        fn attach_reconnect_and_refresh_issue_no_posts(cx: &mut gpui_kit::TestAppContext) {
            let (cx, root, calls) = fixture(cx, 200, json!([]), 200);
            cx.update(|_window, app| {
                let panel = root.read(app).view.clone();
                panel.update(app, |panel, cx| {
                    panel.reconnect(cx);
                    panel.refresh(cx);
                    panel.attach(cx, panel.engine.clone().expect("engine"), "p2".to_string());
                });
            });
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            let sent = posts(&calls);
            println!("QA lifecycle POSTs: {sent:?}");
            assert!(
                sent.is_empty(),
                "connection lifecycle and refresh never dispatch a POST"
            );
            assert!(
                calls
                    .lock()
                    .expect("calls lock")
                    .iter()
                    .any(|(m, p, _)| m == "GET" && p.starts_with("/api/git/status")),
                "the lifecycle still asks for status"
            );
        }
    );

    crate::orion_test!(
        fn every_clickable_meets_the_44px_touch_target(cx: &mut gpui_kit::TestAppContext) {
            let entries = json!([
                entry("src/a.rs", "staged", "M", json!(3), json!(1)),
                entry("src/b.rs", "staged", "A", json!(5), json!(0)),
            ]);
            let (cx, root, _calls) = fixture(cx, 200, entries, 200);
            cx.update(|window, app| {
                let panel = root.read(app).view.clone();
                panel.update(app, |panel, cx| {
                    panel.message.update(cx, |input, cx| {
                        input.set_value("finish it", window, cx);
                    });
                    cx.notify();
                });
            });
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            assert_eq!(
                cx.update(|_window, app| root.read(app).view.read(app).primary_action(app)),
                PrimaryAction::Commit,
                "all staged with a message offers Commit"
            );
            for selector in [
                "source-control-stage-all",
                "source-control-create-pr-blocked",
                "source-control-primary",
                "source-control-row",
            ] {
                let bounds = cx
                    .debug_bounds(selector)
                    .unwrap_or_else(|| panic!("missing clickable {selector}"));
                println!(
                    "QA touch target {selector}: height={:?}",
                    bounds.size.height
                );
                assert!(
                    bounds.size.height >= px(TOUCH_TARGET_PX),
                    "{selector} is at least 44px tall"
                );
            }
            cx.update(|_window, app| {
                let panel = root.read(app).view.clone();
                panel.update(app, |panel, cx| {
                    panel.error = Some("That change could not be made.".to_string());
                    cx.notify();
                });
            });
            cx.update(|window, app| window.render_frame(app));
            let retry = cx.debug_bounds("source-control-retry").expect("Retry");
            println!(
                "QA touch target source-control-retry: height={:?}",
                retry.size.height
            );
            assert!(retry.size.height >= px(TOUCH_TARGET_PX));
        }
    );

    crate::orion_test!(
        fn a_failed_commit_keeps_the_draft_and_offers_retry(cx: &mut gpui_kit::TestAppContext) {
            let entries = json!([entry("src/a.rs", "staged", "M", json!(3), json!(1))]);
            let (cx, root, calls) = fixture(cx, 200, entries, 500);
            cx.update(|window, app| {
                let panel = root.read(app).view.clone();
                panel.update(app, |panel, cx| {
                    panel.message.update(cx, |input, cx| {
                        input.set_value("finish it  ", window, cx);
                    });
                    cx.notify();
                });
            });
            cx.update(|window, app| window.render_frame(app));
            let bounds = cx
                .debug_bounds("source-control-primary")
                .expect("the Commit action");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            println!("QA commit POSTs: {:?}", posts(&calls));
            assert_eq!(posts(&calls), vec!["/api/git/commit".to_string()]);
            assert!(cx.debug_bounds("source-control-error").is_some());
            assert!(cx.debug_bounds("source-control-retry").is_some());
            cx.update(|_window, app| {
                let panel = root.read(app).view.clone();
                assert_eq!(panel.read(app).message(app), "finish it  ");
            });
        }
    );

    crate::orion_test!(
        fn source_control_selects_diff_scope_from_panel_row(cx: &mut gpui_kit::TestAppContext) {
            let staged = json!([entry("src/b.rs", "staged", "A", json!(5), json!(0))]);
            let (cx, root, calls) = fixture(cx, 200, staged, 200);
            let bounds = cx
                .debug_bounds("source-control-row")
                .expect("the staged row");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            cx.update(|_window, app| {
                let changes = root.read(app).view.read(app).changes.clone();
                let changes = changes.read(app);
                assert_eq!(
                    changes.scope(),
                    RepoDiffScope::Staged,
                    "a staged row switches the diff scope to Staged"
                );
                assert_eq!(changes.selected_path(), Some("src/b.rs"));
            });
            assert_eq!(posts(&calls).len(), 0, "selecting a row sends no git POST");

            let unstaged = json!([entry("src/a.rs", "unstaged", "M", json!(3), json!(1))]);
            let (cx, root, calls) = fixture(cx, 200, unstaged, 200);
            cx.update(|_window, app| {
                let changes = root.read(app).view.read(app).changes.clone();
                changes.update(app, |view, cx| {
                    view.select_file_in_scope("src/other.rs", RepoDiffScope::Staged, cx);
                });
            });
            let bounds = cx
                .debug_bounds("source-control-row")
                .expect("the unstaged row");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            cx.update(|_window, app| {
                let changes = root.read(app).view.read(app).changes.clone();
                let changes = changes.read(app);
                assert_eq!(
                    changes.scope(),
                    RepoDiffScope::Workspace,
                    "an unstaged row switches the diff scope back to Workspace"
                );
                assert_eq!(changes.selected_path(), Some("src/a.rs"));
            });
            assert_eq!(posts(&calls).len(), 0, "selecting a row sends no git POST");
            println!(
                "QA panel row -> diff: staged=>Staged/b.rs, unstaged=>Workspace/a.rs, POSTs=0"
            );
        }
    );

    crate::orion_test!(
        fn an_unknown_area_does_not_guess_a_diff_scope(cx: &mut gpui_kit::TestAppContext) {
            let entries = json!([entry("src/z.rs", "unknown", "M", Value::Null, Value::Null)]);
            let (cx, root, calls) = fixture(cx, 200, entries, 200);
            cx.update(|_window, app| {
                let changes = root.read(app).view.read(app).changes.clone();
                changes.update(app, |view, cx| {
                    view.select_file_in_scope("src/keep.rs", RepoDiffScope::Staged, cx);
                });
            });
            cx.update(|_window, app| {
                let panel = root.read(app).view.clone();
                panel.update(app, |panel, cx| {
                    panel.select("src/z.rs".to_string(), SourceControlArea::Unknown, cx);
                });
            });
            cx.run_until_parked();
            cx.update(|_window, app| {
                let changes = root.read(app).view.read(app).changes.clone();
                let changes = changes.read(app);
                assert_eq!(changes.scope(), RepoDiffScope::Staged);
                assert_eq!(changes.selected_path(), Some("src/keep.rs"));
            });
            assert_eq!(posts(&calls).len(), 0);
            println!("QA unknown area: scope unchanged (staged), path unchanged, POSTs=0");
        }
    );

    crate::orion_test!(
        fn source_control_row_reveals_diff(cx: &mut gpui_kit::TestAppContext) {
            let entries = json!([entry("src/a.rs", "unstaged", "M", json!(3), json!(1))]);
            let (cx, root, calls) = fixture(cx, 200, entries, 200);
            assert!(
                cx.debug_bounds("source-control-row-selected").is_none(),
                "nothing is selected before the click"
            );
            let bounds = cx
                .debug_bounds("source-control-row")
                .expect("the changed row");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            assert!(
                cx.debug_bounds("source-control-row-selected").is_some(),
                "the clicked row is marked as selected"
            );
            assert!(
                cx.debug_bounds("source-control-row").is_none(),
                "the same row cannot stay an unmarked row"
            );
            cx.update(|_window, app| {
                let changes = root.read(app).view.read(app).changes.clone();
                let changes = changes.read(app);
                assert_eq!(changes.selected_path(), Some("src/a.rs"));
                assert_eq!(changes.scope(), RepoDiffScope::Workspace);
            });
            assert_eq!(posts(&calls).len(), 0, "revealing a diff sends no git POST");
            println!("QA row reveal: selected marker present, path=src/a.rs, POSTs=0");
        }
    );

    crate::orion_test!(
        fn source_control_unavailable(cx: &mut gpui_kit::TestAppContext) {
            assert_eq!(
                unavailable_message("git status . failed: fatal: not a git repository ."),
                "Source Control could not read this repository.",
                "raw git stderr becomes one plain sentence"
            );
            assert_eq!(
                unavailable_message("No repository"),
                "No repository",
                "already-plain copy passes through"
            );

            let stderr = json!({
                "repository": {
                    "root": "C:/tmp/plain",
                    "branch": null,
                    "head": null,
                    "detached": true,
                    "unborn": true,
                },
                "entries": [],
                "upstream": null,
                "ahead": null,
                "behind": null,
                "total": 0,
                "truncated": false,
                "unavailable": "git status . failed: fatal: not a git repository .",
                "limits": {
                    "max_files": 2000,
                    "max_list_bytes": 1048576,
                    "max_patch_bytes": 262144,
                },
            });
            let (cx, _root, calls) = fixture_with_status(cx, 200, stderr, 200);
            assert!(
                cx.debug_bounds("source-control-unavailable").is_some(),
                "the unavailable block renders"
            );
            let retry = cx
                .debug_bounds("source-control-unavailable-retry")
                .expect("the unavailable Retry control");
            let copy = cx
                .debug_bounds("source-control-unavailable-copy")
                .expect("the unavailable sentence");
            let panel = cx.debug_bounds("source-control").expect("the panel bounds");
            assert!(
                retry.origin.y >= copy.origin.y + copy.size.height,
                "the Retry sits below the sentence, not beside it where a 300px column clips it"
            );
            assert!(
                retry.origin.x + retry.size.width <= panel.origin.x + panel.size.width + px(0.5),
                "the Retry stays inside the panel"
            );
            let gets_before = calls
                .lock()
                .expect("calls lock")
                .iter()
                .filter(|(method, _, _)| method == "GET")
                .count();
            cx.simulate_click(retry.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            let gets_after = calls
                .lock()
                .expect("calls lock")
                .iter()
                .filter(|(method, _, _)| method == "GET")
                .count();
            assert_eq!(
                gets_after,
                gets_before + 1,
                "Retry asks for the status once"
            );
            assert_eq!(posts(&calls).len(), 0, "the unavailable Retry never POSTs");
            println!(
                "QA unavailable: sentence above Retry inside the panel, GETs {gets_before}->{gets_after}, POSTs=0"
            );
        }
    );

    crate::orion_test!(
        fn source_control_identity_is_readable(cx: &mut gpui_kit::TestAppContext) {
            assert_eq!(display_root("/repo"), "/repo", "a short root is untouched");
            assert_eq!(
                display_root("C:/rust-projects/orion"),
                "orion",
                "a long posix root keeps its last segment"
            );
            assert_eq!(
                display_root("G:\\Temp\\tmp\\opencode\\f3\\repo\\"),
                "repo",
                "a long windows root keeps its last segment"
            );

            let long: RepoDiffRepository = serde_json::from_value(json!({
                "root": "G:/Temp/tmp/opencode/f3/repo",
                "branch": "feature/f3-source-control",
                "head": "abc1234def5678",
                "detached": false,
                "unborn": false,
            }))
            .expect("a long-root repository");
            assert_eq!(
                header_identity(&long),
                "repo · feature/f3-source-control · abc1234",
                "the short HEAD stays visible in the narrow column"
            );

            let short: RepoDiffRepository = serde_json::from_value(json!({
                "root": "/repo",
                "branch": "main",
                "head": "abc1234def5678",
                "detached": false,
                "unborn": false,
            }))
            .expect("a short-root repository");
            assert_eq!(
                header_identity(&short),
                "/repo · main · abc1234",
                "the todo-13 identity string is unchanged"
            );
            let (cx, _root, _calls) = fixture_with_status(cx, 200, status_payload(json!([])), 200);
            assert!(cx.debug_bounds("source-control-identity").is_some());
            println!("QA identity: long root -> repo, HEAD=abc1234, /repo unchanged");
        }
    );

    #[::core::prelude::v1::test]
    fn malformed_status_is_an_error_not_a_panic() {
        let bad = json!({ "entries": "not-a-list" });
        assert!(SourceControlStatus::parse(&bad).is_err());
        let unknown = SourceControlStatus::parse(&status_payload(json!([entry(
            "src/z.rs",
            "unstaged",
            "Z",
            Value::Null,
            Value::Null
        ),])))
        .expect("unknown letter still parses");
        let parsed_entry: &SourceControlEntry = &unknown.entries[0];
        assert_eq!(parsed_entry.status, RepoDiffStatus::Unknown);
        assert_eq!(parsed_entry.status.mark(), RepoDiffStatus::Unknown.mark());
        assert_eq!(count_label(parsed_entry), "no counts");
        let failed = ActionResult::Failed;
        assert_eq!(
            crate::source_control_entities::draft_after_action("keep  ", failed),
            "keep  "
        );
        println!(
            "QA malformed input: error + Unknown mark {} with no panic",
            parsed_entry.status.mark()
        );
    }

    #[::core::prelude::v1::test]
    fn action_request_maps_every_primary_action() {
        assert_eq!(
            action_request(PrimaryAction::StageAll, "p1", "", PrDraft::default()).map(|(p, _)| p),
            Some("/api/git/stage-all")
        );
        assert_eq!(
            action_request(PrimaryAction::Commit, "p1", "msg", PrDraft::default())
                .map(|(p, body)| (p, body["message"].clone())),
            Some(("/api/git/commit", json!("msg")))
        );
        for (action, path) in [
            (PrimaryAction::Push, "/api/git/push"),
            (PrimaryAction::Pull, "/api/git/pull"),
            (PrimaryAction::Sync, "/api/git/sync"),
        ] {
            assert_eq!(
                action_request(action, "p1", "", PrDraft::default()).map(|(p, _)| p),
                Some(path)
            );
        }

        // Create PR is the one action with explicit fields. An incomplete
        // draft sends nothing; a complete one sends exactly those words.
        let draft = PrDraft {
            base: "main",
            title: "Add the panel",
            body: "It ships.",
        };
        assert!(action_request(PrimaryAction::CreatePr, "p1", "", PrDraft::default()).is_none());
        assert_eq!(
            action_request(PrimaryAction::CreatePr, "p1", "", draft),
            Some((
                "/api/git/create-pr",
                json!({
                    "pane_id": "p1",
                    "base": "main",
                    "title": "Add the panel",
                    "body": "It ships.",
                })
            ))
        );
        assert!(action_request(PrimaryAction::None, "p1", "", PrDraft::default()).is_none());
        println!("QA action mapping: seven states, None and a blank PR draft send nothing");
    }

    crate::orion_test!(
        fn commit_history_and_branch_compare_open_the_review_diff(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let repository = json!({
                "root": "/repo",
                "branch": "feature",
                "head": "abc1234",
                "detached": false,
                "unborn": false,
            });
            let history = json!({
                "repository": repository,
                "commits": [
                    {
                        "sha": "2222222222222222222222222222222222222222",
                        "short": "2222222",
                        "author": "Grace",
                        "date": "2026-12-02T10:00:00Z",
                        "subject": "Second change",
                    },
                    {
                        "sha": "1111111111111111111111111111111111111111",
                        "short": "1111111",
                        "author": "Ada",
                        "date": "2026-12-01T10:00:00Z",
                        "subject": "First change",
                    }
                ],
                "total": 2,
                "truncated": false,
                "unavailable": null,
                "limits": { "max_commits": 100 },
            });
            let compare = json!({
                "repository": repository,
                "base": "main",
                "base_sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "merge_base": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "head": "feature",
                "head_sha": "cccccccccccccccccccccccccccccccccccccccc",
                "ahead": 2,
                "behind": 1,
                "commits": [],
                "total": 2,
                "truncated": false,
                "unavailable": null,
                "limits": { "max_commits": 100 },
            });
            let staged = json!([entry("src/a.rs", "staged", "M", json!(1), json!(0))]);
            let (cx, root, calls) = fixture_with_git(
                cx,
                200,
                status_payload(staged),
                200,
                history,
                compare,
                Value::Null,
            );

            for selector in [
                "source-control-commits",
                "source-control-commit:2222222222222222222222222222222222222222",
                "source-control-compare",
                "source-control-compare-button",
                "source-control-pr-section",
            ] {
                assert!(
                    cx.debug_bounds(selector).is_some(),
                    "missing stable selector {selector}"
                );
            }

            let commit = cx
                .debug_bounds("source-control-commit:2222222222222222222222222222222222222222")
                .expect("the newest commit row");
            cx.simulate_click(commit.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            let changes = cx.update(|_window, app| root.read(app).view.read(app).changes.clone());
            cx.update(|_window, app| {
                assert_eq!(
                    changes.read(app).scope(),
                    RepoDiffScope::Commit,
                    "a commit opens a two-commit diff"
                );
                assert_eq!(
                    changes.read(app).base(),
                    Some("2222222222222222222222222222222222222222^")
                );
                assert_eq!(
                    changes.read(app).head(),
                    Some("2222222222222222222222222222222222222222")
                );
            });
            let files_gets = gets(&calls);
            assert!(
                files_gets.iter().any(|path| {
                    path.starts_with("/api/workspace/diff/files")
                        && path.contains("scope=commit")
                        && path.contains("base=2222222222222222222222222222222222222222%5E")
                }),
                "the commit row asks for its own file list at once, not on the next poll: {files_gets:?}"
            );

            cx.update(|window, app| {
                let panel = root.read(app).view.clone();
                panel.update(app, |panel, cx| {
                    panel
                        .compare_base
                        .update(cx, |input, cx| input.set_value("main", window, cx));
                });
            });
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            let button = cx
                .debug_bounds("source-control-compare-button")
                .expect("the Compare control");
            cx.simulate_click(button.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            assert!(
                gets(&calls)
                    .iter()
                    .any(|path| path.starts_with("/api/git/compare") && path.contains("base=main")),
                "Compare asks for the named base: {:?}",
                gets(&calls)
            );
            cx.update(|_window, app| {
                assert_eq!(
                    changes.read(app).base(),
                    Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
                    "the branch diff starts at the merge base"
                );
                assert_eq!(
                    changes.read(app).head(),
                    Some("cccccccccccccccccccccccccccccccccccccccc"),
                    "the branch diff ends at the checked-out head"
                );
            });
            assert_eq!(posts(&calls).len(), 0, "history and compare are reads");
            println!("QA source control: commit and base comparison open the Review diff");
        }
    );

    crate::orion_test!(
        fn pull_request_link_appears_only_after_an_explicit_load(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let pr = json!({
                "number": 42,
                "title": "Source control parity",
                "state": "OPEN",
                "url": "https://github.com/noemarch/orion/pull/42",
                "draft": false,
                "author": "hamzrahraihan",
                "base": "main",
                "head": "feat/source-control",
                "body": "A read-only view.",
                "comments": [
                    {"author": "ada", "body": "Looks good.", "created_at": "2026-12-06T09:00:00Z"}
                ],
                "reviews": [],
                "checks": [
                    {"name": "ci", "status": "COMPLETED", "conclusion": "SUCCESS"}
                ],
                "mergeable": "MERGEABLE",
                "merge_state": "CLEAN",
                "updated_at": "2026-12-06T10:00:00Z",
            });
            let staged = json!([entry("src/a.rs", "staged", "M", json!(1), json!(0))]);
            let (cx, _root, calls) = fixture_with_git(
                cx,
                200,
                status_payload(staged),
                200,
                json!({"commits": [], "total": 0, "unavailable": null}),
                Value::Null,
                pr,
            );

            assert!(
                !gets(&calls)
                    .iter()
                    .any(|path| path.starts_with("/api/git/pr")),
                "attaching never reaches GitHub: {:?}",
                gets(&calls)
            );
            assert!(
                cx.debug_bounds("source-control-pr-link").is_none(),
                "no PR link is shown before the reader asks"
            );
            let load = cx
                .debug_bounds("source-control-load-pr")
                .expect("the Load PR control");
            cx.simulate_click(load.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            assert!(
                gets(&calls)
                    .iter()
                    .any(|path| path.starts_with("/api/git/pr")),
                "Load PR reads the current branch's pull request"
            );
            assert!(
                cx.debug_bounds("source-control-pr-link").is_some(),
                "the read-only PR view shows its link"
            );
            assert!(
                cx.debug_bounds("source-control-pr-title").is_some(),
                "the read-only PR view shows its title"
            );
            assert_eq!(posts(&calls).len(), 0, "the PR view never posts");
            println!("QA source control: PR link appears only after an explicit load");
        }
    );
}
