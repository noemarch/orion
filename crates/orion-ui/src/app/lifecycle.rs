//! Shell lifecycle: construction, runtime bootstrap, subscriptions, and the
//! first workspace.

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use orion_core::engine::store::default_data_dir;
use orion_core::runtime::Runtime;
use orion_core::Engine;
use serde_json::{json, Value};

use crate::chat::{ChatEvent, ChatView};
use crate::diff_view::ChangesView;
use crate::files_view::FileTree;
use crate::new_workspace::{recent_directory, NewWorkspaceEvent, NewWorkspaceModal};
use crate::review_pane::ReviewPane;
use crate::settings::{Preferences, SettingsModal};
use crate::shell_model::{LensBook, RightColumnMode, WindowGeometry};
use crate::shell_picker::{ShellPickerEvent, ShellPickerModal};
use crate::sidebar::SidebarEvent;
use crate::source_control::{SourceControl, SourceControlEvent};
use crate::terminal::{TerminalPane, TerminalPaneEvent};
use crate::workspace::WorkspaceSidebar;

use super::runtime::{connect_or_start_runtime, runtime_notice, runtime_session};
use super::status::spawn_exit_watcher;
use super::{ChatPane, Lens, OrionApp};

impl OrionApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = runtime_session();
        let startup = tokio::runtime::Runtime::new()
            .map_err(|error| format!("could not start the async runtime: {error}"))
            .and_then(|rt| rt.block_on(connect_or_start_runtime(&session)));
        // Without a runtime of its own the shell keeps the engine in this
        // process, and the reader is told the terminals will not survive it.
        let (engine, notice) = match startup {
            Ok(engine) => {
                orion_core::trace::record(orion_core::trace::Event::BackendConnected);
                (engine, None)
            }
            Err(reason) => (
                Arc::new(Engine::new()) as Arc<dyn Runtime>,
                Some(runtime_notice(&reason)),
            ),
        };
        Self::with_runtime(window, cx, engine, notice)
    }

    /// Polls the SnapShots service channel on the background executor and
    /// attaches each capture as a Snapshot chip to the focused pane's chat
    /// composer, then best-effort brings Orion to the front. With no focused
    /// pane the capture is a no-op.
    #[cfg(windows)]
    fn start_snapshot_drain(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let pending = crate::snapshots::take_pending();
            if pending.is_empty() {
                continue;
            }
            for png in pending {
                let dir = default_data_dir().join("attachments");
                // The save touches disk, so do it off the UI thread.
                let saved = cx
                    .background_executor()
                    .spawn(async move {
                        orion_core::engine::composer::save_clipboard_image(
                            &dir,
                            "png",
                            &png,
                            orion_core::engine::composer::image_content_id(&png),
                        )
                    })
                    .await;
                if let Ok(path) = saved {
                    let _ = this.update(cx, |this, cx| {
                        this.chat_view.update(cx, |chat, cx| {
                            chat.composer().update(cx, |composer, _| {
                                composer.model_mut().attach_snapshot_path(path.clone());
                            });
                        });
                        cx.notify();
                    });
                }
            }
            // Bring-front is best-effort: flag it for render, where the
            // GPUI window is available. Windows may refuse focus stealing.
            let _ = this.update(cx, |this, cx| {
                this.snapshot_activate = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// Build the shell around a chosen runtime. `new` connects the real one;
    /// tests pass a fake so the status counts and transcript are driven without
    /// a daemon.
    pub(super) fn with_runtime(
        window: &mut Window,
        cx: &mut Context<Self>,
        engine: Arc<dyn Runtime>,
        notice: Option<String>,
    ) -> Self {
        let workspace_sidebar = cx.new(|cx| WorkspaceSidebar::new(window, cx));
        let terminal_pane = cx.new(TerminalPane::new);
        let chat_view = cx.new(|cx| ChatView::new(window, cx));
        let transcript_view = cx.new(|cx| ChatView::new(window, cx));
        transcript_view.update(cx, |view, _cx| view.set_read_only(true));
        let file_tree = cx.new(FileTree::new);
        let changes_view = cx.new(ChangesView::new);
        let review_pane = cx.new(|cx| ReviewPane::new(changes_view.clone(), cx));
        let source_control = cx.new(|cx| SourceControl::new(changes_view.clone(), window, cx));
        let settings = cx.new(SettingsModal::new);
        let new_workspace = cx.new(|cx| NewWorkspaceModal::new(window, cx));
        let shell_picker = cx.new(ShellPickerModal::new);
        let split_chat_view = cx.new(|cx| ChatView::new(window, cx));
        let split_terminal_pane = cx.new(TerminalPane::new);
        let split_file_tree = cx.new(FileTree::new);
        let split_changes_view = cx.new(ChangesView::new);
        workspace_sidebar.update(cx, |view, cx| {
            view.set_runtime_online(notice.is_none(), cx);
        });

        let mut app = Self {
            workspace_sidebar,
            terminal_pane,
            chat_view,
            transcript_view,
            file_tree,
            changes_view,
            review_pane,
            source_control,
            source_control_pane: None,
            review_open: true,
            right_column_mode: RightColumnMode::default(),
            sidebar_open: true,
            settings,
            snapshot_activate: false,
            new_workspace,
            shell_picker,
            engine,
            lens_book: LensBook::new(),
            focused_pane: None,
            attached_pane: None,
            attach_generation: Arc::new(AtomicU64::new(0)),
            split_attach_generation: Arc::new(AtomicU64::new(0)),
            editing_tab: None,
            split_chat_view,
            split_terminal_pane,
            split_attached_pane: None,
            split_file_tree,
            split_changes_view,
            subscriptions: Vec::new(),
            bounds_save_generation: 0,
            focus_handle: cx.focus_handle().tab_stop(true),
            notice,
            last_render_prefs: None,
            cached_live_panes: Vec::new(),
            cached_shell_panes: Vec::new(),
            cached_agent_label: "the agent".to_string(),
            cached_agent_model: None,
            cached_branch_count: 0,
            cached_usage_windows: None,
            cached_usage_quota_percent: None,
            cached_has_workspaces: false,
            cached_split_panes: Vec::new(),
            cached_workspaces: Vec::new(),
            cached_tabs: Vec::new(),
            cached_tabs_workspace_id: None,
            cached_sidebar_fingerprint: None,
            cached_host_count: None,
            cached_working_agents: 0,
            cached_pane_count: 0,
            cached_session_available: false,
            cached_usage: None,
            cached_usage_aria: None,
        };

        // Apply the persisted Snapshots preference at launch: the service
        // runs only while the setting is enabled (default off).
        #[cfg(windows)]
        {
            let (status, body) = app.engine.http("GET", "/api/preferences", &Value::Null);
            if status == 200 {
                let effective = orion_core::preferences::effective(&body, None);
                crate::snapshots::set_enabled(Preferences::from_settings(&effective).snapshots);
            }
        }
        #[cfg(windows)]
        app.start_snapshot_drain(cx);

        // Lifecycle clicks are events, so the shell re-renders at once instead
        // of waiting for the next sidebar poll.
        let sidebar_events = app.workspace_sidebar.clone();
        let modal_events = app.new_workspace.clone();
        let sidebar_sub = cx.subscribe(&sidebar_events, |this, _, event: &SidebarEvent, cx| {
            match event {
                SidebarEvent::NewWorkspace => this.open_new_workspace(cx, None),
                SidebarEvent::CloseWorkspace(_)
                | SidebarEvent::PaneRenamed(_)
                | SidebarEvent::WorkspaceRenamed(_)
                | SidebarEvent::PaneClosed(_)
                | SidebarEvent::PaneCreated(_) => {
                    this.workspace_sidebar
                        .update(cx, |view, _cx| view.refresh());
                }
                SidebarEvent::PaneFocused(pane_id) => {
                    this.focused_pane = Some(pane_id.clone());
                    this.attach_pane(cx, pane_id);
                }
                SidebarEvent::OpenSettings(opener) => {
                    let opener = opener.clone();
                    let project = this
                        .workspace_sidebar
                        .read(cx)
                        .workspaces()
                        .iter()
                        .find(|workspace| workspace.focused)
                        .and_then(|workspace| workspace.cwd.clone());
                    this.settings.update(cx, |view, cx| {
                        view.set_project(project, cx);
                        view.open_with_focus(opener);
                        cx.notify();
                    });
                }
                SidebarEvent::TerminalLens => this.set_lens(Lens::Terminal, cx),
                SidebarEvent::ChatLens => this.set_lens(Lens::Chat, cx),
            }
            this.refresh_shell_cache(cx);
            cx.notify();
        });
        let modal_sub = cx.subscribe(&modal_events, |this, _, event: &NewWorkspaceEvent, cx| {
            let NewWorkspaceEvent::Created(pane_id) = event;
            this.workspace_sidebar
                .update(cx, |view, _cx| view.refresh());
            this.focused_pane = Some(pane_id.clone());
            this.attach_pane(cx, pane_id);
            this.refresh_shell_cache(cx);
            cx.notify();
        });
        let shell_picker_events = app.shell_picker.clone();
        let shell_picker_sub = cx.subscribe(
            &shell_picker_events,
            |this, _, event: &ShellPickerEvent, cx| {
                let ShellPickerEvent::Created(pane_id) = event;
                this.workspace_sidebar
                    .update(cx, |view, _cx| view.refresh());
                this.lens_book.set(Some(pane_id), Lens::Terminal);
                this.focused_pane = Some(pane_id.clone());
                let attach_id = pane_id.clone();
                cx.spawn(async move |this: WeakEntity<Self>, cx| {
                    let _ = this.update(cx, |this, cx| this.attach_pane(cx, &attach_id));
                })
                .detach();
                this.terminal_pane.update(cx, |view, _cx| view.take_focus());
                this.refresh_shell_cache(cx);
                cx.notify();
            },
        );
        // The chat asks the shell for the Terminal Lens or for a file: the
        // lens switch and the file viewer live in the app root.
        let chat_events = app.chat_view.clone();
        let split_chat_events = app.split_chat_view.clone();
        let chat_sub = cx.subscribe(&chat_events, |this, _, event: &ChatEvent, cx| {
            this.handle_chat_event(event, ChatPane::Focused, cx);
            cx.notify();
        });
        let split_chat_sub = cx.subscribe(&split_chat_events, |this, _, event: &ChatEvent, cx| {
            this.handle_chat_event(event, ChatPane::Split, cx);
            cx.notify();
        });
        // A Restart click is a view event: the engine call belongs to the app,
        // which can keep the blocking round-trip off the UI thread.
        let terminal_events = app.terminal_pane.clone();
        let terminal_sub = cx.subscribe(
            &terminal_events,
            |this, _, event: &TerminalPaneEvent, cx| {
                let TerminalPaneEvent::RestartRequested { pane_id } = event;
                this.restart_pane(pane_id.clone(), cx);
            },
        );
        // A row click is a view event: the diff lives in the Review column, so
        // the shell switches back to it instead of leaving the click invisible.
        let source_control_events = app.source_control.clone();
        let source_control_sub = cx.subscribe(
            &source_control_events,
            |this, _, _event: &SourceControlEvent, cx| {
                this.right_column_mode = RightColumnMode::Review;
                cx.notify();
            },
        );
        let sidebar_observe = cx.observe(&app.workspace_sidebar, |this, view, cx| {
            // The sidebar notifies on every pulse tick while a status animates.
            // Its session data is unchanged on those ticks, so skip the costly
            // cache rebuild and repaint unless the snapshot actually moved.
            let unchanged =
                view.read(cx).snapshot_fingerprint() == this.cached_sidebar_fingerprint.as_deref();
            if unchanged {
                return;
            }
            this.refresh_shell_cache(cx);
            cx.notify();
        });
        let bounds_observe = cx.observe_window_bounds(window, |this, window, cx| {
            let bounds = window.bounds();
            let geometry = WindowGeometry {
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y),
                width: f32::from(bounds.size.width),
                height: f32::from(bounds.size.height),
            };
            let generation = this.bounds_save_generation.wrapping_add(1);
            this.bounds_save_generation = generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.bounds_save_generation == generation {
                        this.settings
                            .update(cx, |settings, cx| settings.set_window_bounds(geometry, cx));
                    }
                });
            })
            .detach();
        });
        app.subscriptions = vec![
            sidebar_sub,
            modal_sub,
            shell_picker_sub,
            chat_sub,
            split_chat_sub,
            terminal_sub,
            source_control_sub,
            sidebar_observe,
            bounds_observe,
        ];

        // Register before the first pane attaches: an exit that happens while
        // the shell is starting must still reach the terminal view.
        spawn_exit_watcher(&app.engine, app.terminal_pane.clone(), cx);
        app.start_usage_ticker(cx);
        app.start_session(cx);
        app
    }
}

