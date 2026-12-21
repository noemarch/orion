//! Pane and tab actions: attach, restart, split, close, create, rename, and the
//! view toggles they share.

use std::sync::Arc;

use gpui_kit::component::input::InputState;
use gpui_kit::component::WindowExt;
use gpui_kit::*;
use orion_core::Role;
use serde_json::{json, Value};

use crate::pane_seam::seam_of;

use super::pty::{
    attach_split_terminal, detach_split_terminal, pty_sink, spawn_pty_pump, SPLIT_CONNECTION,
};
use super::status::{pane_is_shell, spawn_status_poller, tab_has_running_agent, RestartAnswer};
use super::{Lens, OrionApp};

impl OrionApp {
    /// Point every lens at one pane and start its PTY pump. Re-attaching is
    /// cheap and keeps workspace/tab switches showing the active pane.
    pub(super) fn attach_pane(&mut self, cx: &mut App, pane_id: &str) {
        self.attach_pane_inner(cx, pane_id, false);
    }

    fn attach_pane_inner(&mut self, cx: &mut App, pane_id: &str, restarted: bool) {
        let engine = Arc::clone(&self.engine);
        if !restarted && self.attached_pane.as_deref() == Some(pane_id) {
            return;
        }
        // The Source Control panel shares the Changes view and the same pane,
        // but it only needs the runtime and pane_id to fetch status — not a
        // live PTY handle. Wire it before the pane guard so a pane without a
        // live handle (a headless fixture, a pane that has not spawned yet)
        // still shows repository status. Once per pane: render retries the
        // attach while the PTY handle is missing, and each retry would spawn
        // another status GET and race the panel's own state. Attaching only
        // refreshes; it never dispatches the draft.
        if self.source_control_pane.as_deref() != Some(pane_id) {
            self.source_control_pane = Some(pane_id.to_string());
            self.source_control.update(cx, |view, cx| {
                view.attach(cx, Arc::clone(&engine), pane_id.to_string());
            });
        }
        let Some(pane) = engine.pane_by_id(pane_id) else {
            return;
        };
        // Stop streaming the pane we are leaving; its pump also stops on the
        // generation check below.
        if let Some(previous) = self.attached_pane.take() {
            if let Some(previous_pane) = engine.pane_by_id(&previous) {
                previous_pane.detach("gpu-terminal");
            }
        }
        let engine = Arc::clone(&engine);

        // The attach sink runs on the PTY reader thread, so it can only push
        // into a channel; the async task below drains that channel, feeds the
        // grid, and notifies the view so GPUI repaints.
        let (pty_rx, sink) = pty_sink();
        if pane
            .attach("gpu-terminal", sink, Role::Interact, 120, 32, false)
            .is_err()
        {
            return;
        }
        self.attached_pane = Some(pane_id.to_string());

        let is_shell = engine
            .snapshot_value()
            .get("panes")
            .and_then(Value::as_array)
            .and_then(|panes| {
                panes
                    .iter()
                    .find(|pane| pane.get("pane_id").and_then(Value::as_str) == Some(pane_id))
            })
            .is_some_and(pane_is_shell);
        if is_shell {
            self.lens_book.set(Some(pane_id), Lens::Terminal);
        }

        self.terminal_pane.update(cx, |view, cx| {
            if restarted {
                view.set_restarted_pane(Arc::clone(&pane));
            } else {
                view.set_pane(Arc::clone(&pane));
            }
            cx.notify();
        });
        // The chat lens shares the same pane: conversation fetches go through
        // the wire seam, prompt answers go straight to the in-process pane.
        self.chat_view.update(cx, |view, cx| {
            let seam = seam_of(&pane);
            view.attach(Some(Arc::clone(&engine)), seam, pane_id.to_string(), cx);
        });
        // The right column's transcript is the same pane, read-only: it shows
        // the same turns and tool cards but never offers a composer.
        self.transcript_view.update(cx, |view, cx| {
            let seam = seam_of(&pane);
            view.attach(Some(Arc::clone(&engine)), seam, pane_id.to_string(), cx);
        });
        // The work-duration line reads the pane's own start time, not a guess.
        let started_at = engine
            .snapshot_value()
            .get("panes")
            .and_then(Value::as_array)
            .and_then(|panes| {
                panes
                    .iter()
                    .find(|pane| pane.get("pane_id").and_then(Value::as_str) == Some(pane_id))
            })
            .and_then(|pane| pane.get("started_at").and_then(Value::as_str))
            .map(str::to_string);
        self.chat_view
            .update(cx, |view, _cx| view.set_started_at(started_at.clone()));
        self.transcript_view
            .update(cx, |view, _cx| view.set_started_at(started_at));
        // The Changes lens shares the same pane: the file tree starts at
        // the pane's cwd, the diff runs from the pane's repository.
        self.file_tree.update(cx, |view, cx| {
            view.attach(
                cx,
                Arc::clone(&engine),
                Arc::clone(&pane),
                pane_id.to_string(),
            );
        });
        self.changes_view.update(cx, |view, _cx| {
            view.attach(Arc::clone(&engine), Arc::clone(&pane), pane_id.to_string());
        });

        let generation = Arc::clone(&self.attach_generation);
        let terminal_pane = self.terminal_pane.clone();
        spawn_pty_pump(terminal_pane.clone(), pty_rx, Arc::clone(&generation), cx);
        spawn_status_poller(terminal_pane, pane, generation, cx);
    }
}

