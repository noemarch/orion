//! The REST seam: matches HTTP method+path to a handler.
//!
//! Owns every `/api/*` route that lived in `engine.rs`'s `http()` match, plus the pure helpers
//! (`split_path`, `percent_decode`, `resolve_cwd`, `agent_request`, …). `RouteTable` is
//! constructed with the modules it needs and handles a request end to end.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{json, Value};
use tracing::warn;
use uuid::Uuid;

use crate::access::{self, AccessMode};
use crate::agents::{find_in_path, AgentRegistry, LaunchSpec};
use crate::engine::composer::{self, Attachment, AttachmentKind, Delivery};
use crate::engine::connection_registry::ConnectionRegistry;
use crate::engine::devices::DeviceStore;
use crate::engine::pane::{Pane, PaneConfig, PaneEvent};
use crate::engine::push::PushService;
use crate::engine::session::{SessionState, Tab, Workspace};
use crate::engine::store::{spec_for_saved_pane, Store, DEFAULT_SIZE};
use crate::engine::tailscale;
use crate::engine::thread::{is_git_repo, Project, Thread};
use crate::engine::transcript_manager::TranscriptManager;
use crate::engine::update::{self, UpdateFetcher, UpdateResult, UpdateState};
use crate::engine::watcher::Watcher;
use crate::engine::{expand_home, home_dir, PROTOCOL_VERSION};
use crate::error::Result;
use crate::protocol::{AgentKind, AgentStatus, ShellKind, TabLayout, TerminalSize};
use crate::providers::CommandAction;

/// The REST seam.
pub struct RouteTable {
    session: Arc<SessionState>,
    connections: Arc<ConnectionRegistry>,
    transcripts: Arc<TranscriptManager>,
    store: Arc<Store>,
    devices: Arc<DeviceStore>,
    push: Arc<PushService>,
    watchers: Arc<Mutex<HashMap<String, Watcher>>>,
    preferences: Arc<Mutex<Value>>,
    /// The grid revision last written for each pane, so a flush only writes what changed.
    histories: Mutex<HashMap<String, u64>>,
    version: String,
    /// The manual update check's single-flight flag and cached result. The
    /// `Arc` lets the one fetch thread own the state after the POST that
    /// started it has already answered.
    update_state: Arc<Mutex<UpdateState>>,
    /// How a started check fetches its answer; production is the GitHub
    /// call in `engine::update`, tests substitute a canned answer.
    update_fetcher: UpdateFetcher,
}

