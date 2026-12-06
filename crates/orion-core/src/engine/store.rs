//! Where Orion keeps what must survive a restart.
//!
//! Three documents and one directory, all under one data directory: `workspaces.json` (what was
//! open and which agent ran where), `preferences.json` (the settings every window shares),
//! `devices.json` (paired phones, M3), and `history/` (the newest scrollback of each pane, so a
//! reopened pane still shows what its agent said). Every write goes to a sibling temp file and is
//! renamed over the old one, so a crash mid-write leaves the previous document intact instead of a
//! half-written file the next start cannot read.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::AccessMode;
use crate::agents::LaunchSpec;
use crate::engine::composer::{QueuedMessage, SentMessage};
use crate::error::{OrionError, Result};
use crate::protocol::{AgentKind, TabLayout, TerminalSize};

/// The saved shape of one pane. Only what is needed to start the agent again: the terminal grid
/// is rebuilt from the agent's own output and transcript.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPane {
    pub id: String,
    pub agent: String,
    pub label: String,
    pub cwd: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Claude's session id, when it was learned: a restart resumes that conversation.
    #[serde(default)]
    pub session_id: Option<String>,
    /// The user-supplied shell executable, when the pane was opened from a custom path.
    #[serde(default)]
    pub shell_path: Option<String>,
    /// The composer ledger: what the shell sent this pane, most recent last. Absent in a file
    /// written before the composer existed, so `default` keeps an old document loadable.
    #[serde(default)]
    pub sent: Vec<SentMessage>,
    /// Follow-ups that had not run yet when the session was saved. They come back paused.
    #[serde(default)]
    pub queue: Vec<QueuedMessage>,
    #[serde(default)]
    pub queue_paused: bool,
    /// The permission mode the pane was launched under. Absent in an older file,
    /// which loads as Supervised: a restart of a pane saved before modes existed
    /// must keep asking.
    #[serde(default)]
    pub access: AccessMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedTab {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub number: u32,
    pub pane_ids: Vec<String>,
    pub active_pane_id: String,
    #[serde(default)]
    pub layout: TabLayout,
    #[serde(default)]
    pub zoomed_pane: Option<String>,
    #[serde(default)]
    pub split_ratios: Vec<(Vec<bool>, f64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedWorkspace {
    pub id: String,
    pub label: String,
    pub cwd: String,
    pub active_tab_id: String,
    pub tabs: Vec<SavedTab>,
}

/// The saved shape of one project: one directory, optionally a git repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProject {
    pub id: String,
    pub label: String,
    pub path: String,
    #[serde(default)]
    pub is_git: bool,
}

/// The saved shape of one thread: its durable id, the project it hangs off, the worktree it was
/// opened in (when any), and the single pane it owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedThread {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
    pub pane_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub version: u32,
    #[serde(default)]
    pub workspaces: Vec<SavedWorkspace>,
    #[serde(default)]
    pub panes: Vec<SavedPane>,
    #[serde(default)]
    pub focused_pane_id: Option<String>,
    /// Project records. Absent in a file written before threads existed, so `default` keeps an
    /// old document loadable.
    #[serde(default)]
    pub projects: Vec<SavedProject>,
    /// Thread records, same compatibility rule as `projects`.
    #[serde(default)]
    pub threads: Vec<SavedThread>,
}

impl Default for SavedSession {
    fn default() -> Self {
        Self {
            version: 1,
            workspaces: Vec::new(),
            panes: Vec::new(),
            focused_pane_id: None,
            projects: Vec::new(),
            threads: Vec::new(),
        }
    }
}

/// The directory Orion writes to: `%APPDATA%\Orion` on Windows, XDG data elsewhere.
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ORION_DATA_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Orion");
    }
    if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(data).join("orion");
    }
    home().unwrap_or_else(|| PathBuf::from(".")).join(".orion")
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
}

/// One directory's worth of documents.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

/// The subdirectory that holds each pane's newest scrollback.
const PANE_HISTORY: &str = "history";

impl Default for Store {
    fn default() -> Self {
        Self::at(default_data_dir())
    }
}

