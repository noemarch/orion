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
    count_label, primary_action, PrimaryAction, SourceControlArea, SourceControlState,
    SourceControlStatus,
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

/// The one wire request for a primary action. `None` means there is nothing
/// the reader asked to send: no POST is fabricated from a missing action.
fn action_request(
    action: PrimaryAction,
    pane_id: &str,
    message: &str,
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
        PrimaryAction::CreatePr => Some(("/api/git/create-pr", base)),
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
    _message_subscription: Subscription,
    _changes_subscription: Subscription,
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
            _message_subscription: message_subscription,
            _changes_subscription: changes_subscription,
        }
    }

    /// Wire the runtime and pane. This issues a status GET at most; no POST,
    /// and no dispatch of the draft the reader may already have typed.
    pub fn attach(&mut self, cx: &mut Context<Self>, engine: Arc<dyn Runtime>, pane_id: String) {
        self.engine = Some(engine);
        self.pane_id = pane_id;
        self.refresh(cx);
    }

    /// Ask for fresh status. A GET only; the draft stays where the reader put
    /// it and no git action runs.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pending = true;
        self.pump_refresh(cx);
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

    /// Clear a failure and ask again. Still a GET only.
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.refresh(cx);
    }

    /// The only mutation seam. Called from click handlers and nowhere else.
    fn post(&mut self, path: &'static str, body: Value, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { engine.http("POST", path, &body) })
                .await;
            let _ = view.update(cx, |view, cx| {
                let (code, _) = answer;
                if code == 200 {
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

    /// The words currently in the Message box. Exposed for tests and for the
    /// mount that preserves the draft across mode switches.
    pub fn message(&self, cx: &App) -> String {
        self.message.read(cx).value().to_string()
    }

    /// Focus the Message input so typing lands in the draft.
    pub fn focus_message(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.message.read(cx).focus_handle(cx).focus(window, cx);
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
                        let (path, body) =
                            action_request(PrimaryAction::CreatePr, &this.pane_id, "")
                                .expect("create-pr has a request");
                        this.post(path, body, cx);
                        cx.notify();
                    })),
            )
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
                        let (path, body) =
                            action_request(PrimaryAction::StageAll, &this.pane_id, "")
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
                        if let Some((path, body)) =
                            action_request(action, &this.pane_id, &this.message(cx))
                        {
                            this.post(path, body, cx);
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

    type FixtureCalls = Arc<Mutex<Vec<(String, String)>>>;
    type Fixture<'a> = (
        &'a mut gpui_kit::VisualTestContext,
        Entity<SourceControlRoot>,
        FixtureCalls,
    );

    struct FixtureRuntime {
        status_code: u16,
        status_body: Value,
        post_code: u16,
        calls: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl Runtime for FixtureRuntime {
        fn identity(&self) -> Value {
            json!({ "version": "fixture", "protocol": 1 })
        }

        fn http(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
            self.calls
                .lock()
                .expect("calls lock")
                .push((method.to_string(), path.to_string()));
            if method == "GET" && path.starts_with("/api/git/status") {
                return if self.status_code == 200 {
                    (200, self.status_body.clone())
                } else {
                    (self.status_code, Value::Null)
                };
            }
            if method == "POST" && path.starts_with("/api/git/") {
                let _ = body;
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
        let calls = Arc::new(Mutex::new(Vec::new()));
        let runtime: Arc<dyn Runtime> = Arc::new(FixtureRuntime {
            status_code,
            status_body,
            post_code,
            calls: calls.clone(),
        });
        let (root, cx) = cx.add_window_view(|window, cx| {
            let changes = cx.new(ChangesView::new);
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

    fn posts(calls: &Arc<Mutex<Vec<(String, String)>>>) -> Vec<String> {
        calls
            .lock()
            .expect("calls lock")
            .iter()
            .filter(|(method, _)| method == "POST")
            .map(|(_, path)| path.clone())
            .collect()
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
            let (cx, _root, calls) = fixture(cx, 200, json!([]), 200);
            assert!(
                cx.debug_bounds("source-control-create-pr").is_some(),
                "a clean synced branch offers Create PR"
            );
            assert!(
                cx.debug_bounds("source-control-create-pr-blocked")
                    .is_none(),
                "the ready control is not marked blocked"
            );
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
                    .any(|(m, p)| m == "GET" && p.starts_with("/api/git/status")),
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
                .filter(|(method, _)| method == "GET")
                .count();
            cx.simulate_click(retry.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, app| window.render_frame(app));
            let gets_after = calls
                .lock()
                .expect("calls lock")
                .iter()
                .filter(|(method, _)| method == "GET")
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
            crate::source_control_entities::message_survives_failure("keep  ", failed),
            "keep  "
        );
        assert!(!crate::source_control_entities::no_auto_dispatch_on_attach(
            crate::source_control_entities::ConnectionEvent::Attached,
            "keep  ",
        ));
        println!(
            "QA malformed input: error + Unknown mark {} with no panic",
            parsed_entry.status.mark()
        );
    }

    #[::core::prelude::v1::test]
    fn action_request_maps_every_primary_action() {
        assert_eq!(
            action_request(PrimaryAction::StageAll, "p1", "").map(|(p, _)| p),
            Some("/api/git/stage-all")
        );
        assert_eq!(
            action_request(PrimaryAction::Commit, "p1", "msg")
                .map(|(p, body)| (p, body["message"].clone())),
            Some(("/api/git/commit", json!("msg")))
        );
        for (action, path) in [
            (PrimaryAction::Push, "/api/git/push"),
            (PrimaryAction::Pull, "/api/git/pull"),
            (PrimaryAction::Sync, "/api/git/sync"),
            (PrimaryAction::CreatePr, "/api/git/create-pr"),
        ] {
            assert_eq!(action_request(action, "p1", "").map(|(p, _)| p), Some(path));
        }
        assert!(action_request(PrimaryAction::None, "p1", "").is_none());
        println!("QA action mapping: seven states, None sends nothing");
    }
}