impl RouteTable {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session: Arc<SessionState>,
        transcripts: Arc<TranscriptManager>,
        store: Arc<Store>,
        push: Arc<PushService>,
        devices: Arc<DeviceStore>,
        watchers: Arc<Mutex<HashMap<String, Watcher>>>,
        preferences: Arc<Mutex<Value>>,
        version: String,
        connections: Arc<ConnectionRegistry>,
    ) -> Self {
        Self {
            session,
            connections,
            transcripts,
            store,
            devices,
            push,
            watchers,
            preferences,
            histories: Mutex::new(HashMap::new()),
            version,
            update_state: Arc::new(Mutex::new(UpdateState::default())),
            update_fetcher: Arc::new(update::fetch_latest_release),
        }
    }

    /// Builds the `on_event` closure passed to `Pane::spawn`.
    fn on_event(&self) -> Arc<dyn Fn(PaneEvent) + Send + Sync> {
        let session = Arc::clone(&self.session);
        let connections = Arc::clone(&self.connections);
        let push = Arc::clone(&self.push);
        Arc::new(move |event| {
            crate::engine::on_pane_event(&session, &connections, &push, event);
        })
    }

    /// Handles one REST call end to end as the local (drive) caller.
    pub fn http(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        self.http_as(method, path, body, "drive", "local")
    }

    /// Handles one REST call for a caller whose role the transport resolved
    /// (`watch` = read-only, `drive` = read + write; see `auth::watch_may`).
    /// A watch mutation is refused here — before any handler runs — so the
    /// gateway and every other transport share one enforcement point.
    /// `via` is transport provenance for the health answer (`local`,
    /// `owner`, or `device`), never a credential.
    pub fn http_as(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        caller_role: &str,
        via: &str,
    ) -> (u16, Value) {
        let (route, query) = split_path(path);
        let method = method.to_ascii_uppercase();
        if caller_role == "watch" && !crate::engine::auth::watch_may(&method, &route) {
            return api_error(
                403,
                "forbidden",
                "This watch device is read-only; mutating requests require a drive device or the owner token.",
            );
        }
        let caller_role = caller_role.to_string();
        let via = via.to_string();
        let result = match (method.as_str(), route.as_str()) {
            ("GET", "/api/health") => match query.get("scope").map(String::as_str) {
                Some("bridge") => Ok((
                    200,
                    json!({
                        "ok": true,
                        "auth": {
                            "required": false,
                            "authenticated": true,
                            "via": via,
                            "role": caller_role,
                        },
                        "bridge_protocol": PROTOCOL_VERSION,
                    }),
                )),
                _ => Ok((
                    200,
                    json!({
                        "ok": true,
                        "orion": {
                            "version": self.version,
                            "protocol": PROTOCOL_VERSION,
                            "terminal_attach": true,
                        },
                        "auth": {
                            "required": false,
                            "authenticated": true,
                            "via": via,
                            "role": caller_role,
                        },
                    }),
                )),
            },
            ("GET", "/api/machines") => Ok((200, self.machines())),
            ("GET", "/api/session") => Ok((200, json!({ "snapshot": self.snapshot_value() }))),
            ("GET", "/api/agents") => Ok((200, self.agents())),
            ("GET", "/api/shells") => Ok((200, self.shells())),
            ("GET", "/api/integrations") => Ok((200, self.integrations())),
            ("GET", "/api/preferences") => self.get_preferences(),
            ("PUT", "/api/preferences") => self.put_preferences(body),
            ("POST", "/api/workspace/create") => self.create_workspace(body),
            ("POST", "/api/workspace/rename") => self.rename_workspace(body),
            ("GET", "/api/plugins/actions") => Ok((200, json!({ "plugins": [] }))),
            ("POST", "/api/plugin/action") => Ok(api_error(
                404,
                "plugin_not_found",
                "No plugins are installed on this PC.",
            )),
            ("GET", "/api/plugin/action") => Ok(api_error(
                404,
                "plugin_log_not_found",
                "No plugin runs are recorded on this PC.",
            )),
            ("POST", "/api/workspace/move") => self.move_workspace(body),
            ("POST", "/api/workspace/close") => self.close_workspace(body),
            ("GET", "/api/worktree/list") => self.worktree_list(&query),
            ("POST", "/api/worktree/create") => self.worktree_create(body, true),
            ("POST", "/api/worktree/open") => self.worktree_create(body, false),
            ("POST", "/api/worktree/remove") => self.worktree_remove(body),
            ("GET", "/api/projects") => Ok((200, self.projects())),
            ("GET", "/api/threads") => self.threads(&query),
            ("POST", "/api/thread/create") => self.thread_create(body),
            ("POST", "/api/tab/create") => self.create_tab(body),
            ("POST", "/api/tab/rename") => self.rename_tab(body),
            ("POST", "/api/tab/close") => self.close_tab(body),
            ("POST", "/api/tab/move") => self.move_tab(body),
            ("POST", "/api/pane/close") => self.close_pane(body),
            ("POST", "/api/pane/restart") => self.restart_pane(body),
            ("POST", "/api/pane/split") => self.split_pane(body),
            ("POST", "/api/pane/shell") => self.create_shell_pane(body),
            ("POST", "/api/pane/zoom") => self.zoom_pane(body),
            ("POST", "/api/pane/swap") => self.swap_pane(body),
            ("POST", "/api/pane/resize") => self.resize_pane(body),
            ("POST", "/api/layout/ratio") => self.set_split_ratio(body),
            ("POST", "/api/pane/focus") => self.focus_pane(body),
            ("POST", "/api/pane/rename") => self.rename_pane(body),
            ("POST", "/api/pane/clear") => self.clear_pane(body),
            ("GET", "/api/pane/model") => self.model_options(&query),
            ("POST", "/api/pane/model") => self.select_model(body),
            ("GET", "/api/pane/access") => self.access_mode(&query),
            ("POST", "/api/pane/access") => self.select_access_mode(body),
            ("POST", "/api/pane/message") => self.send_message(body),
            ("GET", "/api/pane/queue") => self.queue(&query),
            ("POST", "/api/pane/queue/resume") => self.queue_resume(body),
            ("POST", "/api/pane/queue/send") => self.queue_send(body),
            ("POST", "/api/pane/queue/edit") => self.queue_edit(body),
            ("POST", "/api/pane/queue/remove") => self.queue_remove(body),
            ("GET", "/api/pane/read") => self.read_pane(&query),
            ("GET", "/api/pane/conversation") => self.conversation(&query),
            ("GET", "/api/pane/usage") => self.pane_usage(&query),
            ("GET", "/api/pane/omo-tasks") => self.omo_tasks(&query),
            ("GET", "/api/pane/commands") => self.pane_commands(&query),
            ("GET", "/api/pane/plan") => self.pane_plan(&query),
            ("POST", "/api/pane/prompt/answer") => self.answer_prompt(body),
            ("GET", "/api/pane/prompt") => self.prompt(&query),
            ("GET", "/api/pane/scroll") => self.scroll(&query),
            ("POST", "/api/pane/scroll") => self.scroll_to(body),
            ("POST", "/api/pane/find") => self.find(body),
            ("GET", "/api/pane/selection") => self.selection(&query),
            ("GET", "/api/workspace/directories") => self.directories(&query),
            ("GET", "/api/workspace/mentions") => self.workspace_mentions(&query),
            ("GET", "/api/workspace/diff/files") => self.diff_files(&query),
            ("GET", "/api/workspace/diff/file") => self.diff_file(&query),
            ("GET", "/api/git/status") => self.git_status(&query),
            ("GET", "/api/git/history") => self.git_history(&query),
            ("GET", "/api/git/compare") => self.git_compare(&query),
            ("GET", "/api/git/pr") => self.git_pull_request(&query),
            ("POST", "/api/git/stage") => self.git_action(body, GitAction::Stage),
            ("POST", "/api/git/unstage") => self.git_action(body, GitAction::Unstage),
            ("POST", "/api/git/stage-all") => self.git_action(body, GitAction::StageAll),
            ("POST", "/api/git/commit") => self.git_action(body, GitAction::Commit),
            ("POST", "/api/git/push") => self.git_action(body, GitAction::Push),
            ("POST", "/api/git/pull") => self.git_action(body, GitAction::Pull),
            ("POST", "/api/git/sync") => self.git_action(body, GitAction::Sync),
            ("POST", "/api/git/create-pr") => self.git_action(body, GitAction::CreatePr),
            ("GET", "/api/fs/stat") => self.fs_stat(&query),
            ("GET", "/api/fs/file") => self.fs_file(&query),
            ("GET", "/api/fs/favicon") => self.fs_favicon(&query),
            ("POST", "/api/devices/pairing-code") => self.pairing_code(body),
            ("POST", "/api/devices/pair") => self.pair_device(body),
            ("GET", "/api/devices") => Ok((200, self.devices.list())),
            ("POST", "/api/devices/pair/start") => Ok((200, self.devices.new_pairing_code())),
            ("POST", "/api/machines/setup") => {
                if query.contains_key("id") {
                    let id = query.get("id").unwrap();
                    Ok((200, self.setup_answer(id, body)))
                } else {
                    self.setup_start(body)
                }
            }
            ("GET", "/api/machines/setup") => {
                let id = match query.get("id") {
                    Some(id) => id,
                    None => return api_error(400, "invalid_request", "setup id is required."),
                };
                Ok((200, self.setup_status(id)))
            }
            ("PATCH", "/api/machines") => self.machine_patch(body),
            ("DELETE", "/api/machines") => {
                let id = match query.get("id") {
                    Some(id) => id,
                    None => return api_error(400, "invalid_request", "machine id is required."),
                };
                self.machine_delete(id).ok();
                Ok((204, Value::Null))
            }
            ("DELETE", "/api/devices/:id") => {
                let id = match query.get("id") {
                    Some(id) => id,
                    None => return api_error(400, "invalid_request", "device id is required."),
                };
                self.device_delete(id).ok();
                Ok((204, Value::Null))
            }
            // The RESTful spelling of device revoke; the literal `:id` route
            // above is kept for clients that already use it.
            ("DELETE", path)
                if path.starts_with("/api/devices/") && path.len() > "/api/devices/".len() =>
            {
                let id = path.strip_prefix("/api/devices/").unwrap_or(path);
                self.device_delete(id).ok();
                Ok((204, Value::Null))
            }
            ("GET", "/api/push") => Ok((200, json!({ "public_key": self.push.public_key() }))),
            ("POST", "/api/push/subscribe") => {
                self.push.subscribe(
                    body.get("subscription").cloned().unwrap_or(Value::Null),
                    body.get("alerts").cloned(),
                );
                Ok((204, Value::Null))
            }
            ("DELETE", "/api/push/subscribe") => {
                if let Some(endpoint) = body.get("endpoint").and_then(Value::as_str) {
                    self.push.unsubscribe(endpoint);
                }
                Ok((204, Value::Null))
            }
            // GET answers from the cache only — it never fetches. The fetch
            // is the POST's one background thread, started by an explicit
            // user click and single-flighted there.
            ("GET", "/api/orion/update") => Ok((200, self.update_value())),
            ("POST", "/api/orion/update") => {
                self.start_update_check();
                Ok((200, json!({ "ok": true, "pending": true })))
            }
            ("GET", "/api/access") => Ok((200, self.access())),
            (_, path) if path.starts_with("/api/") => Err(api_error(
                404,
                "not_found",
                "This build does not serve that route yet.",
            )),
            _ => Err(api_error(404, "not_found", "No such route.")),
        };
        result.unwrap_or_else(|error| error)
    }

    // ---- handlers ----

    /// Starts the one update-check fetch thread, unless one is already
    /// running. Returns whether this call started it; either way the POST
    /// answers `pending` immediately and the fetch lands in the cache.
    fn start_update_check(&self) -> bool {
        {
            let mut state = self.update_state.lock();
            if !state.begin() {
                return false;
            }
        }
        let state = Arc::clone(&self.update_state);
        let fetcher = Arc::clone(&self.update_fetcher);
        let current = env!("CARGO_PKG_VERSION").to_string();
        std::thread::spawn(move || {
            let checked_at = update::now_rfc3339();
            let result = match fetcher(&current) {
                Ok(release) => UpdateResult {
                    latest_version: Some(release.tag_name),
                    update_available: release.update_available,
                    release_url: release.release_url,
                    checked_at: Some(checked_at),
                    error: None,
                },
                Err(error) => UpdateResult {
                    latest_version: None,
                    update_available: false,
                    release_url: None,
                    checked_at: Some(checked_at),
                    // Only the sanitized taxonomy ever reaches the UI.
                    error: Some(error.to_string()),
                },
            };
            state.lock().finish(result);
        });
        true
    }

    /// The cached update-check answer for `GET /api/orion/update`. Never
    /// fetches: before the first click every result field is empty, and a
    /// check already in flight reads as `phase: "checking"`.
    fn update_value(&self) -> Value {
        let state = self.update_state.lock();
        let (latest_version, update_available, release_url, checked_at, error) = match &state.result
        {
            Some(result) => (
                result.latest_version.clone(),
                result.update_available,
                result.release_url.clone(),
                result.checked_at.clone(),
                result.error.clone(),
            ),
            None => (None, false, None, None, None),
        };
        json!({
            "supported": true,
            "phase": if state.pending { "checking" } else { "idle" },
            "pending": state.pending,
            "server_version": env!("CARGO_PKG_VERSION"),
            "binary_version": env!("CARGO_PKG_VERSION"),
            "stale": false,
            "output": null,
            "finished_at": checked_at.clone(),
            "latest_version": latest_version,
            "update_available": update_available,
            "release_url": release_url,
            "checked_at": checked_at,
            "error": error,
        })
    }

    fn access(&self) -> Value {
        let output = tailscale::read_tailscale();
        let tailscale = match &output {
            Some(output) => tailscale::parse_tailscale(output, 7317),
            None => tailscale::parse_tailscale(
                &tailscale::TailscaleOutput {
                    status: None,
                    serve: None,
                },
                7317,
            ),
        };
        json!({
            "tailscale_active": tailscale["state"] == "running",
            "tailscale_ip": output
                .as_ref()
                .and_then(|output| output.status.as_deref())
                .and_then(tailscale::parse_tailscale_ip),
            "tailnet_url": tailscale["serving_url"].as_str().map(str::to_string),
            "port": 7317,
            "tailscale": tailscale,
            "qr_code_svg": null,
            "pairing_code": null,
        })
    }

    fn machines(&self) -> Value {
        json!({
            "machines": [{
                "id": "local",
                "name": "This PC",
                "kind": "local",
                "enabled": true,
                "state": "connected",
                "error": null,
                "snapshot": self.snapshot_value(),
                "orion": {
                    "version": self.version,
                    "protocol": PROTOCOL_VERSION,
                    "terminal_attach": true,
                },
            }],
        })
    }

    fn agents(&self) -> Value {
        let agents = AgentRegistry::discover_all()
            .into_iter()
            .map(|agent| {
                let profile = crate::providers::profile(agent.kind);
                json!({
                    "kind": agent.kind.wire_kind(),
                    "label": agent.name,
                    "installed": agent.installed,
                    "switch": profile.switch.wire(),
                    "models": profile
                        .models
                        .iter()
                        .map(|model| {
                            json!({
                                "id": model.id,
                                "label": model.label,
                                "default": model.default,
                            })
                        })
                        .collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>();
        json!({ "agents": agents })
    }

    fn shells(&self) -> Value {
        let shells = AgentRegistry::discover_shells()
            .into_iter()
            .map(|shell| {
                json!({
                    "kind": shell.kind.wire_kind(),
                    "label": shell.name,
                    "command": shell.command,
                    "installed": shell.installed,
                })
            })
            .collect::<Vec<_>>();
        json!({ "shells": shells })
    }

    fn integrations(&self) -> Value {
        let integrations = crate::agents::AgentRegistry::discover_all()
            .into_iter()
            .map(|agent| {
                json!({
                    "target": agent.kind.wire_kind(),
                    "label": agent.name,
                    "command": agent.command,
                    "available": agent.installed,
                    "state": if agent.installed { "current" } else { "not_installed" },
                })
            })
            .collect::<Vec<_>>();
        json!({ "integrations": integrations })
    }

    fn get_preferences(&self) -> std::result::Result<(u16, Value), (u16, Value)> {
        let preferences = self.preferences.lock();
        if preferences.is_null() {
            return Err(api_error(
                404,
                "not_found",
                "No preference has been written.",
            ));
        }
        Ok((200, preferences.clone()))
    }

    fn put_preferences(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let mut preferences = self.preferences.lock();
        let revision = preferences
            .get("revision")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        // Keep every section the document already has: this request changes
        // what it names (settings, a project override, keybindings, pins) and
        // leaves the rest alone.
        let mut next = preferences.as_object().cloned().unwrap_or_default();
        next.insert("revision".to_string(), json!(revision));
        if let Some(change) = body.get("settings").and_then(Value::as_object) {
            match body.get("project") {
                Some(project) => {
                    let Some(project) = project.as_str() else {
                        return Err(api_error(
                            400,
                            "invalid_project",
                            "The project must be a path string.",
                        ));
                    };
                    let mut document = Value::Object(next.clone());
                    let replace = body
                        .get("replace")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let stored = if replace {
                        crate::preferences::replace_override(&mut document, project, change)
                    } else {
                        crate::preferences::put_override(&mut document, project, change)
                    };
                    if !stored {
                        return Err(api_error(
                            400,
                            "invalid_project",
                            "The project path is empty or has control characters.",
                        ));
                    }
                    next = document.as_object().cloned().unwrap_or_default();
                }
                None => {
                    let settings = next
                        .entry("settings".to_string())
                        .or_insert_with(|| json!({}));
                    if !settings.is_object() {
                        *settings = json!({});
                    }
                    let settings = settings
                        .as_object_mut()
                        .expect("an object was just ensured");
                    for (key, value) in change {
                        settings.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        if let Some(keybindings) = body.get("keybindings") {
            let Some(rules) = crate::preferences::sanitize_keybindings(keybindings) else {
                return Err(api_error(
                    400,
                    "invalid_keybindings",
                    "Keybindings must be an array of { key, command } rules.",
                ));
            };
            next.insert("keybindings".to_string(), rules);
        }
        if let Some(pins) = body.get("pins") {
            next.insert("pins".to_string(), pins.clone());
        }
        let next = Value::Object(next);
        if let Err(error) = self.store.save_preferences(&next) {
            warn!("preferences not saved: {error}");
        }
        *preferences = next.clone();
        Ok((200, next))
    }

    fn create_workspace(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let cwd = resolve_cwd(body.get("cwd").and_then(Value::as_str))?;
        // One workspace per folder. Asking again for a folder that is already
        // open hands back the pane that is there, so the reader lands on the
        // running agent instead of a second one started on the same files.
        {
            let session = self.session.read();
            if let Some(existing) = session
                .workspaces
                .iter()
                .find(|workspace| workspace.cwd == cwd)
            {
                let workspace_id = existing.id.clone();
                let pane_id = existing
                    .tabs
                    .first()
                    .and_then(|tab| tab.panes.first())
                    .cloned();
                drop(session);
                return Ok((
                    200,
                    json!({
                        "workspace_id": workspace_id,
                        "pane_id": pane_id,
                        "agent_started": true,
                    }),
                ));
            }
        }
        let label = body
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| !label.trim().is_empty())
            .map(str::to_string)
            .or_else(|| folder_name(&cwd));
        let agent = agent_request(body)?;
        let access = access_request(body)?;
        let workspace_id = Uuid::new_v4().to_string();
        let tab_id = Uuid::new_v4().to_string();
        let pane_id = Uuid::new_v4().to_string();
        let label = label.unwrap_or_else(|| "Workspace".to_string());
        let pane_label = agent.name.clone().unwrap_or_else(|| label.clone());
        let pane = self
            .spawn_pane_request(PaneRequest {
                id: pane_id.clone(),
                workspace_id: workspace_id.clone(),
                tab_id: tab_id.clone(),
                agent: agent.kind,
                label: pane_label,
                cwd: cwd.clone(),
                args: agent.args,
                session: None,
                resume_last: false,
                access,
            })
            .map_err(|error| {
                api_error(
                    400,
                    "agent_failed",
                    &format!("The agent could not start: {error}"),
                )
            })?;
        {
            let mut session = self.session.write();
            session.next_number += 1;
            let number = session.next_number;
            session.workspaces.push(Workspace {
                id: workspace_id.clone(),
                label: label.clone(),
                cwd: cwd.clone(),
                number,
                tabs: vec![Tab {
                    id: tab_id.clone(),
                    label: label.clone(),
                    number: 1,
                    panes: vec![pane_id.clone()],
                    active_pane: pane_id.clone(),
                    layout: TabLayout::Single,
                    zoomed_pane: None,
                    split_ratios: HashMap::new(),
                }],
                active_tab: tab_id,
            });
            session.panes.insert(pane_id.clone(), pane);
            session.focused_pane = Some(pane_id.clone());
        }
        self.watchers.lock().insert(
            workspace_id.clone(),
            Watcher::start(cwd, Arc::clone(&self.connections)),
        );
        self.save();
        tracing::info!("workspace {workspace_id} opened with agent {pane_id}");
        Ok((
            200,
            json!({
                "workspace_id": workspace_id,
                "pane_id": pane_id,
                "agent_started": true,
            }),
        ))
    }

    fn worktree_list(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        // Two callers: an open workspace names itself, and the new-thread dialog names a folder
        // it has not opened yet. Both ask the same question about the same repository.
        let cwd = match query.get("path").map(String::as_str) {
            Some(path) if !path.is_empty() => resolve_cwd(Some(path))?,
            _ => {
                let workspace_id = required(query, "workspace_id")?;
                let session = self.session.read();
                let workspace = session.workspace_of(workspace_id).ok_or_else(|| {
                    api_error(404, "workspace_not_found", "That workspace is not open.")
                })?;
                workspace.cwd.clone()
            }
        };
        Ok((
            200,
            json!({ "worktrees": crate::engine::worktree::list(&cwd) }),
        ))
    }

    fn worktree_create(
        &self,
        body: &Value,
        creating: bool,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let workspace_id = body
            .get("workspace_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "workspace_id is required."))?;
        let source_cwd = {
            let session = self.session.read();
            let workspace = session.workspace_of(workspace_id).ok_or_else(|| {
                api_error(404, "workspace_not_found", "That workspace is not open.")
            })?;
            workspace.cwd.clone()
        };
        let branch = body
            .get("branch")
            .and_then(Value::as_str)
            .filter(|branch| !branch.trim().is_empty())
            .map(str::to_string);
        let base = body
            .get("base")
            .and_then(Value::as_str)
            .filter(|base| !base.trim().is_empty())
            .map(str::to_string);
        let label = body
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| !label.trim().is_empty())
            .map(str::to_string);
        let path = match body.get("path").and_then(Value::as_str) {
            Some(path) if !path.trim().is_empty() => {
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return Err(api_error(400, "invalid_path", "path must be absolute."));
                }
                path
            }
            _ => match &branch {
                Some(branch) => crate::engine::worktree::default_worktree_path(&source_cwd, branch),
                None => {
                    return Err(api_error(
                        400,
                        "invalid_request",
                        "branch or path is required.",
                    ))
                }
            },
        };
        let branch = branch.unwrap_or_else(|| {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("worktree")
                .to_string()
        });
        if creating {
            crate::engine::worktree::create(&source_cwd, &path, &branch, base.as_deref()).map_err(
                |error| {
                    api_error(
                        400,
                        "worktree_create_failed",
                        &format!("The worktree could not be created: {error}"),
                    )
                },
            )?;
        }
        let agent = body.get("agent").cloned();
        let request = match agent {
            Some(agent) if !agent.is_null() => json!({
                "cwd": path.to_string_lossy(),
                "label": label.unwrap_or_else(|| branch.clone()),
                "agent": agent,
            }),
            _ => {
                // No agent named: the checkout still opens as a workspace with its branch agent.
                json!({
                    "cwd": path.to_string_lossy(),
                    "label": label.unwrap_or_else(|| branch.clone()),
                    "agent": { "kind": "claude" },
                })
            }
        };
        let (status, created) = self.create_workspace(&request)?;
        let _ = status;
        Ok((
            200,
            json!({
                "workspace_id": created["workspace_id"],
                "pane_id": created["pane_id"],
                "path": path.to_string_lossy(),
                "branch": branch,
                "already_open": false,
            }),
        ))
    }

    /// `GET /api/projects`: the durable project records threads hang off.
    fn projects(&self) -> Value {
        let session = self.session.read();
        let projects = session
            .projects
            .iter()
            .map(|project| {
                json!({
                    "id": project.id,
                    "label": project.label,
                    "path": project.path.to_string_lossy(),
                    "is_git": project.is_git,
                    "thread_count": session
                        .threads
                        .iter()
                        .filter(|thread| thread.project_id == project.id)
                        .count(),
                })
            })
            .collect::<Vec<_>>();
        json!({ "projects": projects })
    }

    /// `GET /api/threads[?project_id=…]`: the sidebar's thread rows. Git is asked for the branch
    /// after the session lock is released, so a slow repository cannot stall the session.
    fn threads(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let filter = query
            .get("project_id")
            .map(String::as_str)
            .filter(|id| !id.is_empty());
        let rows = {
            let session = self.session.read();
            session
                .threads
                .iter()
                .filter(|thread| filter.is_none_or(|id| thread.project_id == id))
                .map(|thread| {
                    (
                        thread.id.clone(),
                        thread.project_id.clone(),
                        session
                            .project(&thread.project_id)
                            .map(|project| project.label.clone())
                            .unwrap_or_default(),
                        thread.worktree_path.clone(),
                        session.panes.get(&thread.pane_id).cloned(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let threads = rows
            .into_iter()
            .map(|(id, project_id, project_label, worktree_path, pane)| {
                let branch = worktree_path
                    .as_deref()
                    .and_then(|path| crate::engine::worktree::branch_at(Path::new(path)));
                json!({
                    "id": id,
                    "project_id": project_id,
                    "project_label": project_label,
                    "label": pane.as_ref().map(|pane| pane.label()).unwrap_or_default(),
                    "worktree_path": worktree_path,
                    "branch": branch,
                    "pane": {
                        "pane_id": pane.as_ref().map(|pane| pane.id.clone()),
                        "status": pane.as_ref().map(|pane| pane.status().as_wire()),
                        "model": pane.as_ref().and_then(|pane| pane.selected_model()),
                        "agent": pane.as_ref().map(|pane| pane.agent.wire_kind().to_string()),
                        "agent_label": pane.as_ref().map(|pane| pane.agent.display_name().to_string()),
                    },
                })
            })
            .collect::<Vec<_>>();
        Ok((200, json!({ "threads": threads })))
    }

    /// `POST /api/thread/create`: resolve the project, choose the worktree once, and spawn the
    /// thread's single agent pane under a workspace whose id is the thread's.
    fn thread_create(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let agent = agent_request(body)?;
        let access = access_request(body)?;
        let project_path = self.thread_project_path(body)?;
        let project_is_git = is_git_repo(&project_path);
        let thread_id = Uuid::new_v4().to_string();
        let worktree_spec = body.get("worktree");
        let mode = worktree_spec
            .and_then(|worktree| worktree.get("mode"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|mode| !mode.is_empty())
            .unwrap_or("none");
        let explicit_path = match worktree_spec
            .and_then(|worktree| worktree.get("path"))
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty())
        {
            Some(path) => {
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return Err(api_error(
                        400,
                        "invalid_path",
                        "worktree.path must be absolute.",
                    ));
                }
                Some(path)
            }
            None => None,
        };
        let worktree = match mode {
            "none" => None,
            "new" | "existing" => {
                if !project_is_git {
                    return Err(api_error(
                        400,
                        "not_a_repository",
                        "A worktree needs a git repository; that folder is not one.",
                    ));
                }
                let requested_branch = worktree_spec
                    .and_then(|worktree| worktree.get("branch"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|branch| !branch.is_empty())
                    .map(str::to_string);
                let branch = match (mode, requested_branch) {
                    (_, Some(branch)) => branch,
                    ("new", None) => {
                        let suffix = Uuid::new_v4().simple().to_string();
                        format!("thread/{}", &suffix[..8])
                    }
                    _ => {
                        return Err(api_error(
                            400,
                            "invalid_request",
                            "worktree.branch is required for an existing branch.",
                        ))
                    }
                };
                let path = explicit_path.unwrap_or_else(|| {
                    crate::engine::worktree::default_worktree_path(&project_path, &branch)
                });
                let created = if mode == "new" {
                    let base = worktree_spec
                        .and_then(|worktree| worktree.get("base"))
                        .and_then(Value::as_str)
                        .filter(|base| !base.trim().is_empty());
                    crate::engine::worktree::create(&project_path, &path, &branch, base)
                } else {
                    crate::engine::worktree::checkout(&project_path, &path, &branch)
                };
                created.map_err(|error| {
                    api_error(
                        400,
                        "worktree_create_failed",
                        &format!("The worktree could not be created: {error}"),
                    )
                })?;
                Some((path, branch))
            }
            _ => {
                return Err(api_error(
                    400,
                    "invalid_request",
                    "worktree.mode must be new, existing, or none.",
                ))
            }
        };
        let project_label = folder_name(&project_path).unwrap_or_else(|| "Project".to_string());
        let label = body
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| !label.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                worktree
                    .as_ref()
                    .map(|(_, branch)| branch.clone())
                    .unwrap_or_else(|| project_label.clone())
            });
        let project_id = {
            let mut session = self.session.write();
            match session
                .projects
                .iter()
                .find(|project| project.path == project_path)
            {
                Some(project) => project.id.clone(),
                None => {
                    let project = Project::new(project_label, project_path.clone(), project_is_git);
                    let id = project.id.clone();
                    session.projects.push(project);
                    id
                }
            }
        };
        let tab_id = Uuid::new_v4().to_string();
        let pane_id = Uuid::new_v4().to_string();
        let run_cwd = worktree
            .as_ref()
            .map(|(path, _)| path.clone())
            .unwrap_or_else(|| project_path.clone());
        let pane = self
            .spawn_pane_request(PaneRequest {
                id: pane_id.clone(),
                workspace_id: thread_id.clone(),
                tab_id: tab_id.clone(),
                agent: agent.kind,
                label: label.clone(),
                cwd: run_cwd.clone(),
                args: agent.args,
                session: None,
                resume_last: false,
                access,
            })
            .map_err(|error| {
                api_error(
                    400,
                    "agent_failed",
                    &format!("The agent could not start: {error}"),
                )
            })?;
        // A thread is one workspace, one tab, one pane: the ids line up so the shell's existing
        // activation paths (focus a workspace or a pane) work without a translation layer.
        let created_workspace = self
            .session
            .register_pane(&pane, &thread_id, &tab_id, &label, &run_cwd);
        if created_workspace {
            self.watchers.lock().insert(
                thread_id.clone(),
                Watcher::start(run_cwd, Arc::clone(&self.connections)),
            );
        }
        {
            let mut session = self.session.write();
            session.threads.push(Thread::new(
                thread_id.clone(),
                project_id.clone(),
                worktree
                    .as_ref()
                    .map(|(path, _)| path.to_string_lossy().to_string()),
                pane_id.clone(),
            ));
        }
        self.save();
        Ok((
            200,
            json!({
                "thread_id": thread_id,
                "project_id": project_id,
                "pane_id": pane_id,
                "worktree_path": worktree
                    .as_ref()
                    .map(|(path, _)| path.to_string_lossy().to_string()),
                "branch": worktree.map(|(_, branch)| branch),
            }),
        ))
    }

    /// The project a create request names: a path (expanded like every other cwd) or an id from a
    /// record that is already known.
    fn thread_project_path(&self, body: &Value) -> std::result::Result<PathBuf, (u16, Value)> {
        if let Some(path) = body
            .get("project_path")
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty())
        {
            return resolve_cwd(Some(path));
        }
        if let Some(id) = body.get("project_id").and_then(Value::as_str) {
            let session = self.session.read();
            if let Some(project) = session.project(id) {
                if project.path.is_dir() {
                    return Ok(project.path.clone());
                }
                return Err(api_error(
                    400,
                    "invalid_cwd",
                    "That project's directory is not there.",
                ));
            }
        }
        Err(api_error(
            400,
            "invalid_request",
            "project_path or project_id is required.",
        ))
    }

    fn worktree_remove(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let workspace_id = body
            .get("workspace_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "workspace_id is required."))?;
        let force = body.get("force").and_then(Value::as_bool).unwrap_or(false);
        let cwd = {
            let session = self.session.read();
            let workspace = session.workspace_of(workspace_id).ok_or_else(|| {
                api_error(404, "workspace_not_found", "That workspace is not open.")
            })?;
            workspace.cwd.clone()
        };
        // Closing the workspace kills its panes first; removing a checkout with live agents
        // in it would strand them.
        self.close_workspace(&json!({ "workspace_id": workspace_id }))?;
        crate::engine::worktree::remove(&cwd, &cwd, force).map_err(|error| {
            api_error(
                400,
                "worktree_remove_failed",
                &format!("The worktree could not be removed: {error}"),
            )
        })?;
        Ok((
            200,
            json!({ "ok": true, "path": cwd.to_string_lossy(), "forced": force }),
        ))
    }

    fn diff_files(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let cwd = self.diff_cwd(query)?;
        let scope = query
            .get("scope")
            .map(String::as_str)
            .unwrap_or("workspace");
        let base = query.get("base").map(String::as_str);
        let head = query.get("head").map(String::as_str);
        Ok((
            200,
            crate::engine::diff::files(&cwd, scope, base, head, None),
        ))
    }

    fn diff_file(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let cwd = self.diff_cwd(query)?;
        let scope = query
            .get("scope")
            .map(String::as_str)
            .unwrap_or("workspace");
        let base = query.get("base").map(String::as_str);
        let head = query.get("head").map(String::as_str);
        let path = query
            .get("path")
            .map(String::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "path is required."))?;
        let old_path = query.get("old_path").map(String::as_str);
        Ok((
            200,
            crate::engine::diff::file_patch(&cwd, scope, base, head, path, old_path),
        ))
    }

    fn diff_cwd(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<PathBuf, (u16, Value)> {
        if let Some(pane_id) = query.get("pane_id") {
            let pane = self.pane(pane_id)?;
            return Ok(pane.cwd.clone());
        }
        let directory = query.get("directory").map(String::as_str).ok_or_else(|| {
            api_error(400, "invalid_request", "pane_id or directory is required.")
        })?;
        resolve_cwd(Some(directory))
    }

    fn git_status(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let cwd = self.diff_cwd(query)?;
        Ok((200, crate::engine::source_control::status(&cwd)))
    }

    fn git_history(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let cwd = self.diff_cwd(query)?;
        let limit = query
            .get("limit")
            .and_then(|limit| limit.parse::<usize>().ok())
            .unwrap_or(crate::engine::source_control::MAX_COMMITS);
        Ok((200, crate::engine::source_control::history(&cwd, limit)))
    }

    fn git_compare(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let cwd = self.diff_cwd(query)?;
        let base = query.get("base").map(String::as_str);
        Ok((200, crate::engine::source_control::compare(&cwd, base)))
    }

    fn git_pull_request(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let cwd = self.diff_cwd(query)?;
        let selector = query
            .get("selector")
            .or_else(|| query.get("number"))
            .or_else(|| query.get("url"))
            .map(String::as_str)
            .unwrap_or("");
        pull_request_with_gh(&cwd, selector)
            .map(|value| (200, value))
            .map_err(git_error)
    }

    fn git_action(
        &self,
        body: &Value,
        action: GitAction,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let cwd = self.git_cwd(body)?;
        let mut answer = json!({ "ok": true, "action": action.name() });
        match action {
            GitAction::Stage => {
                let path = git_body_str(body, "path")?;
                crate::engine::git_actions::stage(&cwd, Path::new(path)).map_err(git_error)?;
                answer["path"] = json!(path);
            }
            GitAction::Unstage => {
                let path = git_body_str(body, "path")?;
                crate::engine::git_actions::unstage(&cwd, Path::new(path)).map_err(git_error)?;
                answer["path"] = json!(path);
            }
            GitAction::StageAll => {
                crate::engine::git_actions::stage_all(&cwd).map_err(git_error)?;
            }
            GitAction::Commit => {
                let message = git_body_str(body, "message")?;
                crate::engine::git_actions::commit(&cwd, message).map_err(git_error)?;
                answer["message"] = json!(message);
            }
            GitAction::Push => {
                crate::engine::git_actions::push(&cwd).map_err(git_error)?;
            }
            GitAction::Pull => {
                crate::engine::git_actions::pull(&cwd).map_err(git_error)?;
            }
            GitAction::Sync => {
                crate::engine::git_actions::sync(&cwd).map_err(git_error)?;
            }
            GitAction::CreatePr => {
                let base = git_body_str(body, "base")?;
                let title = git_body_str(body, "title")?;
                let pr_body = git_body_str(body, "body")?;
                let url = create_pr_with_gh(&cwd, base, title, pr_body).map_err(git_error)?;
                answer["url"] = json!(url);
            }
        }
        answer["status"] = crate::engine::source_control::status(&cwd);
        Ok((200, answer))
    }

    fn git_cwd(&self, body: &Value) -> std::result::Result<PathBuf, (u16, Value)> {
        if let Some(pane_id) = body.get("pane_id").and_then(Value::as_str) {
            return Ok(self.pane(pane_id)?.cwd.clone());
        }
        if let Some(workspace_id) = body.get("workspace_id").and_then(Value::as_str) {
            let session = self.session.read();
            let workspace = session.workspace_of(workspace_id).ok_or_else(|| {
                api_error(404, "workspace_not_found", "That workspace is not open.")
            })?;
            return Ok(workspace.cwd.clone());
        }
        if let Some(directory) = body.get("directory").and_then(Value::as_str) {
            return resolve_cwd(Some(directory));
        }
        Err(api_error(
            400,
            "invalid_request",
            "pane_id, workspace_id, or directory is required.",
        ))
    }

    fn fs_path(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<PathBuf, (u16, Value)> {
        let path = query
            .get("path")
            .map(String::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "path is required."))?;
        let base = match query.get("pane_id") {
            Some(pane_id) => match self.pane(pane_id) {
                Ok(pane) => pane.cwd.clone(),
                Err(_) => PathBuf::from("."),
            },
            None => PathBuf::from("."),
        };
        let expanded = if path == "~" {
            home_dir().unwrap_or(base)
        } else if let Some(rest) = path.strip_prefix("~/") {
            home_dir()
                .map(|home| home.join(rest))
                .unwrap_or(base.join(rest))
        } else {
            let path = PathBuf::from(path);
            if path.is_absolute() {
                path
            } else {
                base.join(path)
            }
        };
        Ok(expanded)
    }

    fn fs_stat(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let path = self.fs_path(query)?;
        if !path.exists() {
            return Err(api_error(404, "not_found", "no readable file at that path"));
        }
        let metadata = std::fs::metadata(&path)
            .map_err(|_| api_error(404, "not_found", "no readable file at that path"))?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        Ok((
            200,
            json!({
                "path": path.to_string_lossy(),
                "name": name,
                "size": metadata.len(),
                "modified": metadata
                    .modified()
                    .ok()
                    .and_then(|when| chrono::DateTime::<chrono::Utc>::from(when).into())
                    .map(|when| when.to_rfc3339())
                    .unwrap_or_default(),
                "mime": "text/plain",
                "kind": if metadata.is_dir() { "directory" } else { "file" },
            }),
        ))
    }

    fn fs_file(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let path = self.fs_path(query)?;
        if !path.is_file() {
            return Err(api_error(404, "not_found", "no readable file at that path"));
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|_| api_error(400, "unsupported", "not a text file"))?;
        Ok((200, json!({ "__raw_text__": text })))
    }

    fn fs_favicon(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let root = query
            .get("root")
            .map(String::as_str)
            .filter(|root| !root.trim().is_empty())
            .ok_or_else(|| api_error(400, "invalid_request", "root is required."))?;
        let root = PathBuf::from(root);
        for candidate in ["favicon.ico", "icon.png", "favicon.png"] {
            let path = root.join(candidate);
            if path.is_file() {
                return Ok((
                    200,
                    json!({
                        "icon": {
                            "path": path.to_string_lossy(),
                            "name": candidate,
                            "size": std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0),
                            "modified": String::new(),
                            "mime": "image/png",
                            "kind": "file",
                        }
                    }),
                ));
            }
        }
        Ok((200, json!({ "icon": null })))
    }

    fn pairing_code(&self, _body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        Ok((200, self.devices.new_pairing_code()))
    }

    fn pair_device(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let code = body
            .get("code")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "code is required."))?;
        let label = body.get("label").and_then(Value::as_str).unwrap_or("Phone");
        let role = body.get("role").and_then(Value::as_str).unwrap_or("drive");
        self.devices
            .pair(code, label, role)
            .map(|paired| (200, paired))
            .ok_or_else(|| {
                api_error(
                    401,
                    "pairing_required",
                    "that code is wrong or has expired; start a new pairing",
                )
            })
    }

    fn device_delete(&self, device_id: &str) -> std::result::Result<(), (u16, Value)> {
        if self.devices.remove(device_id) {
            Ok(())
        } else {
            Err(api_error(
                404,
                "device_not_found",
                "That device is not paired.",
            ))
        }
    }

    fn setup_start(&self, _body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        Ok((
            200,
            json!({ "job_id": "local-setup", "phase": "connecting", "step": "connecting" }),
        ))
    }

    fn setup_status(&self, _id: &str) -> Value {
        json!({ "job_id": "local-setup", "phase": "connecting", "step": "connecting", "error": null })
    }

    fn setup_answer(&self, _id: &str, _body: &Value) -> Value {
        json!({ "job_id": "local-setup", "phase": "connecting", "step": "connecting", "error": null })
    }

    fn pane_plan(
        &self,
        _query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        Ok((
            200,
            json!({ "plan": null, "server_time": chrono::Utc::now().to_rfc3339() }),
        ))
    }

    fn machine_patch(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let device_id = body
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "id is required."))?;
        let label = body.get("label").and_then(Value::as_str);
        let devices = self.devices.devices_vec();
        if !devices.iter().any(|d| d.id == device_id) {
            return Err(api_error(
                404,
                "device_not_found",
                "That device is not paired.",
            ));
        }
        let remaining = devices
            .into_iter()
            .map(|mut d| {
                if d.id == device_id {
                    if let Some(label) = label.filter(|l| !l.trim().is_empty()) {
                        d.label = label.to_string();
                    }
                }
                d
            })
            .collect::<Vec<_>>();
        self.devices.save_devices(remaining);
        Ok((200, json!({ "ok": true })))
    }

    fn machine_delete(&self, device_id: &str) -> std::result::Result<(), (u16, Value)> {
        self.device_delete(device_id)
    }

    fn rename_workspace(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let workspace_id = body
            .get("workspace_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "workspace_id is required."))?;
        let label = body
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| !label.trim().is_empty())
            .ok_or_else(|| api_error(400, "invalid_request", "label is required."))?;
        {
            let mut session = self.session.write();
            let workspace = session
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.id == *workspace_id)
                .ok_or_else(|| {
                    api_error(404, "workspace_not_found", "That workspace is not open.")
                })?;
            workspace.label = label.to_string();
        }
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    fn move_workspace(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let workspace_id = body
            .get("workspace_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "workspace_id is required."))?;
        let index = body
            .get("insert_index")
            .and_then(Value::as_u64)
            .ok_or_else(|| api_error(400, "invalid_request", "insert_index is required."))?;
        {
            let mut session = self.session.write();
            let from = session
                .workspaces
                .iter()
                .position(|workspace| workspace.id == *workspace_id)
                .ok_or_else(|| {
                    api_error(404, "workspace_not_found", "That workspace is not open.")
                })?;
            let workspace = session.workspaces.remove(from);
            let at = (index as usize).min(session.workspaces.len());
            session.workspaces.insert(at, workspace);
        }
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    fn close_workspace(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let workspace_id = body
            .get("workspace_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "workspace_id is required."))?;
        let mut gone = Vec::new();
        {
            let mut session = self.session.write();
            let position = session
                .workspaces
                .iter()
                .position(|workspace| workspace.id == *workspace_id)
                .ok_or_else(|| {
                    api_error(404, "workspace_not_found", "That workspace is not open.")
                })?;
            let workspace = session.workspaces.remove(position);
            for tab in &workspace.tabs {
                for pane_id in &tab.panes {
                    if let Some(pane) = session.panes.remove(pane_id) {
                        drop(pane);
                        gone.push(pane_id.clone());
                    }
                }
            }
            refocus_after_close(&mut session);
        }
        for pane_id in &gone {
            self.transcripts.remove_pane(pane_id);
            // A closed pane has no words to come back to.
            self.store.forget_pane_history(pane_id);
            self.histories.lock().remove(pane_id);
        }
        if let Some(watcher) = self.watchers.lock().remove(workspace_id) {
            watcher.stop();
        }
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    fn rename_tab(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let tab_id = body
            .get("tab_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "tab_id is required."))?;
        let label = body
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| !label.trim().is_empty())
            .ok_or_else(|| api_error(400, "invalid_request", "label is required."))?;
        {
            let mut session = self.session.write();
            let tab = session
                .workspaces
                .iter_mut()
                .flat_map(|workspace| workspace.tabs.iter_mut())
                .find(|tab| tab.id == *tab_id)
                .ok_or_else(|| api_error(404, "tab_not_found", "That tab is not open."))?;
            tab.label = label.to_string();
        }
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    fn close_tab(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let tab_id = body
            .get("tab_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "tab_id is required."))?;
        let mut gone = Vec::new();
        {
            let mut session = self.session.write();
            let mut closed = false;
            let mut pane_ids = Vec::new();
            for workspace in &mut session.workspaces {
                if let Some(position) = workspace.tabs.iter().position(|tab| tab.id == *tab_id) {
                    let tab = workspace.tabs.remove(position);
                    closed = true;
                    pane_ids.extend(tab.panes.iter().cloned());
                    if workspace.active_tab == *tab_id {
                        if let Some(first) = workspace.tabs.first() {
                            workspace.active_tab = first.id.clone();
                        }
                    }
                    break;
                }
            }
            if !closed {
                return Err(api_error(404, "tab_not_found", "That tab is not open."));
            }
            for pane_id in pane_ids {
                if let Some(pane) = session.panes.remove(&pane_id) {
                    drop(pane);
                    gone.push(pane_id);
                }
            }
            session
                .workspaces
                .retain(|workspace| !workspace.tabs.is_empty());
            let live: std::collections::HashSet<String> = session
                .workspaces
                .iter()
                .map(|workspace| workspace.id.clone())
                .collect();
            self.watchers.lock().retain(|id, _| live.contains(id));
            refocus_after_close(&mut session);
        }
        for pane_id in &gone {
            self.transcripts.remove_pane(pane_id);
            self.store.forget_pane_history(pane_id);
            self.histories.lock().remove(pane_id);
        }
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    fn move_tab(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let tab_id = body
            .get("tab_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "tab_id is required."))?;
        let index = body
            .get("insert_index")
            .and_then(Value::as_u64)
            .ok_or_else(|| api_error(400, "invalid_request", "insert_index is required."))?;
        {
            let mut session = self.session.write();
            let workspace = session
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.tabs.iter().any(|tab| tab.id == *tab_id))
                .ok_or_else(|| api_error(404, "tab_not_found", "That tab is not open."))?;
            let from = workspace
                .tabs
                .iter()
                .position(|tab| tab.id == *tab_id)
                .expect("tab found above");
            let tab = workspace.tabs.remove(from);
            let at = (index as usize).min(workspace.tabs.len());
            workspace.tabs.insert(at, tab);
        }
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    fn create_tab(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let workspace_id = body
            .get("workspace_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "workspace_id is required."))?
            .to_string();
        let (cwd, label) = {
            let session = self.session.read();
            let workspace = session.workspace_of(&workspace_id).ok_or_else(|| {
                api_error(404, "workspace_not_found", "That workspace is not open.")
            })?;
            (workspace.cwd.clone(), workspace.label.clone())
        };
        let cwd = match body.get("cwd").and_then(Value::as_str) {
            Some(cwd) => resolve_cwd(Some(cwd))?,
            None => cwd,
        };
        let label = body
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| !label.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| label.clone());
        let agent = agent_request(body)?;
        let access = access_request(body)?;
        let tab_id = Uuid::new_v4().to_string();
        let pane_id = Uuid::new_v4().to_string();
        let pane_label = agent.name.clone().unwrap_or_else(|| label.clone());
        let pane = self
            .spawn_pane_request(PaneRequest {
                id: pane_id.clone(),
                workspace_id: workspace_id.clone(),
                tab_id: tab_id.clone(),
                agent: agent.kind,
                label: pane_label,
                cwd,
                args: agent.args,
                session: None,
                resume_last: false,
                access,
            })
            .map_err(|error| {
                api_error(
                    400,
                    "agent_failed",
                    &format!("The agent could not start: {error}"),
                )
            })?;
        {
            let mut session = self.session.write();
            let workspace = session
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.id == workspace_id)
                .ok_or_else(|| {
                    api_error(404, "workspace_not_found", "That workspace is not open.")
                })?;
            let number = workspace.tabs.len() as u32 + 1;
            workspace.tabs.push(Tab {
                id: tab_id.clone(),
                label,
                number,
                panes: vec![pane_id.clone()],
                active_pane: pane_id.clone(),
                layout: TabLayout::Single,
                zoomed_pane: None,
                split_ratios: HashMap::new(),
            });
            workspace.active_tab = tab_id;
            session.panes.insert(pane_id.clone(), pane);
            session.focused_pane = Some(pane_id.clone());
        }
        self.save();
        Ok((
            200,
            json!({
                "workspace_id": workspace_id,
                "pane_id": pane_id,
                "agent_started": true,
            }),
        ))
    }

    /// Opens a user-invoked shell terminal pane in an existing workspace. Shells are the one
    /// deliberate exception to the agent-only rule; they never run agent status detection.
    fn create_shell_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let (workspace_id, tab_id, workspace_cwd) = {
            let session = self.session.read();
            let workspace = if let Some(id) = body.get("workspace_id").and_then(Value::as_str) {
                session.workspace_of(id)
            } else if let Some(focused) = session.focused_pane.as_deref() {
                session
                    .panes
                    .get(focused)
                    .and_then(|pane| session.workspace_of(&pane.workspace_id))
            } else {
                session.workspaces.first()
            }
            .ok_or_else(|| {
                api_error(
                    400,
                    "invalid_request",
                    "No workspace is open. Create a workspace first.",
                )
            })?;
            let tab_id = if workspace.active_tab.is_empty() {
                workspace.tabs.first().map(|tab| tab.id.clone())
            } else {
                Some(workspace.active_tab.clone())
            }
            .ok_or_else(|| {
                api_error(
                    400,
                    "invalid_request",
                    "The workspace has no tab to host a shell pane.",
                )
            })?;
            (workspace.id.clone(), tab_id, workspace.cwd.clone())
        };

        let cwd = match body.get("cwd").and_then(Value::as_str) {
            Some(cwd) => resolve_cwd(Some(cwd))?,
            None => workspace_cwd,
        };

        let shell = body.get("shell");
        let custom_path = shell
            .and_then(|shell| shell.get("path"))
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty())
            .map(str::to_string);
        let raw_kind = shell
            .and_then(|shell| shell.get("kind"))
            .and_then(Value::as_str);

        let (kind, spec, shell_path, label) = if let Some(path) = custom_path {
            if !Path::new(&path).is_file() {
                return Err(api_error(
                    400,
                    "shell_not_found",
                    "The shell executable is not a file on this PC.",
                ));
            }
            let kind = match raw_kind {
                Some(raw) => ShellKind::from_wire(raw).ok_or_else(|| {
                    api_error(400, "unknown_shell", "Orion does not start that shell.")
                })?,
                None => ShellKind::Cmd,
            };
            let spec = LaunchSpec::for_shell_path(Path::new(&path), &[]).map_err(|error| {
                api_error(
                    400,
                    "shell_failed",
                    &format!("The shell could not start: {error}"),
                )
            })?;
            let label = body
                .get("label")
                .and_then(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .map(str::to_string)
                .or_else(|| {
                    Path::new(&path)
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| kind.display_name().to_string());
            (kind, spec, Some(path), label)
        } else {
            let raw_kind = raw_kind
                .ok_or_else(|| api_error(400, "unknown_shell", "shell.kind is required."))?;
            let kind = ShellKind::from_wire(raw_kind).ok_or_else(|| {
                api_error(400, "unknown_shell", "Orion does not start that shell.")
            })?;
            let command = kind.default_command();
            if find_in_path(command).is_none() {
                return Err(api_error(
                    400,
                    "shell_not_found",
                    &format!("'{command}' is not on this PC's PATH."),
                ));
            }
            let spec = LaunchSpec::for_shell(kind, &[]).map_err(|error| {
                api_error(
                    400,
                    "shell_failed",
                    &format!("The shell could not start: {error}"),
                )
            })?;
            let label = body
                .get("label")
                .and_then(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| kind.display_name().to_string());
            (kind, spec, None, label)
        };

        let id = Uuid::new_v4().to_string();
        self.spawn_pane(PaneConfig {
            id: id.clone(),
            workspace_id: workspace_id.clone(),
            tab_id: tab_id.clone(),
            agent: kind.into(),
            label,
            cwd,
            spec,
            args: Vec::new(),
            shell_path,
            launch_command: None,
            access: AccessMode::Supervised,
            size: TerminalSize {
                rows: DEFAULT_SIZE.rows,
                cols: DEFAULT_SIZE.cols,
                pixel_width: 0,
                pixel_height: 0,
            },
        })
        .map_err(|error| {
            api_error(
                400,
                "shell_failed",
                &format!("The shell could not start: {error}"),
            )
        })?;

        // register_pane already focuses the new pane; make the tab membership explicit so a
        // caller that races with another spawn still sees this pane as the active one.
        {
            let mut session = self.session.write();
            for workspace in &mut session.workspaces {
                if workspace.id != workspace_id {
                    continue;
                }
                for tab in &mut workspace.tabs {
                    if tab.id == tab_id {
                        if !tab.panes.contains(&id) {
                            tab.panes.push(id.clone());
                        }
                        tab.active_pane = id.clone();
                    }
                }
            }
            session.focused_pane = Some(id.clone());
        }

        Ok((
            200,
            json!({
                "pane_id": id,
                "workspace_id": workspace_id,
                "shell": kind.wire_kind(),
            }),
        ))
    }

    fn close_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        {
            let mut session = self.session.write();
            let Some(pane) = session.panes.remove(pane_id) else {
                return Err(api_error(404, "pane_not_found", "That pane is not open."));
            };
            // Dropping the pane ends its job object, so the agent's whole tree goes with it.
            drop(pane);
            for workspace in &mut session.workspaces {
                for tab in &mut workspace.tabs {
                    tab.panes.retain(|id| id != pane_id);
                    // The tab remembers the pane the user last chose; when that
                    // pane closes, fall back to the first one still open.
                    if tab.active_pane.as_str() == pane_id {
                        tab.active_pane = tab.panes.first().cloned().unwrap_or_default();
                    }
                }
                workspace.tabs.retain(|tab| !tab.panes.is_empty());
                if !workspace
                    .tabs
                    .iter()
                    .any(|tab| tab.id == workspace.active_tab)
                {
                    if let Some(first) = workspace.tabs.first() {
                        workspace.active_tab = first.id.clone();
                    }
                }
            }
            session
                .workspaces
                .retain(|workspace| !workspace.tabs.is_empty());
            refocus_after_close(&mut session);
        }
        self.transcripts.remove_pane(pane_id);
        // The pane is gone, so the scrollback kept for it goes too.
        self.store.forget_pane_history(pane_id);
        self.histories.lock().remove(pane_id);
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    fn focus_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let mut session = self.session.write();
        if !session.panes.contains_key(pane_id) {
            return Err(api_error(404, "pane_not_found", "That pane is not open."));
        }
        session.focused_pane = Some(pane_id.to_string());
        // Keep the workspace and tab selection in step with the focused pane so
        // a restart restores the same Workspace, Tab, and Pane.
        for workspace in &mut session.workspaces {
            let mut active_tab = None;
            for tab in &mut workspace.tabs {
                if tab.panes.iter().any(|id| id == pane_id) {
                    tab.active_pane = pane_id.to_string();
                    active_tab = Some(tab.id.clone());
                }
            }
            if let Some(active) = active_tab {
                workspace.active_tab = active;
            }
        }
        drop(session);
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    /// Splits a pane: starts a same-agent pane beside it in the same tab and marks the tab split.
    fn split_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let direction = body
            .get("direction")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "direction is required."))?;
        let focus = body.get("focus").and_then(Value::as_bool).unwrap_or(false);

        let layout = match direction {
            "right" => TabLayout::SplitHorizontal,
            "down" => TabLayout::SplitVertical,
            _ => {
                return Err(api_error(
                    400,
                    "invalid_request",
                    "direction must be 'right' or 'down'.",
                ))
            }
        };

        // Take the source pane's identity out of the session before we mutate it.
        let (agent, workspace_id, tab_id, cwd, args, source_shell_path, access) = {
            let session = self.session.read();
            let pane = session
                .panes
                .get(pane_id)
                .ok_or_else(|| api_error(404, "pane_not_found", "That pane is not open."))?;
            (
                pane.agent,
                pane.workspace_id.clone(),
                pane.tab_id.clone(),
                pane.cwd.clone(),
                pane.args.clone(),
                pane.shell_path.clone(),
                pane.access_mode(),
            )
        };

        let new_pane_id = Uuid::new_v4().to_string();
        let (spec, shell_path, launch_command) = if let Some(shell) = agent.as_shell() {
            let spec = match source_shell_path.as_deref() {
                Some(path) => LaunchSpec::for_shell_path(Path::new(path), &args),
                None => LaunchSpec::for_shell(shell, &args),
            }
            .map_err(|error| api_error(400, "agent_failed", &format!("{error}")))?;
            (spec, source_shell_path, None)
        } else {
            #[cfg(test)]
            let agent_spec = Self::test_agent_spec(agent);
            #[cfg(not(test))]
            let agent_spec = LaunchSpec::for_agent(agent, &args, None, false)
                .map_err(|error| api_error(400, "agent_failed", &format!("{error}")))?;
            let (spec, shell_path, inner) = self
                .wrap_agent(&agent_spec)
                .map_err(|error| api_error(400, "agent_failed", &format!("{error}")))?;
            (spec, shell_path, Some(inner))
        };
        let on_event = self.on_event();
        let new_pane = Pane::spawn(
            PaneConfig {
                id: new_pane_id.clone(),
                workspace_id: workspace_id.clone(),
                tab_id: tab_id.clone(),
                agent,
                label: agent.display_name().to_string(),
                cwd,
                spec,
                args,
                shell_path,
                launch_command,
                access,
                size: DEFAULT_SIZE,
            },
            on_event,
        )
        .map_err(|error| {
            api_error(
                400,
                "agent_failed",
                &format!("The agent could not start: {error}"),
            )
        })?;

        let focused = focus;
        {
            let mut session = self.session.write();
            // Mark the tab split and add the new pane to it.
            let mut target: Option<(usize, usize)> = None;
            for (wi, workspace) in session.workspaces.iter_mut().enumerate() {
                for (ti, tab) in workspace.tabs.iter_mut().enumerate() {
                    if tab.panes.contains(&pane_id.to_string()) {
                        tab.panes.push(new_pane_id.clone());
                        tab.layout = layout;
                        if tab.active_pane == pane_id {
                            tab.active_pane = new_pane_id.clone();
                        }
                        target = Some((wi, ti));
                        break;
                    }
                }
                if target.is_some() {
                    break;
                }
            }
            if focused {
                if let Some((wi, _)) = target {
                    session.workspaces[wi].active_tab = session.workspaces[wi]
                        .tabs
                        .iter()
                        .find(|tab| tab.panes.contains(&new_pane_id))
                        .map(|tab| tab.id.clone())
                        .unwrap_or_default();
                }
                session.focused_pane = Some(new_pane_id.clone());
            }
            session
                .panes
                .insert(new_pane_id.clone(), Arc::new(new_pane));
        }
        self.save();

        let pane_value = {
            let session = self.session.read();
            let pane = session.panes.get(&new_pane_id).expect("just inserted");
            pane.info(focused)
        };

        Ok((200, json!({ "ok": true, "pane": pane_value })))
    }

    /// Zooms a pane to fill its tab (prefix+z): the tab shows that pane alone.
    /// mode: "toggle" | "on" | "off".
    fn zoom_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let mode = body.get("mode").and_then(Value::as_str).unwrap_or("toggle");

        let mut session = self.session.write();

        // Find the tab containing this pane.
        let tab = session
            .workspaces
            .iter_mut()
            .flat_map(|workspace| workspace.tabs.iter_mut())
            .find(|tab| tab.panes.iter().any(|id| id == pane_id))
            .ok_or_else(|| api_error(404, "pane_not_found", "That pane is not open."))?;

        // A single-pane tab can never be meaningfully zoomed.
        if tab.panes.len() <= 1 {
            return Ok((
                200,
                json!({
                    "ok": true,
                    "zoomed": false,
                    "changed": false,
                    "reason": "single_pane",
                }),
            ));
        }

        let already_zoomed = tab.zoomed_pane.as_deref() == Some(pane_id);
        let zoomed = match mode {
            "on" => {
                if already_zoomed {
                    return Ok((
                        200,
                        json!({
                            "ok": true,
                            "zoomed": true,
                            "changed": false,
                            "reason": "already_zoomed",
                        }),
                    ));
                }
                tab.zoomed_pane = Some(pane_id.to_string());
                tab.active_pane = pane_id.to_string();
                true
            }
            "off" => {
                if tab.zoomed_pane.is_none() {
                    return Ok((
                        200,
                        json!({
                            "ok": true,
                            "zoomed": false,
                            "changed": false,
                            "reason": "already_unzoomed",
                        }),
                    ));
                }
                tab.zoomed_pane = None;
                false
            }
            "toggle" => {
                if already_zoomed {
                    tab.zoomed_pane = None;
                    false
                } else {
                    tab.zoomed_pane = Some(pane_id.to_string());
                    tab.active_pane = pane_id.to_string();
                    true
                }
            }
            _ => {
                return Err(api_error(
                    400,
                    "invalid_request",
                    "mode must be toggle|on|off.",
                ))
            }
        };

        // Orion focuses the pane it zooms.
        session.focused_pane = Some(pane_id.to_string());
        drop(session);
        self.save();

        Ok((
            200,
            json!({
                "ok": true,
                "zoomed": zoomed,
                "changed": true,
                "reason": null,
            }),
        ))
    }

    /// Swaps a pane with a neighbour on that side, or an explicit same-tab pane.
    fn swap_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let target: Option<String> =
            if let Some(target_id) = body.get("target_pane_id").and_then(Value::as_str) {
                Some(target_id.to_string())
            } else if let Some(direction) = body.get("direction").and_then(Value::as_str) {
                // Directional: the neighbour's identity depends on the tab layout order.
                // For this engine, panes are ordered; left/up = previous, right/down = next.
                let session = self.session.read();
                let tab = session
                    .workspaces
                    .iter()
                    .flat_map(|workspace| workspace.tabs.iter())
                    .find(|tab| tab.panes.iter().any(|id| id == pane_id))
                    .ok_or_else(|| api_error(404, "pane_not_found", "That pane is not open."))?;
                let at = tab
                    .panes
                    .iter()
                    .position(|id| id == pane_id)
                    .expect("pane found above");
                let neighbour = match direction {
                    "left" | "up" => at.checked_sub(1),
                    "right" | "down" => Some(at + 1),
                    _ => {
                        return Err(api_error(
                            400,
                            "invalid_request",
                            "direction must be left|right|up|down",
                        ))
                    }
                };
                match neighbour.and_then(|index| tab.panes.get(index)) {
                    Some(id) => Some(id.clone()),
                    None => {
                        return Ok((
                            200,
                            json!({
                                "ok": true,
                                "changed": false,
                                "reason": "no_neighbor",
                                "target_pane_id": null,
                            }),
                        ))
                    }
                }
            } else {
                return Err(api_error(
                    400,
                    "invalid_request",
                    "direction or target_pane_id is required.",
                ));
            };

        let target = target.unwrap();

        if target == pane_id {
            return Ok((
                200,
                json!({
                    "ok": true,
                    "changed": false,
                    "reason": "same_pane",
                    "target_pane_id": target,
                }),
            ));
        }

        let mut session = self.session.write();
        let tab = session
            .workspaces
            .iter_mut()
            .flat_map(|workspace| workspace.tabs.iter_mut())
            .find(|tab| tab.panes.iter().any(|id| id == pane_id));

        let Some(tab) = tab else {
            return Ok((
                200,
                json!({
                    "ok": true,
                    "changed": false,
                    "reason": "not_found",
                    "target_pane_id": null,
                }),
            ));
        };

        if !tab.panes.contains(&target) {
            // Target is not in the same tab.
            let exists = if session.panes.contains_key(&target) {
                "cross_tab"
            } else {
                "not_found"
            };
            return Ok((
                200,
                json!({
                    "ok": true,
                    "changed": false,
                    "reason": exists,
                    "target_pane_id": null,
                }),
            ));
        }

        let source_at = tab
            .panes
            .iter()
            .position(|id| id == pane_id)
            .expect("found");
        let target_at = tab
            .panes
            .iter()
            .position(|id| *id == target)
            .expect("found");
        tab.panes.swap(source_at, target_at);
        drop(session);
        self.save();

        Ok((
            200,
            json!({
                "ok": true,
                "changed": true,
                "reason": null,
                "target_pane_id": target,
            }),
        ))
    }

    /// Moves the border a pane shares with a neighbour in `direction`.
    /// Validate `amount` (0.1..0.5 if given; default 0.05) and report whether the
    /// border could move.
    fn resize_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let direction = body
            .get("direction")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "direction is required."))?;
        let amount = match body.get("amount") {
            Some(value) => value
                .as_f64()
                .ok_or_else(|| api_error(400, "invalid_amount", "amount must be a number."))?,
            None => 0.05,
        };
        if !(0.1..=0.5).contains(&amount) && amount != 0.05 {
            // The protocol says the server refuses more than 0.5, and 0.05 when absent.
            if amount > 0.5 || amount < 0.0 {
                return Err(api_error(400, "invalid_amount", "amount out of range."));
            }
        }
        if amount < 0.0 {
            return Err(api_error(
                400,
                "invalid_amount",
                "amount must not be negative.",
            ));
        }

        // A pane with no neighbour in that direction has no border to move.
        let session = self.session.read();
        let tab = session
            .workspaces
            .iter()
            .flat_map(|workspace| workspace.tabs.iter())
            .find(|tab| tab.panes.iter().any(|id| id == pane_id))
            .ok_or_else(|| api_error(404, "pane_not_found", "That pane is not open."))?;

        if tab.panes.len() <= 1 {
            return Ok((
                200,
                json!({ "ok": true, "changed": false, "reason": "unchanged" }),
            ));
        }

        let at = tab
            .panes
            .iter()
            .position(|id| id == pane_id)
            .expect("found");
        let has_neighbour = match direction {
            "left" | "up" => at > 0,
            "right" | "down" => at + 1 < tab.panes.len(),
            _ => {
                return Err(api_error(
                    400,
                    "invalid_request",
                    "direction must be left|right|up|down",
                ))
            }
        };

        if !has_neighbour {
            return Ok((
                200,
                json!({ "ok": true, "changed": false, "reason": "unchanged" }),
            ));
        }

        // The engine reports the border moved; the concrete split ratio adjustment
        // is modelled by the layout layer, which owns pane rectangles.
        drop(session);
        Ok((200, json!({ "ok": true, "changed": true, "reason": null })))
    }

    /// Sets the split ratio for one split in a tab. The path is a binary path
    /// (false = first branch, true = second; [] = root split); the ratio is
    /// held to 0.1...0.9 like Orion's split drag.
    fn set_split_ratio(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let tab_id = body
            .get("tab_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "tab_id is required."))?;
        let path = body
            .get("path")
            .and_then(Value::as_array)
            .ok_or_else(|| api_error(400, "invalid_request", "path must be an array."))?
            .iter()
            .map(|value| value.as_bool().unwrap_or(false))
            .collect::<Vec<bool>>();
        let ratio = body
            .get("ratio")
            .and_then(Value::as_f64)
            .ok_or_else(|| api_error(400, "invalid_request", "ratio is required."))?;
        if !ratio.is_finite() || !(0.1..=0.9).contains(&ratio) {
            return Err(api_error(400, "invalid_ratio", "ratio must be 0.1...0.9."));
        }

        let mut session = self.session.write();
        let tab = session
            .workspaces
            .iter_mut()
            .flat_map(|workspace| workspace.tabs.iter_mut())
            .find(|tab| tab.id == tab_id)
            .ok_or_else(|| api_error(404, "tab_not_found", "That tab is not open."))?;

        if tab.layout == TabLayout::Single {
            return Ok((
                200,
                json!({
                    "ok": true,
                    "changed": false,
                    "reason": "single_pane",
                    "path": path,
                    "ratio": ratio,
                }),
            ));
        }

        tab.split_ratios.insert(path.clone(), ratio);
        drop(session);
        self.save();

        Ok((
            200,
            json!({
                "ok": true,
                "changed": true,
                "reason": null,
                "path": path,
                "ratio": ratio,
            }),
        ))
    }

    fn rename_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let label = body
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let pane = self.pane(pane_id)?;
        pane.rename(&label);
        self.save();
        Ok((200, json!({ "ok": true })))
    }

    fn clear_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        self.pane(pane_id)?.clear();
        Ok((200, json!({ "ok": true })))
    }

    fn read_pane(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        let source = query
            .get("source")
            .cloned()
            .unwrap_or_else(|| "recent".to_string());
        let lines = query
            .get("lines")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(2000)
            .clamp(1, 20_000);
        let (text, truncated, revision) = match source.as_str() {
            "visible" | "detection" => (pane.visible_text(), false, pane.revision()),
            "recent" => pane.read(lines, false),
            "recent_unwrapped" => pane.read(lines, true),
            other => {
                return Err(api_error(
                    400,
                    "invalid_request",
                    &format!("unknown read source '{other}'"),
                ))
            }
        };
        let format = query
            .get("format")
            .cloned()
            .unwrap_or_else(|| "text".to_string());
        Ok((
            200,
            json!({
                "read": {
                    "pane_id": pane.id,
                    "workspace_id": pane.workspace_id,
                    "tab_id": pane.tab_id,
                    "source": source,
                    "format": format,
                    "text": text,
                    "truncated": truncated,
                    "revision": revision,
                }
            }),
        ))
    }

    fn conversation(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        // The composer's own ledger rides along in either shape: the shell renders a sent message
        // with the chips it carried, which the provider transcript never records.
        let sent = json!(pane
            .sent_messages()
            .iter()
            .map(sent_message_wire)
            .collect::<Vec<_>>());
        if let Some((response, status)) = self.transcripts.conversation(
            pane_id,
            pane.agent,
            &pane.cwd,
            pane.started(),
            &pane.visible_text(),
        ) {
            // The transcript is this pane's only status record for agents whose TUI says
            // nothing reliable about its turn; a turn it reports running starts, and the step
            // that stops for good ends it as done.
            if let Some(status) = status {
                if let Some((next, completion)) = pane.note_transcript_status(status) {
                    crate::engine::on_pane_event(
                        &self.session,
                        &self.connections,
                        &self.push,
                        PaneEvent::Status {
                            pane_id: pane_id.to_string(),
                            status: next,
                            completion,
                        },
                    );
                }
            }
            let mut response = response;
            response["sent"] = sent;
            return Ok((200, response));
        }
        // The agent has not written a transcript yet, or it keeps none: the chat reads the grid.
        Ok((
            200,
            json!({
                "source": "scrollback",
                "turns": [],
                "sent": sent,
            }),
        ))
    }

    /// GET /api/pane/usage: local provider usage for the focused pane,
    /// from the transcript reader bound through the conversation path.
    /// Always 200 for a known pane (unavailable is a status, not an error);
    /// a missing pane_id is a 400 and an unknown pane a 404, like the
    /// conversation route.
    fn pane_usage(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        Ok((
            200,
            self.transcripts.usage(
                pane_id,
                pane.agent,
                &pane.cwd,
                pane.started(),
                &pane.visible_text(),
            ),
        ))
    }

    /// GET /api/pane/omo-tasks: the background tasks and workflows the pane's OmO session started.
    /// A pane of any other agent has none; the answer is empty, never an error.
    fn omo_tasks(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        let empty = || {
            json!({
                "tasks": [],
                "runs": [],
                "server_time": chrono::Utc::now().to_rfc3339(),
            })
        };
        if !matches!(pane.agent, AgentKind::Omo | AgentKind::Omp) {
            return Ok((200, empty()));
        }
        // The session the pane's chat is reading; opening it here binds the same file the
        // conversation route would, so both answer about one session.
        let Some(session_id) = self.transcripts.session_id(
            pane_id,
            pane.agent,
            &pane.cwd,
            pane.started(),
            &pane.visible_text(),
        ) else {
            return Ok((200, empty()));
        };
        Ok((
            200,
            crate::engine::omo_tasks::activity(pane.agent, &pane.cwd, &session_id),
        ))
    }

    fn prompt(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        let detected = pane.prompt().or_else(|| {
            // Codex backfill: a collapsed queue shows only a count on screen, so the
            // card comes from the rollout's unanswered questions.
            if pane.agent == AgentKind::Codex {
                let unanswered = self
                    .transcripts
                    .codex_unanswered(pane_id, &pane.cwd, pane.started(), &pane.visible_text())
                    .into_iter()
                    .map(|question| crate::prompt::QueuedQuestion {
                        key: question.key,
                        title: question.title,
                        options: question.options,
                    })
                    .collect::<Vec<_>>();
                crate::prompt::codex_queued_prompt(&pane.visible_text(), &unanswered)
            } else {
                None
            }
        });
        Ok((
            200,
            json!({
                "prompt": detected.map(|detected| detected.to_wire()),
                "suggestion": null,
                "restored": null,
            }),
        ))
    }

    /// GET /api/pane/model: the models the pane's provider names, its choice,
    /// and how a choice reaches the pane. Shells and providers Orion has no
    /// model for answer with an empty list.
    fn model_options(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        let profile = crate::providers::profile(pane.agent);
        Ok((
            200,
            json!({
                "pane_id": pane.id,
                "provider": pane.agent.default_command(),
                "current": pane.selected_model(),
                "switch": profile.switch.wire(),
                "models": profile
                    .models
                    .iter()
                    .map(|model| {
                        json!({
                            "id": model.id,
                            "label": model.label,
                            "default": model.default,
                        })
                    })
                    .collect::<Vec<_>>(),
            }),
        ))
    }

    /// POST /api/pane/model: record a model for the pane. A provider that can
    /// switch from its prompt (`in_place`) gets the command typed into the live
    /// PTY; a relaunch provider saves the choice for the next launch. `model:
    /// null` clears the choice.
    fn select_model(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let pane = self.pane(pane_id)?;
        let model_field = body.get("model");
        let model = match model_field {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_str().ok_or_else(|| {
                api_error(400, "invalid_request", "model must be a string or null.")
            })?),
        };
        let profile = crate::providers::profile(pane.agent);
        let applied = match model {
            Some(model) => {
                if !profile.names(model) {
                    return Err(api_error(
                        400,
                        "unknown_model",
                        &format!("`{model}` is not a model of {}.", pane.agent.display_name()),
                    ));
                }
                pane.select_model(Some(model.to_string()));
                match profile.switch.in_place_command(model) {
                    Some(command) if pane.exited().is_none() => {
                        pane.write(&format!("{command}\r"))
                            .map_err(|error| api_error(500, "write_failed", &format!("{error}")))?;
                        "in_place"
                    }
                    _ => "next_launch",
                }
            }
            None => {
                pane.select_model(None);
                "reset"
            }
        };
        self.connections
            .broadcast(json!({ "type": "session-changed" }));
        Ok((
            200,
            json!({
                "pane_id": pane_id,
                "model": model,
                "applied": applied,
                "switch": profile.switch.wire(),
            }),
        ))
    }

    /// `GET /api/pane/access`: the pane's permission mode, the modes this
    /// provider can actually enforce, and whether a change waits for the next
    /// launch. A shell pane answers Supervised and nothing else.
    fn access_mode(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        Ok((200, access_shape(&pane)))
    }

    /// `POST /api/pane/access`: record the mode a launch should use. The choice
    /// is saved and composed onto the command line the next time the pane
    /// starts; a live agent keeps the mode it was launched with, because a
    /// permission flag is a launch argument and not something typed at a prompt.
    fn select_access_mode(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let pane = self.pane(pane_id)?;
        let requested = body
            .get("mode")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "mode is required."))?;
        let requested = AccessMode::from_wire(requested).ok_or_else(|| {
            api_error(
                400,
                "unknown_access_mode",
                "mode must be supervised, auto-accept, auto, or full-access.",
            )
        })?;
        let mode = access::effective(pane.agent, requested);
        pane.set_access_mode(mode);
        self.save();
        self.connections
            .broadcast(json!({ "type": "session-changed" }));
        let mut answer = access_shape(&pane);
        answer["requested"] = Value::String(requested.wire().to_string());
        answer["applied"] = answer["applies"].clone();
        Ok((200, answer))
    }

    /// `POST /api/pane/message`: the composer's send. Validates the text and its chips, expands
    /// the prompt with the attached paths, then either queues it behind a running turn or types
    /// it into the PTY and records it in the pane's ledger.
    fn send_message(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let text = body
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "text is required."))?;
        let attachments = parse_attachments(body.get("attachments"))?;
        let delivery = match body.get("delivery") {
            None | Some(Value::Null) => Delivery::Steer,
            Some(Value::String(raw)) if raw == "steer" => Delivery::Steer,
            Some(Value::String(raw)) if raw == "queue" => Delivery::Queue,
            Some(_) => {
                return Err(api_error(
                    400,
                    "invalid_request",
                    "delivery must be \"steer\" or \"queue\".",
                ))
            }
        };
        let pane = self.pane(pane_id)?;
        let attachments = composer::validate(text, &attachments).map_err(composer_error)?;

        // A queued follow-up waits behind a turn that is already running or asking a question.
        if delivery == Delivery::Queue
            && matches!(pane.status(), AgentStatus::Working | AgentStatus::Blocked)
        {
            let queued = composer::QueuedMessage {
                id: Uuid::new_v4().to_string(),
                text: text.trim().to_string(),
                attachments,
                ts: composer::now_ms(),
            };
            pane.enqueue(queued.clone());
            self.connections.broadcast(json!({
                "type": "queue-changed",
                "pane_id": pane.id,
            }));
            return Ok((
                200,
                json!({
                    "ok": true,
                    "queued": true,
                    "message": queued_message_wire(&queued),
                }),
            ));
        }

        let prompt = composer::expand_prompt(text, &attachments);
        self.deliver(&pane, text, prompt, attachments, delivery)
    }

    /// `GET /api/pane/queue`: the follow-up queue and whether it is holding.
    fn queue(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        Ok((200, queue_shape(&pane)))
    }

    /// `POST /api/pane/queue/resume`: lets the queue move again and starts the next follow-up
    /// when the pane is not running a turn.
    fn queue_resume(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane = self.pane(required_body_str(body, "pane_id")?)?;
        pane.resume_queue();
        let sent = pane.flush_queued();
        if sent.is_some() {
            self.broadcast_sent(&pane, true);
        }
        let mut answer = queue_shape(&pane);
        answer["message"] = sent.as_ref().map(sent_message_wire).unwrap_or(Value::Null);
        Ok((200, answer))
    }

    /// `POST /api/pane/queue/send`: sends one queued follow-up now, even while the pane runs a
    /// turn — an explicit steer, not a wait.
    fn queue_send(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane = self.pane(required_body_str(body, "pane_id")?)?;
        let id = required_body_str(body, "id")?;
        let queued = pane.take_queued(id).ok_or_else(|| {
            api_error(
                404,
                "queued_message_not_found",
                "That follow-up is not in the queue.",
            )
        })?;
        let prompt = composer::expand_prompt(&queued.text, &queued.attachments);
        let (_, sent_body) = self.deliver(
            &pane,
            &queued.text,
            prompt,
            queued.attachments,
            Delivery::Steer,
        )?;
        let mut answer = queue_shape(&pane);
        answer["message"] = sent_body["message"].clone();
        Ok((200, answer))
    }

    /// `POST /api/pane/queue/edit`: replaces one queued follow-up's text, keeping its chips.
    fn queue_edit(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane = self.pane(required_body_str(body, "pane_id")?)?;
        let id = required_body_str(body, "id")?;
        let text = body
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "text is required."))?;
        if text.len() > composer::MAX_TEXT {
            return Err(api_error(
                400,
                "message_too_long",
                &format!(
                    "A message carries at most {} characters.",
                    composer::MAX_TEXT
                ),
            ));
        }
        if !pane.edit_queued(id, text.trim()) {
            return Err(api_error(
                404,
                "queued_message_not_found",
                "That follow-up is not in the queue.",
            ));
        }
        self.connections.broadcast(json!({
            "type": "queue-changed",
            "pane_id": pane.id,
        }));
        Ok((200, queue_shape(&pane)))
    }

    /// `POST /api/pane/queue/remove`: drops one queued follow-up.
    fn queue_remove(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane = self.pane(required_body_str(body, "pane_id")?)?;
        let id = required_body_str(body, "id")?;
        if !pane.remove_queued(id) {
            return Err(api_error(
                404,
                "queued_message_not_found",
                "That follow-up is not in the queue.",
            ));
        }
        self.connections.broadcast(json!({
            "type": "queue-changed",
            "pane_id": pane.id,
        }));
        Ok((200, queue_shape(&pane)))
    }

    /// `GET /api/pane/commands`: the pane's provider commands, plus Orion's own `model` action
    /// when the provider has a catalog. Nothing here runs: an `insert` command is text and a
    /// `pick_model` is the shell calling `POST /api/pane/model`.
    fn pane_commands(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        // A pane that is not open (or a provider Orion names nothing for) answers with no
        // commands rather than an error: a picker with an empty list is the honest answer.
        let Some(pane) = self.session.pane(pane_id) else {
            return Ok((200, json!({ "commands": [] })));
        };
        let profile = crate::providers::profile(pane.agent);
        let mut commands = profile
            .commands
            .iter()
            .map(|command| {
                json!({
                    "name": command.name,
                    "description": command.description,
                    "action": command.action.wire(),
                })
            })
            .collect::<Vec<_>>();
        if !profile.models.is_empty() {
            commands.insert(
                0,
                json!({
                    "name": "model",
                    "description": "Change the model for this thread",
                    "action": CommandAction::PickModel.wire(),
                }),
            );
        }
        Ok((
            200,
            json!({
                "pane_id": pane.id,
                "provider": pane.agent.default_command(),
                "commands": commands,
            }),
        ))
    }

    /// `GET /api/workspace/mentions`: one search over everything an `@` can name — the pane's
    /// files and folders, the session's threads and projects, and the provider's models.
    ///
    /// The session read lock is released before the walk so a large tree cannot stall the
    /// engine, and nothing here asks git anything.
    fn workspace_mentions(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        let needle = query
            .get("q")
            .map(|q| q.trim().to_lowercase())
            .unwrap_or_default();
        let limit = query
            .get("limit")
            .and_then(|limit| limit.parse::<usize>().ok())
            .unwrap_or(60)
            .clamp(1, 100);

        // Snapshot the session's durable records under one short read lock, then drop it.
        let (threads, projects) = {
            let session = self.session.read();
            let threads = session
                .threads
                .iter()
                .map(|thread| {
                    (
                        thread.id.clone(),
                        session
                            .panes
                            .get(&thread.pane_id)
                            .map(|pane| pane.label())
                            .unwrap_or_default(),
                        session
                            .project(&thread.project_id)
                            .map(|project| project.label.clone())
                            .unwrap_or_default(),
                    )
                })
                .collect::<Vec<_>>();
            let projects = session
                .projects
                .iter()
                .map(|project| {
                    (
                        project.id.clone(),
                        project.label.clone(),
                        project.path.clone(),
                    )
                })
                .collect::<Vec<_>>();
            (threads, projects)
        };

        let profile = crate::providers::profile(pane.agent);
        let mut entries: Vec<(i32, Value)> = Vec::new();

        // Threads, projects, and models: always present, matching ones first. A thread's mention
        // carries the pane it activates; a project's carries its directory.
        let rank = |text: &str| -> i32 {
            if needle.is_empty() {
                1
            } else if text.to_lowercase().starts_with(&needle) {
                0
            } else if text.to_lowercase().contains(&needle) {
                2
            } else {
                -1
            }
        };
        for (id, label, project_label) in threads {
            let label = if label.is_empty() {
                project_label.clone()
            } else {
                label
            };
            let order = rank(&label);
            if order >= 0 {
                entries.push((
                    order,
                    json!({
                        "kind": "thread",
                        "label": label,
                        "id": id,
                        "detail": project_label,
                    }),
                ));
            }
        }
        for (id, label, path) in projects {
            let order = rank(&label);
            if order >= 0 {
                entries.push((
                    order,
                    json!({
                        "kind": "project",
                        "label": label,
                        "id": id,
                        "path": path.to_string_lossy(),
                    }),
                ));
            }
        }
        for model in profile.models {
            let order = rank(model.label);
            if order >= 0 {
                entries.push((
                    order,
                    json!({
                        "kind": "model",
                        "label": model.label,
                        "id": model.id,
                        "detail": if model.default { "default" } else { "" },
                    }),
                ));
            }
        }

        let (files, folders) = walk_mentions(&pane.cwd, &needle);
        for found in &files {
            entries.push((
                2,
                json!({
                    "kind": "file",
                    "label": found.relative,
                    "path": found.absolute,
                    "detail": mention_detail(&found.relative),
                }),
            ));
        }
        for found in &folders {
            entries.push((
                2,
                json!({
                    "kind": "folder",
                    "label": found.relative,
                    "path": found.absolute,
                    "detail": mention_detail(&found.relative),
                }),
            ));
        }

        // A stable sort keeps the walk's order (it already puts prefix matches first) inside
        // each rank, and the limit clamps the total.
        entries.sort_by_key(|(order, _)| *order);
        let mentions = entries
            .into_iter()
            .map(|(_, mention)| mention)
            .take(limit)
            .collect::<Vec<_>>();
        Ok((
            200,
            json!({
                "pane_id": pane.id,
                "query": needle,
                "mentions": mentions,
            }),
        ))
    }

    /// Types a composed message into the pane and records it. Every direct delivery clears the
    /// queue's pause: the user just acted.
    fn deliver(
        &self,
        pane: &Arc<Pane>,
        text: &str,
        prompt: String,
        attachments: Vec<composer::Attachment>,
        delivery: Delivery,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        pane.write(&format!("{prompt}\r"))
            .map_err(|error| api_error(500, "write_failed", &format!("{error}")))?;
        pane.resume_queue();
        pane.note_submit();
        let sent = composer::SentMessage {
            id: Uuid::new_v4().to_string(),
            text: text.trim().to_string(),
            prompt,
            attachments,
            ts: composer::now_ms(),
            delivery,
        };
        pane.record_sent(sent.clone());
        self.broadcast_sent(pane, false);
        Ok((
            200,
            json!({
                "ok": true,
                "queued": false,
                "message": sent_message_wire(&sent),
            }),
        ))
    }

    /// Tells clients a send landed: the pane is working, and the ledger (and maybe the queue)
    /// changed. Pane-level frames, never `session-changed`.
    fn broadcast_sent(&self, pane: &Arc<Pane>, queue_changed: bool) {
        self.connections.broadcast(json!({
            "type": "pane-status",
            "pane_id": pane.id,
            "agent_status": AgentStatus::Working.as_wire(),
        }));
        self.connections.broadcast(json!({
            "type": "sent-changed",
            "pane_id": pane.id,
        }));
        if queue_changed {
            self.connections.broadcast(json!({
                "type": "queue-changed",
                "pane_id": pane.id,
            }));
        }
    }

    fn answer_prompt(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let prompt_id = body
            .get("prompt_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "prompt_id is required."))?;
        let option = body
            .get("option_index")
            .and_then(Value::as_u64)
            .map(|index| index as usize);
        let custom = body.get("custom_text").and_then(Value::as_str);
        if option.is_none() && custom.is_none() {
            return Err(api_error(
                400,
                "invalid_request",
                "This build answers with option_index or custom_text.",
            ));
        }
        let pane = self.pane(pane_id)?;
        // A collapsed Codex queue answers by opening it first (alt+up), then answering the
        // question that shows.
        let mut answer_id = prompt_id.to_string();
        if pane.agent == AgentKind::Codex
            && pane.prompt().is_none()
            && pane.keys(&["alt+up".to_string()]).is_ok()
        {
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if let Some(open) = pane.prompt() {
                    answer_id = open.id;
                    break;
                }
            }
        }
        let result = match (option, custom) {
            (Some(option), _) => pane.answer_prompt(&answer_id, option),
            (None, Some(text)) => pane.answer_prompt_custom(&answer_id, text),
            (None, None) => unreachable!(),
        };
        match result {
            Ok(()) => {
                self.connections.broadcast(json!({
                    "type": "pane-status",
                    "pane_id": pane_id,
                    "agent_status": AgentStatus::Working.as_wire(),
                }));
                Ok((200, json!({ "ok": true })))
            }
            Err(code) if code == "prompt_changed" => Err(api_error(
                409,
                "prompt_changed",
                "The question on screen changed; read it again.",
            )),
            Err(code) => Err(api_error(400, "invalid_request", &code)),
        }
    }

    fn scroll(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let pane = self.pane(pane_id)?;
        Ok((200, json!({ "scroll": pane.scroll_info() })))
    }

    fn scroll_to(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let offset = body
            .get("offset_from_bottom")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let pane = self.pane(pane_id)?;
        Ok((200, json!({ "scroll": pane.scroll_to(offset) })))
    }

    fn find(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let query = body
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let direction = body
            .get("direction")
            .and_then(Value::as_str)
            .unwrap_or("forward");
        let jump = body.get("jump").and_then(Value::as_bool).unwrap_or(true);
        let pane = self.pane(pane_id)?;
        let matches = pane.find(query);
        let revision = pane.revision();
        let total = matches.len();
        let current = if total == 0 {
            None
        } else if direction == "backward" {
            Some(total)
        } else {
            Some(1)
        };
        let hit = current.and_then(|index| matches.get(index - 1).cloned());
        if jump {
            if let Some(hit) = &hit {
                let row = hit["start"]["row"].as_u64().unwrap_or(0) as usize;
                let viewport = pane
                    .scroll_info()
                    .get("viewport_rows")
                    .and_then(Value::as_u64)
                    .unwrap_or(24) as usize;
                let history = pane.history().len();
                let offset = history.saturating_sub(row + viewport / 2);
                pane.scroll_to(offset);
            }
        }
        Ok((
            200,
            json!({
                "total": total,
                "current": current,
                "match": hit,
                "content_revision": revision,
                "matches": matches,
                "scroll": pane.scroll_info(),
            }),
        ))
    }

    fn selection(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = required(query, "pane_id")?;
        let number = |name: &str| -> usize {
            query
                .get(name)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
        };
        let pane = self.pane(pane_id)?;
        let text = pane.selection(
            number("anchor_row"),
            number("anchor_col"),
            number("cursor_row"),
            number("cursor_col"),
        );
        Ok((200, json!({ "text": text })))
    }

    fn directories(
        &self,
        query: &HashMap<String, String>,
    ) -> std::result::Result<(u16, Value), (u16, Value)> {
        let home = home_dir().unwrap_or_else(|| PathBuf::from("."));
        let requested = query
            .get("path")
            .filter(|path| !path.is_empty())
            .map(|path| expand_home(path, &home))
            .unwrap_or_else(|| home.clone());
        let hidden = query.get("hidden").map(String::as_str) == Some("1");
        let files = query.get("files").map(String::as_str) == Some("1");
        let entries = std::fs::read_dir(&requested).map_err(|_| {
            api_error(
                400,
                "invalid_cwd",
                "That directory is not there or cannot be read.",
            )
        })?;
        let mut directories = Vec::new();
        let mut file_entries = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !hidden && name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                directories.push(name);
            } else if files && kind.is_file() {
                let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
                file_entries.push(json!({ "name": name, "size": size }));
            }
        }
        directories.sort_by_key(|name| name.to_lowercase());
        let parent = requested
            .parent()
            .filter(|parent| parent != &requested)
            .map(|parent| parent.to_string_lossy().to_string());
        let mut body = json!({
            "path": requested.to_string_lossy(),
            "parent": parent,
            "home": home.to_string_lossy(),
            "directories": directories,
            "truncated": false,
        });
        if files {
            body["files"] = Value::Array(file_entries);
        }
        Ok((200, body))
    }

    // ---- shared mechanics ----

    fn pane(&self, pane_id: &str) -> std::result::Result<Arc<Pane>, (u16, Value)> {
        self.session
            .pane(pane_id)
            .ok_or_else(|| api_error(404, "pane_not_found", "That pane is not open."))
    }

    fn snapshot_value(&self) -> Value {
        self.session.snapshot_value(&self.version, PROTOCOL_VERSION)
    }

    fn save(&self) {
        if let Err(error) = self.store.save_session(&self.session.to_saved()) {
            warn!("session not saved: {error}");
        }
        self.save_histories();
    }

    /// Writes the newest scrollback of every open pane, skipping panes whose screen has not moved
    /// since the last write.
    ///
    /// The session document says what to open; this keeps the words a reopened pane shows before
    /// its agent prints anything new. It gives up rather than waiting behind a structural change
    /// (a handler that holds the session write lock while it saves); the periodic flush retries.
    pub fn save_histories(&self) {
        let Some(session) = self.session.try_read() else {
            return;
        };
        let panes: Vec<Arc<Pane>> = session.panes.values().cloned().collect();
        drop(session);

        let mut saved = self.histories.lock();
        saved.retain(|id, _| panes.iter().any(|pane| pane.id == *id));
        for pane in panes {
            let revision = pane.revision();
            if saved.get(&pane.id) == Some(&revision) {
                continue;
            }
            match self.store.save_pane_history(&pane.id, &pane.history_text()) {
                Ok(()) => {
                    saved.insert(pane.id.clone(), revision);
                }
                Err(error) => warn!("history not saved for {}: {error}", pane.id),
            }
        }
    }

    fn platform_default_shell() -> ShellKind {
        if cfg!(windows) {
            ShellKind::PowerShell
        } else {
            ShellKind::Bash
        }
    }

    /// A custom shell path is used only when it names a file; an unknown or empty preference
    /// falls back to the platform shell.
    fn shell_preference(&self) -> (ShellKind, Option<PathBuf>) {
        let preferences = self.preferences.lock();
        let settings = preferences.get("settings");
        let raw = settings
            .and_then(|settings| settings.get("defaultShell"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let kind = ShellKind::from_wire(raw).unwrap_or_else(Self::platform_default_shell);
        let path = settings
            .and_then(|settings| settings.get("shellPath"))
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_file());
        (kind, path)
    }

    /// Returns the shell-rooted spec, the resolved shell path, and the inner agent command that
    /// a later restart rebuilds from.
    fn wrap_agent(&self, agent: &LaunchSpec) -> Result<(LaunchSpec, Option<String>, String)> {
        let (shell, path) = self.shell_preference();
        let (spec, inner) = LaunchSpec::wrap_agent_in_shell(agent, &shell, path.as_deref())?;
        Ok((
            spec,
            path.map(|path| path.to_string_lossy().to_string()),
            inner,
        ))
    }

    /// Spawns a pane for a direct caller (the native shell) and registers it in the session.
    ///
    /// `create_workspace` and `create_tab` are the structured routes; this is the same promise
    /// for a caller that already knows the pane's workspace and tab ids: when it returns, the
    /// Workspace, Tab, and Pane are visible to every route.
    pub(crate) fn spawn_pane(&self, config: PaneConfig) -> Result<Arc<Pane>> {
        let workspace_id = config.workspace_id.clone();
        let tab_id = config.tab_id.clone();
        let cwd = config.cwd.clone();
        let cwd_label = folder_name(&cwd).unwrap_or_else(|| "Workspace".to_string());
        let pane = Arc::new(Pane::spawn(config, self.on_event())?);
        let created_workspace =
            self.session
                .register_pane(&pane, &workspace_id, &tab_id, &cwd_label, &cwd);
        if created_workspace {
            self.watchers.lock().insert(
                workspace_id,
                Watcher::start(cwd, Arc::clone(&self.connections)),
            );
        }
        self.save();
        self.connections
            .broadcast(json!({ "type": "session-changed" }));
        Ok(pane)
    }

    /// A deterministic stand-in for unit tests: the test binary lists its own tests and exits.
    /// Integration smoke tests still resolve the real agent CLI via `LaunchSpec::for_agent`.
    #[cfg(test)]
    fn test_agent_spec(_agent: crate::protocol::AgentKind) -> LaunchSpec {
        LaunchSpec {
            program: std::env::current_exe().expect("the test binary's path"),
            args: vec!["--list".to_string()],
        }
    }

    fn spawn_pane_request(&self, request: PaneRequest) -> Result<Arc<Pane>> {
        #[cfg(test)]
        let agent_spec = {
            let _ = (&request.session, request.resume_last);
            Self::test_agent_spec(request.agent)
        };
        // The mode is a launch argument, in the provider's own dialect. It is
        // composed here, once, so every route that starts an agent agrees and
        // the pane keeps the exact command line a restart rebuilds.
        let args = access::apply(request.agent, &request.args, request.access);
        #[cfg(not(test))]
        let agent_spec = LaunchSpec::for_agent(
            request.agent,
            &args,
            request.session.as_deref(),
            request.session.is_none() && request.resume_last,
        )?;
        let (spec, shell_path, launch_command) = self.wrap_agent(&agent_spec)?;
        let size = TerminalSize {
            rows: DEFAULT_SIZE.rows,
            cols: DEFAULT_SIZE.cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let on_event = self.on_event();
        let pane = Pane::spawn(
            PaneConfig {
                id: request.id,
                workspace_id: request.workspace_id,
                tab_id: request.tab_id,
                agent: request.agent,
                label: request.label,
                cwd: request.cwd,
                spec,
                args,
                shell_path,
                launch_command: Some(launch_command),
                access: request.access,
                size,
            },
            on_event,
        )?;
        Ok(Arc::new(pane))
    }

    /// Brings an exited pane back under the same id. The stored command is wrapped in the
    /// current shell preference; no prompt is dispatched to the agent on the way up.
    fn restart_pane(&self, body: &Value) -> std::result::Result<(u16, Value), (u16, Value)> {
        let pane_id = body
            .get("pane_id")
            .and_then(Value::as_str)
            .ok_or_else(|| api_error(400, "invalid_request", "pane_id is required."))?;
        let old = self.pane(pane_id)?;
        if old.exited().is_none() {
            return Err(api_error(409, "pane_alive", "The pane is still running."));
        }
        // A restart replaces the process, not the conversation: the scrollback the pane had is
        // carried onto the fresh pane so the user keeps the context they restarted in.
        let previous = old.history_text();
        // A model the user chose for a provider that only reads it at launch
        // goes on the command line; the spec is built from the stored args plus
        // that flag. In-place providers keep their choice in the pane instead.
        let mut args = old.args.clone();
        if let Some(model) = old.selected_model() {
            if let Some(flag) = crate::providers::profile(old.agent).switch.launch_flag() {
                if !args.iter().any(|arg| arg == flag) {
                    args.push(flag.to_string());
                    args.push(model);
                }
            }
        }
        // The mode the pane already runs under is a launch argument too, and the
        // stored args still carry the previous flag; applying it strips and
        // re-adds, so a restarted pane never stacks two permission flags.
        let access = old.access_mode();
        let args = access::apply(old.agent, &args, access);
        let (workspace_id, tab_id, label, cwd, agent, shell_path, launch_command) = (
            old.workspace_id.clone(),
            old.tab_id.clone(),
            old.label(),
            old.cwd.clone(),
            old.agent,
            old.shell_path.clone(),
            old.launch_command.clone(),
        );
        let focused_before = self.session.read().focused_pane.clone();
        let (shell, preference_path) = self.shell_preference();
        let spec = if let Some(shell_kind) = agent.as_shell() {
            match shell_path.as_deref().map(Path::new) {
                Some(path) => LaunchSpec::for_shell_path(path, &args),
                None => LaunchSpec::for_shell(shell_kind, &args),
            }
        } else {
            let path = preference_path
                .as_deref()
                .or_else(|| shell_path.as_deref().map(Path::new));
            match launch_command.as_deref() {
                Some(inner) => LaunchSpec::for_shell_command(inner, &shell, path),
                None => LaunchSpec::for_agent(agent, &args, None, false).and_then(|agent_spec| {
                    LaunchSpec::wrap_agent_in_shell(&agent_spec, &shell, path).map(|(spec, _)| spec)
                }),
            }
        }
        .map_err(|error| api_error(400, "restart_failed", &format!("{error}")))?;
        let new_pane = Arc::new(
            Pane::spawn(
                PaneConfig {
                    id: pane_id.to_string(),
                    workspace_id: workspace_id.clone(),
                    tab_id: tab_id.clone(),
                    agent,
                    label,
                    cwd,
                    spec,
                    args,
                    shell_path,
                    launch_command,
                    access,
                    size: DEFAULT_SIZE,
                },
                self.on_event(),
            )
            .map_err(|error| api_error(400, "restart_failed", &format!("{error}")))?,
        );
        new_pane.seed_history(&previous);
        {
            let mut session = self.session.write();
            session
                .panes
                .insert(pane_id.to_string(), Arc::clone(&new_pane));
            session.focused_pane = focused_before;
        }
        // Carry the user's model choice onto the fresh pane so a relaunch keeps
        // it (and a later restart applies it to the command line again).
        if let Some(model) = old.selected_model() {
            new_pane.select_model(Some(model));
        }
        self.save();
        self.connections
            .broadcast(json!({ "type": "session-changed" }));
        Ok((
            200,
            json!({
                "pane_id": pane_id,
                "workspace_id": workspace_id,
                "tab_id": tab_id,
                "restarted": true,
            }),
        ))
    }

    /// Restores the workspaces saved by the last run. Each pane resumes its agent (`--continue`
    /// or the saved session id), so a restart puts the user back where they were.
    pub fn restore(&self) {
        let saved = self.store.load_session();
        if saved.panes.is_empty() {
            return;
        }
        let mut restored: HashMap<String, Arc<Pane>> = HashMap::new();
        for pane in &saved.panes {
            let cwd = PathBuf::from(&pane.cwd);
            if !cwd.is_dir() {
                warn!("not restoring pane {}: {} is gone", pane.id, pane.cwd);
                continue;
            }
            let Some(agent) = AgentKind::from_wire(&pane.agent) else {
                continue;
            };
            let orphan_workspace = saved
                .workspaces
                .iter()
                .find(|workspace| {
                    workspace
                        .tabs
                        .iter()
                        .any(|tab| tab.pane_ids.iter().any(|id| id == &pane.id))
                })
                .map(|workspace| workspace.id.clone())
                .unwrap_or_default();
            let tab_id = saved
                .workspaces
                .iter()
                .flat_map(|workspace| workspace.tabs.iter())
                .find(|tab| tab.pane_ids.iter().any(|id| id == &pane.id))
                .map(|tab| tab.id.clone())
                .unwrap_or_default();
            let agent_spec = match spec_for_saved_pane(pane) {
                Ok(spec) => spec,
                Err(error) => {
                    warn!("not restoring pane {}: {error}", pane.id);
                    continue;
                }
            };
            let (spec, shell_path, launch_command) = if agent.as_shell().is_some() {
                (agent_spec, pane.shell_path.clone(), None)
            } else {
                match self.wrap_agent(&agent_spec) {
                    Ok((spec, shell_path, inner)) => (spec, shell_path, Some(inner)),
                    Err(error) => {
                        warn!("not restoring pane {}: {error}", pane.id);
                        continue;
                    }
                }
            };
            let on_event = self.on_event();
            match Pane::spawn(
                PaneConfig {
                    id: pane.id.clone(),
                    workspace_id: orphan_workspace,
                    tab_id,
                    agent,
                    label: pane.label.clone(),
                    cwd,
                    spec,
                    args: pane.args.clone(),
                    shell_path,
                    launch_command,
                    access: pane.access,
                    size: DEFAULT_SIZE,
                },
                on_event,
            ) {
                Ok(spawned) => {
                    // A restored pane shows what it said last time before its agent says anything
                    // new: the grid is gone, the words are kept.
                    if let Some(history) = self.store.load_pane_history(&pane.id) {
                        spawned.seed_history(&history);
                    }
                    // The composer ledger comes back with the pane: what was sent stays, and any
                    // follow-up that had not run waits behind the pause a restart sets.
                    spawned.restore_ledger(pane.sent.clone(), pane.queue.clone());
                    restored.insert(spawned.id.clone(), Arc::new(spawned));
                }
                Err(error) => warn!("not restoring pane {}: {error}", pane.id),
            }
        }
        if restored.is_empty() {
            return;
        }
        let count = self.session.load_restored(&saved, restored);
        tracing::info!("restored {} pane(s)", count);
    }
}

// ---- pure helpers (were free functions in engine.rs) ----

/// The first pane still open, in workspace/tab order. Closing the selected
/// pane or tab moves focus here instead of leaving the shell with none.
fn first_live_pane(session: &crate::engine::session::Session) -> Option<String> {
    session
        .workspaces
        .iter()
        .flat_map(|workspace| workspace.tabs.iter())
        .flat_map(|tab| tab.panes.iter())
        .find(|pane_id| session.panes.contains_key(*pane_id))
        .cloned()
}

/// Every close route ends here: a closed focused pane gives up focus, and an
/// empty selection falls back to the first live pane. One helper so a new close
/// path cannot forget half of the rule.
fn refocus_after_close(session: &mut crate::engine::session::Session) {
    let focused_is_gone = session
        .focused_pane
        .as_deref()
        .is_some_and(|focused| !session.panes.contains_key(focused));
    if focused_is_gone {
        session.focused_pane = None;
    }
    if session.focused_pane.is_none() {
        session.focused_pane = first_live_pane(session);
    }
}

/// The closed set of git mutations the REST surface may invoke. A caller never supplies a git
/// command: it picks one of these names and the handler picks the fixed argument array.
enum GitAction {
    Stage,
    Unstage,
    StageAll,
    Commit,
    Push,
    Pull,
    Sync,
    CreatePr,
}

impl GitAction {
    fn name(&self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::Unstage => "unstage",
            Self::StageAll => "stage-all",
            Self::Commit => "commit",
            Self::Push => "push",
            Self::Pull => "pull",
            Self::Sync => "sync",
            Self::CreatePr => "create-pr",
        }
    }
}