impl Store {
    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn read(&self, name: &str) -> Option<Value> {
        let bytes = fs::read(self.path(name)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Writes one document atomically: temp file, flush, rename.
    pub fn write(&self, name: &str, value: &Value) -> Result<()> {
        fs::create_dir_all(&self.dir).map_err(|error| {
            OrionError::Store(format!("failed to create {}: {error}", self.dir.display()))
        })?;
        let text = serde_json::to_vec_pretty(value)
            .map_err(|error| OrionError::Store(format!("failed to encode {name}: {error}")))?;
        let temp = self.path(&format!("{name}.tmp"));
        fs::write(&temp, &text).map_err(|error| {
            OrionError::Store(format!("failed to write {}: {error}", temp.display()))
        })?;
        fs::rename(&temp, self.path(name))
            .map_err(|error| OrionError::Store(format!("failed to replace {name}: {error}")))?;
        Ok(())
    }

    pub fn load_session(&self) -> SavedSession {
        self.read("workspaces.json")
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    pub fn save_session(&self, session: &SavedSession) -> Result<()> {
        let value = serde_json::to_value(session)
            .map_err(|error| OrionError::Store(format!("failed to encode the session: {error}")))?;
        self.write("workspaces.json", &value)
    }

    pub fn load_preferences(&self) -> Value {
        self.read("preferences.json").unwrap_or(Value::Null)
    }

    pub fn save_preferences(&self, value: &Value) -> Result<()> {
        self.write("preferences.json", value)
    }

    /// Writes the scrollback a pane had, trimmed to the retained history.
    ///
    /// Trimming happens in [`crate::history::bounded`], the one place the cap lives, so no writer
    /// can keep more than the reference does.
    pub fn save_pane_history(&self, id: &str, history: &str) -> Result<()> {
        let dir = self.dir.join(PANE_HISTORY);
        fs::create_dir_all(&dir).map_err(|error| {
            OrionError::Store(format!("failed to create {}: {error}", dir.display()))
        })?;
        let path = self.pane_history_path(id);
        let temp = dir.join(format!("{}.tmp", crate::runtime::transport::sanitize(id)));
        let kept = crate::history::bounded(history);
        fs::write(&temp, kept.as_bytes()).map_err(|error| {
            OrionError::Store(format!("failed to write {}: {error}", temp.display()))
        })?;
        fs::rename(&temp, &path).map_err(|error| {
            OrionError::Store(format!("failed to replace {}: {error}", path.display()))
        })?;
        Ok(())
    }

    /// Reads the scrollback kept for a pane, trimmed again in case an older build kept more.
    pub fn load_pane_history(&self, id: &str) -> Option<String> {
        let text = fs::read_to_string(self.pane_history_path(id)).ok()?;
        Some(crate::history::bounded(&text).to_string())
    }

    /// Drops the scrollback kept for a pane. A pane that is gone has no words to come back to.
    pub fn forget_pane_history(&self, id: &str) {
        let _ = fs::remove_file(self.pane_history_path(id));
    }

    fn pane_history_path(&self, id: &str) -> PathBuf {
        self.dir
            .join(PANE_HISTORY)
            .join(format!("{}.txt", crate::runtime::transport::sanitize(id)))
    }

    /// One-shot import of predecessor client preferences into this store.
    ///
    /// Orion's preferences document has the same `{ revision, settings, pins }` shape as
    /// the predecessor, so the whole document is copied verbatim when Orion has none of its own.
    /// Guarded by a marker file (`.predecessor-imported`) so it never clobbers a preference the
    /// user has since set in Orion, and never runs twice. Returns whether an import happened.
    pub fn import_predecessor_preferences(&self) -> Result<bool> {
        let marker = self.dir.join(".predecessor-imported");
        if marker.exists() {
            return Ok(false);
        }
        // Orion already has its own preferences: keep them, but mark so we stop retrying.
        if self.path("preferences.json").exists() {
            let _ = fs::write(&marker, b"");
            return Ok(false);
        }
        let Some(legacy_dir) = predecessor_config_dir() else {
            return Ok(false);
        };
        let legacy_prefs = legacy_dir.join("preferences.json");
        if !legacy_prefs.is_file() {
            let _ = fs::write(&marker, b"");
            return Ok(false);
        }
        let bytes = fs::read(&legacy_prefs)?;
        // Validate before writing so a corrupt source never replaces a missing document
        // with garbage.
        let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
            OrionError::Store(format!("predecessor preferences invalid: {error}"))
        })?;
        self.write("preferences.json", &value)?;
        let _ = fs::write(&marker, b"");
        Ok(true)
    }
}

/// Where the predecessor client keeps its config.
fn predecessor_config_dir() -> Option<PathBuf> {
    let legacy_name = concat!("her", "dr-web-ui");
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let candidate = PathBuf::from(xdg).join(legacy_name);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let candidate = PathBuf::from(home).join(".config").join(legacy_name);
    if candidate.is_dir() {
        Some(candidate)
    } else {
        None
    }
}

/// The saved pane as a runnable launch: a saved session id wins, else the directory's latest
/// conversation (`--continue`), matching what a user would type after a restart.
pub fn spec_for_saved_pane(pane: &SavedPane) -> Result<LaunchSpec> {
    let kind = AgentKind::from_wire(&pane.agent).ok_or_else(|| {
        OrionError::AgentNotFound(format!("'{}' is not an agent Orion starts", pane.agent))
    })?;
    if let Some(shell) = kind.as_shell() {
        if let Some(path) = pane.shell_path.as_deref().filter(|path| !path.is_empty()) {
            return LaunchSpec::for_shell_path(Path::new(path), &pane.args);
        }
        return LaunchSpec::for_shell(shell, &pane.args);
    }
    // An agent pane's saved shell_path is the wrapper shell, not the program to run: the caller
    // wraps this agent spec in that shell again.
    LaunchSpec::for_agent(
        kind,
        &pane.args,
        pane.session_id.as_deref(),
        pane.session_id.is_none(),
    )
}

pub const DEFAULT_SIZE: TerminalSize = TerminalSize {
    rows: 32,
    cols: 120,
    pixel_width: 0,
    pixel_height: 0,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_survives_a_write_and_read() {
        let dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let session = SavedSession {
            version: 1,
            workspaces: vec![SavedWorkspace {
                id: "w1".into(),
                label: "orion".into(),
                cwd: "C:\\rust-projects\\orion".into(),
                active_tab_id: "t1".into(),
                tabs: vec![SavedTab {
                    id: "t1".into(),
                    label: "orion".into(),
                    number: 1,
                    pane_ids: vec!["p1".into()],
                    active_pane_id: "p1".into(),
                    layout: TabLayout::Single,
                    zoomed_pane: None,
                    split_ratios: Vec::new(),
                }],
            }],
            panes: vec![SavedPane {
                id: "p1".into(),
                agent: "claude".into(),
                label: "claude".into(),
                cwd: "C:\\rust-projects\\orion".into(),
                args: vec!["--permission-mode".into(), "bypassPermissions".into()],
                session_id: Some("abc".into()),
                shell_path: None,
                sent: Vec::new(),
                queue: Vec::new(),
                queue_paused: false,
                access: AccessMode::Supervised,
            }],
            focused_pane_id: Some("p1".into()),
            projects: Vec::new(),
            threads: Vec::new(),
        };
        store.save_session(&session).expect("write");
        let read = store.load_session();
        assert_eq!(read.workspaces.len(), 1);
        assert_eq!(read.panes[0].session_id.as_deref(), Some("abc"));
        // the temp file is gone: the rename consumed it
        assert!(!dir.join("workspaces.json.tmp").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_project_and_thread_survive_a_write_and_read() {
        let dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let session = SavedSession {
            version: 1,
            workspaces: Vec::new(),
            panes: Vec::new(),
            focused_pane_id: None,
            projects: vec![SavedProject {
                id: "project-1".into(),
                label: "orion".into(),
                path: "C:\\rust-projects\\orion".into(),
                is_git: true,
            }],
            threads: vec![SavedThread {
                id: "thread-1".into(),
                project_id: "project-1".into(),
                worktree_path: Some("C:\\rust-projects\\orion-feat".into()),
                pane_id: "pane-1".into(),
            }],
        };
        store.save_session(&session).expect("write");
        let read = store.load_session();
        assert_eq!(read.projects, session.projects, "project ids are stable");
        assert_eq!(read.threads, session.threads, "thread ids are stable");
        assert_eq!(
            read.threads[0].worktree_path.as_deref(),
            Some("C:\\rust-projects\\orion-feat"),
            "the worktree chosen at creation survives"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_composer_ledger_survives_a_write_and_read() {
        let dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let sent = SentMessage {
            id: "sent-1".into(),
            text: "look at this".into(),
            prompt: "look at this\n\nAttached paths:\n- C:\\work\\main.rs".into(),
            attachments: vec![crate::engine::composer::Attachment {
                kind: crate::engine::composer::AttachmentKind::File,
                path: Some("C:\\work\\main.rs".into()),
                id: None,
                label: "main.rs".into(),
            }],
            ts: 1_700_000_000_000,
            delivery: crate::engine::composer::Delivery::Steer,
        };
        let queued = QueuedMessage {
            id: "queued-1".into(),
            text: "then summarise".into(),
            attachments: Vec::new(),
            ts: 1_700_000_000_001,
        };
        let session = SavedSession {
            version: 1,
            workspaces: Vec::new(),
            panes: vec![SavedPane {
                id: "p1".into(),
                agent: "claude".into(),
                label: "claude".into(),
                cwd: "C:\\work".into(),
                args: Vec::new(),
                session_id: None,
                shell_path: None,
                sent: vec![sent.clone()],
                queue: vec![queued.clone()],
                queue_paused: true,
                access: AccessMode::Supervised,
            }],
            focused_pane_id: None,
            projects: Vec::new(),
            threads: Vec::new(),
        };
        store.save_session(&session).expect("write");
        let read = store.load_session();
        assert_eq!(read.panes[0].sent, vec![sent], "the sent ledger comes back");
        assert_eq!(
            read.panes[0].queue,
            vec![queued],
            "the follow-up queue comes back"
        );
        assert!(read.panes[0].queue_paused, "a restored queue is paused");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_written_before_the_composer_still_loads() {
        let dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        fs::create_dir_all(&dir).expect("dir");
        fs::write(
            dir.join("workspaces.json"),
            r#"{"version":1,"workspaces":[],"panes":[{"id":"p1","agent":"claude","label":"claude","cwd":"C:\\work"}]}"#,
        )
        .expect("old document");
        let read = store.load_session();
        assert_eq!(read.panes.len(), 1);
        assert!(read.panes[0].sent.is_empty());
        assert!(read.panes[0].queue.is_empty());
        assert!(!read.panes[0].queue_paused);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_leftover_temp_file_does_not_corrupt_the_saved_document() {
        let dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let session = SavedSession::default();
        store.save_session(&session).expect("write");
        // simulate a crashed write: a half-written temp file beside the good document
        fs::write(dir.join("workspaces.json.tmp"), b"{not json").expect("tmp");
        let read = store.load_session();
        assert_eq!(read.version, 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_saved_shell_pane_never_gets_resume_flags() {
        #[cfg(windows)]
        let agent = "powershell";
        #[cfg(not(windows))]
        let agent = "bash";
        let pane = SavedPane {
            id: "p1".into(),
            agent: agent.into(),
            label: "shell".into(),
            cwd: ".".into(),
            args: vec!["-Extra".into()],
            session_id: Some("some-session".into()),
            shell_path: None,
            sent: Vec::new(),
            queue: Vec::new(),
            queue_paused: false,
            access: AccessMode::Supervised,
        };
        let spec = spec_for_saved_pane(&pane).expect("shell spec");
        assert!(!spec
            .args
            .iter()
            .any(|arg| arg == "--resume" || arg == "--continue"));
        assert!(spec.args.iter().any(|arg| arg == "-Extra"));
    }

    #[test]
    fn a_saved_shell_pane_with_a_custom_path_restores_from_that_path() {
        let exe = std::env::current_exe().expect("the test binary's path");
        let pane = SavedPane {
            id: "p1".into(),
            agent: "cmd".into(),
            label: "custom".into(),
            cwd: ".".into(),
            args: vec![],
            session_id: None,
            shell_path: Some(exe.to_string_lossy().to_string()),
            sent: Vec::new(),
            queue: Vec::new(),
            queue_paused: false,
            access: AccessMode::Supervised,
        };
        let spec = spec_for_saved_pane(&pane).expect("custom shell spec");
        assert_eq!(spec.program, exe);
    }

    #[test]
    fn an_unknown_agent_in_the_saved_session_is_refused_not_guessed() {
        let pane = SavedPane {
            id: "p1".into(),
            agent: "not-an-agent".into(),
            label: "x".into(),
            cwd: ".".into(),
            args: vec![],
            session_id: None,
            shell_path: None,
            sent: Vec::new(),
            queue: Vec::new(),
            queue_paused: false,
            access: AccessMode::Supervised,
        };
        assert!(spec_for_saved_pane(&pane).is_err());
    }

    #[test]
    fn predecessor_preferences_are_imported_once() {
        // Pretend a legacy config dir exists by pointing HOME at a temp root.
        let home = std::env::temp_dir().join(format!("orion-legacy-home-{}", uuid::Uuid::new_v4()));
        let legacy_dir = home.join(".config").join(concat!("her", "dr-web-ui"));
        fs::create_dir_all(&legacy_dir).expect("legacy dir");
        fs::write(
            legacy_dir.join("preferences.json"),
            r#"{"revision":42,"settings":{"theme":"dark","palette":"amber"},"pins":[]}"#,
        )
        .expect("legacy prefs");

        // Run the import with HOME/USERPROFILE pointed at the temp root. The store itself
        // lives in a separate temp dir so the marker does not collide.
        let store_dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let old_home = std::env::var_os("USERPROFILE");
        std::env::set_var("USERPROFILE", &home);
        let store = Store::at(store_dir.clone());
        assert!(store.import_predecessor_preferences().expect("import"));
        let imported = store.load_preferences();
        assert_eq!(imported["revision"], 42);
        assert_eq!(imported["settings"]["palette"], "amber");
        // a second run is a no-op and does not overwrite
        assert!(!store
            .import_predecessor_preferences()
            .expect("second import"));
        if let Some(value) = old_home {
            std::env::set_var("USERPROFILE", value);
        } else {
            std::env::remove_var("USERPROFILE");
        }
        let _ = fs::remove_dir_all(home);
        let _ = fs::remove_dir_all(store_dir);
    }

    #[test]
    fn a_pane_history_survives_a_write_and_read() {
        let dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let text = "first line\r\nsecond line\r\n";

        store
            .save_pane_history("pane-1", text)
            .expect("the history is written");

        assert_eq!(store.load_pane_history("pane-1").as_deref(), Some(text));
        assert_eq!(store.load_pane_history("pane-missing"), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_pane_history_is_trimmed_and_can_be_forgotten() {
        let dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let text = (0..crate::history::MAX_LINES + 3)
            .map(|row| format!("row {row}"))
            .collect::<Vec<_>>()
            .join("\n");

        store
            .save_pane_history("pane-2", &text)
            .expect("the history is written");
        let kept = store
            .load_pane_history("pane-2")
            .expect("the history reads");
        assert_eq!(kept.lines().count(), crate::history::MAX_LINES);
        assert_eq!(kept.lines().next(), Some("row 3"));

        store.forget_pane_history("pane-2");
        assert_eq!(store.load_pane_history("pane-2"), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_pane_id_cannot_escape_the_history_directory() {
        let dir = std::env::temp_dir().join(format!("orion-store-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());

        store
            .save_pane_history("../../escape", "words")
            .expect("the history is written");

        assert!(!dir.parent().expect("parent").join("escape.txt").exists());
        assert_eq!(
            store.load_pane_history("../../escape").as_deref(),
            Some("words")
        );
        let _ = fs::remove_dir_all(dir);
    }
}
