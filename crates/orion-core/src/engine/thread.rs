//! Projects and threads: the durable work identity above a pane.
//!
//! A **Project** is one directory the user works in, optionally a git repository. A **Thread** is
//! one agent conversation on a project: exactly one agent pane, and optionally one git worktree
//! that was chosen when the thread was opened. Both carry a UUID minted once and then persisted,
//! so a thread survives a daemon restart with the same identity and its pane can be relaunched
//! (`--continue`) in the same place.
//!
//! The worktree is fixed at creation. This slice never creates or settles one implicitly, and it
//! does not clean worktrees up when a workspace closes.

use std::path::{Path, PathBuf};

/// One project directory. `is_git` records whether it held a repository when the record was
/// made, so the UI can tell a worktree choice is meaningful without shelling out to git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    pub is_git: bool,
}

/// One thread: a project, an optional worktree checkout, and its single agent pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub project_id: String,
    /// The checkout this thread runs in, when the user asked for one at creation.
    pub worktree_path: Option<String>,
    /// The one agent pane this thread owns.
    pub pane_id: String,
}

impl Project {
    /// A new record with a durable id.
    pub fn new(label: String, path: PathBuf, is_git: bool) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            label,
            path,
            is_git,
        }
    }
}

impl Thread {
    /// A record for a thread whose id the caller already owns — the same id its workspace carries,
    /// so the shell's workspace and pane activation paths need no translation.
    pub fn new(
        id: String,
        project_id: String,
        worktree_path: Option<String>,
        pane_id: String,
    ) -> Self {
        Self {
            id,
            project_id,
            worktree_path,
            pane_id,
        }
    }
}

/// Whether `path` is the root of a git repository or a worktree of one. A worktree has a `.git`
/// file instead of a directory, so both forms count.
pub fn is_git_repo(path: &Path) -> bool {
    path.join(".git").exists()
}