fn git_body_str<'a>(body: &'a Value, name: &str) -> std::result::Result<&'a str, (u16, Value)> {
    body.get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| api_error(400, "invalid_request", &format!("{name} is required.")))
}

/// Maps a helper failure to a structured status. The message is the helper's static plain-language
/// text, so a failing `git`/`gh` can never echo stderr (and a token in it) onto the wire.
fn git_error(error: crate::engine::git_actions::GitActionError) -> (u16, Value) {
    use crate::engine::git_actions::GitActionError as E;
    let code = match &error {
        E::InvalidPath { .. } => "invalid_path",
        E::EmptyMessage => "invalid_request",
        E::GhUnavailable => "gh_unavailable",
        E::GhUnauthenticated => "gh_unauthenticated",
        E::GhRateLimited => "gh_rate_limited",
        E::GhFailed | E::PrUrlNotFound => "gh_failed",
        E::GitUnavailable | E::GitFailed { .. } | E::InvalidRepository => "git_action_failed",
    };
    api_error(400, code, &error.to_string())
}

/// Runs `gh` through the resolved absolute path so a `gh.cmd`/`gh.bat` shim is honoured on Windows.
struct ResolvedGh(PathBuf);

impl crate::engine::git_actions::CommandRunner for ResolvedGh {
    fn run(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> crate::engine::git_actions::CommandOutcome {
        let program = if program == "gh" {
            self.0.to_string_lossy().into_owned()
        } else {
            program.to_string()
        };
        crate::engine::git_actions::SystemCommandRunner::system().run(&program, args, cwd)
    }
}

/// Runs `gh pr view` against the `gh` that `PATH` resolves to.
fn pull_request_with_gh(
    cwd: &Path,
    selector: &str,
) -> std::result::Result<Value, crate::engine::git_actions::GitActionError> {
    use crate::engine::git_actions::GitActions;

    match find_in_path("gh") {
        Some(gh) => GitActions::with_runner(ResolvedGh(gh)).pull_request(cwd, selector),
        None => crate::engine::git_actions::pull_request(cwd, selector),
    }
}

/// Runs `gh pr create` against the `gh` that `PATH` resolves to.
///
/// `std::process::Command` on Windows appends only `.exe` when it resolves a bare program name,
/// so a `gh.cmd`/`gh.bat` shim (an npm- or scoop-style install, and the fake these route tests
/// put on `PATH`) would be skipped and the real `gh.exe` used instead. Resolving the tool through
/// [`find_in_path`] and passing its absolute path makes the shim the tool that runs, so the tests
/// exercise the real argument building and URL parsing against a fake `gh`.
fn create_pr_with_gh(
    cwd: &Path,
    base: &str,
    title: &str,
    body: &str,
) -> std::result::Result<String, crate::engine::git_actions::GitActionError> {
    use crate::engine::git_actions::GitActions;

    match find_in_path("gh") {
        Some(gh) => GitActions::with_runner(ResolvedGh(gh)).create_pr(cwd, base, title, body),
        None => crate::engine::git_actions::create_pr(cwd, base, title, body),
    }
}

pub(crate) fn api_error(status: u16, code: &str, message: &str) -> (u16, Value) {
    (
        status,
        json!({ "error": { "code": code, "message": message } }),
    )
}

/// A composed message's refusal, in the route's uniform error shape.
fn composer_error(error: composer::ComposerError) -> (u16, Value) {
    api_error(400, error.code, &error.message)
}

/// A required string field from a POST body.
fn required_body_str<'a>(
    body: &'a Value,
    name: &str,
) -> std::result::Result<&'a str, (u16, Value)> {
    body.get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| api_error(400, "invalid_request", &format!("{name} is required.")))
}

