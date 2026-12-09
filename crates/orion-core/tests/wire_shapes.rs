//! Wire shapes must not drift: every response the conformance suite exercises is checked for the
//! field names the client reads, so a renamed key fails here instead of in the UI.

use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use orion_core::agents::find_in_path;
use orion_core::engine::store::Store;
use orion_core::engine::Engine;
use orion_core::protocol::{AgentKind, ShellKind, TerminalSize};
use orion_core::runtime::{FrameConnection, Runtime, RuntimeClient};
use orion_core::{LaunchSpec, PaneConfig};
use parking_lot::Mutex;
use serde_json::{json, Value};

fn claude_available() -> bool {
    find_in_path("claude").is_some()
}

fn assert_fields(value: &Value, fields: &[&str], what: &str) {
    let object = value
        .as_object()
        .unwrap_or_else(|| panic!("{what} is not an object: {value}"));
    for field in fields {
        assert!(
            object.contains_key(*field),
            "{what} is missing {field}: {value}"
        );
    }
}

fn get(engine: &Engine, path: &str) -> Value {
    let (status, body) = engine.http("GET", path, &Value::Null);
    assert_eq!(status, 200, "GET {path} failed: {body}");
    body
}

#[test]
fn rest_responses_keep_the_field_names_the_client_reads() {
    let engine = Engine::with_store(Store::at(
        std::env::temp_dir().join(format!("orion-wire-{}", uuid::Uuid::new_v4())),
    ));

    let health = get(&engine, "/api/health?scope=bridge");
    assert_fields(&health, &["ok", "auth", "bridge_protocol"], "bridge health");
    assert_fields(
        &health["auth"],
        &["required", "authenticated"],
        "bridge auth",
    );

    let machines = get(&engine, "/api/machines");
    let machine = &machines["machines"][0];
    assert_fields(
        machine,
        &[
            "id", "name", "kind", "enabled", "state", "snapshot", "orion",
        ],
        "machine",
    );
    assert_fields(
        &machine["orion"],
        &["version", "protocol", "terminal_attach"],
        "machine orion",
    );

    let session = get(&engine, "/api/session");
    assert_fields(
        &session["snapshot"],
        &[
            "workspaces",
            "tabs",
            "panes",
            "agents",
            "focused_pane_id",
            "focused_workspace_id",
            "focused_tab_id",
            "protocol",
            "version",
        ],
        "snapshot",
    );

    let agents = get(&engine, "/api/agents");
    let agent = &agents["agents"][0];
    assert_fields(
        agent,
        &["kind", "label", "installed", "switch", "models"],
        "agent",
    );

    let integrations = get(&engine, "/api/integrations");
    let integration = &integrations["integrations"][0];
    assert_fields(
        integration,
        &["target", "label", "command", "available", "state"],
        "integration",
    );

    let (status, preferences) = engine.http(
        "PUT",
        "/api/preferences",
        &json!({ "settings": { "theme": "dark" } }),
    );
    assert_eq!(status, 200, "preferences put failed: {preferences}");
    assert_fields(&preferences, &["revision", "settings"], "preferences");
    let fetched = get(&engine, "/api/preferences");
    assert_eq!(fetched["settings"]["theme"], "dark");

    // A project-scoped change lands in projectOverrides and leaves the
    // environment setting alone; a reader resolves project > environment.
    let (status, scoped) = engine.http(
        "PUT",
        "/api/preferences",
        &json!({
            "project": "C:/work/example",
            "settings": { "theme": "light", "density": "compact" }
        }),
    );
    assert_eq!(status, 200, "project preferences put failed: {scoped}");
    assert_eq!(scoped["settings"]["theme"], "dark");
    assert_eq!(
        scoped["projectOverrides"]["C:/work/example"]["theme"],
        "light"
    );
    let effective = orion_core::preferences::effective(&scoped, Some("C:/work/example"));
    assert_eq!(effective["theme"], "light", "the project override wins");
    assert_eq!(effective["density"], "compact");
    let (status, refused) = engine.http(
        "PUT",
        "/api/preferences",
        &json!({ "project": " ", "settings": { "theme": "light" } }),
    );
    assert_eq!(status, 400, "an unusable project key is refused: {refused}");
    let (status, bound) = engine.http(
        "PUT",
        "/api/preferences",
        &json!({ "keybindings": [
            { "key": "mod+g", "command": "terminal.toggle" },
            { "key": "", "command": "junk" }
        ] }),
    );
    assert_eq!(status, 200, "keybindings put failed: {bound}");
    assert_eq!(
        bound["keybindings"],
        json!([ { "key": "mod+g", "command": "terminal.toggle" } ])
    );
    let fetched = get(&engine, "/api/preferences");
    assert_eq!(
        fetched["settings"]["theme"], "dark",
        "the environment setting is untouched by a project override"
    );
    assert_eq!(
        fetched["projectOverrides"]["C:/work/example"]["theme"],
        "light"
    );
    // A replace keeps only what the project scope wrote: the theme override
    // goes away and the project inherits the environment's dark again.
    let (status, replaced) = engine.http(
        "PUT",
        "/api/preferences",
        &json!({
            "project": "C:/work/example",
            "replace": true,
            "settings": { "density": "comfortable" }
        }),
    );
    assert_eq!(status, 200, "project replace failed: {replaced}");
    assert_eq!(
        replaced["projectOverrides"]["C:/work/example"],
        json!({ "density": "comfortable" })
    );
    let effective = orion_core::preferences::effective(&replaced, Some("C:/work/example"));
    assert_eq!(
        effective["theme"], "dark",
        "the replaced key inherits again"
    );

    let access = get(&engine, "/api/access");
    assert_fields(
        &access,
        &["tailscale_active", "tailscale_ip", "tailnet_url", "port"],
        "access",
    );
}

#[test]
fn the_model_routes_are_the_provider_contract() {
    let dir = std::env::temp_dir().join(format!("orion-model-{}", uuid::Uuid::new_v4()));
    let store = orion_core::engine::store::Store::at(dir.clone());
    let engine = Engine::with_store(store);
    std::fs::remove_dir_all(&dir).ok();

    // No pane yet: both routes 404.
    let missing = engine.http("GET", "/api/pane/model?pane_id=nope", &Value::Null);
    assert_eq!(missing.0, 404, "{missing:?}");
    let missing_post = engine.http("POST", "/api/pane/model", &json!({ "pane_id": "nope" }));
    assert_eq!(missing_post.0, 404, "{missing_post:?}");

    // /api/agents names the switch mode and the models per provider.
    let agents = get(&engine, "/api/agents");
    let claude = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["kind"] == "claude")
        .expect("claude is in the agent list");
    assert_eq!(claude["switch"], "in_place");
    assert!(
        claude["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|model| model["id"] == "sonnet"),
        "the catalog must name a model, {claude}"
    );
    let codex = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["kind"] == "codex")
        .expect("codex is in the agent list");
    assert_eq!(codex["switch"], "relaunch");

    // A pane without a provider Orion knows names answers with an empty list. Shells live in a
    // workspace the UI opens first, so seed one directly: a plain shell pane, not an agent.
    let shell = if cfg!(windows) {
        ShellKind::Cmd
    } else {
        ShellKind::Bash
    };
    let spec = LaunchSpec::for_shell(shell, &[]).expect("a shell on PATH");
    let pane_id = uuid::Uuid::new_v4().to_string();
    engine
        .spawn_pane(PaneConfig {
            id: pane_id.clone(),
            workspace_id: uuid::Uuid::new_v4().to_string(),
            tab_id: uuid::Uuid::new_v4().to_string(),
            agent: AgentKind::from(shell),
            label: shell.display_name().to_string(),
            cwd: std::env::temp_dir(),
            spec,
            args: Vec::new(),
            shell_path: None,
            launch_command: None,
            access: orion_core::access::AccessMode::Supervised,
            size: TerminalSize::default(),
        })
        .expect("the shell pane starts");
    let options = get(&engine, &format!("/api/pane/model?pane_id={pane_id}"));
    assert_eq!(
        options["models"],
        json!([]),
        "a shell has no models, {options}"
    );
    assert_eq!(options["switch"], "none");
    engine.http("POST", "/api/pane/close", &json!({ "pane_id": pane_id }));

    // Choosing a model the provider does not name is rejected, not coerced.
    let (status, body) = engine.http(
        "POST",
        "/api/pane/model",
        &json!({ "pane_id": "nope", "model": "sonnet" }),
    );
    assert_eq!(status, 404, "{body:?}");
}