impl OrionApp {
    /// POST /api/pane/restart for a pane whose process ended.
    ///
    /// The call is a blocking round-trip, so a thread owns it and the answer
    /// returns through a channel; the UI thread never waits. A failure is one
    /// plain sentence, never an automatic retry.
    pub(super) fn restart_pane(&mut self, pane_id: String, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let (tx, rx) = flume::bounded::<RestartAnswer>(1);
        let requested = pane_id.clone();
        std::thread::spawn(move || {
            let body = json!({ "pane_id": requested });
            let (status, answer) = engine.http("POST", "/api/pane/restart", &body);
            let _ = tx.send(RestartAnswer { status, answer });
        });
        cx.spawn(async move |this, cx| {
            let Ok(answer) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.finish_restart(&pane_id, answer, cx));
        })
        .detach();
    }

    fn finish_restart(&mut self, pane_id: &str, answer: RestartAnswer, cx: &mut App) {
        self.terminal_pane
            .update(cx, |view, _cx| view.clear_restart_pending());
        if answer.status == 200 {
            // The core replaced the pane under the same id. Re-attach to the
            // new handle with a fresh grid: the exited process's scrollback is
            // not the new process's.
            self.attached_pane = None;
            self.attach_pane_inner(cx, pane_id, true);
        } else {
            let message = crate::new_workspace::error_message(
                &answer.answer,
                "The pane could not be restarted.",
            );
            self.terminal_pane.update(cx, |view, cx| {
                view.set_restart_error(message);
                cx.notify();
            });
        }
    }
}

impl OrionApp {
    /// Point the split canvas at one pane and start its own PTY pump.
    ///
    /// The split is a second lens over a second pane. It attaches with its own
    /// connection id and its own pump, so it never takes the main pane's
    /// attachment away and never feeds the main pane's grid.
    pub(super) fn attach_split_pane(&mut self, cx: &mut App, pane_id: &str) {
        if self.split_attached_pane.as_deref() == Some(pane_id) {
            return;
        }
        let engine = Arc::clone(&self.engine);
        // The pane the split is leaving keeps no split attachment.
        if let Some(previous) = self.split_attached_pane.replace(pane_id.to_string()) {
            if let Some(previous_pane) = engine.pane_by_id(&previous) {
                previous_pane.detach(SPLIT_CONNECTION);
            }
        }
        let Some(pane) = engine.pane_by_id(pane_id) else {
            return;
        };
        self.split_chat_view.update(cx, |view, cx| {
            let seam = seam_of(&pane);
            view.attach(Some(Arc::clone(&engine)), seam, pane_id.to_string(), cx);
        });
        self.split_file_tree.update(cx, |view, cx| {
            view.attach(
                cx,
                Arc::clone(&self.engine),
                Arc::clone(&pane),
                pane_id.to_string(),
            );
        });
        self.split_changes_view.update(cx, |view, _cx| {
            view.attach(
                Arc::clone(&self.engine),
                Arc::clone(&pane),
                pane_id.to_string(),
            );
        });
        // The split's terminal watches the pane: the attach keeps the PTY's
        // size, and the view never resizes it.
        let generation = Arc::clone(&self.split_attach_generation);
        attach_split_terminal(&self.split_terminal_pane, pane, &generation, cx);
    }