/// Parses the `attachments` array of a send. A malformed chip is a bad request, never a partial
/// send.
fn parse_attachments(value: Option<&Value>) -> std::result::Result<Vec<Attachment>, (u16, Value)> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value.as_array().ok_or_else(|| {
        api_error(
            400,
            "invalid_request",
            "attachments must be an array of chips.",
        )
    })?;
    let mut attachments = Vec::with_capacity(items.len());
    for item in items {
        let kind = item
            .get("kind")
            .and_then(Value::as_str)
            .and_then(|raw| match raw {
                "file" => Some(AttachmentKind::File),
                "folder" => Some(AttachmentKind::Folder),
                "thread" => Some(AttachmentKind::Thread),
                "project" => Some(AttachmentKind::Project),
                "model" => Some(AttachmentKind::Model),
                _ => None,
            })
            .ok_or_else(|| {
                api_error(
                    400,
                    "invalid_request",
                    "an attachment kind must be file, folder, thread, project, or model.",
                )
            })?;
        attachments.push(Attachment {
            kind,
            path: item.get("path").and_then(Value::as_str).map(str::to_string),
            id: item.get("id").and_then(Value::as_str).map(str::to_string),
            label: item
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
    }
    Ok(attachments)
}

/// One attachment chip on the wire: `kind, path, id, label`.
fn attachment_wire(attachment: &Attachment) -> Value {
    json!({
        "kind": attachment.kind.wire(),
        "path": attachment.path,
        "id": attachment.id,
        "label": attachment.label,
    })
}

/// One sent message on the wire: `id, text, prompt, attachments, ts, delivery`.
fn sent_message_wire(message: &composer::SentMessage) -> Value {
    json!({
        "id": message.id,
        "text": message.text,
        "prompt": message.prompt,
        "attachments": message
            .attachments
            .iter()
            .map(attachment_wire)
            .collect::<Vec<_>>(),
        "ts": message.ts,
        "delivery": match message.delivery {
            Delivery::Steer => "steer",
            Delivery::Queue => "queue",
        },
    })
}

/// One queued follow-up on the wire: `id, text, attachments, ts`.
fn queued_message_wire(message: &composer::QueuedMessage) -> Value {
    json!({
        "id": message.id,
        "text": message.text,
        "attachments": message
            .attachments
            .iter()
            .map(attachment_wire)
            .collect::<Vec<_>>(),
        "ts": message.ts,
    })
}

/// The queue routes' shared answer: `{paused, queue}`.
fn queue_shape(pane: &Pane) -> Value {
    json!({
        "paused": pane.queue_paused(),
        "queue": pane
            .queued()
            .iter()
            .map(queued_message_wire)
            .collect::<Vec<_>>(),
    })
}

/// Where a recorded permission mode lands: `next_launch` while the live process
/// still runs an older mode, `now` once the running process already has it.
/// A pane that has exited applies the recorded mode on its next start, which is
/// as immediate as an exited pane can be.
fn access_applies(pane: &Pane) -> &'static str {
    if pane.exited().is_none() && pane.access_mode() != pane.launched_access() {
        "next_launch"
    } else {
        "now"
    }
}

