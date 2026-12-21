//! The shell's cached state: the sidebar snapshot, the local status counts,
//! and the usage ticker.

use std::sync::Arc;

use gpui_kit::{App, Context};
use serde_json::Value;

use crate::session_status;

use super::status::pane_is_shell;
use super::usage::{format_quota_usage, format_usage_label_with_windows, UsageWindow};
use super::OrionApp;

impl OrionApp {
    /// Recompute the cached shell state from the sidebar snapshot. Called on
    /// session events and at startup, never from `render`, so the frame path
    /// never clones the whole session JSON or rebuilds these collections.
    pub(super) fn refresh_shell_cache(&mut self, cx: &mut App) {
        self.cached_sidebar_fingerprint = self
            .workspace_sidebar
            .read(cx)
            .snapshot_fingerprint()
            .map(str::to_string);
        let (
            focused,
            live,
            shell_panes,
            agent_label,
            agent_model,
            branch_count,
            has_workspaces,
            split_panes,
            workspaces,
            tabs,
            tabs_ws_id,
        ) = self.workspace_sidebar.update(cx, |view, _cx| {
            let snapshot = view.snapshot();
            let focused = snapshot.as_ref().and_then(|snapshot| {
                snapshot
                    .get("focused_pane_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
            let live = snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.get("panes"))
                .and_then(Value::as_array)
                .map(|panes| {
                    panes
                        .iter()
                        .filter_map(|pane| {
                            pane.get("pane_id")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let shell_panes = snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.get("panes"))
                .and_then(Value::as_array)
                .map(|panes| {
                    panes
                        .iter()
                        .filter(|pane| pane_is_shell(pane))
                        .filter_map(|pane| {
                            pane.get("pane_id")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let focused_pane_field = |field: &str| {
                focused.as_deref().and_then(|pane_id| {
                    snapshot.as_ref().and_then(|snapshot| {
                        snapshot
                            .get("panes")
                            .and_then(Value::as_array)
                            .and_then(|panes| {
                                panes.iter().find(|pane| {
                                    pane.get("pane_id").and_then(Value::as_str) == Some(pane_id)
                                })
                            })
                            .and_then(|pane| pane.get(field).and_then(Value::as_str))
                            .map(str::to_string)
                    })
                })
            };
            let agent_label =
                focused_pane_field("display_agent").unwrap_or_else(|| "the agent".to_string());
            let agent_model = focused_pane_field("model");
            let branch_count = view.branch_count();
            let workspaces = view.workspaces();
            let has_workspaces = !workspaces.is_empty();
            let focused_ws = workspaces
                .iter()
                .find(|w| w.focused)
                .or_else(|| workspaces.first())
                .cloned();
            let (split_panes, tabs, tabs_ws_id) = match focused_ws {
                Some(ws) => {
                    let tabs = view.tabs(&ws.id);
                    let focused_tab = tabs.iter().find(|t| t.focused).or_else(|| tabs.first());
                    let split_panes = match focused_tab {
                        Some(tab) if tab.layout != "single" && tab.pane_ids.len() >= 2 => {
                            tab.pane_ids.clone()
                        }
                        _ => Vec::new(),
                    };
                    (split_panes, tabs, Some(ws.id))
                }
                None => (Vec::new(), Vec::new(), None),
            };
            (
                focused,
                live,
                shell_panes,
                agent_label,
                agent_model,
                branch_count,
                has_workspaces,
                split_panes,
                workspaces,
                tabs,
                tabs_ws_id,
            )
        });
        self.focused_pane = focused;
        self.cached_live_panes = live;
        self.cached_shell_panes = shell_panes;
        self.cached_agent_label = agent_label;
        self.cached_agent_model = agent_model;
        self.cached_branch_count = branch_count;
        self.cached_has_workspaces = has_workspaces;
        self.cached_split_panes = split_panes;
        self.cached_workspaces = workspaces;
        self.cached_tabs = tabs;
        self.cached_tabs_workspace_id = tabs_ws_id;
        self.refresh_local_status();
    }

    /// Derive the status bar's counts from the two local reads. A failed or
    /// malformed answer is an explicit unavailable state, never a zero or a
    /// guessed number. Cost is not available locally at all.
    fn refresh_local_status(&mut self) {
        let engine = Arc::clone(&self.engine);
        let (session_status, session_body) = engine.http("GET", "/api/session", &Value::Null);
        let (machines_status, machines_body) = engine.http("GET", "/api/machines", &Value::Null);

        self.cached_session_available =
            session_status == 200 && session_body.get("snapshot").is_some();
        let panes = self
            .cached_session_available
            .then(|| {
                session_body["snapshot"]
                    .get("panes")
                    .and_then(Value::as_array)
            })
            .flatten();
        self.cached_pane_count = panes.map_or(0, Vec::len);
        let states = panes
            .map(|panes| {
                panes
                    .iter()
                    .map(|pane| {
                        session_status::row_state(
                            pane.get("agent_status").and_then(Value::as_str),
                            pane_is_shell(pane),
                            true,
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.cached_working_agents = session_status::working_count(&states);

        self.cached_host_count = if machines_status == 200 {
            machines_body
                .get("machines")
                .and_then(Value::as_array)
                .map(Vec::len)
        } else {
            None
        };

        // Local usage for the focused pane, read the same synchronous way
        // as the reads above. Any non-200 or non-figure answer leaves the
        // explicit unavailable fallback in place.
        let (usage, usage_aria, windows) = match self.focused_pane.clone() {
            Some(pane_id) => {
                let (status, body) = engine.http(
                    "GET",
                    &format!("/api/pane/usage?pane_id={pane_id}"),
                    &Value::Null,
                );
                if status == 200 {
                    format_usage_label_with_windows(&body)
                } else {
                    (None, None, None)
                }
            }
            None => (None, None, None),
        };
        self.cached_usage_quota_percent = windows
            .as_ref()
            .and_then(|windows| UsageWindow::primary(windows))
            .map(|primary| primary.used_percent);
        self.cached_usage_windows = windows;
        self.cached_usage = usage;
        self.cached_usage_aria = usage_aria;
    }

    /// Recompute the quota label from the cached windows at the current
    /// time. Returns true only when a displayed string actually changed,
    /// so the ticker below never repaints an idle shell.
    fn tick_usage_label(&mut self) -> bool {
        let Some(windows) = self.cached_usage_windows.clone() else {
            return false;
        };
        let Some((display, aria)) = format_quota_usage(&windows, chrono::Utc::now().timestamp())
        else {
            return false;
        };
        if self.cached_usage.as_deref() == Some(display.as_str())
            && self.cached_usage_aria.as_deref() == Some(aria.as_str())
        {
            return false;
        }
        self.cached_usage = Some(display);
        self.cached_usage_aria = Some(aria);
        true
    }

    /// The slow usage ticker: at most one wake every 30 seconds, following
    /// the sidebar pulse pattern (timer + `cx.notify()` only on change),
    /// so a reset countdown moves as the reset approaches without repaint
    /// storms. The loop ends when this view is gone.
    pub(super) fn start_usage_ticker(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(30))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.tick_usage_label() {
                    cx.notify();
                }
            });
            if this.upgrade().is_none() {
                break;
            }
        })
        .detach();
    }
}