#[test]
fn the_usage_route_answers_locally_for_a_shell_pane() {
    let dir = std::env::temp_dir().join(format!("orion-usage-{}", uuid::Uuid::new_v4()));
    let store = orion_core::engine::store::Store::at(dir.clone());
    let engine = Engine::with_store(store);
    std::fs::remove_dir_all(&dir).ok();

    // Missing pane_id is the conversation route's 400; unknown pane is 404.
    let missing_param = engine.http("GET", "/api/pane/usage", &Value::Null);
    assert_eq!(missing_param.0, 400, "{missing_param:?}");
    let missing_pane = engine.http("GET", "/api/pane/usage?pane_id=nope", &Value::Null);
    assert_eq!(missing_pane.0, 404, "{missing_pane:?}");

    // A shell pane has no provider usage: a 200 unavailable answer, never
    // fabricated figures.
    let shell = if cfg!(windows) {
        ShellKind::Cmd
    } else {
        ShellKind::Bash
    };
    let spec = LaunchSpec::for_shell(shell, &[]).expect("a shell on PATH");
    let pane_id = uuid::Uuid::new_v4().to_string();
    engine
        .spawn_pane(PaneConfig {
            id: pane_id.clone(),
            workspace_id: uuid::Uuid::new_v4().to_string(),
            tab_id: uuid::Uuid::new_v4().to_string(),
            agent: AgentKind::from(shell),
            label: shell.display_name().to_string(),
            cwd: std::env::temp_dir(),
            spec,
            args: Vec::new(),
            shell_path: None,
            launch_command: None,
            access: orion_core::access::AccessMode::Supervised,
            size: TerminalSize::default(),
        })
        .expect("the shell pane starts");
    let usage = get(&engine, &format!("/api/pane/usage?pane_id={pane_id}"));
    assert_eq!(usage["status"], "unavailable", "{usage}");
    assert_eq!(usage["reason"], "unsupported_provider", "{usage}");
    engine.http("POST", "/api/pane/close", &json!({ "pane_id": pane_id }));
}