/// What a pane's permission mode is, and which modes its provider can enforce.
/// `modes` is the truth the picker draws: a mode absent from it would only be
/// promised and then quietly replaced by Supervised.
fn access_shape(pane: &Pane) -> Value {
    json!({
        "pane_id": pane.id,
        "provider": pane.agent.default_command(),
        "mode": pane.access_mode().wire(),
        "label": pane.access_mode().label(),
        "applies": access_applies(pane),
        "modes": AccessMode::ALL
            .iter()
            .filter(|mode| access::supports(pane.agent, **mode))
            .map(|mode| json!({
                "id": mode.wire(),
                "label": mode.label(),
                "detail": mode.detail(),
            }))
            .collect::<Vec<_>>(),
    })
}

/// One file or folder the mention walker found: how to show it and what to attach.
struct MentionPath {
    /// The absolute path, which is what a chip carries.
    absolute: String,
    /// The cwd-relative path, which is what the row shows and what the query matched.
    relative: String,
}

/// The folder a relative path sits in, for the picker's secondary line.
fn mention_detail(relative: &str) -> String {
    Path::new(relative)
        .parent()
        .map(|parent| parent.to_string_lossy().replace('\\', "/"))
        .filter(|parent| !parent.is_empty())
        .unwrap_or_default()
}