impl OrionApp {
    /// Attach the singletons, restore the saved session, and otherwise open a
    /// default workspace through the Route Table.
    fn start_session(&mut self, cx: &mut App) {
        let engine = Arc::clone(&self.engine);
        self.workspace_sidebar
            .update(cx, |view, _cx| view.attach(Arc::clone(&engine)));
        self.settings
            .update(cx, |view, cx| view.attach(Arc::clone(&engine), cx));
        self.new_workspace
            .update(cx, |view, _cx| view.attach(Arc::clone(&engine)));
        self.shell_picker
            .update(cx, |view, _cx| view.attach(Arc::clone(&engine)));

        // Put the user back where they were before starting a fresh agent.
        engine.restore();
        self.workspace_sidebar
            .update(cx, |view, _cx| view.refresh());
        self.refresh_shell_cache(cx);

        let snapshot = engine.snapshot_value();
        let first_pane = snapshot
            .get("panes")
            .and_then(Value::as_array)
            .and_then(|panes| panes.first())
            .and_then(|pane| pane.get("pane_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let focused = snapshot
            .get("focused_pane_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(first_pane);
        if let Some(pane_id) = focused {
            self.attach_pane(cx, &pane_id);
        } else {
            self.open_default_workspace(cx);
        }
    }

    /// First run: open the current folder with Claude through
    /// `POST /api/workspace/create`. If the agent is missing the shell stays in
    /// its empty state and the New Workspace flow is the way in.
    fn open_default_workspace(&mut self, cx: &mut App) {
        let cwd = std::env::current_dir().unwrap_or_default();
        let body = json!({ "cwd": cwd.to_string_lossy(), "agent": { "kind": "claude" } });
        orion_core::trace::begin();
        orion_core::trace::record_with(
            orion_core::trace::Event::WorkspaceOpenClicked,
            Some(format!("claude in {}", cwd.to_string_lossy())),
        );
        let response = self.call_route("/api/workspace/create", &body);
        self.workspace_sidebar
            .update(cx, |view, _cx| view.refresh());
        let Some(response) = response else {
            return;
        };
        if let Some(pane_id) = response
            .get("pane_id")
            .and_then(Value::as_str)
            .map(str::to_string)
        {
            self.attach_pane(cx, &pane_id);
        }
    }
}

impl OrionApp {
    /// Seed the New Workspace picker from the most recent folder.
    pub(super) fn open_new_workspace(&mut self, cx: &mut App, opener: Option<FocusHandle>) {
        let (focused_cwd, any_cwd) = self.workspace_sidebar.update(cx, |view, _cx| {
            let workspaces = view.workspaces();
            let focused = workspaces
                .iter()
                .find(|workspace| workspace.focused)
                .or_else(|| workspaces.first());
            (
                focused.and_then(|workspace| workspace.cwd.clone()),
                workspaces
                    .iter()
                    .find_map(|workspace| workspace.cwd.clone()),
            )
        });
        let engine = Arc::clone(&self.engine);
        let (status, body) = engine.http("GET", "/api/preferences", &Value::Null);
        let explicit = if status == 200 {
            body.get("settings")
                .and_then(|settings| settings.get("recentDirectory"))
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            None
        };
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        let start = recent_directory(
            explicit.as_deref(),
            focused_cwd.as_deref(),
            any_cwd.as_deref(),
            &home,
        );
        let start = if start.is_empty() { None } else { Some(start) };
        self.new_workspace.update(cx, |view, cx| {
            view.open_with_focus(opener, start, cx);
        });
    }
}
