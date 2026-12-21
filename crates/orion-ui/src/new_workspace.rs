//! New Workspace flow: the folder browser and the agent picker.
//!
//! The modal posts `POST /api/workspace/create` with `{cwd, label?, agent:
//! {kind}}`; the Engine starts the agent, records the Workspace/Tab/Pane, and
//! returns the new ids. Folder browsing uses
//! `GET /api/workspace/directories?path=…` and the agent picker uses
//! `GET /api/agents` (`{agents: [{kind, label, installed}]}`).

use serde_json::Value;

use crate::theme::Theme;
use crate::widgets::FormField;
use gpui_kit::assets::IconName;
use gpui_kit::base::component_traits::Disableable;
use gpui_kit::base::StyledExt;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::{div, px, Context, FocusHandle, Render, Styled, Window};
use orion_core::runtime::Runtime;
use serde_json::json;
use std::sync::Arc;

/// One agent the New Workspace picker can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentChoice {
    pub kind: String,
    pub label: String,
    pub installed: bool,
}

impl AgentChoice {
    /// A short written hint for the picker row.
    pub fn hint(&self) -> &'static str {
        if self.installed {
            "Installed"
        } else {
            "Not on PATH"
        }
    }
}

/// Projects `GET /api/agents` into picker rows, in the route's order.
pub fn agent_choices(agents_body: &Value) -> Vec<AgentChoice> {
    let Some(agents) = agents_body.get("agents").and_then(Value::as_array) else {
        return Vec::new();
    };
    agents
        .iter()
        .filter_map(|agent| {
            let kind = agent.get("kind").and_then(Value::as_str)?.to_string();
            let label = agent
                .get("label")
                .and_then(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .unwrap_or(&kind)
                .to_string();
            let installed = agent
                .get("installed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Some(AgentChoice {
                kind,
                label,
                installed,
            })
        })
        .collect()
}

/// Where the folder browser starts: the explicit recent directory, else the
/// focused workspace's cwd, else any open workspace's cwd, else home.
///
/// Blank entries are ignored so an empty saved setting does not strand the
/// picker at a path it cannot read.
pub fn recent_directory(
    explicit: Option<&str>,
    focused_workspace_cwd: Option<&str>,
    any_workspace_cwd: Option<&str>,
    home: &str,
) -> String {
    [
        explicit,
        focused_workspace_cwd,
        any_workspace_cwd,
        Some(home),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|path| !path.is_empty())
    .unwrap_or_default()
    .to_string()
}

/// What the picker reports after `POST /api/workspace/create`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewWorkspaceEvent {
    Created(String),
}

/// One known project from `GET /api/projects`, offered above the folder browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChoice {
    pub id: String,
    pub label: String,
    pub path: String,
    pub is_git: bool,
    pub thread_count: u64,
}