/// Walks the pane's directory for `@` candidates.
///
/// Bounded and cheap: at most 4000 directory entries are read, path containers and hidden
/// entries (`.git`, `target`, `node_modules`, `.orion`) are skipped, and the walk never shells
/// out. Prefix matches come first, then substring matches; at most 40 files and 15 folders.
fn walk_mentions(cwd: &Path, needle: &str) -> (Vec<MentionPath>, Vec<MentionPath>) {
    const MAX_ENTRIES: usize = 4000;
    const MAX_FILES: usize = 40;
    const MAX_FOLDERS: usize = 15;
    let skipped = [".git", "target", "node_modules", ".orion"];

    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut directories = vec![cwd.to_path_buf()];
    let mut visited = 0usize;
    while let Some(directory) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        let mut entries = entries
            .filter_map(std::result::Result::ok)
            .collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            visited += 1;
            if visited > MAX_ENTRIES {
                break;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || skipped.contains(&name.as_str()) {
                continue;
            }
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(cwd) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            let lower = relative.to_lowercase();
            let matched = if needle.is_empty() {
                true
            } else {
                lower.contains(needle) || name.to_lowercase().starts_with(needle)
            };
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if matched && folders.len() < MAX_FOLDERS {
                    folders.push(MentionPath {
                        absolute: path.to_string_lossy().to_string(),
                        relative,
                    });
                }
                directories.push(path);
            } else if file_type.is_file() && matched && files.len() < MAX_FILES {
                files.push(MentionPath {
                    absolute: path.to_string_lossy().to_string(),
                    relative,
                });
            }
        }
    }
    // Prefix matches first; `sort_by_key` is stable, so the walk's order survives inside a rank.
    files.sort_by_key(|found| !is_prefix_match(&found.relative, needle));
    folders.sort_by_key(|found| !is_prefix_match(&found.relative, needle));
    (files, folders)
}

/// Whether a candidate starts with the query, at the start of its path or its final component.
fn is_prefix_match(relative: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let lower = relative.to_lowercase();
    lower.starts_with(needle)
        || lower
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with(needle))
}

fn required<'a>(
    query: &'a HashMap<String, String>,
    name: &str,
) -> std::result::Result<&'a str, (u16, Value)> {
    query
        .get(name)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| api_error(400, "invalid_request", &format!("{name} is required.")))
}

/// One `agent` object from a create request: which agent, what to call it, and its own arguments.
struct AgentRequest {
    kind: AgentKind,
    name: Option<String>,
    args: Vec<String>,
}