    /// Let the split canvas go: the pane keeps no split attachment and the
    /// split's pump stops feeding the grid it was reading.
    pub(super) fn detach_split_pane(&mut self) {
        let Some(previous) = self.split_attached_pane.take() else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        let pane = engine.pane_by_id(&previous);
        detach_split_terminal(pane.as_ref(), &self.split_attach_generation);
    }
}

impl OrionApp {
    /// Close one tab without ever blocking the UI thread.
    ///
    /// `POST /api/tab/close` is a synchronous round-trip on the daemon path
    /// (30s timeout) and dropping an in-process pane can wait on process
    /// termination and the session save. A dedicated thread owns the call and
    /// a one-slot channel hands the answer back; the sidebar then refreshes
    /// asynchronously for the same reason.
    fn close_tab_off_thread(&self, tab_id: String, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let (tx, rx) = flume::bounded::<(u16, Value)>(1);
        std::thread::spawn(move || {
            let body = json!({ "tab_id": tab_id });
            let (status, answer) = engine.http("POST", "/api/tab/close", &body);
            let _ = tx.send((status, answer));
        });
        cx.spawn(async move |this, cx| {
            let Ok((status, answer)) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if status == 200 {
                    this.notice = None;
                } else {
                    this.notice = Some(crate::new_workspace::error_message(
                        &answer,
                        "The tab could not be closed.",
                    ));
                }
                this.workspace_sidebar
                    .update(cx, |view, cx| view.refresh_async(cx));
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs one lifecycle command through the Route Table. A failure becomes
    /// the shell's one-line notice instead of a silent no-op.
    pub(super) fn call_route(&mut self, path: &str, body: &Value) -> Option<Value> {
        let engine = Arc::clone(&self.engine);
        let (status, answer) = engine.http("POST", path, body);
        if status == 200 {
            self.notice = None;
            return Some(answer);
        }
        self.notice = Some(crate::new_workspace::error_message(
            &answer,
            "That action could not be completed.",
        ));
        None
    }

    /// Commit the tab rename the kit input holds: the input owns the editing
    /// keys (caret, selection, paste, IME), this only reads its value into the
    /// rename route.
    pub(super) fn commit_tab_rename(&mut self, cx: &mut Context<Self>) {
        let Some((tab_id, input)) = self.editing_tab.take() else {
            return;
        };
        let label = input.read(cx).value().trim().to_string();
        if !label.is_empty() {
            self.call_route(
                "/api/tab/rename",
                &json!({ "tab_id": tab_id, "label": label }),
            );
            self.workspace_sidebar
                .update(cx, |view, _cx| view.refresh());
        }
        cx.notify();
    }

    /// Escape leaves the rename without committing and returns focus to the
    /// shell chrome.
    pub(super) fn cancel_tab_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_tab.take().is_none() {
            return;
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }
}

impl OrionApp {
    /// The tab-strip twin of `confirm_close_pane`: closing a tab whose agent
    /// is still running asks first, and only the confirmation closes it (off
    /// the UI thread, like an immediate close).
    fn confirm_close_tab(&self, tab_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let app_entity = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let app_entity = app_entity.clone();
            let tab_id = tab_id.clone();
            alert
                .title("Close running agent?")
                .description("The agent is still running. Closing it will terminate it.")
                .confirm()
                .ok_text("Close")
                .on_ok(move |_, _, app| {
                    app_entity.update(app, |this, app_cx| {
                        this.close_tab_off_thread(tab_id.clone(), app_cx);
                    });
                    true
                })
        });
    }

    fn confirm_close_pane(&self, pane_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let app_entity = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let app_entity = app_entity.clone();
            let pane_id = pane_id.clone();
            alert
                .title("Close running agent?")
                .description("The agent is still running. Closing it will terminate it.")
                .confirm()
                .ok_text("Close")
                .on_ok(move |_, _, app| {
                    app_entity.update(app, |this, app_cx| {
                        this.call_route("/api/pane/close", &json!({ "pane_id": pane_id }));
                        this.workspace_sidebar
                            .update(app_cx, |view, _cx| view.refresh());
                        app_cx.notify();
                    });
                    true
                })
        });
    }
}