/// Projects `GET /api/projects` into picker rows, in the route's order.
pub fn project_choices(projects_body: &Value) -> Vec<ProjectChoice> {
    let Some(projects) = projects_body.get("projects").and_then(Value::as_array) else {
        return Vec::new();
    };
    projects
        .iter()
        .filter_map(|project| {
            let id = project.get("id").and_then(Value::as_str)?.to_string();
            let path = project.get("path").and_then(Value::as_str)?.to_string();
            let label = project
                .get("label")
                .and_then(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| path.clone());
            Some(ProjectChoice {
                id,
                label,
                path,
                is_git: project
                    .get("is_git")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                thread_count: project
                    .get("thread_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            })
        })
        .collect()
}

/// The worktree choice is fixed when the thread opens; the modal names the three answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeMode {
    None,
    New,
    Existing,
}

impl WorktreeMode {
    /// The wire spelling of `worktree.mode`.
    pub fn wire(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::New => "new",
            Self::Existing => "existing",
        }
    }
}

/// The branch labels `GET /api/worktree/list` reports for the worktrees that already exist.
/// Git answers `refs/heads/<name>`, so the ref prefix is stripped once here.
pub fn branch_names(worktrees_body: &Value) -> Vec<String> {
    let Some(worktrees) = worktrees_body.get("worktrees").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for worktree in worktrees {
        let Some(branch) = worktree.get("branch").and_then(Value::as_str) else {
            continue;
        };
        let name = branch.strip_prefix("refs/heads/").unwrap_or(branch);
        if !name.is_empty() && !names.iter().any(|known| known == name) {
            names.push(name.to_string());
        }
    }
    names
}

impl gpui_kit::EventEmitter<NewWorkspaceEvent> for NewWorkspaceModal {}

/// The folder-browser + agent-picker modal behind `POST /api/workspace/create`.
///
/// The app opens it with [`NewWorkspaceModal::open_with_focus`] and listens for
/// [`NewWorkspaceEvent::Created`] to focus the returned pane. The modal never
/// touches the sidebar directly; the Engine snapshot is the only source of
/// truth.
pub struct NewWorkspaceModal {
    engine: Option<Arc<dyn Runtime>>,
    open: bool,
    cwd: String,
    parent: Option<String>,
    directories: Vec<String>,
    projects: Vec<ProjectChoice>,
    agents: Vec<AgentChoice>,
    selected_agent: Option<String>,
    worktree_mode: WorktreeMode,
    branches: Vec<String>,
    branch_input: Entity<InputState>,
    _branch_subscription: Subscription,
    error: Option<String>,
    focus_handle: FocusHandle,
    opener_focus: Option<FocusHandle>,
    row_seq: usize,
}

impl NewWorkspaceModal {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let branch_input = cx.new(|cx| InputState::new(window, cx).placeholder("Branch name"));
        let branch_subscription = cx.subscribe(
            &branch_input,
            |_this, _input: Entity<InputState>, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        Self {
            engine: None,
            open: false,
            cwd: String::new(),
            parent: None,
            directories: Vec::new(),
            projects: Vec::new(),
            agents: Vec::new(),
            selected_agent: None,
            worktree_mode: WorktreeMode::None,
            branches: Vec::new(),
            branch_input,
            _branch_subscription: branch_subscription,
            error: None,
            focus_handle: cx.focus_handle(),
            opener_focus: None,
            row_seq: 0,
        }
    }

    pub fn attach(&mut self, engine: Arc<dyn Runtime>) {
        self.engine = Some(engine);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open the picker at `start` (or home when blank) and load agents.
    pub fn open_at(&mut self, start: Option<String>) {
        self.open = true;
        self.error = None;
        // A stale listing from the previous open must not mask a missing recent
        // folder: clear it so `load` decides whether `cwd` is usable.
        self.cwd.clear();
        self.parent = None;
        self.directories.clear();
        self.worktree_mode = WorktreeMode::None;
        self.branches.clear();
        self.load_projects();
        self.load_agents();
        let start = start
            .filter(|path| !path.trim().is_empty())
            .unwrap_or_else(|| "~".to_string());
        self.load(&start);
        // A moved or deleted recent folder should not strand the picker.
        if self.cwd.is_empty() {
            self.load("~");
        }
    }

    pub fn open_with_focus(
        &mut self,
        opener: Option<FocusHandle>,
        start: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.opener_focus = opener;
        self.open_at(start);
        cx.notify();
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    fn next_row_id(&mut self) -> usize {
        let id = self.row_seq;
        self.row_seq += 1;
        id
    }

    fn load(&mut self, path: &str) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let route = format!(
            "/api/workspace/directories?path={}",
            crate::files_entities::url_encode(path)
        );
        let (status, body) = engine.http("GET", &route, &Value::Null);
        if status != 200 {
            self.error = Some(error_message(&body, "That folder could not be read."));
            return;
        }
        match crate::files_entities::DirectoryListing::parse(&body) {
            Ok(listing) => {
                self.cwd = listing.path;
                self.parent = listing.parent;
                self.directories = listing.directories;
                self.error = None;
                self.load_branches();
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// `GET /api/projects`: the project picker's rows. An older engine without the route simply
    /// offers no known projects, and the folder browser still works.
    fn load_projects(&mut self) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let (status, body) = engine.http("GET", "/api/projects", &Value::Null);
        if status == 200 {
            self.projects = project_choices(&body);
        }
    }

    /// `GET /api/worktree/list?path=…`: the worktrees that already exist for this folder. A
    /// folder that is not a git repository answers an empty list, so no flag is needed.
    fn load_branches(&mut self) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        if self.cwd.trim().is_empty() {
            self.branches.clear();
            return;
        }
        let route = format!(
            "/api/worktree/list?path={}",
            crate::files_entities::url_encode(&self.cwd)
        );
        let (status, body) = engine.http("GET", &route, &Value::Null);
        if status == 200 {
            self.branches = branch_names(&body);
        } else {
            self.branches.clear();
        }
    }

    fn load_agents(&mut self) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let (status, body) = engine.http("GET", "/api/agents", &Value::Null);
        if status != 200 {
            return;
        }
        self.agents = agent_choices(&body);
        if self.selected_agent.as_ref().is_none_or(|kind| {
            !self
                .agents
                .iter()
                .any(|agent| &agent.kind == kind && agent.installed)
        }) {
            self.selected_agent = self
                .agents
                .iter()
                .find(|agent| agent.installed)
                .map(|agent| agent.kind.clone());
        }
    }

    fn navigate(&mut self, name: &str) {
        let next = crate::files_entities::join_path(&self.cwd, name);
        self.load(&next);
    }

    fn go_up(&mut self) {
        if let Some(parent) = self.parent.clone() {
            self.load(&parent);
        }
    }

    fn go_home(&mut self) {
        self.load("~");
    }

    fn create(&mut self, open_thread: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let Some(kind) = self.selected_agent.clone() else {
            self.error = Some("Choose an installed agent first.".to_string());
            cx.notify();
            return;
        };
        if self.cwd.trim().is_empty() {
            self.error = Some("Choose a folder first.".to_string());
            cx.notify();
            return;
        }
        let branch = self.branch_input.read(cx).value().trim().to_string();
        // A new branch may be named or left to the engine's default; an existing branch must be
        // named, because checking out implies choosing which one.
        if open_thread && self.worktree_mode == WorktreeMode::Existing && branch.is_empty() {
            self.error =
                Some("Choose the existing branch the thread should check out.".to_string());
            cx.notify();
            return;
        }
        // A thread is the durable record; a plain workspace is the old path, kept as a
        // secondary action so the modal still opens one when the user does not want a thread.
        let (path, body) = if open_thread {
            let mut body = json!({ "project_path": self.cwd, "agent": { "kind": kind } });
            if self.worktree_mode != WorktreeMode::None {
                let mut worktree = json!({ "mode": self.worktree_mode.wire() });
                if !branch.is_empty() {
                    worktree["branch"] = json!(branch);
                }
                body["worktree"] = worktree;
            }
            ("/api/thread/create", body)
        } else {
            (
                "/api/workspace/create",
                json!({ "cwd": self.cwd, "agent": { "kind": kind } }),
            )
        };
        orion_core::trace::begin();
        orion_core::trace::record_with(
            orion_core::trace::Event::WorkspaceOpenClicked,
            Some(format!("{kind} in {}", self.cwd)),
        );
        let (status, response) = engine.http("POST", path, &body);
        if status != 200 {
            self.error = Some(error_message(
                &response,
                if open_thread {
                    "The thread could not be opened."
                } else {
                    "The workspace could not be opened."
                },
            ));
            cx.notify();
            return;
        }
        let _ = engine.http(
            "PUT",
            "/api/preferences",
            &json!({ "settings": { "recentDirectory": self.cwd } }),
        );
        let pane_id = response
            .get("pane_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        self.open = false;
        self.opener_focus = None;
        if let Some(pane_id) = pane_id {
            cx.emit(NewWorkspaceEvent::Created(pane_id));
        }
        cx.notify();
    }
}

/// The Engine's plain-language message from an error body, or `fallback`.
pub(crate) fn error_message(body: &Value, fallback: &str) -> String {
    body.get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or(fallback)
        .to_string()
}

impl Render for NewWorkspaceModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.open && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window, cx);
        }
        let theme = Theme::current();
        let scale = theme.density_scale();
        let _row_h = theme.row_height() * scale;
        let can_create = self.selected_agent.is_some() && !self.cwd.trim().is_empty();
        let cwd = self.cwd.clone();
        let parent = self.parent.clone();
        let error = self.error.clone();
        let directories = self.directories.clone();
        let agents = self.agents.clone();
        let selected = self.selected_agent.clone();
        let projects = self.projects.clone();
        let mode = self.worktree_mode;
        let branches = self.branches.clone();

        // A known project is one click: it points the folder browser at the project's path, and
        // the worktree choices below then describe that repository.
        let project_rows = projects
            .iter()
            .map(|project| {
                let path = project.path.clone();
                let count = project.thread_count;
                let label = format!(
                    "{} · {count} thread{}",
                    project.label,
                    if count == 1 { "" } else { "s" }
                );
                Button::new(format!("new-workspace-project-{}", project.id))
                    .label(label)
                    .secondary()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.load(&path);
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();

        // The worktree is fixed when the thread opens; the modal names the three answers.
        let worktree_modes = [
            (WorktreeMode::None, "Run in the project folder"),
            (WorktreeMode::New, "New branch"),
            (WorktreeMode::Existing, "Existing branch"),
        ];
        let mode_index = worktree_modes
            .iter()
            .position(|(choice, _)| *choice == mode);
        let worktree_choices = worktree_modes
            .iter()
            .map(|(choice, label)| {
                Radio::new(format!("new-workspace-worktree-{}", choice.wire()))
                    .label(*label)
                    .checked(mode == *choice)
            })
            .collect::<Vec<_>>();
        let branch_rows = branches
            .iter()
            .map(|name| {
                let name_for_click = name.clone();
                let input = self.branch_input.clone();
                Button::new(format!("new-workspace-branch-{name}"))
                    .label(name.clone())
                    .secondary()
                    .on_click(cx.listener(move |_, _, window, cx| {
                        input.update(cx, |state, cx| {
                            state.set_value(name_for_click.clone(), window, cx);
                        });
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        let branch_hint = if branches.is_empty() {
            "No other worktrees yet — type a branch name."
        } else {
            "Existing branches — pick one or type another."
        };

        // A folder is a button: the row opens the folder, and the kit's
        // text button carries the chevron and the name in one label.
        let directory_rows = directories
            .iter()
            .map(|name| {
                let name_for_click = name.clone();
                let row_id = self.next_row_id();
                Button::new(format!("new-workspace-dir-{row_id}"))
                    .label(name.clone())
                    .icon(IconName::ChevronRight)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate(&name_for_click);
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();

        // The agent list is one choice out of many: the kit's radio group
        // owns the selection, and an agent that is not installed stays
        // unselectable — the handler ignores the change, so the group's
        // selected index keeps pointing at the agent that can be used.
        let selected_index = agents
            .iter()
            .position(|agent| selected.as_deref() == Some(agent.kind.as_str()));
        let agent_choices = agents.iter().map(|agent| {
            let kind = agent.kind.clone();
            let label = if agent.installed {
                agent.label.clone()
            } else {
                format!("{} — {}", agent.label, agent.hint())
            };
            Radio::new(format!("new-workspace-agent-{kind}"))
                .label(label)
                .checked(selected.as_deref() == Some(kind.as_str()))
                .disabled(!agent.installed)
        });

        crate::modal_shell::ModalShell::new(
            "new-workspace",
            "New thread",
            &self.focus_handle,
            self.opener_focus.clone(),
            520.0,
            680.0,
            div()
                .v_flex()
                .gap(px(10.0 * scale))
                .when(!project_rows.is_empty(), |el| {
                    el.child(
                        div()
                            .v_flex()
                            .gap(px(8.0 * scale))
                            .border_b_1()
                            .border_color(theme.border)
                            .pb(px(8.0 * scale))
                            .child(
                                div()
                                    .text_size(px(theme.font_ui_caption()))
                                    .text_color(theme.text_dim)
                                    .child("Projects"),
                            )
                            .child(
                                div()
                                    .id("new-workspace-projects")
                                    .debug_selector(|| "new-workspace-projects".to_string())
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .children(project_rows),
                            ),
                    )
                })
                .child(
                    div()
                        .v_flex()
                        .gap(px(8.0 * scale))
                        .border_b_1()
                        .border_color(theme.border)
                        .pb(px(8.0 * scale))
                        .child(
                            div()
                                .text_size(px(theme.font_ui_caption()))
                                .text_color(theme.text_dim)
                                .child("Folder"),
                        )
                        .child(
                            div()
                                .text_size(px(theme.font_ui_caption()))
                                .text_color(theme.text_dim)
                                .child(cwd.clone()),
                        )
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.0 * scale))
                                .child(
                                    Button::new("new-workspace-home")
                                        .label("Home")
                                        .secondary()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.go_home();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("new-workspace-up")
                                        .label("Up")
                                        .secondary()
                                        .disabled(parent.is_none())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.go_up();
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id("new-workspace-directories")
                                .debug_selector(|| "new-workspace-directories".to_string())
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(directory_rows),
                        ),
                )
                .child(
                    div()
                        .v_flex()
                        .gap(px(8.0 * scale))
                        .child(
                            div()
                                .text_size(px(theme.font_ui_caption()))
                                .text_color(theme.text_dim)
                                .child("Agent"),
                        )
                        .child(
                            div()
                                .id("new-workspace-agent-scroll")
                                .flex()
                                .flex_col()
                                .child(
                                    RadioGroup::new("new-workspace-agents")
                                        .children(agent_choices)
                                        .selected_index(selected_index)
                                        .on_change(cx.listener(|this, index: &usize, _, cx| {
                                            if let Some(agent) = this.agents.get(*index) {
                                                if agent.installed {
                                                    this.selected_agent = Some(agent.kind.clone());
                                                    cx.notify();
                                                }
                                            }
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .v_flex()
                        .gap(px(8.0 * scale))
                        .child(
                            div()
                                .text_size(px(theme.font_ui_caption()))
                                .text_color(theme.text_dim)
                                .child("Worktree"),
                        )
                        .child(
                            div()
                                .id("new-workspace-worktree")
                                .debug_selector(|| "new-workspace-worktree".to_string())
                                .flex()
                                .flex_col()
                                .child(
                                    RadioGroup::new("new-workspace-worktree-modes")
                                        .children(worktree_choices)
                                        .selected_index(mode_index)
                                        .on_change(cx.listener(|this, index: &usize, _, cx| {
                                            this.worktree_mode = match index {
                                                1 => WorktreeMode::New,
                                                2 => WorktreeMode::Existing,
                                                _ => WorktreeMode::None,
                                            };
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(mode != WorktreeMode::None, |el| {
                            let input = &self.branch_input;
                            el.child(
                                div()
                                    .id("new-workspace-branch")
                                    .debug_selector(|| "new-workspace-branch".to_string())
                                    .child(
                                        FormField::label("").control(Input::new(input).w_full()),
                                    ),
                            )
                        })
                        .when(mode == WorktreeMode::Existing, |el| {
                            el.child(
                                div()
                                    .text_size(px(theme.font_ui_caption()))
                                    .text_color(theme.text_dim)
                                    .child(branch_hint),
                            )
                            .child(
                                div()
                                    .id("new-workspace-branches")
                                    .debug_selector(|| "new-workspace-branches".to_string())
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .children(branch_rows),
                            )
                        }),
                )
                .child(if let Some(error) = error {
                    Alert::error("new-workspace-error", error).into_any_element()
                } else {
                    div().into_any_element()
                })
                .child(
                    div()
                        .h_flex()
                        .justify_end()
                        .gap(px(8.0 * scale))
                        .child(
                            Button::new("new-workspace-open-workspace")
                                .label("Open workspace")
                                .secondary()
                                .disabled(!can_create)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.create(false, cx);
                                })),
                        )
                        .child(
                            Button::new("new-workspace-create")
                                .label("Create thread")
                                .primary()
                                .disabled(!can_create)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.create(true, cx);
                                })),
                        ),
                ),
            {
                let view = cx.entity();
                move |_: &mut Window, app: &mut App| {
                    view.update(app, |this, cx| {
                        this.close();
                        cx.notify();
                    });
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orion_core::Engine;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn agent_choices_read_the_agents_route() {
        let body = json!({
            "agents": [
                { "kind": "claude", "label": "Claude Code", "installed": true },
                { "kind": "codex", "label": "Codex", "installed": false },
            ],
        });
        let choices = agent_choices(&body);
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].kind, "claude");
        assert_eq!(choices[0].label, "Claude Code");
        assert!(choices[0].installed);
        assert_eq!(choices[0].hint(), "Installed");
        assert!(!choices[1].installed);
        assert_eq!(choices[1].hint(), "Not on PATH");
    }

    #[::core::prelude::v1::test]
    fn agent_choices_ignore_malformed_rows() {
        let body = json!({
            "agents": [
                { "label": "No kind", "installed": true },
                { "kind": "codex" },
            ],
        });
        let choices = agent_choices(&body);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].label, "codex");
        assert!(!choices[0].installed);
    }

    #[::core::prelude::v1::test]
    fn agent_choices_are_empty_without_the_key() {
        assert!(agent_choices(&json!({})).is_empty());
    }

    #[::core::prelude::v1::test]
    fn project_choices_read_the_projects_route() {
        let body = json!({
            "projects": [
                {
                    "id": "pr-1", "label": "Orion", "path": "C:/work/orion",
                    "is_git": true, "thread_count": 2
                },
                { "id": "pr-2", "path": "C:/work/docs", "is_git": false },
                { "label": "No id", "path": "C:/work/ignored" },
            ],
        });
        let choices = project_choices(&body);
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].id, "pr-1");
        assert_eq!(choices[0].label, "Orion");
        assert!(choices[0].is_git);
        assert_eq!(choices[0].thread_count, 2);
        assert_eq!(
            choices[1].label, "C:/work/docs",
            "a missing label is the path"
        );
        assert!(!choices[1].is_git);
        assert_eq!(choices[1].thread_count, 0);
        assert!(project_choices(&json!({})).is_empty());
    }

    #[::core::prelude::v1::test]
    fn branch_names_strip_the_ref_prefix_and_deduplicate() {
        let body = json!({
            "worktrees": [
                { "path": "C:/work/orion", "branch": "refs/heads/main" },
                { "path": "C:/work/orion-feature", "branch": "refs/heads/feature" },
                { "path": "C:/work/orion-main", "branch": "refs/heads/main" },
                { "path": "C:/work/detached", "branch": null },
            ],
        });
        assert_eq!(branch_names(&body), vec!["main", "feature"]);
        assert!(branch_names(&json!({})).is_empty());
    }

    #[::core::prelude::v1::test]
    fn worktree_modes_use_the_wire_spelling() {
        assert_eq!(WorktreeMode::None.wire(), "none");
        assert_eq!(WorktreeMode::New.wire(), "new");
        assert_eq!(WorktreeMode::Existing.wire(), "existing");
    }

    #[::core::prelude::v1::test]
    fn recent_directory_prefers_the_explicit_value() {
        let start = recent_directory(
            Some("C:/work/explicit"),
            Some("C:/work/focused"),
            Some("C:/work/any"),
            "C:/home",
        );
        assert_eq!(start, "C:/work/explicit");
    }

    #[::core::prelude::v1::test]
    fn recent_directory_prefers_the_focused_workspace() {
        let start = recent_directory(
            None,
            Some("C:/work/focused"),
            Some("C:/work/any"),
            "C:/home",
        );
        assert_eq!(start, "C:/work/focused");
    }

    #[::core::prelude::v1::test]
    fn recent_directory_falls_back_to_any_workspace_then_home() {
        assert_eq!(
            recent_directory(None, None, Some("C:/work/any"), "C:/home"),
            "C:/work/any"
        );
        assert_eq!(recent_directory(None, None, None, "C:/home"), "C:/home");
    }

    #[::core::prelude::v1::test]
    fn recent_directory_ignores_blank_entries() {
        assert_eq!(
            recent_directory(Some("   "), Some(""), Some("C:/work/any"), "C:/home"),
            "C:/work/any"
        );
    }

    crate::orion_test!(
        fn non_installed_agents_are_disabled_and_unselectable(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::test::TestWindowExt;
            let (root, cx) = cx.add_window_view(NewWorkspaceModal::new);
            cx.update(|_, cx| {
                root.update(cx, |view, cx| {
                    view.agents = vec![
                        AgentChoice {
                            kind: "claude".into(),
                            label: "Claude Code".into(),
                            installed: true,
                        },
                        AgentChoice {
                            kind: "codex".into(),
                            label: "Codex".into(),
                            installed: false,
                        },
                    ];
                    view.selected_agent = Some("claude".into());
                    view.cwd = "C:/work".into();
                    view.open = true;
                    cx.notify();
                });
            });
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window
                        .within("new-workspace-agents")
                        .find("new-workspace-agent-claude")
                        .disabled(),
                    None
                );
                assert_eq!(
                    window
                        .within("new-workspace-agents")
                        .find("new-workspace-agent-codex")
                        .disabled(),
                    Some(true)
                );
                window
                    .within("new-workspace-agents")
                    .click("new-workspace-agent-codex", cx);
            });
            cx.update(|_, app| {
                assert_eq!(
                    root.read(app).selected_agent.as_deref(),
                    Some("claude"),
                    "a non-installed agent cannot be selected"
                );
            });
        }
    );

    crate::orion_test!(
        fn primary_action_is_disabled_until_a_valid_choice(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::test::TestWindowExt;
            let (root, cx) = cx.add_window_view(NewWorkspaceModal::new);
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("new-workspace-create").disabled(), Some(true));
            });
            cx.update(|_, cx| {
                root.update(cx, |view, cx| {
                    view.agents = vec![AgentChoice {
                        kind: "claude".into(),
                        label: "Claude Code".into(),
                        installed: true,
                    }];
                    view.selected_agent = Some("claude".into());
                    view.cwd = "C:/work".into();
                    cx.notify();
                });
            });
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("new-workspace-create").disabled(), None);
            });
        }
    );

    crate::orion_test!(
        fn modal_has_one_close_control(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::test::TestWindowExt;
            let (_, cx) = cx.add_window_view(NewWorkspaceModal::new);
            cx.update(|window, cx| {
                window.render_frame(cx);
            });
            assert!(cx.debug_bounds("new-workspace-close").is_some());
            assert!(cx.debug_bounds("new-workspace-cancel").is_none());
            assert!(cx.debug_bounds("new-workspace-directories").is_some());
        }
    );

    fn assert_panel_fits(cx: &mut gpui_kit::TestAppContext, width: f32) {
        use gpui_kit::test::TestWindowExt;
        use gpui_kit::Size;
        use std::ops::Deref;
        let window = cx.open_window(
            Size {
                width: gpui_kit::px(width),
                height: gpui_kit::px(800.0),
            },
            NewWorkspaceModal::new,
        );
        let root = window.root(cx).expect("the new workspace root");
        let mut cx = gpui_kit::VisualTestContext::from_window(*window.deref(), cx);
        cx.update(|_window, app| {
            root.update(app, |view, cx| {
                view.open_with_focus(None, None, cx);
            });
        });
        cx.update(|window, cx| window.render_frame(cx));
        let panel = cx
            .debug_bounds("new-workspace-panel")
            .unwrap_or_else(|| panic!("the panel is drawn at {width}px"));
        let bounds = cx.update(|window, _cx| window.bounds());
        assert!(
            f32::from(panel.size.width) > 0.0,
            "panel has width at {width}px"
        );
        assert!(
            f32::from(panel.origin.x) >= f32::from(bounds.origin.x),
            "panel inside the left edge at {width}px"
        );
        assert!(
            f32::from(panel.origin.x + panel.size.width)
                <= f32::from(bounds.origin.x + bounds.size.width),
            "panel inside the right edge at {width}px"
        );
    }

    crate::orion_test!(
        fn modal_panel_fits_at_desktop_width(cx: &mut gpui_kit::TestAppContext) {
            assert_panel_fits(cx, 1280.0);
        }
    );

    crate::orion_test!(
        fn modal_panel_fits_at_narrow_width(cx: &mut gpui_kit::TestAppContext) {
            assert_panel_fits(cx, 480.0);
        }
    );

    crate::orion_test!(
        fn modal_restores_opener_focus_on_escape(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::test::TestWindowExt;
            let opener = cx.update(|app| app.focus_handle().tab_stop(true));
            let (root, cx) = cx.add_window_view(NewWorkspaceModal::new);
            cx.update(|window, cx| {
                root.update(cx, |view, cx| {
                    view.open_with_focus(Some(opener.clone()), None, cx);
                });
                opener.focus(window, cx);
                window.render_frame(cx);
            });
            cx.simulate_keystrokes("escape");
            cx.update(|window, app| {
                assert!(!root.read(app).is_open());
                assert!(opener.is_focused(window));
            });
        }
    );

    crate::orion_test!(
        fn modal_draws_the_folder_browser_at_the_recent_directory(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            use gpui_kit::{point, size};
            let unique = format!(
                "orion-modal-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_nanos())
                    .unwrap_or_default()
            );
            let dir = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(dir.join("project")).expect("project directory");
            let engine = Arc::new(Engine::with_store(orion_core::engine::store::Store::at(
                dir.join("state"),
            )));
            let start = dir.to_string_lossy().to_string();
            let cx = cx.add_empty_window();
            cx.draw(
                point(px(0.), px(0.)),
                size(px(640.), px(560.)),
                |window, cx| {
                    let modal = cx.new(|cx| NewWorkspaceModal::new(window, cx));
                    modal.update(cx, |view, _cx| {
                        view.attach(engine);
                        view.open_at(Some(start));
                    });
                    modal.into_any_element()
                },
            );
        }
    );

    crate::orion_test!(
        fn reopening_the_picker_recovers_from_a_missing_recent_folder(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            use gpui_kit::{point, size};
            let unique = format!(
                "orion-modal-recover-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_nanos())
                    .unwrap_or_default()
            );
            let dir = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(dir.join("project")).expect("project directory");
            let engine = Arc::new(Engine::with_store(orion_core::engine::store::Store::at(
                dir.join("state"),
            )));
            let valid = dir.to_string_lossy().to_string();
            let missing = dir.join("gone").to_string_lossy().to_string();
            let cx = cx.add_empty_window();
            cx.draw(
                point(px(0.), px(0.)),
                size(px(640.), px(560.)),
                move |window, cx| {
                    let modal = cx.new(|cx| NewWorkspaceModal::new(window, cx));
                    modal.update(cx, |view, _cx| {
                        view.attach(engine);
                        view.open_at(Some(valid.clone()));
                        let first = view.cwd.clone();
                        assert!(!first.is_empty(), "the first folder loads");
                        assert!(view.error.is_none());

                        view.open_at(Some(missing.clone()));
                        assert!(
                            view.error.is_none(),
                            "a deleted recent folder falls back home: {:?}",
                            view.error
                        );
                        assert!(!view.cwd.is_empty(), "the picker still points somewhere");
                        assert_ne!(view.cwd, first, "it does not keep the stale listing");
                    });
                    modal.into_any_element()
                },
            );
        }
    );
}