fn agent_request(body: &Value) -> std::result::Result<AgentRequest, (u16, Value)> {
    let agent = body.get("agent").ok_or_else(|| {
        api_error(
            400,
            "invalid_request",
            "Orion only opens agent panes: name the agent to start.",
        )
    })?;
    let kind = agent
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| api_error(400, "invalid_request", "agent.kind is required."))?;
    let kind = AgentKind::from_wire(kind)
        .ok_or_else(|| api_error(400, "unknown_agent", "Orion does not start that agent."))?;
    if kind.is_shell() {
        return Err(api_error(
            400,
            "unknown_agent",
            "Use POST /api/pane/shell to open a shell terminal.",
        ));
    }
    let command = kind.default_command();
    #[cfg(not(test))]
    if find_in_path(command).is_none() {
        return Err(api_error(
            400,
            "agent_not_found",
            &format!("'{command}' is not on this PC's PATH."),
        ));
    }
    #[cfg(test)]
    let _ = command;
    let name = agent
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(str::to_string);
    let args = agent
        .get("args")
        .and_then(Value::as_array)
        .map(|args| {
            args.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(AgentRequest { kind, name, args })
}

/// Reads the permission mode a caller asked for. An absent `access_mode` is
/// Supervised, the safe answer; a word Orion does not know is refused rather
/// than guessed, so a typo cannot quietly widen what an agent may do.
fn access_request(body: &Value) -> std::result::Result<AccessMode, (u16, Value)> {
    let raw = body
        .get("access_mode")
        .and_then(Value::as_str)
        .unwrap_or("supervised");
    AccessMode::from_wire(raw).ok_or_else(|| {
        api_error(
            400,
            "unknown_access_mode",
            "access_mode must be supervised, auto-accept, auto, or full-access.",
        )
    })
}

fn resolve_cwd(cwd: Option<&str>) -> std::result::Result<PathBuf, (u16, Value)> {
    let home = home_dir().unwrap_or_else(|| PathBuf::from("."));
    let path = match cwd {
        Some(cwd) if !cwd.trim().is_empty() => expand_home(cwd.trim(), &home),
        _ => home,
    };
    if !path.is_dir() {
        return Err(api_error(
            400,
            "invalid_cwd",
            "That directory is not there.",
        ));
    }
    Ok(path)
}

fn folder_name(cwd: &Path) -> Option<String> {
    cwd.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
}

/// Splits `/api/pane/read?pane_id=x` into the route and its decoded query.
fn split_path(path: &str) -> (String, HashMap<String, String>) {
    let mut parts = path.splitn(2, '?');
    let route = parts.next().unwrap_or_default().to_string();
    let mut query = HashMap::new();
    if let Some(text) = parts.next() {
        for pair in text.split('&') {
            if pair.is_empty() {
                continue;
            }
            let mut sides = pair.splitn(2, '=');
            let key = percent_decode(sides.next().unwrap_or_default());
            let value = percent_decode(sides.next().unwrap_or_default());
            query.insert(key, value);
        }
    }
    (route, query)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = |byte: u8| -> Option<u8> {
                    match byte {
                        b'0'..=b'9' => Some(byte - b'0'),
                        b'a'..=b'f' => Some(byte - b'a' + 10),
                        b'A'..=b'F' => Some(byte - b'A' + 10),
                        _ => None,
                    }
                };
                if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                    out.push(high * 16 + low);
                    index += 3;
                } else {
                    out.push(bytes[index]);
                    index += 1;
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

struct PaneRequest {
    id: String,
    workspace_id: String,
    tab_id: String,
    agent: AgentKind,
    label: String,
    cwd: PathBuf,
    args: Vec<String>,
    session: Option<String>,
    resume_last: bool,
    /// When the agent asks before it acts. Composed onto rgs before launch.
    access: AccessMode,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::connection_registry::ConnectionRegistry;
    use crate::engine::devices::DeviceStore;
    use crate::engine::pane::{FrameSink, Role};
    use crate::engine::push::PushService;
    use crate::engine::session::{SessionState, Tab, Workspace};
    use crate::engine::transcript_manager::TranscriptManager;
    use crate::engine::Engine;

    fn test_routes() -> RouteTable {
        let dir = std::env::temp_dir().join(format!("orion-routes-{}", Uuid::new_v4()));
        test_routes_in(dir)
    }

    /// Routes on a named directory, so a test can close and reopen the same store.
    fn test_routes_in(dir: PathBuf) -> RouteTable {
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::at(dir);
        let devices = DeviceStore::new(&store);
        let push = PushService::new(&store);
        RouteTable::new(
            Arc::new(SessionState::new()),
            Arc::new(TranscriptManager::new()),
            Arc::new(store),
            Arc::new(push),
            Arc::new(devices),
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(Mutex::new(json!({}))),
            "test".to_string(),
            Arc::new(ConnectionRegistry::new()),
        )
    }

    #[test]
    fn update_get_reports_the_empty_cache_without_fetching() {
        let mut routes = test_routes();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        routes.update_fetcher = Arc::new(move |_| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(update::ERROR_NETWORK)
        });

        let (status, body) = routes.http("GET", "/api/orion/update", &Value::Null);
        assert_eq!(status, 200);
        assert_eq!(body["supported"], true);
        assert_eq!(body["phase"], "idle");
        assert_eq!(body["pending"], false);
        assert_eq!(body["latest_version"], Value::Null);
        assert_eq!(body["update_available"], false);
        assert_eq!(body["release_url"], Value::Null);
        assert_eq!(body["checked_at"], Value::Null);
        assert_eq!(body["error"], Value::Null);
        // The pre-existing stub fields are still answered.
        assert_eq!(body["server_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["binary_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["stale"], false);
        assert_eq!(body["output"], Value::Null);
        assert_eq!(body["finished_at"], Value::Null);
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a GET never fetches"
        );
    }

    #[test]
    fn update_post_is_single_flight_and_lands_in_the_cache() {
        let mut routes = test_routes();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        routes.update_fetcher = Arc::new(move |_| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // Stay in flight long enough for the second POST to arrive.
            std::thread::sleep(std::time::Duration::from_millis(400));
            Ok(update::ParsedRelease {
                tag_name: "v99.0.0".to_string(),
                update_available: true,
                release_url: Some(
                    "https://github.com/noemarch/orion/releases/tag/v99.0.0".to_string(),
                ),
            })
        });

        let (status, body) = routes.http("POST", "/api/orion/update", &json!({}));
        assert_eq!(status, 200);
        assert_eq!(body, json!({ "ok": true, "pending": true }));

        let (status, body) = routes.http("POST", "/api/orion/update", &json!({}));
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({ "ok": true, "pending": true }),
            "a second POST while pending answers the same pending shape"
        );

        // Poll the cache (GET) until the single fetch lands.
        let mut landed = Value::Null;
        for _ in 0..100 {
            let (_, body) = routes.http("GET", "/api/orion/update", &Value::Null);
            if body["pending"] == false && body["checked_at"].is_string() {
                landed = body;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "two POSTs started exactly one fetch"
        );
        assert_eq!(landed["supported"], true);
        assert_eq!(landed["phase"], "idle");
        assert_eq!(landed["latest_version"], "v99.0.0");
        assert_eq!(landed["update_available"], true);
        assert_eq!(
            landed["release_url"],
            "https://github.com/noemarch/orion/releases/tag/v99.0.0"
        );
        assert_eq!(landed["error"], Value::Null);
        assert!(
            landed["checked_at"]
                .as_str()
                .is_some_and(|stamp| stamp.ends_with('Z')),
            "checked_at is an RFC 3339 stamp: {landed}"
        );
    }

    fn git_thread_project() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orion-thread-git-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("project dir");
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "test@example.com"][..],
            &["config", "user.name", "Test"][..],
        ] {
            run_git(&dir, args);
        }
        std::fs::write(dir.join("seed.txt"), "seed\n").expect("seed file");
        run_git(&dir, &["add", "--", "seed.txt"]);
        run_git(&dir, &["commit", "-q", "-m", "seed"]);
        dir
    }

    fn run_git(cwd: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn git_available() -> bool {
        find_in_path("git").is_some()
    }

    fn plain_project() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orion-thread-plain-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("project dir");
        dir
    }

    fn create_thread(routes: &RouteTable, body: Value) -> Value {
        let (status, created) = routes.http("POST", "/api/thread/create", &body);
        assert_eq!(status, 200, "thread create failed: {created}");
        created
    }

    #[test]
    fn thread_create_without_a_worktree_records_a_durable_project_and_thread() {
        let routes = test_routes();
        let project = plain_project();
        let created = create_thread(
            &routes,
            json!({ "project_path": project.to_string_lossy(), "agent": { "kind": "claude" } }),
        );
        assert_eq!(created["worktree_path"], Value::Null);
        assert_eq!(created["branch"], Value::Null);
        let thread_id = created["thread_id"]
            .as_str()
            .expect("thread id")
            .to_string();
        let project_id = created["project_id"]
            .as_str()
            .expect("project id")
            .to_string();

        // Asking again for the same directory reuses the project record, never the thread.
        let second = create_thread(
            &routes,
            json!({ "project_id": project_id, "agent": { "kind": "claude" } }),
        );
        assert_eq!(second["project_id"].as_str(), Some(project_id.as_str()));
        assert_ne!(second["thread_id"].as_str(), Some(thread_id.as_str()));

        let saved = routes.session.to_saved();
        assert_eq!(saved.projects.len(), 1, "one project record");
        assert_eq!(saved.projects[0].id, project_id);
        assert_eq!(saved.threads.len(), 2, "two threads on one project");
        assert!(saved.threads.iter().any(|thread| thread.id == thread_id));
        let _ = std::fs::remove_dir_all(project);
    }

    #[test]
    fn thread_create_with_a_new_worktree_checks_out_the_branch() {
        if !git_available() {
            eprintln!("skipped: git is not on PATH");
            return;
        }
        let routes = test_routes();
        let project = git_thread_project();
        let created = create_thread(
            &routes,
            json!({
                "project_path": project.to_string_lossy(),
                "agent": { "kind": "claude" },
                "worktree": { "mode": "new", "branch": "feat/thread" },
            }),
        );
        let worktree = PathBuf::from(created["worktree_path"].as_str().expect("a worktree path"));
        assert!(worktree.is_dir(), "the checkout exists: {worktree:?}");
        assert_eq!(created["branch"], "feat/thread");
        assert_eq!(
            crate::engine::worktree::branch_at(&worktree).as_deref(),
            Some("feat/thread"),
            "the checkout is on the branch the thread named"
        );
        let snapshot = routes.snapshot_value();
        let pane = snapshot["panes"]
            .as_array()
            .expect("panes")
            .iter()
            .find(|pane| pane["pane_id"] == created["pane_id"])
            .expect("the thread pane");
        assert_eq!(
            pane["cwd"].as_str(),
            Some(worktree.to_string_lossy().as_ref()),
            "the agent runs in the worktree"
        );
        assert_eq!(pane["git_branch"], "feat/thread");
        let _ = std::fs::remove_dir_all(project);
    }

    #[test]
    fn thread_create_with_an_existing_branch_checks_it_out() {
        if !git_available() {
            eprintln!("skipped: git is not on PATH");
            return;
        }
        let routes = test_routes();
        let project = git_thread_project();
        run_git(&project, &["branch", "existing"]);
        let created = create_thread(
            &routes,
            json!({
                "project_path": project.to_string_lossy(),
                "agent": { "kind": "claude" },
                "worktree": { "mode": "existing", "branch": "existing" },
            }),
        );
        assert_eq!(created["branch"], "existing");
        let worktree = PathBuf::from(created["worktree_path"].as_str().expect("a worktree path"));
        assert_eq!(
            crate::engine::worktree::branch_at(&worktree).as_deref(),
            Some("existing"),
            "an existing branch is checked out, not created"
        );
        let _ = std::fs::remove_dir_all(project);
    }

    #[test]
    fn thread_create_with_a_worktree_on_a_plain_folder_is_refused() {
        let routes = test_routes();
        let project = plain_project();
        let (status, body) = routes.http(
            "POST",
            "/api/thread/create",
            &json!({
                "project_path": project.to_string_lossy(),
                "agent": { "kind": "claude" },
                "worktree": { "mode": "new" },
            }),
        );
        assert_eq!(status, 400, "{body}");
        assert_eq!(body["error"]["code"], "not_a_repository");
        assert!(routes.session.to_saved().threads.is_empty());
        let _ = std::fs::remove_dir_all(project);
    }

    #[test]
    fn threads_list_filters_by_project() {
        let routes = test_routes();
        let one = plain_project();
        let two = plain_project();
        let first = create_thread(
            &routes,
            json!({ "project_path": one.to_string_lossy(), "agent": { "kind": "claude" } }),
        );
        let second = create_thread(
            &routes,
            json!({ "project_path": two.to_string_lossy(), "agent": { "kind": "claude" } }),
        );

        let (status, all) = routes.http("GET", "/api/threads", &Value::Null);
        assert_eq!(status, 200);
        assert_eq!(all["threads"].as_array().expect("threads").len(), 2);
        let (status, filtered) = routes.http(
            "GET",
            &format!(
                "/api/threads?project_id={}",
                first["project_id"].as_str().unwrap()
            ),
            &Value::Null,
        );
        assert_eq!(status, 200);
        let threads = filtered["threads"].as_array().expect("threads");
        assert_eq!(threads.len(), 1, "only the requested project: {filtered}");
        assert_eq!(threads[0]["id"], first["thread_id"]);
        assert_ne!(threads[0]["id"], second["thread_id"]);
        assert_eq!(threads[0]["pane"]["pane_id"], first["pane_id"]);
        let _ = std::fs::remove_dir_all(one);
        let _ = std::fs::remove_dir_all(two);
    }

    fn seed_workspace(routes: &RouteTable) {
        let mut session = routes.session.write();
        session.workspaces.push(Workspace {
            id: "w1".into(),
            label: "w".into(),
            cwd: std::env::current_dir().expect("cwd"),
            number: 1,
            tabs: vec![Tab {
                id: "t1".into(),
                label: "t".into(),
                number: 1,
                panes: Vec::new(),
                active_pane: String::new(),
                layout: TabLayout::Single,
                zoomed_pane: None,
                split_ratios: HashMap::new(),
            }],
            active_tab: "t1".into(),
        });
    }

    fn harmless_executable() -> PathBuf {
        #[cfg(windows)]
        {
            std::env::var_os("COMSPEC")
                .map(PathBuf::from)
                .or_else(|| find_in_path("cmd"))
                .expect("cmd.exe on Windows")
        }
        #[cfg(not(windows))]
        {
            PathBuf::from("/bin/sh")
        }
    }

    #[test]
    fn shells_route_lists_five_shells() {
        let routes = test_routes();
        let (status, body) = routes.http("GET", "/api/shells", &json!({}));
        assert_eq!(status, 200);
        let shells = body["shells"].as_array().expect("shells array");
        assert_eq!(shells.len(), 5);
        assert_eq!(shells[0]["kind"], "powershell");
        assert_eq!(shells[1]["kind"], "pwsh");
        assert_eq!(shells[2]["kind"], "bash");
        assert_eq!(shells[3]["kind"], "cmd");
        assert_eq!(shells[4]["kind"], "zsh");
    }

    #[test]
    fn create_shell_pane_rejects_unknown_shell() {
        let routes = test_routes();
        seed_workspace(&routes);
        let (status, body) = routes.http(
            "POST",
            "/api/pane/shell",
            &json!({ "workspace_id": "w1", "shell": { "kind": "not-a-shell" } }),
        );
        assert_eq!(status, 400);
        assert_eq!(body["error"]["code"], "unknown_shell");
    }

    #[test]
    fn create_shell_pane_rejects_a_missing_custom_path() {
        let routes = test_routes();
        seed_workspace(&routes);
        let missing = std::env::temp_dir().join(format!("orion-missing-shell-{}", Uuid::new_v4()));
        let (status, body) = routes.http(
            "POST",
            "/api/pane/shell",
            &json!({
                "workspace_id": "w1",
                "shell": { "path": missing.to_string_lossy().to_string() }
            }),
        );
        assert_eq!(status, 400);
        assert_eq!(body["error"]["code"], "shell_not_found");
    }

    #[test]
    fn create_shell_pane_with_a_custom_path_carries_shell_path() {
        let routes = test_routes();
        seed_workspace(&routes);
        let exe = harmless_executable();
        let path = exe.to_string_lossy().to_string();
        let (status, body) = routes.http(
            "POST",
            "/api/pane/shell",
            &json!({ "workspace_id": "w1", "shell": { "path": path } }),
        );
        assert_eq!(status, 200, "{body}");
        let pane_id = body["pane_id"].as_str().expect("pane id").to_string();

        let snapshot = routes.snapshot_value();
        let pane = snapshot["panes"]
            .as_array()
            .expect("panes array")
            .iter()
            .find(|pane| pane["pane_id"].as_str() == Some(pane_id.as_str()))
            .expect("the new pane is in the snapshot");
        assert_eq!(pane["shell_path"], path);
        assert_eq!(pane["pane_kind"], "shell");

        let saved = routes.session.to_saved();
        let saved_pane = saved
            .panes
            .iter()
            .find(|pane| pane.id == pane_id)
            .expect("the new pane is saved");
        assert_eq!(saved_pane.shell_path.as_deref(), Some(path.as_str()));
        let spec = spec_for_saved_pane(saved_pane).expect("the shell restores from its path");
        assert_eq!(spec.program, exe);
    }

    #[test]
    fn create_shell_pane_requires_a_workspace() {
        let routes = test_routes();
        let (status, body) = routes.http(
            "POST",
            "/api/pane/shell",
            &json!({ "shell": { "kind": "pwsh" } }),
        );
        assert_eq!(status, 400);
        assert_eq!(body["error"]["code"], "invalid_request");
    }

    #[test]
    fn agent_request_rejects_shell_kind() {
        for kind in ["pwsh", "zsh"] {
            let (status, body) = match agent_request(&json!({ "agent": { "kind": kind } })) {
                Ok(_) => panic!("shells are not agents"),
                Err(error) => error,
            };
            assert_eq!(status, 400);
            assert_eq!(body["error"]["code"], "unknown_agent");
        }
    }

    fn exiting_spec() -> LaunchSpec {
        #[cfg(windows)]
        let args = vec!["/D".to_string(), "/C".to_string(), "exit 0".to_string()];
        #[cfg(not(windows))]
        let args = vec!["-c".to_string(), "exit 0".to_string()];
        LaunchSpec {
            program: harmless_executable(),
            args,
        }
    }

    fn wait_for_exit(pane: &Arc<Pane>) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if pane.exited().is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the pane did not exit");
    }

    #[test]
    fn agent_spawn_wraps_the_agent_in_the_configured_shell() {
        let routes = test_routes();
        let shell = harmless_executable();
        *routes.preferences.lock() = json!({
            "settings": {
                "defaultShell": "cmd",
                "shellPath": shell.to_string_lossy().to_string()
            }
        });
        let agent = LaunchSpec {
            program: PathBuf::from("C:\\agents\\orion-fake-agent.exe"),
            args: vec!["--resume".to_string(), "session-42".to_string()],
        };
        let (spec, shell_path, inner) = routes.wrap_agent(&agent).expect("the agent wraps");
        assert_eq!(spec.program, shell, "the PTY root is the configured shell");
        assert_eq!(spec.args[0], "/D");
        assert_eq!(spec.args[1], "/K", "the shell stays after the agent exits");
        assert_eq!(spec.args[2], inner);
        assert!(
            inner.contains("orion-fake-agent"),
            "the inner command runs the agent: {inner}"
        );
        assert_eq!(
            shell_path.as_deref(),
            Some(shell.to_string_lossy().as_ref()),
            "the resolved shell path is saved on the pane"
        );
    }

    #[test]
    fn shell_preference_falls_back_for_unknown_values() {
        let routes = test_routes();
        *routes.preferences.lock() = json!({
            "settings": { "defaultShell": "not-a-shell", "shellPath": "" }
        });
        let (kind, path) = routes.shell_preference();
        assert_eq!(kind, RouteTable::platform_default_shell());
        assert!(path.is_none());
    }

    #[test]
    fn shell_preference_ignores_a_custom_path_that_is_not_a_file() {
        let routes = test_routes();
        let missing = std::env::temp_dir().join(format!("orion-no-shell-{}", Uuid::new_v4()));
        *routes.preferences.lock() = json!({
            "settings": {
                "defaultShell": "cmd",
                "shellPath": missing.to_string_lossy().to_string()
            }
        });
        let (_, path) = routes.shell_preference();
        assert!(path.is_none(), "a path that is not a file is ignored");
    }

    #[test]
    fn restart_keeps_the_pane_id_after_exit() {
        let routes = test_routes();
        let shell = harmless_executable();
        *routes.preferences.lock() = json!({
            "settings": {
                "defaultShell": "cmd",
                "shellPath": shell.to_string_lossy().to_string()
            }
        });
        let pane = routes
            .spawn_pane(PaneConfig {
                id: "p-restart".into(),
                workspace_id: "w1".into(),
                tab_id: "t1".into(),
                agent: AgentKind::Claude,
                label: "Claude".into(),
                cwd: std::env::temp_dir(),
                spec: exiting_spec(),
                args: vec!["--resume".to_string(), "abc".to_string()],
                shell_path: None,
                launch_command: Some("fake-agent --resume abc".into()),
                access: AccessMode::Supervised,
                size: DEFAULT_SIZE,
            })
            .expect("the pane starts");
        wait_for_exit(&pane);

        let (status, body) = routes.http(
            "POST",
            "/api/pane/restart",
            &json!({ "pane_id": "p-restart" }),
        );
        assert_eq!(status, 200, "restart failed: {body}");
        assert_eq!(body["pane_id"], "p-restart");
        assert_eq!(body["restarted"], true);

        let restarted = routes
            .session
            .pane("p-restart")
            .expect("the pane is still open");
        assert!(
            !Arc::ptr_eq(&pane, &restarted),
            "a new process backs the same id"
        );
        assert_eq!(restarted.id, "p-restart");
        assert_eq!(restarted.workspace_id, "w1");
        assert_eq!(restarted.tab_id, "t1");
        assert_eq!(restarted.label(), "Claude");
        assert_eq!(restarted.cwd, std::env::temp_dir());
        assert_eq!(
            restarted.launch_command.as_deref(),
            Some("fake-agent --resume abc")
        );
    }

    #[test]
    fn the_access_route_names_the_modes_claude_can_enforce() {
        let routes = test_routes();
        let pane = routes
            .spawn_pane(PaneConfig {
                id: "p-access".into(),
                workspace_id: "w1".into(),
                tab_id: "t1".into(),
                agent: AgentKind::Claude,
                label: "Claude".into(),
                cwd: std::env::temp_dir(),
                spec: exiting_spec(),
                args: Vec::new(),
                shell_path: None,
                launch_command: None,
                access: AccessMode::Supervised,
                size: DEFAULT_SIZE,
            })
            .expect("the pane starts");
        wait_for_exit(&pane);

        let (status, body) = routes.http("GET", "/api/pane/access?pane_id=p-access", &Value::Null);
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["mode"], "supervised");
        assert_eq!(body["provider"], "claude");
        let modes = body["modes"].as_array().expect("a list of modes");
        let ids: Vec<&str> = modes
            .iter()
            .filter_map(|mode| mode["id"].as_str())
            .collect();
        // No `auto` flag exists in Claude Code, so the route must not offer it.
        assert_eq!(ids, vec!["supervised", "auto-accept", "full-access"]);
    }

    #[test]
    fn choosing_a_mode_is_saved_and_says_when_it_applies() {
        let routes = test_routes();
        let pane = routes
            .spawn_pane(PaneConfig {
                id: "p-mode".into(),
                workspace_id: "w1".into(),
                tab_id: "t1".into(),
                agent: AgentKind::Claude,
                label: "Claude".into(),
                cwd: std::env::temp_dir(),
                spec: exiting_spec(),
                args: Vec::new(),
                shell_path: None,
                launch_command: None,
                access: AccessMode::Supervised,
                size: DEFAULT_SIZE,
            })
            .expect("the pane starts");

        // A live pane keeps the mode it started with; the choice is saved.
        let (status, body) = routes.http(
            "POST",
            "/api/pane/access",
            &json!({ "pane_id": "p-mode", "mode": "auto-accept" }),
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["requested"], "auto-accept");
        assert_eq!(body["mode"], "auto-accept");
        assert_eq!(body["applied"], "next_launch");
        assert_eq!(pane.access_mode(), AccessMode::AutoAccept);

        // The saved session carries it, so a restart keeps asking the same way.
        assert_eq!(
            routes.session.to_saved().panes[0].access,
            AccessMode::AutoAccept
        );

        // A mode the provider cannot enforce is answered with the safe one, not
        // with a promise the CLI will not keep.
        let (status, body) = routes.http(
            "POST",
            "/api/pane/access",
            &json!({ "pane_id": "p-mode", "mode": "auto" }),
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["requested"], "auto");
        assert_eq!(body["mode"], "supervised");
        assert_eq!(pane.access_mode(), AccessMode::Supervised);

        let (status, body) = routes.http(
            "POST",
            "/api/pane/access",
            &json!({ "pane_id": "p-mode", "mode": "yolo" }),
        );
        assert_eq!(status, 400);
        assert_eq!(body["error"]["code"], "unknown_access_mode");
    }

    #[test]
    fn a_new_agent_pane_composes_its_mode_onto_the_command_line() {
        let routes = test_routes();
        let pane = routes
            .spawn_pane_request(PaneRequest {
                id: "p-compose".into(),
                workspace_id: "w1".into(),
                tab_id: "t1".into(),
                agent: AgentKind::Claude,
                label: "Claude".into(),
                cwd: std::env::temp_dir(),
                args: vec!["--resume".to_string(), "abc".to_string()],
                session: None,
                resume_last: false,
                access: AccessMode::FullAccess,
            })
            .expect("the pane starts");
        assert_eq!(
            pane.args,
            vec![
                "--resume".to_string(),
                "abc".to_string(),
                "--permission-mode".to_string(),
                "bypassPermissions".to_string(),
            ]
        );
        assert_eq!(pane.access_mode(), AccessMode::FullAccess);
        pane.session().kill();
    }

    #[test]
    fn a_restart_replaces_the_mode_flag_instead_of_stacking_it() {
        let routes = test_routes();
        let shell = harmless_executable();
        *routes.preferences.lock() = json!({
            "settings": {
                "defaultShell": "cmd",
                "shellPath": shell.to_string_lossy().to_string()
            }
        });
        let pane = routes
            .spawn_pane(PaneConfig {
                id: "p-restack".into(),
                workspace_id: "w1".into(),
                tab_id: "t1".into(),
                agent: AgentKind::Claude,
                label: "Claude".into(),
                cwd: std::env::temp_dir(),
                spec: exiting_spec(),
                args: vec![
                    "--resume".to_string(),
                    "abc".to_string(),
                    "--permission-mode".to_string(),
                    "bypassPermissions".to_string(),
                ],
                shell_path: None,
                launch_command: Some("fake-agent --resume abc".into()),
                access: AccessMode::FullAccess,
                size: DEFAULT_SIZE,
            })
            .expect("the pane starts");
        wait_for_exit(&pane);

        let (status, body) = routes.http(
            "POST",
            "/api/pane/access",
            &json!({ "pane_id": "p-restack", "mode": "auto-accept" }),
        );
        assert_eq!(status, 200, "{body}");
        let (status, body) = routes.http(
            "POST",
            "/api/pane/restart",
            &json!({ "pane_id": "p-restack" }),
        );
        assert_eq!(status, 200, "restart failed: {body}");

        let restarted = routes.session.pane("p-restack").expect("still open");
        let flags = restarted
            .args
            .iter()
            .filter(|arg| arg.as_str() == "--permission-mode")
            .count();
        assert_eq!(flags, 1, "one flag, not two: {:?}", restarted.args);
        assert!(
            restarted.args.iter().any(|arg| arg == "acceptEdits"),
            "the new mode is the one on the line: {:?}",
            restarted.args
        );
        assert_eq!(restarted.access_mode(), AccessMode::AutoAccept);

        // The restart settles the change: nothing is pending any more.
        let (status, body) = routes.http("GET", "/api/pane/access?pane_id=p-restack", &Value::Null);
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["mode"], "auto-accept");
        assert_eq!(body["applies"], "now");
        restarted.session().kill();
    }

    #[test]
    fn restart_refuses_a_live_pane() {
        let routes = test_routes();
        let pane = routes
            .spawn_pane(PaneConfig {
                id: "p-live".into(),
                workspace_id: "w1".into(),
                tab_id: "t1".into(),
                agent: AgentKind::from(ShellKind::Cmd),
                label: "shell".into(),
                cwd: std::env::temp_dir(),
                spec: LaunchSpec {
                    program: harmless_executable(),
                    args: Vec::new(),
                },
                args: Vec::new(),
                shell_path: None,
                launch_command: None,
                access: AccessMode::Supervised,
                size: DEFAULT_SIZE,
            })
            .expect("the pane starts");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline && pane.visible_text().trim().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            !pane.visible_text().trim().is_empty(),
            "the shell drew a prompt"
        );
        assert!(pane.exited().is_none(), "the shell is still running");

        let (status, body) =
            routes.http("POST", "/api/pane/restart", &json!({ "pane_id": "p-live" }));
        assert_eq!(status, 409, "a live pane cannot be restarted: {body}");
        assert_eq!(body["error"]["code"], "pane_alive");
    }

    fn git_output(cwd: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// Percent-encodes a path for a query value. `:` and `\` are left raw because the
    /// route's query splitter only treats `&`, `=` and `%` as syntax.
    fn query_value(text: &str) -> String {
        let mut out = String::new();
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/' | b':' | b'\\')
            {
                out.push(byte as char);
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }

    struct GitFixture {
        base: PathBuf,
        repo: PathBuf,
        remote: PathBuf,
    }

    impl GitFixture {
        fn new() -> Self {
            let base = std::env::temp_dir().join(format!("orion-git-routes-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&base).expect("fixture dir");
            let remote = base.join("remote.git");
            let repo = base.join("work");
            git_output(&base, &["init", "--bare", "-q", &remote.to_string_lossy()]);
            git_output(
                &base,
                &[
                    "clone",
                    "-q",
                    &remote.to_string_lossy(),
                    &repo.to_string_lossy(),
                ],
            );
            git_output(&repo, &["config", "user.email", "test@example.com"]);
            git_output(&repo, &["config", "user.name", "Test"]);
            std::fs::write(repo.join("seed.txt"), "seed\n").expect("seed");
            git_output(&repo, &["add", "--", "seed.txt"]);
            git_output(&repo, &["commit", "-q", "-m", "seed"]);
            git_output(&repo, &["push", "-q", "-u", "origin", "HEAD"]);
            Self { base, repo, remote }
        }

        fn head(&self) -> String {
            git_output(&self.repo, &["rev-parse", "HEAD"])
        }

        fn remote_head(&self) -> String {
            git_output(&self.remote, &["rev-parse", "HEAD"])
        }

        fn index(&self) -> String {
            git_output(&self.repo, &["diff", "--cached", "--name-only"])
        }

        fn subject(&self) -> String {
            git_output(&self.repo, &["log", "-1", "--pretty=%s"])
        }

        fn directory(&self) -> String {
            self.repo.to_string_lossy().to_string()
        }
    }

    impl Drop for GitFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn git_engine() -> Engine {
        std::env::set_var("ORION_SKIP_LEGACY_IMPORT", "1");
        let dir = std::env::temp_dir().join(format!("orion-git-engine-{}", Uuid::new_v4()));
        Engine::with_store(Store::at(dir))
    }

    fn assert_action_keys(body: &Value, action: &str) {
        let object = body
            .as_object()
            .unwrap_or_else(|| panic!("not an object: {body}"));
        for key in ["ok", "action", "status"] {
            assert!(object.contains_key(key), "missing {key}: {body}");
        }
        assert_eq!(body["ok"], json!(true), "action succeeded: {body}");
        assert_eq!(body["action"], json!(action), "action name: {body}");
        for key in [
            "repository",
            "entries",
            "upstream",
            "ahead",
            "behind",
            "total",
            "truncated",
            "unavailable",
            "limits",
        ] {
            assert!(
                body["status"]
                    .as_object()
                    .is_some_and(|o| o.contains_key(key)),
                "status payload missing {key}: {body}"
            );
        }
    }

    /// Both create-pr tests rewrite the process `PATH`; run them one at a time so one test's
    /// shim directory cannot be the `gh` the other resolves.
    static GH_SHIM_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Prepends a directory holding a fake `gh` to the child process PATH. The original
    /// PATH is appended so real `git` keeps resolving for concurrent tests.
    struct PathGuard {
        original_path: Option<std::ffi::OsString>,
        #[cfg(windows)]
        original_path_lower: Option<std::ffi::OsString>,
        dir: PathBuf,
    }

    impl PathGuard {
        fn with_gh_shim(script: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("orion-git-gh-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("shim dir");
            #[cfg(windows)]
            std::fs::write(dir.join("gh.cmd"), format!("@echo off\r\n{script}\r\n"))
                .expect("gh shim");
            #[cfg(not(windows))]
            {
                std::fs::write(dir.join("gh"), format!("#!/bin/sh\n{script}\n")).expect("gh shim");
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = std::fs::metadata(dir.join("gh"))
                    .expect("shim metadata")
                    .permissions();
                permissions.set_mode(0o755);
                std::fs::set_permissions(dir.join("gh"), permissions).expect("shim executable");
            }
            let original_path = std::env::var_os("PATH");
            #[cfg(windows)]
            let original_path_lower = std::env::var_os("Path");
            let combined = match &original_path {
                Some(path) => format!("{};{}", dir.display(), path.to_string_lossy()),
                None => dir.display().to_string(),
            };
            std::env::set_var("PATH", &combined);
            #[cfg(windows)]
            std::env::set_var("Path", &combined);
            Self {
                original_path,
                #[cfg(windows)]
                original_path_lower,
                dir,
            }
        }
    }

    impl Drop for PathGuard {
        fn drop(&mut self) {
            match &self.original_path {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
            #[cfg(windows)]
            match &self.original_path_lower {
                Some(path) => std::env::set_var("Path", path),
                None => std::env::remove_var("Path"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn git_routes_status_returns_the_typed_payload() {
        let fx = GitFixture::new();
        // A file that only exists in the working tree is `untracked`. Track it, then change it,
        // so the entry under test is the unstaged modification the assertion names.
        std::fs::write(fx.repo.join("change.txt"), "one\ntwo\n").expect("change");
        git_output(&fx.repo, &["add", "--", "change.txt"]);
        git_output(&fx.repo, &["commit", "-q", "-m", "track change"]);
        std::fs::write(fx.repo.join("change.txt"), "one\ntwo\nthree\n").expect("modify");
        let engine = git_engine();
        let path = format!("/api/git/status?directory={}", query_value(&fx.directory()));
        let (status, body) = engine.http("GET", &path, &Value::Null);
        assert_eq!(status, 200, "status failed: {body}");
        for key in [
            "repository",
            "entries",
            "upstream",
            "ahead",
            "behind",
            "total",
            "truncated",
            "unavailable",
            "limits",
        ] {
            assert!(
                body.as_object().is_some_and(|o| o.contains_key(key)),
                "status payload missing {key}: {body}"
            );
        }
        assert_eq!(
            body["unavailable"],
            Value::Null,
            "status is available: {body}"
        );
        assert_eq!(body["total"], json!(1), "one changed file: {body}");
        assert_eq!(body["entries"][0]["path"], json!("change.txt"));
        assert_eq!(body["entries"][0]["area"], json!("unstaged"));
        assert!(
            body["repository"]["root"].is_string(),
            "root identity: {body}"
        );
        println!(
            "QA git status total={} root={} keys={:?}",
            body["total"],
            body["repository"]["root"],
            body.as_object().map(|o| o.keys().collect::<Vec<_>>())
        );
    }

    #[test]
    fn git_routes_status_requires_a_cwd() {
        let engine = git_engine();
        let (status, body) = engine.http("GET", "/api/git/status", &Value::Null);
        assert_eq!(status, 400, "missing cwd is refused: {body}");
        assert_eq!(body["error"]["code"], "invalid_request", "{body}");
        let (status, body) = engine.http("POST", "/api/git/commit", &json!({}));
        assert_eq!(status, 400, "missing cwd is refused: {body}");
        assert_eq!(body["error"]["code"], "invalid_request", "{body}");
        println!("QA missing-cwd codes: invalid_request / invalid_request");
    }

    #[test]
    fn git_routes_stage_and_unstage_change_the_index() {
        let fx = GitFixture::new();
        std::fs::write(fx.repo.join("new.txt"), "hello\n").expect("new file");
        let engine = git_engine();
        let directory = fx.directory();

        let (status, body) = engine.http(
            "POST",
            "/api/git/stage",
            &json!({ "directory": directory, "path": "new.txt" }),
        );
        assert_eq!(status, 200, "stage failed: {body}");
        assert_action_keys(&body, "stage");
        assert!(fx.index().contains("new.txt"), "index has the file");
        assert!(
            body["status"]["entries"]
                .as_array()
                .is_some_and(|entries| entries.iter().any(|entry| {
                    entry["path"] == json!("new.txt") && entry["area"] == json!("staged")
                })),
            "status payload reflects the staged file: {body}"
        );
        println!("QA staged index: {}", fx.index());

        let (status, body) = engine.http(
            "POST",
            "/api/git/unstage",
            &json!({ "directory": directory, "path": "new.txt" }),
        );
        assert_eq!(status, 200, "unstage failed: {body}");
        assert_action_keys(&body, "unstage");
        assert_eq!(fx.index(), "", "index is empty again");
        assert!(
            body["status"]["entries"]
                .as_array()
                .is_some_and(|entries| entries.iter().any(|entry| {
                    entry["path"] == json!("new.txt") && entry["area"] == json!("untracked")
                })),
            "status payload reflects the untracked file: {body}"
        );
        println!("QA unstaged index: {:?}", fx.index());
    }

    #[test]
    fn git_routes_stage_all_commit_push_pull_sync_change_real_git_state() {
        let fx = GitFixture::new();
        let before = fx.head();
        std::fs::write(fx.repo.join("added.txt"), "x\n").expect("added file");
        let engine = git_engine();
        let directory = fx.directory();

        let (status, body) = engine.http(
            "POST",
            "/api/git/stage-all",
            &json!({ "directory": directory }),
        );
        assert_eq!(status, 200, "stage-all failed: {body}");
        assert_action_keys(&body, "stage-all");
        assert!(
            fx.index().contains("added.txt"),
            "stage-all filled the index"
        );

        let (status, body) = engine.http(
            "POST",
            "/api/git/commit",
            &json!({ "directory": directory, "message": "route commit" }),
        );
        assert_eq!(status, 200, "commit failed: {body}");
        assert_action_keys(&body, "commit");
        assert_eq!(fx.subject(), "route commit", "message was used");
        assert_ne!(fx.head(), before, "HEAD moved");

        let (status, body) =
            engine.http("POST", "/api/git/push", &json!({ "directory": directory }));
        assert_eq!(status, 200, "push failed: {body}");
        assert_action_keys(&body, "push");
        assert_eq!(fx.remote_head(), fx.head(), "remote ref moved to HEAD");

        for action in ["pull", "sync"] {
            let (status, body) = engine.http(
                "POST",
                &format!("/api/git/{action}"),
                &json!({ "directory": directory }),
            );
            assert_eq!(status, 200, "{action} failed: {body}");
            assert_action_keys(&body, action);
        }
        assert_eq!(
            fx.head(),
            fx.remote_head(),
            "sync left the branches aligned"
        );
        println!(
            "QA HEAD_BEFORE={before} HEAD_AFTER={} REMOTE={} SUBJECT={}",
            fx.head(),
            fx.remote_head(),
            fx.subject()
        );
    }

    #[test]
    fn git_routes_rejects_a_path_outside_the_repository() {
        let fx = GitFixture::new();
        let before_head = fx.head();
        let before_index = fx.index();
        let outside = fx.base.join("outside.txt");
        std::fs::write(&outside, "nope\n").expect("outside file");
        let engine = git_engine();

        let (status, body) = engine.http(
            "POST",
            "/api/git/stage",
            &json!({
                "directory": fx.directory(),
                "path": outside.to_string_lossy(),
            }),
        );
        assert_eq!(status, 400, "foreign path refused: {body}");
        assert_eq!(body["error"]["code"], "invalid_path", "{body}");
        assert_eq!(fx.head(), before_head, "HEAD unchanged");
        assert_eq!(fx.index(), before_index, "index unchanged");
        println!("QA foreign-path error: {}", body["error"]["code"]);
    }

    #[test]
    fn git_routes_rejects_an_injected_git_failure() {
        let fx = GitFixture::new();
        let before_head = fx.head();
        let before_index = fx.index();
        let not_a_repo = fx.base.join("not-a-repo");
        std::fs::create_dir_all(&not_a_repo).expect("non-repo directory");
        let engine = git_engine();

        let (status, body) = engine.http(
            "POST",
            "/api/git/commit",
            &json!({
                "directory": not_a_repo.to_string_lossy(),
                "message": "must not run",
            }),
        );
        assert_eq!(status, 400, "git failure is a status: {body}");
        assert_eq!(body["error"]["code"], "git_action_failed", "{body}");
        assert_eq!(fx.head(), before_head, "HEAD unchanged");
        assert_eq!(fx.index(), before_index, "index unchanged");
        println!("QA injected git failure: {}", body["error"]["code"]);
    }

    #[test]
    fn git_routes_create_pr_returns_only_the_parsed_url() {
        let fx = GitFixture::new();
        let _serial = GH_SHIM_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _guard = PathGuard::with_gh_shim(
            "echo Creating pull request... & echo https://example.invalid/acme/widgets/pull/7",
        );
        let engine = git_engine();

        let (status, body) = engine.http(
            "POST",
            "/api/git/create-pr",
            &json!({
                "directory": fx.directory(),
                "base": "main",
                "title": "Route title",
                "body": "Route body",
            }),
        );
        assert_eq!(status, 200, "create-pr failed: {body}");
        assert_action_keys(&body, "create-pr");
        assert!(
            body.as_object().is_some_and(|o| o.contains_key("url")),
            "create-pr carries a url: {body}"
        );
        assert_eq!(
            body["url"],
            json!("https://example.invalid/acme/widgets/pull/7"),
            "only the parsed URL is returned: {body}"
        );
        println!("QA create-pr url: {}", body["url"]);
    }

    #[test]
    fn git_routes_create_pr_reports_gh_unavailable_without_leaking_a_token() {
        let fx = GitFixture::new();
        let _serial = GH_SHIM_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before_head = fx.head();
        let before_index = fx.index();
        let token = "ghp_RouteToken0123456789ABCDEF";
        let _guard = PathGuard::with_gh_shim(&format!(
            "echo error: Bad credentials for {token} 1>&2 & exit /b 1"
        ));
        let engine = git_engine();

        let (status, body) = engine.http(
            "POST",
            "/api/git/create-pr",
            &json!({
                "directory": fx.directory(),
                "base": "main",
                "title": "Route title",
                "body": "Route body",
            }),
        );
        assert_eq!(status, 400, "failing gh is a status: {body}");
        assert_eq!(
            body["error"]["code"], "gh_unauthenticated",
            "bad credentials names the auth state, not a generic gh failure: {body}"
        );
        let text = body.to_string();
        assert!(
            !text.contains(token),
            "token leaked into the response: {text}"
        );
        assert_eq!(fx.head(), before_head, "HEAD unchanged");
        assert_eq!(fx.index(), before_index, "index unchanged");
        println!("QA gh failure code: {}", body["error"]["code"]);
    }

    #[test]
    fn git_error_codes_name_each_gh_failure_distinctly_and_stay_static() {
        use crate::engine::git_actions::GitActionError as E;
        for (error, code) in [
            (E::GhUnavailable, "gh_unavailable"),
            (E::GhUnauthenticated, "gh_unauthenticated"),
            (E::GhRateLimited, "gh_rate_limited"),
            (E::GhFailed, "gh_failed"),
            (E::PrUrlNotFound, "gh_failed"),
        ] {
            let (status, body) = git_error(error.clone());
            assert_eq!(status, 400);
            assert_eq!(
                body["error"]["code"],
                json!(code),
                "{error:?} maps to its own code"
            );
            assert_eq!(
                body["error"]["message"],
                json!(error.to_string()),
                "the message is the helper's static sentence"
            );
        }
        println!("QA git_error codes: each gh failure names its own state, static text only");
    }

    // ---- composer: messages, the follow-up queue, commands, and mentions ----

    /// A live shell pane: unlike the test agent (which lists tests and exits), a shell accepts a
    /// write, so the composer's send and queue paths can be driven end to end.
    fn shell_pane(routes: &RouteTable) -> String {
        seed_workspace(routes);
        let shell = if cfg!(windows) { "cmd" } else { "bash" };
        let (status, body) = routes.http(
            "POST",
            "/api/pane/shell",
            &json!({ "workspace_id": "w1", "shell": { "kind": shell } }),
        );
        assert_eq!(status, 200, "shell pane: {body}");
        body["pane_id"].as_str().expect("pane id").to_string()
    }

    fn pane_of(routes: &RouteTable, pane_id: &str) -> Arc<Pane> {
        routes.session.pane(pane_id).expect("the pane is open")
    }

    fn composer_fixture() -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("orion-composer-route-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("src")).expect("fixture dir");
        let file = dir.join("src").join("main.rs");
        std::fs::write(&file, "fn main() {}\n").expect("fixture file");
        (dir, file.to_string_lossy().to_string())
    }

    #[test]
    fn a_sent_message_lands_in_the_ledger_with_its_chips() {
        let routes = test_routes();
        let pane_id = shell_pane(&routes);
        let (dir, file) = composer_fixture();

        let (status, body) = routes.http(
            "POST",
            "/api/pane/message",
            &json!({
                "pane_id": pane_id,
                "text": "  read this  ",
                "attachments": [{ "kind": "file", "path": file }],
            }),
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["ok"], true);
        assert_eq!(body["queued"], false);
        let message = &body["message"];
        for field in ["id", "text", "prompt", "attachments", "ts", "delivery"] {
            assert!(
                message.get(field).is_some(),
                "message is missing {field}: {body}"
            );
        }
        assert_eq!(
            message["text"], "read this",
            "the ledger stores the text trimmed"
        );
        assert_eq!(message["delivery"], "steer");
        assert_eq!(
            message["prompt"],
            format!("read this\n\nAttached paths:\n- {file}"),
            "the prompt carries the attached path"
        );
        let chip = &message["attachments"][0];
        for field in ["kind", "path", "id", "label"] {
            assert!(chip.get(field).is_some(), "chip is missing {field}: {body}");
        }
        assert_eq!(chip["kind"], "file");
        assert_eq!(chip["path"], file);
        assert_eq!(
            chip["label"], "main.rs",
            "the label is derived from the path"
        );

        let pane = pane_of(&routes, &pane_id);
        assert_eq!(pane.sent_messages().len(), 1);
        assert_eq!(pane.status(), AgentStatus::Working);

        let conversation = routes.http(
            "GET",
            &format!("/api/pane/conversation?pane_id={pane_id}"),
            &Value::Null,
        );
        assert_eq!(conversation.0, 200, "{:?}", conversation.1);
        assert_eq!(
            conversation.1["sent"][0]["text"], "read this",
            "the conversation carries the composer ledger: {}",
            conversation.1
        );

        // A refused chip never half-sends.
        let (status, body) = routes.http(
            "POST",
            "/api/pane/message",
            &json!({
                "pane_id": pane_id,
                "text": "missing",
                "attachments": [{ "kind": "file", "path": dir.join("nope.rs").to_string_lossy() }],
            }),
        );
        assert_eq!(status, 400, "{body}");
        assert_eq!(body["error"]["code"], "attachment_missing");
        assert_eq!(pane.sent_messages().len(), 1);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_follow_up_waits_behind_a_running_turn_and_drains_on_done() {
        let routes = test_routes();
        let pane_id = shell_pane(&routes);
        let pane = pane_of(&routes, &pane_id);
        pane.note_submit();

        let (status, body) = routes.http(
            "POST",
            "/api/pane/message",
            &json!({ "pane_id": pane_id, "text": "next", "delivery": "queue" }),
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["queued"], true, "{body}");
        for field in ["id", "text", "attachments", "ts"] {
            assert!(body["message"].get(field).is_some(), "{body}");
        }
        assert!(
            pane.sent_messages().is_empty(),
            "a queued message is not sent"
        );

        let queue = routes.http(
            "GET",
            &format!("/api/pane/queue?pane_id={pane_id}"),
            &Value::Null,
        );
        assert_eq!(queue.0, 200);
        assert_eq!(queue.1["paused"], false);
        assert_eq!(queue.1["queue"].as_array().unwrap().len(), 1);

        // An explicit resume while the pane works clears the pause but flushes nothing.
        let resumed = routes.http(
            "POST",
            "/api/pane/queue/resume",
            &json!({ "pane_id": pane_id }),
        );
        assert_eq!(resumed.0, 200, "{:?}", resumed.1);
        assert_eq!(resumed.1["paused"], false);
        assert_eq!(resumed.1["queue"].as_array().unwrap().len(), 1);
        assert_eq!(resumed.1["message"], Value::Null);

        // The finish hook drains one follow-up and reports the pane working again.
        assert!(pane.note_transcript_status(AgentStatus::Idle).is_some());
        crate::engine::on_pane_event(
            &routes.session,
            &routes.connections,
            &routes.push,
            PaneEvent::Status {
                pane_id: pane_id.clone(),
                status: AgentStatus::Done,
                completion: true,
            },
        );
        assert!(pane.queued().is_empty(), "the follow-up left the queue");
        assert_eq!(
            pane.sent_messages().last().expect("a sent message").text,
            "next"
        );
        assert_eq!(
            pane.status(),
            AgentStatus::Working,
            "the queued send starts the next turn"
        );
    }

    #[test]
    fn a_stop_pauses_the_queue_and_each_item_can_be_edited_removed_or_steered() {
        let routes = test_routes();
        let pane_id = shell_pane(&routes);
        let pane = pane_of(&routes, &pane_id);
        pane.note_submit();
        for text in ["one", "two"] {
            let (status, body) = routes.http(
                "POST",
                "/api/pane/message",
                &json!({ "pane_id": pane_id, "text": text, "delivery": "queue" }),
            );
            assert_eq!(status, 200, "{body}");
            assert_eq!(body["queued"], true);
        }

        // A stop holds the queue: nothing is typed until the user resumes.
        assert!(pane.interrupt().is_ok());
        assert!(pane.queue_paused());
        assert!(pane.flush_queued().is_none());
        let queue = routes
            .http(
                "GET",
                &format!("/api/pane/queue?pane_id={pane_id}"),
                &Value::Null,
            )
            .1;
        assert_eq!(queue["paused"], true);
        assert_eq!(queue["queue"].as_array().unwrap().len(), 2);

        // An exit pauses too.
        pane.resume_queue();
        crate::engine::on_pane_event(
            &routes.session,
            &routes.connections,
            &routes.push,
            PaneEvent::Exited {
                pane_id: pane_id.clone(),
                code: Some(0),
            },
        );
        assert!(pane.queue_paused());

        // Edit keeps the chips and replaces the text.
        let first = pane.queued()[0].id.clone();
        let second = pane.queued()[1].id.clone();
        let edited = routes.http(
            "POST",
            "/api/pane/queue/edit",
            &json!({ "pane_id": pane_id, "id": first, "text": "one edited" }),
        );
        assert_eq!(edited.0, 200, "{:?}", edited.1);
        assert_eq!(edited.1["queue"][0]["text"], "one edited");

        // Remove drops one item and says so when it is gone.
        let removed = routes.http(
            "POST",
            "/api/pane/queue/remove",
            &json!({ "pane_id": pane_id, "id": second }),
        );
        assert_eq!(removed.0, 200, "{:?}", removed.1);
        assert_eq!(removed.1["queue"].as_array().unwrap().len(), 1);
        let missing = routes.http(
            "POST",
            "/api/pane/queue/remove",
            &json!({ "pane_id": pane_id, "id": second }),
        );
        assert_eq!(missing.0, 404);
        assert_eq!(missing.1["error"]["code"], "queued_message_not_found");

        // Send-now steers even while the pane runs a turn, and records the message.
        let sent = routes.http(
            "POST",
            "/api/pane/queue/send",
            &json!({ "pane_id": pane_id, "id": first }),
        );
        assert_eq!(sent.0, 200, "{:?}", sent.1);
        assert!(sent.1["queue"].as_array().unwrap().is_empty());
        assert_eq!(sent.1["message"]["delivery"], "steer");
        assert!(!pane.queue_paused(), "a direct send clears the pause");
        assert!(pane
            .sent_messages()
            .iter()
            .any(|message| message.text == "one edited"));
    }

    #[test]
    fn provider_commands_name_the_model_action_and_claude_clear() {
        let routes = test_routes();
        let project = plain_project();
        let created = create_thread(
            &routes,
            json!({ "project_path": project.to_string_lossy(), "agent": { "kind": "claude" } }),
        );
        let pane_id = created["pane_id"].as_str().expect("pane id").to_string();
        let (status, body) = routes.http(
            "GET",
            &format!("/api/pane/commands?pane_id={pane_id}"),
            &Value::Null,
        );
        assert_eq!(status, 200, "{body}");
        let commands = body["commands"].as_array().expect("commands");
        let model = &commands[0];
        assert_eq!(model["name"], "model");
        assert_eq!(model["action"], "pick_model");
        let clear = commands
            .iter()
            .find(|command| command["name"] == "clear")
            .expect("Claude Code names /clear");
        assert_eq!(clear["action"], "insert");
        assert!(!clear["description"].as_str().unwrap().is_empty());

        // A shell pane (or a pane that is not open) has no commands.
        let shell = shell_pane(&routes);
        let empty = routes
            .http(
                "GET",
                &format!("/api/pane/commands?pane_id={shell}"),
                &Value::Null,
            )
            .1;
        assert_eq!(empty["commands"], json!([]));
        let unknown = routes.http("GET", "/api/pane/commands?pane_id=nope", &Value::Null);
        assert_eq!(unknown.0, 200);
        assert_eq!(unknown.1["commands"], json!([]));

        let _ = std::fs::remove_dir_all(project);
    }

    #[test]
    fn mentions_cover_files_folders_threads_and_models() {
        let routes = test_routes();
        let project = plain_project();
        std::fs::create_dir_all(project.join("src")).expect("src");
        std::fs::write(project.join("src").join("composer.rs"), "// composed\n").expect("file");
        std::fs::write(project.join("README.md"), "# readme\n").expect("readme");
        let created = create_thread(
            &routes,
            json!({ "project_path": project.to_string_lossy(), "agent": { "kind": "claude" } }),
        );
        let pane_id = created["pane_id"].as_str().expect("pane id").to_string();

        // An empty query offers the durable records and the top files: the session's thread and
        // project are always among them, and every provider model is listed.
        let all = routes
            .http(
                "GET",
                &format!("/api/workspace/mentions?pane_id={pane_id}"),
                &Value::Null,
            )
            .1;
        let all_mentions = all["mentions"].as_array().expect("mentions");
        assert!(!all_mentions.is_empty(), "{all}");
        for mention in all_mentions {
            for field in ["kind", "label"] {
                assert!(
                    mention.get(field).is_some(),
                    "a mention is missing {field}: {mention}"
                );
            }
        }
        assert!(
            all_mentions
                .iter()
                .any(|mention| mention["kind"] == "model" && mention["id"] == "sonnet"),
            "models are always offered: {all}"
        );
        assert!(
            all_mentions
                .iter()
                .any(|mention| mention["kind"] == "thread"),
            "the session's thread is offered: {all}"
        );
        assert!(
            all_mentions
                .iter()
                .any(|mention| mention["kind"] == "project"),
            "the session's project is offered: {all}"
        );
        assert!(
            all_mentions
                .iter()
                .any(|mention| mention["kind"] == "file" && mention["label"] == "README.md"),
            "the walker sees the project's files: {all}"
        );

        // A query narrows the list to what matches.
        let body = routes
            .http(
                "GET",
                &format!("/api/workspace/mentions?pane_id={pane_id}&q=comp"),
                &Value::Null,
            )
            .1;
        let mentions = body["mentions"].as_array().expect("mentions");
        assert!(!mentions.is_empty(), "{body}");
        let file = mentions
            .iter()
            .find(|mention| mention["kind"] == "file")
            .expect("a file mention");
        assert_eq!(file["label"], "src/composer.rs");
        assert_eq!(
            file["path"],
            json!(project
                .join("src")
                .join("composer.rs")
                .to_string_lossy()
                .to_string())
        );
        assert_eq!(file["detail"], "src");
        assert!(
            !mentions
                .iter()
                .any(|mention| mention["label"] == "README.md"),
            "the query filters non-matching files: {body}"
        );

        // The limit clamps the total, and a folder is offerable by path.
        let limited = routes
            .http(
                "GET",
                &format!("/api/workspace/mentions?pane_id={pane_id}&limit=2"),
                &Value::Null,
            )
            .1;
        assert_eq!(limited["mentions"].as_array().unwrap().len(), 2);
        let folders = routes
            .http(
                "GET",
                &format!("/api/workspace/mentions?pane_id={pane_id}&q=src"),
                &Value::Null,
            )
            .1;
        assert!(
            folders["mentions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|mention| mention["kind"] == "folder"
                    && mention["path"]
                        .as_str()
                        .is_some_and(|path| path.ends_with("src"))),
            "{folders}"
        );

        let _ = std::fs::remove_dir_all(project);
    }

    #[test]
    fn a_restart_restores_the_scrollback_a_shell_pane_had() {
        let dir = std::env::temp_dir().join(format!("orion-history-route-{}", Uuid::new_v4()));
        let routes = test_routes_in(dir.clone());
        let pane_id = shell_pane(&routes);
        let pane = pane_of(&routes, &pane_id);

        pane.write("echo orion-history\r")
            .expect("type into the shell");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline && !pane.history_text().contains("orion-history")
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            pane.history_text().contains("orion-history"),
            "the shell answered: {:?}",
            pane.history_text()
        );
        // What the daemon's timer does; the session file alone does not carry the screen.
        routes.save_histories();

        drop(pane);
        drop(routes);

        let reopened = test_routes_in(dir.clone());
        reopened.restore();
        let restored = reopened.session.pane(&pane_id).expect("the pane came back");
        // The restarted shell paints its banner after a full-screen erase. The kept rows have to
        // outlive that erase: wait until the second banner is on screen, then look for them.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline
            && restored.history_text().matches("Microsoft Windows").count() < 2
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let text = restored.history_text();
        assert!(
            text.contains("orion-history"),
            "the restored pane kept its scrollback: {text:?}"
        );
        assert!(
            text.matches("Microsoft Windows").count() >= 2,
            "the new shell started: {text:?}"
        );

        // A fresh client gets the kept rows before the repaint, so it can scroll back to them.
        let frames = Arc::new(Mutex::new(Vec::<String>::new()));
        let collected = Arc::clone(&frames);
        let sink: FrameSink = Arc::new(move |frame: Value| {
            if let Some(data) = frame.get("data").and_then(Value::as_str) {
                collected.lock().push(data.to_string());
            }
        });
        restored
            .attach("history-probe", sink, Role::Observe, 0, 0, true)
            .expect("attach");
        let replayed = frames.lock().join("");
        assert!(
            replayed.contains("orion-history"),
            "attach replays the kept rows: {replayed:?}"
        );

        drop(restored);
        drop(reopened);
        let _ = std::fs::remove_dir_all(dir);
    }
}