impl OrionApp {
    pub(super) fn zoom_focused_pane(&mut self, cx: &mut Context<Self>) {
        if let Some(pane_id) = self.focused_pane.clone() {
            self.call_route(
                "/api/pane/zoom",
                &json!({ "pane_id": pane_id, "mode": "toggle" }),
            );
        }
        cx.notify();
    }

    pub(super) fn close_focused_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane_id) = self.focused_pane.clone() {
            if self.terminal_pane.read(cx).is_running() {
                self.confirm_close_pane(pane_id, window, cx);
            } else {
                self.call_route("/api/pane/close", &json!({ "pane_id": pane_id }));
            }
        }
        self.workspace_sidebar
            .update(cx, |view, _cx| view.refresh());
        cx.notify();
    }

    pub(super) fn split_pane_by_id(&mut self, pane_id: Option<String>, cx: &mut Context<Self>) {
        if let Some(pane_id) = pane_id {
            self.call_route(
                "/api/pane/split",
                &json!({ "pane_id": pane_id, "direction": "right" }),
            );
            self.workspace_sidebar
                .update(cx, |view, _cx| view.refresh());
        }
        cx.notify();
    }

    pub(super) fn split_focused_pane(&mut self, cx: &mut Context<Self>) {
        self.split_pane_by_id(self.focused_pane.clone(), cx);
    }

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    pub(super) fn rename_tab_by_id(
        &mut self,
        tab_id: String,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(label));
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.editing_tab = Some((tab_id, input));
        cx.notify();
    }

    pub(super) fn close_tab_by_id(
        &mut self,
        tab_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let running = self.workspace_sidebar.update(cx, |view, _cx| {
            tab_has_running_agent(view.snapshot().as_ref(), &tab_id)
        });
        if running {
            self.confirm_close_tab(tab_id, window, cx);
        } else {
            self.close_tab_off_thread(tab_id, cx);
        }
    }

    pub(super) fn create_tab(
        &mut self,
        workspace_id: String,
        agent: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.call_route(
            "/api/tab/create",
            &json!({
                "workspace_id": workspace_id,
                "agent": { "kind": agent },
                "label": label,
            }),
        );
        self.workspace_sidebar
            .update(cx, |view, _cx| view.refresh());
        cx.notify();
    }

    pub(super) fn open_new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opener = window.focused(cx);
        let default = self
            .settings
            .update(cx, |view, cx| view.prefs(cx).default_shell.clone());
        let cwd = self
            .cached_workspaces
            .iter()
            .find(|workspace| workspace.focused)
            .or_else(|| self.cached_workspaces.first())
            .and_then(|workspace| workspace.cwd.clone());
        self.shell_picker.update(cx, |view, cx| {
            view.open_with_focus(opener, &default, cwd, cx);
        });
        cx.notify();
    }

    pub(super) fn toggle_review(&mut self, cx: &mut Context<Self>) {
        self.review_open = !self.review_open;
        cx.notify();
    }
}