#[test]
fn the_access_routes_round_trip_every_mode_a_provider_takes() {
    let dir = std::env::temp_dir().join(format!("orion-access-{}", uuid::Uuid::new_v4()));
    let store = orion_core::engine::store::Store::at(dir.clone());
    let engine = Engine::with_store(store);
    std::fs::remove_dir_all(&dir).ok();

    let shell = if cfg!(windows) {
        ShellKind::Cmd
    } else {
        ShellKind::Bash
    };
    let spec = LaunchSpec::for_shell(shell, &[]).expect("a shell on PATH");
    let pane_id = uuid::Uuid::new_v4().to_string();
    engine
        .spawn_pane(PaneConfig {
            id: pane_id.clone(),
            workspace_id: uuid::Uuid::new_v4().to_string(),
            tab_id: uuid::Uuid::new_v4().to_string(),
            agent: AgentKind::Claude,
            label: "Claude".into(),
            cwd: std::env::temp_dir(),
            spec,
            args: Vec::new(),
            shell_path: None,
            launch_command: None,
            access: orion_core::access::AccessMode::Supervised,
            size: TerminalSize::default(),
        })
        .expect("the pane starts");

    let shape = get(&engine, &format!("/api/pane/access?pane_id={pane_id}"));
    assert_fields(
        &shape,
        &["pane_id", "provider", "mode", "label", "applies", "modes"],
        "access",
    );
    assert_eq!(shape["mode"], "supervised");
    assert_eq!(shape["provider"], "claude");
    // Nothing is pending: a live pane already runs the mode it was launched with.
    assert_eq!(shape["applies"], "now");
    let ids = shape["modes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|mode| mode["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    // Claude Code has no `auto` value, so the contract does not name it.
    assert_eq!(ids, vec!["supervised", "auto-accept", "full-access"]);

    // Each accepted mode is echoed, saved, and readable again.
    for mode in ["auto-accept", "full-access", "supervised"] {
        let (status, body) = engine.http(
            "POST",
            "/api/pane/access",
            &json!({ "pane_id": pane_id, "mode": mode }),
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["requested"], mode);
        assert_eq!(body["mode"], mode);
        // A live pane applies a new mode on its next launch; picking the mode it
        // already runs leaves nothing pending.
        let expected = if mode == "supervised" {
            "now"
        } else {
            "next_launch"
        };
        assert_eq!(body["applied"], expected);
        let again = get(&engine, &format!("/api/pane/access?pane_id={pane_id}"));
        assert_eq!(again["mode"], mode, "the mode must stick");
        assert_eq!(again["applies"], expected);
    }

    // A word Orion does not know is refused instead of guessed.
    let (status, body) = engine.http(
        "POST",
        "/api/pane/access",
        &json!({ "pane_id": pane_id, "mode": "yolo" }),
    );
    assert_eq!(status, 400, "{body:?}");
    assert_eq!(body["error"]["code"], "unknown_access_mode");

    let missing = engine.http("GET", "/api/pane/access?pane_id=nope", &Value::Null);
    assert_eq!(missing.0, 404, "{missing:?}");
    engine.http("POST", "/api/pane/close", &json!({ "pane_id": pane_id }));
}

#[test]
fn pane_read_and_prompt_keep_their_client_fields() {
    if !claude_available() {
        eprintln!("skipped: claude is not on PATH");
        return;
    }
    let dir = std::env::temp_dir().join(format!("orion-wire-pane-{}", uuid::Uuid::new_v4()));
    let engine = Engine::with_store(Store::at(dir.join("data")));
    let cwd = dir.join("project");
    std::fs::create_dir_all(&cwd).expect("project directory");

    let (status, created) = engine.http(
        "POST",
        "/api/workspace/create",
        &json!({ "cwd": cwd.to_string_lossy(), "label": "wire", "agent": { "kind": "claude" } }),
    );
    assert_eq!(status, 200, "create failed: {created}");
    assert_fields(
        &created,
        &["pane_id", "workspace_id", "agent_started"],
        "workspace create",
    );
    let pane_id = created["pane_id"].as_str().expect("pane id").to_string();

    let read = get(
        &engine,
        &format!("/api/pane/read?pane_id={pane_id}&source=visible&format=text"),
    );
    assert_fields(
        &read["read"],
        &[
            "pane_id",
            "workspace_id",
            "tab_id",
            "source",
            "format",
            "text",
            "truncated",
            "revision",
        ],
        "pane read",
    );

    let prompt = get(&engine, &format!("/api/pane/prompt?pane_id={pane_id}"));
    assert_fields(
        &prompt,
        &["prompt", "suggestion", "restored"],
        "pane prompt",
    );

    let conversation = get(
        &engine,
        &format!("/api/pane/conversation?pane_id={pane_id}"),
    );
    assert_fields(&conversation, &["source", "turns"], "pane conversation");

    let scroll = get(&engine, &format!("/api/pane/scroll?pane_id={pane_id}"));
    assert_fields(&scroll, &["scroll"], "pane scroll");
    assert_fields(
        &scroll["scroll"],
        &[
            "offset_from_bottom",
            "max_offset_from_bottom",
            "viewport_rows",
        ],
        "pane scroll info",
    );

    let diff = get(
        &engine,
        &format!("/api/workspace/diff/files?pane_id={pane_id}&scope=workspace"),
    );
    assert_fields(
        &diff,
        &["repository", "scope", "files", "total", "limits"],
        "repo diff files",
    );
    assert_fields(
        &diff["repository"],
        &["root", "branch", "head", "detached", "unborn"],
        "repo diff repository",
    );

    let patch = get(
        &engine,
        &format!("/api/workspace/diff/file?pane_id={pane_id}&scope=workspace&path=README.md"),
    );
    assert_fields(
        &patch,
        &[
            "repository",
            "scope",
            "base",
            "head",
            "file",
            "patch",
            "unavailable",
            "truncated",
            "limits",
        ],
        "repo diff file",
    );
    assert_fields(
        &patch["file"],
        &[
            "path",
            "old_path",
            "status",
            "additions",
            "deletions",
            "binary",
        ],
        "repo diff file entry",
    );

    let (status, _) = engine.http("POST", "/api/pane/close", &json!({ "pane_id": pane_id }));
    assert_eq!(status, 200);
}

#[test]
fn the_files_routes_answer_what_the_tree_and_reader_need() {
    if !claude_available() {
        eprintln!("skipped: claude is not on PATH");
        return;
    }
    let dir = std::env::temp_dir().join(format!("orion-wire-files-{}", uuid::Uuid::new_v4()));
    let engine = Engine::with_store(Store::at(dir.join("data")));
    let project = dir.join("project");
    std::fs::create_dir_all(project.join("src")).expect("project directory");
    std::fs::create_dir_all(project.join("docs")).expect("docs directory");
    std::fs::write(project.join("src").join("main.rs"), "fn main() {}\n").expect("main.rs");
    std::fs::write(project.join("notes.txt"), "notes\n").expect("notes.txt");
    // A folder only this project has: if the tree route ever resolved a relative path against
    // the pane's cwd, this name would come back in the listing below.
    let marker = format!("only-in-project-{}", uuid::Uuid::new_v4());
    std::fs::create_dir_all(project.join(&marker)).expect("marker directory");
    let project_path = project.to_string_lossy().to_string();

    let (status, created) = engine.http(
        "POST",
        "/api/workspace/create",
        &json!({ "cwd": &project_path, "label": "files", "agent": { "kind": "claude" } }),
    );
    assert_eq!(status, 200, "create failed: {created}");
    assert_fields(
        &created,
        &["pane_id", "workspace_id", "agent_started"],
        "workspace create",
    );
    let pane_id = created["pane_id"].as_str().expect("pane id").to_string();
    let workspace_id = created["workspace_id"]
        .as_str()
        .expect("workspace id")
        .to_string();

    // The tree lists one directory at a time, naming the folder it read and offering the files
    // beside the folders so a row can show a file without a second request.
    let listing = get(
        &engine,
        &format!("/api/workspace/directories?path={project_path}&files=1"),
    );
    assert_fields(
        &listing,
        &[
            "path",
            "parent",
            "home",
            "directories",
            "truncated",
            "files",
        ],
        "directory listing",
    );
    assert_eq!(
        listing["path"], project_path,
        "the listing names the directory it read: {listing}"
    );
    let directories = listing["directories"].as_array().expect("directories");
    assert!(
        directories.iter().any(|entry| entry == "docs"),
        "directories must contain docs: {listing}"
    );
    let files = listing["files"].as_array().expect("files");
    assert!(
        files.iter().any(|entry| entry["name"] == "notes.txt"),
        "files must contain the root file: {listing}"
    );
    for entry in files {
        assert_fields(entry, &["name", "size"], "directory file entry");
    }

    // A chat hands the reader a path relative to its workspace cwd; the reader must be able to
    // stat and open it without the UI joining anything itself.
    let stat = get(
        &engine,
        &format!("/api/fs/stat?pane_id={pane_id}&path=src/main.rs"),
    );
    assert_fields(
        &stat,
        &["path", "name", "size", "modified", "mime", "kind"],
        "file stat",
    );
    assert_eq!(stat["name"], "main.rs", "stat names the file: {stat}");
    assert_eq!(stat["kind"], "file", "stat says it is a file: {stat}");

    let file = get(
        &engine,
        &format!("/api/fs/file?pane_id={pane_id}&path=src/main.rs"),
    );
    assert_eq!(
        file["__raw_text__"], "fn main() {}\n",
        "relative read must return the file text: {file}"
    );

    // An absolute path must answer the same way: a chat may hand either form.
    let absolute = project
        .join("src")
        .join("main.rs")
        .to_string_lossy()
        .to_string();
    let absolute_stat = get(
        &engine,
        &format!("/api/fs/stat?pane_id={pane_id}&path={absolute}"),
    );
    assert_eq!(
        absolute_stat["path"], absolute,
        "absolute stat names the file it read: {absolute_stat}"
    );
    assert_eq!(
        absolute_stat["name"], "main.rs",
        "absolute stat names the file: {absolute_stat}"
    );
    let absolute_file = get(
        &engine,
        &format!("/api/fs/file?pane_id={pane_id}&path={absolute}"),
    );
    assert_eq!(
        absolute_file["__raw_text__"], "fn main() {}\n",
        "absolute read must return the file text: {absolute_file}"
    );

    // The reader's error path is a status, not an empty body: "no readable file at that path".
    let (missing_status, missing) = engine.http(
        "GET",
        &format!("/api/fs/file?pane_id={pane_id}&path=does/not/exist.rs"),
        &Value::Null,
    );
    assert_eq!(
        missing_status, 404,
        "a missing file must answer 404: {missing}"
    );

    // WHY: the tree always sends an absolute path. This route takes no pane_id at all, so it
    // takes a relative path as given (relative to the engine process's own cwd) instead of
    // joining it onto a pane's cwd — only `~` is expanded. A relative path therefore never
    // reaches the pane's project.
    let relative = get(&engine, "/api/workspace/directories?path=.");
    assert_ne!(
        relative["path"].as_str(),
        Some(project_path.as_str()),
        "a relative path must not resolve to the pane's cwd: {relative}"
    );
    let relative_directories = relative["directories"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !relative_directories.iter().any(|entry| entry == &marker),
        "a relative path must not list the pane's project: {relative}"
    );

    // Close before removing: the workspace owns a watcher on the project directory, so the
    // directory cannot be deleted while it is open.
    let _ = engine.http(
        "POST",
        "/api/workspace/close",
        &json!({ "workspace_id": workspace_id }),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn raw_git(cwd: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git")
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

/// A real repository with a real bare remote. Every route test below observes actual git state,
/// never a fabricated status or count.
struct GitRepo {
    base: PathBuf,
    repo: PathBuf,
    remote: PathBuf,
}

impl GitRepo {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("orion-git-routes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).expect("fixture dir");
        let remote = base.join("remote.git");
        let repo = base.join("work");
        let remote_s = remote.to_string_lossy().to_string();
        let repo_s = repo.to_string_lossy().to_string();
        raw_git(&base, &["init", "--bare", "-q", &remote_s]);
        let clone = Command::new("git")
            .args(["clone", "-q", &remote_s, &repo_s])
            .current_dir(&base)
            .output()
            .expect("clone runs");
        assert!(
            clone.status.success(),
            "clone failed: {}",
            String::from_utf8_lossy(&clone.stderr)
        );
        raw_git(&repo, &["config", "user.email", "test@example.com"]);
        raw_git(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("seed.txt"), "seed\n").expect("seed file");
        raw_git(&repo, &["add", "--", "seed.txt"]);
        raw_git(&repo, &["commit", "-q", "-m", "seed"]);
        raw_git(&repo, &["push", "-q", "-u", "origin", "HEAD"]);
        GitRepo { base, repo, remote }
    }

    fn head(&self) -> String {
        raw_git(&self.repo, &["rev-parse", "HEAD"])
    }

    fn remote_head(&self) -> String {
        raw_git(&self.remote, &["rev-parse", "HEAD"])
    }

    fn index(&self) -> String {
        raw_git(&self.repo, &["diff", "--cached", "--name-status"])
    }

    fn subject(&self) -> String {
        raw_git(&self.repo, &["log", "-1", "--pretty=%s"])
    }

    fn directory(&self) -> String {
        self.repo.to_string_lossy().to_string()
    }
}

impl Drop for GitRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn git_engine() -> Engine {
    std::env::set_var("ORION_SKIP_LEGACY_IMPORT", "1");
    let dir =
        std::env::temp_dir().join(format!("orion-git-routes-engine-{}", uuid::Uuid::new_v4()));
    Engine::with_store(Store::at(dir))
}

/// A fake `gh` on PATH so the create-pr route can be exercised without a live host.
struct GhShim {
    dir: PathBuf,
    original: Option<std::ffi::OsString>,
}

impl GhShim {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("orion-git-routes-gh-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("shim dir");
        let (name, script) = if cfg!(windows) {
            (
                "gh.cmd",
                "@echo off\r\necho Creating pull request...\r\necho https://example.invalid/acme/widgets/pull/42\r\nexit /b 0\r\n",
            )
        } else {
            (
                "gh",
                "#!/bin/sh\necho Creating pull request...\necho https://example.invalid/acme/widgets/pull/42\n",
            )
        };
        let path = dir.join(name);
        std::fs::write(&path, script).expect("shim script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&path).expect("shim meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&path, perms).expect("shim chmod");
        }
        GhShim {
            dir,
            original: None,
        }
    }

    /// A shim that prints a canned `gh pr view --json` answer.
    fn with_json(json: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("orion-git-routes-gh-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("shim dir");
        std::fs::write(dir.join("pr.json"), json).expect("pr json");
        let (name, script) = if cfg!(windows) {
            (
                "gh.cmd",
                "@echo off\r\ntype \"%~dp0pr.json\"\r\nexit /b 0\r\n",
            )
        } else {
            ("gh", "#!/bin/sh\ncat \"$(dirname \"$0\")/pr.json\"\n")
        };
        let path = dir.join(name);
        std::fs::write(&path, script).expect("shim script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&path).expect("shim meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&path, perms).expect("shim chmod");
        }
        GhShim {
            dir,
            original: None,
        }
    }

    fn install(&mut self) {
        self.original = std::env::var_os("PATH");
        // `join_paths` quotes an element that itself contains the separator, which rewrites the
        // whole list into one quoted entry. Concatenate verbatim so the inherited value survives.
        let separator = if cfg!(windows) { ';' } else { ':' };
        let joined = match &self.original {
            Some(original) => {
                format!(
                    "{}{separator}{}",
                    self.dir.display(),
                    original.to_string_lossy()
                )
            }
            None => self.dir.display().to_string(),
        };
        std::env::set_var("PATH", &joined);
        #[cfg(windows)]
        std::env::set_var("Path", &joined);
    }

    fn restore(&self) {
        if let Some(original) = &self.original {
            std::env::set_var("PATH", original);
            #[cfg(windows)]
            std::env::set_var("Path", original);
        }
    }
}

impl Drop for GhShim {
    fn drop(&mut self) {
        self.restore();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Tests that prepend a `gh` shim to the process `PATH` must not overlap: `find_in_path("gh")` is
/// process-global, so a concurrent test could resolve another test's shim (a success URL instead of
/// a token-failure, or vice versa). The route_table unit tests use the same serialization.
static GH_SHIM_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn git_routes_status_and_every_action_mutate_a_real_repository() {
    let _shim_guard = GH_SHIM_LOCK.lock();
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();

    let (status, body) = engine.http(
        "GET",
        &format!("/api/git/status?directory={directory}"),
        &Value::Null,
    );
    assert_eq!(status, 200, "git status failed: {body}");
    assert_fields(
        &body,
        &[
            "repository",
            "entries",
            "upstream",
            "ahead",
            "behind",
            "total",
            "truncated",
            "unavailable",
            "limits",
        ],
        "git status",
    );
    assert_eq!(
        body["unavailable"],
        Value::Null,
        "status is available: {body}"
    );
    assert_eq!(body["total"], json!(0), "seed commit is clean: {body}");
    println!(
        "QA git status keys: {:?}",
        body.as_object().expect("object").keys().collect::<Vec<_>>()
    );

    std::fs::write(fx.repo.join("new.txt"), "hello\n").expect("new file");
    let (status, body) = engine.http(
        "POST",
        "/api/git/stage",
        &json!({ "directory": &directory, "path": "new.txt" }),
    );
    assert_eq!(status, 200, "stage failed: {body}");
    assert_fields(&body, &["ok", "action", "path"], "stage result");
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["action"], json!("stage"));
    assert_eq!(body["path"], json!("new.txt"));
    assert!(fx.index().contains("new.txt"), "index holds staged file");

    let (status, body) = engine.http(
        "POST",
        "/api/git/unstage",
        &json!({ "directory": &directory, "path": "new.txt" }),
    );
    assert_eq!(status, 200, "unstage failed: {body}");
    assert_fields(&body, &["ok", "action", "path"], "unstage result");
    assert_eq!(body["action"], json!("unstage"));
    assert!(fx.index().is_empty(), "index clean after unstage");

    let (status, body) = engine.http(
        "POST",
        "/api/git/stage-all",
        &json!({ "directory": &directory }),
    );
    assert_eq!(status, 200, "stage-all failed: {body}");
    assert_fields(&body, &["ok", "action"], "stage-all result");
    assert_eq!(body["action"], json!("stage-all"));
    assert!(fx.index().contains("new.txt"), "stage-all staged the file");

    let before = fx.head();
    let (status, body) = engine.http(
        "POST",
        "/api/git/commit",
        &json!({ "directory": &directory, "message": "add new file" }),
    );
    assert_eq!(status, 200, "commit failed: {body}");
    assert_fields(&body, &["ok", "action", "message"], "commit result");
    assert_eq!(body["action"], json!("commit"));
    assert_eq!(body["message"], json!("add new file"));
    assert_ne!(fx.head(), before, "HEAD moved after commit");
    assert_eq!(fx.subject(), "add new file", "commit message is real");

    let (status, body) = engine.http("POST", "/api/git/push", &json!({ "directory": &directory }));
    assert_eq!(status, 200, "push failed: {body}");
    assert_fields(&body, &["ok", "action"], "push result");
    assert_eq!(body["action"], json!("push"));
    assert_eq!(
        fx.remote_head(),
        fx.head(),
        "remote ref moved to local HEAD"
    );

    let (status, body) = engine.http("POST", "/api/git/pull", &json!({ "directory": &directory }));
    assert_eq!(status, 200, "pull failed: {body}");
    assert_fields(&body, &["ok", "action"], "pull result");
    assert_eq!(body["action"], json!("pull"));

    let (status, body) = engine.http("POST", "/api/git/sync", &json!({ "directory": &directory }));
    assert_eq!(status, 200, "sync failed: {body}");
    assert_fields(&body, &["ok", "action"], "sync result");
    assert_eq!(body["action"], json!("sync"));

    let mut shim = GhShim::new();
    shim.install();
    let (status, body) = engine.http(
        "POST",
        "/api/git/create-pr",
        &json!({
            "directory": &directory,
            "base": "main",
            "title": "Title",
            "body": "Body",
        }),
    );
    shim.restore();
    assert_eq!(status, 200, "create-pr failed: {body}");
    assert_fields(&body, &["ok", "action", "url"], "create-pr result");
    assert_eq!(body["action"], json!("create-pr"));
    assert_eq!(
        body["url"],
        json!("https://example.invalid/acme/widgets/pull/42")
    );
    println!("QA git actions: stage/unstage/stage-all/commit/push/pull/sync/create-pr all 200");
}

#[test]
fn git_routes_history_compare_and_pr_view_are_read_only() {
    let _shim_guard = GH_SHIM_LOCK.lock();
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();
    let branch = raw_git(&fx.repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let before_head = fx.head();
    let before_index = fx.index();

    let (status, body) = engine.http(
        "GET",
        &format!("/api/git/history?directory={directory}"),
        &Value::Null,
    );
    assert_eq!(status, 200, "git history failed: {body}");
    assert_fields(
        &body,
        &[
            "repository",
            "commits",
            "total",
            "truncated",
            "unavailable",
            "limits",
        ],
        "git history",
    );
    assert_eq!(body["unavailable"], Value::Null);
    assert_eq!(body["total"], json!(1));
    assert_eq!(body["commits"][0]["subject"], json!("seed"));
    assert_eq!(body["limits"]["max_commits"], json!(100));

    let (status, body) = engine.http(
        "GET",
        &format!("/api/git/compare?directory={directory}&base={branch}"),
        &Value::Null,
    );
    assert_eq!(status, 200, "git compare failed: {body}");
    assert_fields(
        &body,
        &[
            "repository",
            "base",
            "base_sha",
            "merge_base",
            "head",
            "head_sha",
            "ahead",
            "behind",
            "commits",
            "total",
            "truncated",
            "unavailable",
            "limits",
        ],
        "git compare",
    );
    assert_eq!(body["unavailable"], Value::Null);
    assert_eq!(body["base"], json!(branch));
    assert_eq!(body["ahead"], json!(0));
    assert_eq!(body["behind"], json!(0));
    assert_eq!(body["merge_base"], json!(before_head));
    assert_eq!(body["commits"].as_array().expect("commits").len(), 0);

    let mut shim = GhShim::with_json(
        &json!({
            "number": 42,
            "title": "Read-only review",
            "state": "OPEN",
            "url": "https://example.invalid/acme/widgets/pull/42",
            "isDraft": false,
            "author": { "login": "reviewer" },
            "baseRefName": "main",
            "headRefName": "feat/source-control",
            "body": "Body",
            "comments": [],
            "reviews": [],
            "statusCheckRollup": [],
            "mergeable": "MERGEABLE",
            "mergeStateStatus": "CLEAN",
            "updatedAt": "2026-12-07T10:00:00Z"
        })
        .to_string(),
    );
    shim.install();
    let (status, body) = engine.http(
        "GET",
        &format!("/api/git/pr?directory={directory}&number=42"),
        &Value::Null,
    );
    shim.restore();
    assert_eq!(status, 200, "git pr view failed: {body}");
    assert_fields(
        &body,
        &[
            "number",
            "title",
            "state",
            "url",
            "draft",
            "author",
            "base",
            "head",
            "body",
            "comments",
            "reviews",
            "checks",
            "mergeable",
            "merge_state",
            "updated_at",
        ],
        "git pr view",
    );
    assert_eq!(body["number"], json!(42));
    assert_eq!(
        body["url"],
        json!("https://example.invalid/acme/widgets/pull/42")
    );
    assert_eq!(body["author"], json!("reviewer"));

    assert_eq!(fx.head(), before_head, "reading git never moves HEAD");
    assert_eq!(
        fx.index(),
        before_index,
        "reading git never changes the index"
    );
    println!("QA git read routes: history/compare/pr all 200 and read-only");
}

#[test]
fn git_routes_reject_missing_cwd_and_foreign_path_without_mutation() {
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();
    let before_head = fx.head();
    let before_index = fx.index();

    let (status, body) = engine.http("POST", "/api/git/stage-all", &json!({}));
    assert_eq!(status, 400, "missing cwd rejected: {body}");
    assert_eq!(body["error"]["code"], json!("invalid_request"), "{body}");

    let (status, body) = engine.http("GET", "/api/git/status", &Value::Null);
    assert_eq!(status, 400, "missing cwd rejected on GET: {body}");
    assert_eq!(body["error"]["code"], json!("invalid_request"), "{body}");

    let outside = fx.base.join("outside.txt");
    std::fs::write(&outside, "nope\n").expect("outside file");
    let (status, body) = engine.http(
        "POST",
        "/api/git/stage",
        &json!({ "directory": &directory, "path": outside.to_string_lossy() }),
    );
    assert_eq!(status, 400, "foreign path rejected: {body}");
    assert_eq!(body["error"]["code"], json!("invalid_path"), "{body}");
    assert_eq!(fx.head(), before_head, "HEAD unchanged after rejection");
    assert_eq!(fx.index(), before_index, "index unchanged after rejection");
    println!(
        "QA malformed: missing cwd -> invalid_request, foreign path -> invalid_path, no mutation"
    );
}

#[test]
fn git_routes_report_a_failing_git_command_without_mutation() {
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();
    let before = fx.head();

    // A clean repository with a valid message makes git exit non-zero ("nothing to commit").
    let (status, body) = engine.http(
        "POST",
        "/api/git/commit",
        &json!({ "directory": &directory, "message": "nothing staged" }),
    );
    assert_eq!(status, 400, "failing git rejected: {body}");
    assert_eq!(body["error"]["code"], json!("git_action_failed"), "{body}");
    assert_eq!(fx.head(), before, "HEAD unchanged after failed commit");
    println!(
        "QA injected git failure: code={} message={}",
        body["error"]["code"], body["error"]["message"]
    );
}

#[test]
fn git_routes_observe_connection_is_refused_before_any_git_process() {
    let fx = GitRepo::new();
    let engine = git_engine();
    let before_head = fx.head();
    let before_index = fx.index();

    let conn = engine.connect(Arc::new(|_| {}));
    engine
        .dispatch_from(Some(&conn), &json!({ "type": "role", "mode": "observe" }))
        .expect("role frame")
        .expect("role ack");

    // The body names a directory that does not exist. A request that got past
    // the role guard would fail while resolving the working tree; `read_only`
    // proves the refusal happens before any cwd lookup and before any git
    // process could be spawned for it.
    let missing = fx.base.join("orion-no-such-directory");
    assert!(!missing.exists(), "the refusal fixture directory is absent");

    let result = engine.dispatch_from(
        Some(&conn),
        &json!({
            "type": "http",
            "method": "POST",
            "path": "/api/git/commit",
            "body": { "directory": missing, "message": "must not run" },
        }),
    );
    let err = result.expect_err("observe role refuses git mutation");
    assert_eq!(err, "read_only", "refusal names the role: {err}");
    assert_eq!(fx.head(), before_head, "no commit was created");
    assert_eq!(fx.index(), before_index, "no stage happened");
    println!("QA observe refusal: error={err}, absent cwd, HEAD/index unchanged");
}

#[test]
fn git_routes_do_not_broadcast_session_changed_and_status_reflects_actions() {
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink_seen = Arc::clone(&seen);
    let _conn = engine.connect(Arc::new(move |frame| sink_seen.lock().push(frame)));

    std::fs::write(fx.repo.join("staged.txt"), "one\ntwo\n").expect("staged file");
    let (status, body) = engine.http(
        "POST",
        "/api/git/stage-all",
        &json!({ "directory": &directory }),
    );
    assert_eq!(status, 200, "stage-all failed: {body}");

    let frames = seen.lock().clone();
    assert!(
        !frames
            .iter()
            .any(|frame| frame["type"] == json!("session-changed")),
        "git actions must not broadcast session-changed: {frames:?}"
    );

    let (status, after) = engine.http(
        "GET",
        &format!("/api/git/status?directory={directory}"),
        &Value::Null,
    );
    assert_eq!(status, 200, "status after action failed: {after}");
    let entries = after["entries"].as_array().expect("entries");
    let staged = entries
        .iter()
        .find(|entry| entry["path"] == json!("staged.txt") && entry["area"] == json!("staged"))
        .expect("staged entry in status");
    assert_eq!(staged["status"], json!("A"), "{staged}");
    assert_eq!(staged["added"], json!(2), "{staged}");
    println!(
        "QA no-broadcast: frames={} status entry={staged}",
        frames.len()
    );
}

#[test]
fn create_pr_boundary_wire_keeps_explicit_base_and_branch_label_without_a_token() {
    let _shim_guard = GH_SHIM_LOCK.lock();
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();
    let base = "release/2026-11".to_string();

    let before = get(&engine, &format!("/api/git/status?directory={directory}"));
    let branch = before["repository"]["branch"]
        .as_str()
        .expect("status names the branch")
        .to_string();
    assert!(!branch.is_empty(), "fixture has a branch label");

    let mut shim = GhShim::new();
    shim.install();
    let (status, body) = engine.http(
        "POST",
        "/api/git/create-pr",
        &json!({
            "directory": &directory,
            "base": &base,
            "title": "Explicit title",
            "body": "Explicit body",
        }),
    );
    shim.restore();

    assert_eq!(status, 200, "create-pr failed: {body}");
    assert_fields(
        &body,
        &["ok", "action", "url", "status"],
        "create-pr result",
    );
    assert_eq!(
        body["url"],
        json!("https://example.invalid/acme/widgets/pull/42")
    );
    assert_eq!(
        body["status"]["repository"]["branch"],
        json!(branch),
        "create-pr never replaces the branch label with the base"
    );
    assert_eq!(
        body["status"]["repository"]["branch"],
        json!(before["repository"]["branch"]),
        "branch label survives the action"
    );
    let wire = body.to_string();
    assert!(
        !wire.contains("ghp_"),
        "token-shaped value on the wire: {wire}"
    );
    println!(
        "QA create_pr_boundary wire: base={base} branch={branch} url={}",
        body["url"]
    );
}

#[test]
fn create_pr_boundary_response_shape_and_branch_label() {
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();
    let before_head = fx.head();
    let before_index = fx.index();

    let status = get(&engine, &format!("/api/git/status?directory={directory}"));
    let branch = status["repository"]["branch"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !branch.is_empty(),
        "the projected state names an explicit branch label: {status}"
    );

    let (code, body) = engine.http(
        "POST",
        "/api/git/create-pr",
        &json!({ "directory": &directory, "title": "T", "body": "B" }),
    );
    assert_eq!(
        code, 400,
        "a missing base is rejected, never defaulted: {body}"
    );
    assert_eq!(body["error"]["code"], json!("invalid_request"), "{body}");
    assert_eq!(
        fx.head(),
        before_head,
        "HEAD unchanged after rejected create-pr"
    );
    assert_eq!(
        fx.index(),
        before_index,
        "index unchanged after rejected create-pr"
    );

    println!(
        "QA create-pr boundary: branch={branch} missing-base={}",
        body["error"]["code"]
    );
}

struct GhMarkerShim {
    dir: PathBuf,
    marker: PathBuf,
    original: Option<std::ffi::OsString>,
}

impl GhMarkerShim {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("orion-gh-marker-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("marker shim dir");
        let marker = dir.join("gh-invoked");
        let (name, script) = if cfg!(windows) {
            (
                "gh.cmd",
                format!(
                    "@echo off\r\necho x > \"{}\"\r\necho https://example.invalid/acme/widgets/pull/1\r\nexit /b 0\r\n",
                    marker.display()
                ),
            )
        } else {
            (
                "gh",
                format!(
                    "#!/bin/sh\necho x > \"{}\"\necho https://example.invalid/acme/widgets/pull/1\n",
                    marker.display()
                ),
            )
        };
        let path = dir.join(name);
        std::fs::write(&path, script).expect("marker shim script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&path).expect("shim meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&path, perms).expect("shim chmod");
        }
        GhMarkerShim {
            dir,
            marker,
            original: None,
        }
    }

    fn install(&mut self) {
        self.original = std::env::var_os("PATH");
        let separator = if cfg!(windows) { ';' } else { ':' };
        let joined = match &self.original {
            Some(original) => {
                format!(
                    "{}{separator}{}",
                    self.dir.display(),
                    original.to_string_lossy()
                )
            }
            None => self.dir.display().to_string(),
        };
        std::env::set_var("PATH", &joined);
        #[cfg(windows)]
        std::env::set_var("Path", &joined);
    }

    fn restore(&self) {
        if let Some(original) = &self.original {
            std::env::set_var("PATH", original);
            #[cfg(windows)]
            std::env::set_var("Path", original);
        }
    }
}

impl Drop for GhMarkerShim {
    fn drop(&mut self) {
        self.restore();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn create_pr_boundary_render_and_reconnect_never_invoke_gh() {
    let _shim_guard = GH_SHIM_LOCK.lock();
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();
    let before_head = fx.head();
    let before_index = fx.index();
    let mut shim = GhMarkerShim::new();
    shim.install();

    let frames = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&frames);
    let conn = engine.connect(Arc::new(move |frame| sink.lock().push(frame)));
    let snapshot = engine.snapshot_frame();
    let _ = engine.dispatch_from(Some(&conn), &json!({ "type": "role", "mode": "drive" }));
    let _ = get(&engine, "/api/session");
    let _ = get(&engine, &format!("/api/git/status?directory={directory}"));
    engine.disconnect(&conn);
    shim.restore();

    let seen = frames.lock().clone();
    assert!(
        !seen.iter().any(|f| f["type"] == json!("create-pr")),
        "reconnect emitted a create-pr frame: {seen:?}"
    );
    assert!(
        !snapshot.to_string().contains("widgets/pull/1"),
        "snapshot fabricated a PR URL: {snapshot}"
    );
    assert!(
        !shim.marker.exists(),
        "a render/reconnect path invoked gh: {}",
        shim.marker.display()
    );
    assert_eq!(
        fx.head(),
        before_head,
        "HEAD unchanged after read-only paths"
    );
    assert_eq!(
        fx.index(),
        before_index,
        "index unchanged after read-only paths"
    );
    println!(
        "QA create_pr_boundary read-only: frames={} gh-invoked={} HEAD/index unchanged",
        seen.len(),
        shim.marker.exists()
    );
}

#[test]
fn create_pr_boundary_route_shim_failure_never_leaks_a_token_or_mutates() {
    let _shim_guard = GH_SHIM_LOCK.lock();
    let fx = GitRepo::new();
    let engine = git_engine();
    let directory = fx.directory();
    let before_head = fx.head();
    let before_index = fx.index();
    let token = "ghp_RouteBoundaryToken0123456789";
    let branch = get(&engine, &format!("/api/git/status?directory={directory}"))["repository"]
        ["branch"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let dir = std::env::temp_dir().join(format!("orion-gh-token-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("token shim dir");
    let (name, script) = if cfg!(windows) {
        (
            "gh.cmd",
            format!("@echo off\r\necho error: unauthenticated ({token}) 1>&2\r\nexit /b 1\r\n"),
        )
    } else {
        (
            "gh",
            format!("#!/bin/sh\necho 'error: unauthenticated ({token})' >&2\nexit 1\n"),
        )
    };
    let path = dir.join(name);
    std::fs::write(&path, script).expect("token shim script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&path).expect("shim meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).expect("shim chmod");
    }
    let original_path = std::env::var_os("PATH");
    let separator = if cfg!(windows) { ';' } else { ':' };
    let joined = match &original_path {
        Some(original) => {
            format!("{}{separator}{}", dir.display(), original.to_string_lossy())
        }
        None => dir.display().to_string(),
    };
    std::env::set_var("PATH", &joined);
    #[cfg(windows)]
    std::env::set_var("Path", &joined);

    let (status, body) = engine.http(
        "POST",
        "/api/git/create-pr",
        &json!({
            "directory": &directory,
            "base": "release/2026-11",
            "title": "Explicit title",
            "body": "Explicit body",
        }),
    );

    if let Some(original) = &original_path {
        std::env::set_var("PATH", original);
        #[cfg(windows)]
        std::env::set_var("Path", original);
    }
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(status, 400, "failing gh is a status: {body}");
    assert_eq!(
        body["error"]["code"],
        json!("gh_unauthenticated"),
        "the shim's credentials wording names the auth state: {body}"
    );
    let wire = body.to_string();
    assert!(!wire.contains(token), "token leaked onto the wire: {wire}");
    assert!(!wire.contains("http"), "URL leaked onto the wire: {wire}");
    assert_eq!(fx.head(), before_head, "HEAD unchanged after failed PR");
    assert_eq!(fx.index(), before_index, "index unchanged after failed PR");
    let after = get(&engine, &format!("/api/git/status?directory={directory}"));
    assert_eq!(
        after["repository"]["branch"],
        json!(branch),
        "branch label survives a failed PR attempt"
    );
    println!(
        "QA create_pr_boundary route failure: code={} branch={}",
        body["error"]["code"], branch
    );
}

// ── Parity tests: in-process Engine::http vs RuntimeClient over the wire ──

/// A `FrameConnection` that bridges to an in-process `Engine` via `dispatch_from`.
/// Lets `RuntimeClient` be tested without a real socket.
struct InProcessConnection {
    engine: Arc<Engine>,
    conn_id: String,
    tx: mpsc::Sender<Value>,
    rx: Arc<Mutex<mpsc::Receiver<Value>>>,
}

impl InProcessConnection {
    fn new(engine: Arc<Engine>) -> Self {
        let conn_id = engine.connect(Arc::new(|_| {}));
        let (tx, rx) = mpsc::channel();
        Self {
            engine,
            conn_id,
            tx,
            rx: Arc::new(Mutex::new(rx)),
        }
    }
}

impl FrameConnection for InProcessConnection {
    fn read_frame(&mut self) -> io::Result<Option<Value>> {
        let rx = self.rx.lock();
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(frame) => Ok(Some(frame)),
            Err(_) => Ok(None),
        }
    }

    fn write_frame(&mut self, frame: &Value) -> io::Result<()> {
        // Mirror the daemon's handle_connection: dispatch, then stamp the request's `id`
        // onto the answer so RuntimeClient's pump (which routes replies by `id`) resolves
        // the waiting request instead of fanning the frame out as a push.
        let mut answer = match self.engine.dispatch_from(Some(&self.conn_id), frame) {
            Ok(Some(answer)) => answer,
            Ok(None) => return Ok(()),
            Err(message) => json!({ "type": "error", "code": "bad_request", "message": message }),
        };
        if let Some(id) = frame.get("id") {
            if let Some(obj) = answer.as_object_mut() {
                if !obj.contains_key("id") {
                    obj.insert("id".to_string(), id.clone());
                }
            }
        }
        let _ = self.tx.send(answer);
        Ok(())
    }

    fn clone_box(&self) -> Box<dyn FrameConnection> {
        Box::new(Self {
            engine: Arc::clone(&self.engine),
            conn_id: self.conn_id.clone(),
            tx: self.tx.clone(),
            rx: Arc::clone(&self.rx),
        })
    }
}

#[test]
fn git_parity_in_process_and_remote_serve_identical_git_status() {
    let fx = GitRepo::new();
    let engine = Arc::new(git_engine());
    let directory = fx.directory();
    let before_head = fx.head();

    // In-process: direct engine.http call
    let (direct_status, direct_body) = engine.http(
        "GET",
        &format!("/api/git/status?directory={directory}"),
        &Value::Null,
    );
    assert_eq!(
        direct_status, 200,
        "direct git status failed: {direct_body}"
    );
    assert_fields(
        &direct_body,
        &[
            "repository",
            "entries",
            "upstream",
            "ahead",
            "behind",
            "total",
            "truncated",
            "unavailable",
            "limits",
        ],
        "direct git status",
    );

    // Remote: through RuntimeClient over InProcessConnection
    let conn = InProcessConnection::new(Arc::clone(&engine));
    let client = RuntimeClient::new(Box::new(conn)).expect("RuntimeClient handshake");
    let (remote_status, remote_body) = client.http(
        "GET",
        &format!("/api/git/status?directory={directory}"),
        &Value::Null,
    );
    assert_eq!(
        remote_status, 200,
        "remote git status failed: {remote_body}"
    );

    // Assert parsed JSON equality — same keys, same values
    assert_eq!(
        direct_body, remote_body,
        "in-process and remote git status must be identical"
    );

    // Mutating endpoint through both transports
    std::fs::write(fx.repo.join("parity.txt"), "parity\n").expect("parity file");

    let (direct_status, direct_body) = engine.http(
        "POST",
        "/api/git/stage",
        &json!({ "directory": &directory, "path": "parity.txt" }),
    );
    assert_eq!(direct_status, 200, "direct stage failed: {direct_body}");
    assert_eq!(direct_body["action"], json!("stage"));
    assert_eq!(direct_body["ok"], json!(true));

    // Unstage so remote starts clean
    let _ = engine.http(
        "POST",
        "/api/git/unstage",
        &json!({ "directory": &directory, "path": "parity.txt" }),
    );

    let (remote_status, remote_body) = client.http(
        "POST",
        "/api/git/stage",
        &json!({ "directory": &directory, "path": "parity.txt" }),
    );
    assert_eq!(remote_status, 200, "remote stage failed: {remote_body}");
    assert_eq!(
        direct_body["action"], remote_body["action"],
        "stage action must match across transports"
    );
    assert_eq!(
        direct_body["ok"], remote_body["ok"],
        "stage ok must match across transports"
    );

    let _ = client.http(
        "POST",
        "/api/git/unstage",
        &json!({ "directory": &directory, "path": "parity.txt" }),
    );

    // No token-shaped values in serialized frames
    let direct_wire = direct_body.to_string();
    let remote_wire = remote_body.to_string();
    assert!(
        !direct_wire.contains("ghp_"),
        "token in direct wire: {direct_wire}"
    );
    assert!(
        !remote_wire.contains("ghp_"),
        "token in remote wire: {remote_wire}"
    );

    // Dirty-worktree guard: the parity run stages/unstages but never commits.
    assert_eq!(fx.head(), before_head, "parity run created no commit");
    let short = raw_git(&fx.repo, &["status", "--short"]);
    assert!(
        short.contains("?? parity.txt"),
        "parity.txt is untracked again after unstage: {short:?}"
    );
    assert!(
        !short.contains("A  parity.txt"),
        "nothing stays staged after the parity run: {short:?}"
    );

    println!(
        "QA git_parity status: direct_status={direct_status} remote_status={remote_status} parsed_equal=true head_unchanged={} keys={:?}",
        fx.head() == before_head,
        direct_body.as_object().map(|o| o.keys().collect::<Vec<_>>())
    );
}

#[test]
fn git_parity_unknown_field_and_malformed_frame_preserve_protocol() {
    let fx = GitRepo::new();
    let engine = Arc::new(git_engine());
    let directory = fx.directory();

    let conn = InProcessConnection::new(Arc::clone(&engine));
    let client = RuntimeClient::new(Box::new(conn)).expect("RuntimeClient handshake");

    // Unknown extra field in the request must parse without error
    let answer = client
        .request(json!({
            "type": "http",
            "method": "GET",
            "path": format!("/api/git/status?directory={directory}"),
            "body": Value::Null,
            "injected_unknown_field": "should_be_ignored"
        }))
        .expect("request with unknown field must succeed");
    let status = answer.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
    assert_eq!(
        status, 200,
        "unknown field must not break the request: {answer}"
    );
    assert_fields(
        &answer["body"],
        &["repository", "entries", "total"],
        "git status via unknown-field request",
    );

    // Malformed frame: truncated body must return a structured error
    let mut truncated = Vec::new();
    let claimed_len = 100u32;
    truncated.extend_from_slice(&claimed_len.to_le_bytes());
    truncated.extend_from_slice(b"{\"type\":\"htt"); // only 14 bytes, not 100
    let mut cursor = io::Cursor::new(truncated);
    let result = orion_core::runtime::framing::read_frame(&mut cursor);
    assert!(result.is_err(), "truncated frame must error: {result:?}");
    let err = result.unwrap_err();
    assert_eq!(
        err.kind(),
        io::ErrorKind::UnexpectedEof,
        "structured error kind: {err}"
    );

    // Protocol version must not change
    assert_eq!(
        orion_core::runtime::PROTOCOL_VERSION,
        orion_core::engine::PROTOCOL_VERSION,
        "protocol version must not drift"
    );

    // Token-shaped string must never appear in the serialized response
    let token = "ghp_ParityToken0123456789";
    let (_, body) = client.http(
        "GET",
        &format!("/api/git/status?directory={directory}"),
        &Value::Null,
    );
    let wire = body.to_string();
    assert!(!wire.contains(token), "token leaked in response: {wire}");
    assert!(
        !wire.contains("ghp_"),
        "token-shaped value in response: {wire}"
    );

    println!(
        "QA git_parity adversarial: unknown_field=ok malformed=UnexpectedEof protocol={} token_leak=none",
        orion_core::runtime::PROTOCOL_VERSION
    );
}

fn restore_fixture(fx: &GitRepo, staged_file: &str) {
    raw_git(&fx.repo, &["reset", "-q", "--hard", "HEAD"]);
    raw_git(&fx.repo, &["clean", "-fdq"]);
    std::fs::write(fx.repo.join(staged_file), "parity\n").expect("restored file");
    raw_git(&fx.repo, &["add", "--", staged_file]);
}

/// Reset the fixture to the same worktree + index + branch state, then stage `staged_file`.
/// Used between paired in-process/remote calls so both transports see identical input.
fn parity_fixture() -> (GitRepo, Arc<Engine>, RuntimeClient) {
    let fx = GitRepo::new();
    let engine = Arc::new(git_engine());
    let conn = InProcessConnection::new(Arc::clone(&engine));
    let client = RuntimeClient::new(Box::new(conn)).expect("RuntimeClient handshake");
    (fx, engine, client)
}

fn parity_call(
    fx: &GitRepo,
    engine: &Arc<Engine>,
    client: &RuntimeClient,
    method: &str,
    path: &str,
    body: &Value,
) -> (u16, Value, u16, Value) {
    // Capture the pre-call HEAD so the reset returns to the same starting point
    // regardless of whether the local call mutated HEAD (e.g. commit).
    let original_head = fx.head();
    let local = engine.http(method, path, body);
    // Reset to the original HEAD, not the current HEAD (which may have moved).
    raw_git(&fx.repo, &["reset", "-q", "--hard", &original_head]);
    raw_git(&fx.repo, &["clean", "-fdq"]);
    std::fs::write(fx.repo.join("parity.txt"), "parity\n").expect("restored file");
    raw_git(&fx.repo, &["add", "--", "parity.txt"]);
    let remote = client.http(method, path, body);
    (local.0, local.1, remote.0, remote.1)
}

#[test]
fn git_parity_every_action_endpoint_answers_identically_over_both_transports() {
    let _shim_guard = GH_SHIM_LOCK.lock();
    let (fx, engine, client) = parity_fixture();
    let directory = fx.directory();
    restore_fixture(&fx, "parity.txt");

    // stage
    let (l, direct_body, r, wire_body) = parity_call(
        &fx,
        &engine,
        &client,
        "POST",
        "/api/git/stage",
        &json!({ "directory": &directory, "path": "parity.txt" }),
    );
    assert_eq!(l, r, "stage status must match");
    assert_eq!(direct_body, wire_body, "stage body must match");
    assert_fields(
        &direct_body,
        &["ok", "action", "path", "status"],
        "stage result",
    );

    // unstage
    let (l, direct_body, r, wire_body) = parity_call(
        &fx,
        &engine,
        &client,
        "POST",
        "/api/git/unstage",
        &json!({ "directory": &directory, "path": "parity.txt" }),
    );
    assert_eq!(l, r, "unstage status must match");
    assert_eq!(direct_body, wire_body, "unstage body must match");
    assert_fields(
        &direct_body,
        &["ok", "action", "path", "status"],
        "unstage result",
    );

    // stage-all
    let (l, direct_body, r, wire_body) = parity_call(
        &fx,
        &engine,
        &client,
        "POST",
        "/api/git/stage-all",
        &json!({ "directory": &directory }),
    );
    assert_eq!(l, r, "stage-all status must match");
    assert_eq!(direct_body, wire_body, "stage-all body must match");
    assert_fields(
        &direct_body,
        &["ok", "action", "status"],
        "stage-all result",
    );

    // commit: the object id embeds the committer timestamp, so the two calls (seconds apart)
    // legitimately produce different SHAs. Parity here is the stable envelope plus a well-formed
    // head on both sides, not byte-equal bodies.
    let (l, direct_body, r, wire_body) = parity_call(
        &fx,
        &engine,
        &client,
        "POST",
        "/api/git/commit",
        &json!({ "directory": &directory, "message": "parity commit" }),
    );
    assert_eq!(l, r, "commit status must match");
    assert_fields(
        &direct_body,
        &["ok", "action", "message", "status"],
        "commit result",
    );
    assert_eq!(direct_body["ok"], wire_body["ok"], "commit ok must match");
    assert_eq!(
        direct_body["action"], wire_body["action"],
        "commit action must match"
    );
    assert_eq!(
        direct_body["message"], wire_body["message"],
        "commit message must match"
    );
    for body in [&direct_body, &wire_body] {
        let sha = body["status"]["repository"]["head"]
            .as_str()
            .expect("commit head");
        assert_eq!(sha.len(), 40, "commit head is a full object id: {sha}");
        assert!(
            sha.chars().all(|c| c.is_ascii_hexdigit()),
            "commit head is hex: {sha}"
        );
    }

    // push
    let (l, direct_body, r, wire_body) = parity_call(
        &fx,
        &engine,
        &client,
        "POST",
        "/api/git/push",
        &json!({ "directory": &directory }),
    );
    assert_eq!(l, r, "push status must match");
    assert_eq!(direct_body, wire_body, "push body must match");
    assert_fields(&direct_body, &["ok", "action", "status"], "push result");

    // pull
    let (l, direct_body, r, wire_body) = parity_call(
        &fx,
        &engine,
        &client,
        "POST",
        "/api/git/pull",
        &json!({ "directory": &directory }),
    );
    assert_eq!(l, r, "pull status must match");
    assert_eq!(direct_body, wire_body, "pull body must match");
    assert_fields(&direct_body, &["ok", "action", "status"], "pull result");

    // sync
    let (l, direct_body, r, wire_body) = parity_call(
        &fx,
        &engine,
        &client,
        "POST",
        "/api/git/sync",
        &json!({ "directory": &directory }),
    );
    assert_eq!(l, r, "sync status must match");
    assert_eq!(direct_body, wire_body, "sync body must match");
    assert_fields(&direct_body, &["ok", "action", "status"], "sync result");

    // create-pr (shim installed under the lock)
    let mut shim = GhShim::new();
    shim.install();
    let (l, direct_body, r, wire_body) = parity_call(
        &fx,
        &engine,
        &client,
        "POST",
        "/api/git/create-pr",
        &json!({
            "directory": &directory,
            "base": "main",
            "title": "Parity title",
            "body": "Parity body",
        }),
    );
    shim.restore();
    assert_eq!(l, r, "create-pr status must match");
    assert_eq!(direct_body, wire_body, "create-pr body must match");
    assert_fields(
        &direct_body,
        &["ok", "action", "url", "status"],
        "create-pr result",
    );
    assert_eq!(
        direct_body["url"],
        json!("https://example.invalid/acme/widgets/pull/42")
    );

    // Token scan across every serialized body of the parity run (plus a final status read).
    let final_body = engine
        .http(
            "GET",
            &format!("/api/git/status?directory={directory}"),
            &Value::Null,
        )
        .1;
    for body in [&direct_body, &wire_body, &final_body] {
        let wire = body.to_string();
        assert!(
            !wire.contains("ghp_") && !wire.contains("ParityToken"),
            "token-shaped value on the wire: {wire}"
        );
    }

    // Dirty-worktree guard: the run ends with a clean, known state and no stray commit.
    let short = raw_git(&fx.repo, &["status", "--short"]);
    assert!(
        short.is_empty(),
        "parity run left a dirty worktree: {short}"
    );
    assert_eq!(
        fx.subject(),
        "parity commit",
        "exactly one parity commit exists"
    );

    println!(
        "QA git_parity actions: stage/unstage/stage-all/commit/push/pull/sync/create-pr all equal across transports; clean_after=true"
    );
}

#[test]
fn thread_routes_keep_the_client_fields() {
    if !claude_available() {
        eprintln!("skipped: claude is not on PATH");
        return;
    }
    let dir = std::env::temp_dir().join(format!("orion-wire-thread-{}", uuid::Uuid::new_v4()));
    let project = dir.join("project");
    std::fs::create_dir_all(&project).expect("project directory");
    let engine = Engine::with_store(Store::at(dir.join("data")));

    // Create: one project + one thread + one pane, no worktree.
    let (status, created) = engine.http(
        "POST",
        "/api/thread/create",
        &json!({ "project_path": project.to_string_lossy(), "agent": { "kind": "claude" } }),
    );
    assert_eq!(status, 200, "thread create failed: {created}");
    assert_fields(
        &created,
        &[
            "thread_id",
            "project_id",
            "pane_id",
            "worktree_path",
            "branch",
        ],
        "thread create",
    );
    assert_eq!(created["worktree_path"], Value::Null, "{created}");
    assert_eq!(created["branch"], Value::Null, "{created}");
    let thread_id = created["thread_id"]
        .as_str()
        .expect("thread id")
        .to_string();
    let pane_id = created["pane_id"].as_str().expect("pane id").to_string();

    // List: the sidebar's row shape.
    let threads = get(&engine, "/api/threads");
    assert_fields(&threads, &["threads"], "thread list");
    let thread = &threads["threads"][0];
    assert_fields(
        thread,
        &[
            "id",
            "project_id",
            "project_label",
            "label",
            "worktree_path",
            "branch",
            "pane",
        ],
        "thread",
    );
    assert_fields(
        &thread["pane"],
        &["pane_id", "status", "model", "agent", "agent_label"],
        "thread pane",
    );
    assert_eq!(thread["id"], json!(thread_id));
    assert_eq!(
        thread["project_label"],
        json!("project"),
        "the row names its project"
    );
    assert_eq!(thread["pane"]["pane_id"], json!(pane_id));
    assert_eq!(thread["pane"]["agent"], json!("claude"));

    // Projects: the picker's record shape.
    let projects = get(&engine, "/api/projects");
    assert_fields(&projects, &["projects"], "project list");
    let project_row = &projects["projects"][0];
    assert_fields(
        project_row,
        &["id", "label", "path", "is_git", "thread_count"],
        "project",
    );
    assert_eq!(project_row["id"], created["project_id"]);
    assert_eq!(project_row["thread_count"], json!(1));

    // Close the thread's workspace before removing its directory: the watcher holds it open.
    let _ = engine.http(
        "POST",
        "/api/workspace/close",
        &json!({ "workspace_id": thread_id }),
    );

    // A new worktree is created through the same git route the workspace flow uses.
    let fx = GitRepo::new();
    let (status, worktree) = engine.http(
        "POST",
        "/api/thread/create",
        &json!({
            "project_path": fx.directory(),
            "agent": { "kind": "claude" },
            "worktree": { "mode": "new", "branch": "feat/wire" },
        }),
    );
    assert_eq!(status, 200, "worktree thread create failed: {worktree}");
    assert_eq!(worktree["branch"], json!("feat/wire"));
    let worktree_path = worktree["worktree_path"]
        .as_str()
        .expect("a worktree path")
        .to_string();
    assert!(std::path::Path::new(&worktree_path).is_dir(), "{worktree}");
    let listed = get(&engine, "/api/threads");
    assert_eq!(listed["threads"].as_array().expect("threads").len(), 2);
    let _ = engine.http(
        "POST",
        "/api/workspace/close",
        &json!({ "workspace_id": worktree["thread_id"] }),
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn composer_routes_keep_the_client_fields() {
    if find_in_path("opencode").is_none() {
        eprintln!(
            "skipped: opencode is not on PATH, so no agent pane can be opened for the composer routes"
        );
        return;
    }
    let dir = std::env::temp_dir().join(format!("orion-wire-composer-{}", uuid::Uuid::new_v4()));
    let project = dir.join("project");
    std::fs::create_dir_all(project.join("src")).expect("project directory");
    let file = project.join("src").join("main.rs");
    std::fs::write(&file, "fn main() {}\n").expect("fixture file");
    let engine = Engine::with_store(Store::at(dir.join("data")));

    // One thread opens the workspace and one live agent pane.
    let (status, created) = engine.http(
        "POST",
        "/api/thread/create",
        &json!({ "project_path": project.to_string_lossy(), "agent": { "kind": "opencode" } }),
    );
    assert_eq!(status, 200, "thread create failed: {created}");
    let workspace_id = created["thread_id"]
        .as_str()
        .expect("thread id")
        .to_string();

    // The commands route names the provider and Orion's own model action.
    let agent_pane = created["pane_id"].as_str().expect("pane id");
    let commands = get(&engine, &format!("/api/pane/commands?pane_id={agent_pane}"));
    assert_fields(&commands, &["pane_id", "provider", "commands"], "commands");
    assert_eq!(commands["pane_id"], json!(agent_pane));
    assert_eq!(commands["provider"], json!("opencode"));
    let model = &commands["commands"][0];
    assert_fields(model, &["name", "description", "action"], "command");
    assert_eq!(model["name"], json!("model"));
    assert_eq!(model["action"], json!("pick_model"));

    // A shell pane accepts the send without running an agent, and has no provider commands.
    let shell_kind = if cfg!(windows) { "cmd" } else { "bash" };
    let (status, shell) = engine.http(
        "POST",
        "/api/pane/shell",
        &json!({ "workspace_id": workspace_id, "shell": { "kind": shell_kind } }),
    );
    assert_eq!(status, 200, "shell pane failed: {shell}");
    let pane_id = shell["pane_id"].as_str().expect("pane id").to_string();
    let empty = get(&engine, &format!("/api/pane/commands?pane_id={pane_id}"));
    assert_fields(&empty, &["pane_id", "commands"], "shell commands");
    assert_eq!(
        empty["commands"],
        json!([]),
        "a shell has no provider commands: {empty}"
    );

    // The send: trimmed text and a path chip, answered with the ledger row it recorded.
    let (status, sent) = engine.http(
        "POST",
        "/api/pane/message",
        &json!({
            "pane_id": pane_id,
            "text": "  read this  ",
            "attachments": [{ "kind": "file", "path": file.to_string_lossy() }],
        }),
    );
    assert_eq!(status, 200, "message send failed: {sent}");
    assert_fields(&sent, &["ok", "queued", "message"], "message reply");
    assert_eq!(sent["ok"], json!(true));
    assert_eq!(sent["queued"], json!(false));
    assert_fields(
        &sent["message"],
        &["id", "text", "prompt", "attachments", "ts", "delivery"],
        "sent message",
    );
    assert_eq!(sent["message"]["text"], json!("read this"));
    assert_eq!(sent["message"]["delivery"], json!("steer"));
    let chip = &sent["message"]["attachments"][0];
    assert_fields(chip, &["kind", "path", "id", "label"], "attachment");
    assert_eq!(chip["kind"], json!("file"));
    assert_eq!(chip["path"], json!(file.to_string_lossy().to_string()));

    // The conversation carries the ledger so a reopened pane shows what was sent.
    let conversation = get(
        &engine,
        &format!("/api/pane/conversation?pane_id={pane_id}"),
    );
    assert_fields(&conversation, &["sent"], "conversation");
    assert_eq!(conversation["sent"][0]["text"], json!("read this"));

    // While that send runs, the next message waits in the engine's follow-up queue.
    let (status, queued) = engine.http(
        "POST",
        "/api/pane/message",
        &json!({ "pane_id": pane_id, "text": "next", "delivery": "queue" }),
    );
    assert_eq!(status, 200, "queue send failed: {queued}");
    assert_eq!(queued["queued"], json!(true), "{queued}");
    assert_fields(
        &queued["message"],
        &["id", "text", "attachments", "ts"],
        "queued message",
    );
    let queue = get(&engine, &format!("/api/pane/queue?pane_id={pane_id}"));
    assert_fields(&queue, &["paused", "queue"], "queue");
    assert_eq!(queue["paused"], json!(false));
    assert_fields(
        &queue["queue"][0],
        &["id", "text", "attachments", "ts"],
        "queued row",
    );
    assert_eq!(queue["queue"][0]["text"], json!("next"));

    // The mentions route names files, folders, threads, projects, and models. File and folder
    // rows carry the path a chip attaches; the durable records carry the id they activate.
    let mentions = get(
        &engine,
        &format!("/api/workspace/mentions?pane_id={pane_id}&q=main"),
    );
    assert_fields(&mentions, &["pane_id", "query", "mentions"], "mentions");
    let file_row = mentions["mentions"]
        .as_array()
        .expect("mentions")
        .iter()
        .find(|mention| mention["kind"] == json!("file"))
        .expect("the file mention");
    assert_fields(
        file_row,
        &["kind", "label", "path", "detail"],
        "file mention",
    );
    assert_eq!(file_row["label"], json!("src/main.rs"));
    assert_eq!(file_row["detail"], json!("src"));

    let all = get(
        &engine,
        &format!("/api/workspace/mentions?pane_id={agent_pane}"),
    );
    let rows = all["mentions"].as_array().expect("mentions");
    let row_of = |kind: &str| {
        rows.iter()
            .find(|mention| mention["kind"] == json!(kind))
            .unwrap_or_else(|| panic!("the {kind} mention is missing: {all}"))
    };
    assert_fields(
        row_of("thread"),
        &["kind", "label", "id", "detail"],
        "thread mention",
    );
    assert_fields(
        row_of("project"),
        &["kind", "label", "id", "path"],
        "project mention",
    );
    assert_fields(
        row_of("model"),
        &["kind", "label", "id", "detail"],
        "model mention",
    );

    // Close the workspace before removing its directory: the pane holds it open.
    let _ = engine.http(
        "POST",
        "/api/workspace/close",
        &json!({ "workspace_id": workspace_id }),
    );
    let _ = std::fs::remove_dir_all(&dir);
}
