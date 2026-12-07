//! Safe git and `gh` mutation helpers.
//!
//! Every mutation goes through [`CommandRunner`] with an explicit argument array: no shell, no
//! interpolated command string, no branch switching, no amend, no hard reset, and no implicit
//! commit. The default runner uses [`crate::process::silent_command`] so a GUI build never flashes
//! a console window. Tests inject a runner to fake a missing `gh`, an unauthenticated exit, or a
//! rate-limit message without touching a live host.
//!
//! Errors are structured and carry no raw process output: a failing `gh` may print a token to
//! stderr, and that token must never reach a log, a wire frame, or an error string.
// allow: SIZE_OK — plan checkbox 2 mandates in-file `mod tests`; production core is ~200 LOC.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use serde_json::{json, Value};

use crate::process::silent_command;

/// Why a process could not be started. Deliberately coarse: no raw OS text is retained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnFailure {
    /// The executable was not found on `PATH`.
    NotFound,
    /// The executable exists but could not be started.
    Failed,
}

/// The observable result of one child process. `stderr` is used only for classification inside
/// this module; it is never copied into an error value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutcome {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub spawn_failure: Option<SpawnFailure>,
}

impl CommandOutcome {
    pub fn success(stdout: impl Into<String>) -> Self {
        Self {
            status: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
            spawn_failure: None,
        }
    }

    pub fn failure(status: i32, stdout: &str, stderr: &str) -> Self {
        Self {
            status: Some(status),
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            spawn_failure: None,
        }
    }

    pub fn spawn_failure(kind: SpawnFailure) -> Self {
        Self {
            status: None,
            stdout: String::new(),
            stderr: String::new(),
            spawn_failure: Some(kind),
        }
    }

    fn succeeded(&self) -> bool {
        self.spawn_failure.is_none() && self.status == Some(0)
    }
}

/// The seam every mutation runs through.
pub trait CommandRunner {
    fn run(&self, program: &str, args: &[String], cwd: &Path) -> CommandOutcome;
}

/// Production runner: `silent_command` with explicit args and no shell wrapper.
#[derive(Debug, Clone, Default)]
pub struct SystemCommandRunner {
    /// Optional `PATH` override for children. Production leaves it unset; tests point it at a
    /// directory holding a fake `gh` so a real spawn exercises the credential-safe error path.
    path_override: Option<PathBuf>,
}

impl SystemCommandRunner {
    pub fn system() -> Self {
        Self::default()
    }

    pub fn with_path(path: PathBuf) -> Self {
        Self {
            path_override: Some(path),
        }
    }
}

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[String], cwd: &Path) -> CommandOutcome {
        let mut command = silent_command(program);
        command.args(args).current_dir(cwd).stdin(Stdio::null());
        if let Some(path) = &self.path_override {
            command.env("PATH", path);
            #[cfg(windows)]
            command.env("Path", path);
        }
        let output = command.output();
        match output {
            Ok(output) => CommandOutcome {
                status: output.status.code(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                spawn_failure: None,
            },
            Err(error) => CommandOutcome::spawn_failure(if error.kind() == ErrorKind::NotFound {
                SpawnFailure::NotFound
            } else {
                SpawnFailure::Failed
            }),
        }
    }
}

/// Structured failures. Every message is static plain language: no stderr, no token, no URL.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitActionError {
    #[error("path is outside the repository root: {path}")]
    InvalidPath { path: String },
    #[error("commit message cannot be empty")]
    EmptyMessage,
    #[error("git is not available on PATH")]
    GitUnavailable,
    #[error("git {action} failed")]
    GitFailed { action: &'static str },
    #[error("could not determine the repository root")]
    InvalidRepository,
    #[error("GitHub CLI is not installed or not on PATH")]
    GhUnavailable,
    #[error("GitHub CLI is not authenticated; sign in with gh auth login")]
    GhUnauthenticated,
    #[error("GitHub API rate limit reached; try again later")]
    GhRateLimited,
    #[error("GitHub CLI could not create the pull request")]
    GhFailed,
    #[error("GitHub CLI did not return a pull request URL")]
    PrUrlNotFound,
}

/// Mutation helpers bound to one runner. [`GitActions::system`] is the production choice.
pub struct GitActions<R = SystemCommandRunner> {
    runner: R,
}

impl Default for GitActions<SystemCommandRunner> {
    fn default() -> Self {
        Self {
            runner: SystemCommandRunner::system(),
        }
    }
}

impl GitActions<SystemCommandRunner> {
    pub fn system() -> Self {
        Self::default()
    }
}

impl<R: CommandRunner> GitActions<R> {
    pub fn with_runner(runner: R) -> Self {
        Self { runner }
    }

    fn git(
        &self,
        cwd: &Path,
        args: &[&str],
        action: &'static str,
    ) -> Result<CommandOutcome, GitActionError> {
        let owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        let outcome = self.runner.run("git", &owned, cwd);
        match outcome.spawn_failure {
            Some(_) => Err(GitActionError::GitUnavailable),
            None if !outcome.succeeded() => Err(GitActionError::GitFailed { action }),
            None => Ok(outcome),
        }
    }

    fn repository_root(&self, cwd: &Path) -> Result<PathBuf, GitActionError> {
        let outcome = self.git(cwd, &["rev-parse", "--show-toplevel"], "rev-parse")?;
        let root = PathBuf::from(outcome.stdout.trim());
        if root.as_os_str().is_empty() {
            Err(GitActionError::InvalidRepository)
        } else {
            Ok(root)
        }
    }

    /// Resolves `path` against the repository root and refuses anything that escapes it.
    fn contained(&self, cwd: &Path, path: &Path) -> Result<PathBuf, GitActionError> {
        let root = self.repository_root(cwd)?;
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        let inside = match (std::fs::canonicalize(&root), std::fs::canonicalize(&joined)) {
            (Ok(canonical_root), Ok(canonical_path)) => canonical_path.starts_with(&canonical_root),
            _ => normalize_lexical(&joined).starts_with(normalize_lexical(&root)),
        };
        if inside {
            Ok(joined)
        } else {
            Err(GitActionError::InvalidPath {
                path: path.display().to_string(),
            })
        }
    }

    pub fn stage_all(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.git(cwd, &["add", "--all"], "add")?;
        Ok(())
    }

    pub fn stage(&self, cwd: &Path, path: &Path) -> Result<(), GitActionError> {
        let contained = self.contained(cwd, path)?;
        let text = contained.to_string_lossy().to_string();
        self.git(cwd, &["add", "--", &text], "add")?;
        Ok(())
    }

    pub fn unstage(&self, cwd: &Path, path: &Path) -> Result<(), GitActionError> {
        let contained = self.contained(cwd, path)?;
        let text = contained.to_string_lossy().to_string();
        self.git(cwd, &["reset", "--", &text], "reset")?;
        Ok(())
    }

    pub fn commit(&self, cwd: &Path, message: &str) -> Result<(), GitActionError> {
        if message.trim().is_empty() {
            return Err(GitActionError::EmptyMessage);
        }
        self.git(cwd, &["commit", "-m", message], "commit")?;
        Ok(())
    }

    pub fn push(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.git(cwd, &["push"], "push")?;
        Ok(())
    }

    pub fn pull(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.git(cwd, &["pull"], "pull")?;
        Ok(())
    }

    /// Pull then push. No rebase, no branch switch, no force.
    pub fn sync(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.pull(cwd)?;
        self.push(cwd)
    }

    /// Reads one pull request through `gh`: the current branch's PR when `selector` is empty,
    /// otherwise the number, URL, or branch the reader named. Read-only; nothing is posted.
    pub fn pull_request(&self, cwd: &Path, selector: &str) -> Result<Value, GitActionError> {
        let selector = selector.trim();
        if selector.starts_with('-') || selector.chars().any(char::is_control) {
            return Err(GitActionError::GhFailed);
        }
        let root = self.repository_root(cwd)?;
        let mut args = vec!["pr".to_string(), "view".to_string()];
        if !selector.is_empty() {
            args.push(selector.to_string());
        }
        args.push("--json".to_string());
        args.push(PR_JSON_FIELDS.to_string());
        let outcome = self.runner.run("gh", &args, &root);
        if let Some(failure) = outcome.spawn_failure {
            return Err(match failure {
                SpawnFailure::NotFound => GitActionError::GhUnavailable,
                SpawnFailure::Failed => GitActionError::GhFailed,
            });
        }
        if !outcome.succeeded() {
            return Err(classify_gh_failure(&outcome));
        }
        let raw: Value =
            serde_json::from_str(&outcome.stdout).map_err(|_| GitActionError::GhFailed)?;
        normalize_pull_request(&raw).ok_or(GitActionError::GhFailed)
    }

    pub fn create_pr(
        &self,
        cwd: &Path,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<String, GitActionError> {
        let args = build_pr_args(base, title, body);
        let outcome = self.runner.run("gh", &args, cwd);
        if let Some(failure) = outcome.spawn_failure {
            return Err(match failure {
                SpawnFailure::NotFound => GitActionError::GhUnavailable,
                SpawnFailure::Failed => GitActionError::GhFailed,
            });
        }
        if !outcome.succeeded() {
            return Err(classify_gh_failure(&outcome));
        }
        parse_pr_url(&outcome.stdout).ok_or(GitActionError::PrUrlNotFound)
    }
}

/// The fields a read-only PR view needs. Nothing token-shaped is requested.
const PR_JSON_FIELDS: &str = "number,title,state,url,isDraft,author,baseRefName,headRefName,body,comments,reviews,statusCheckRollup,mergeable,mergeStateStatus,updatedAt";

/// How many comments, reviews, or checks one PR frame carries.
const MAX_PR_ITEMS: usize = 50;

/// How much of a PR body or comment this view keeps. The rest is not needed to read a PR.
const MAX_PR_TEXT: usize = 20_000;

/// Explicit `gh pr create` argument array. No shell, no string interpolation.
pub fn build_pr_args(base: &str, title: &str, body: &str) -> Vec<String> {
    vec![
        "pr".to_string(),
        "create".to_string(),
        "--base".to_string(),
        base.to_string(),
        "--title".to_string(),
        title.to_string(),
        "--body".to_string(),
        body.to_string(),
    ]
}

/// Keeps the PR fields this app renders and drops the rest of `gh`'s answer. Returns `None`
/// when the answer is not a pull request, so a malformed frame never reaches the UI.
fn normalize_pull_request(raw: &Value) -> Option<Value> {
    let number = raw.get("number")?.as_u64()?;
    let url = raw.get("url")?.as_str()?.to_string();
    let text = |key: &str| raw.get(key).and_then(Value::as_str).unwrap_or("");
    let author = raw.get("author").and_then(|author| {
        author
            .get("login")
            .and_then(Value::as_str)
            .or_else(|| author.as_str())
    });
    let comments = raw
        .get("comments")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_PR_ITEMS)
                .map(|comment| {
                    json!({
                        "author": comment_author(comment),
                        "body": clip_text(comment.get("body").and_then(Value::as_str).unwrap_or("")),
                        "created_at": comment.get("createdAt").and_then(Value::as_str),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let reviews = raw
        .get("reviews")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_PR_ITEMS)
                .map(|review| {
                    json!({
                        "author": comment_author(review),
                        "state": review.get("state").and_then(Value::as_str),
                        "body": clip_text(review.get("body").and_then(Value::as_str).unwrap_or("")),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let checks = raw
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_PR_ITEMS)
                .map(|check| {
                    json!({
                        "name": check
                            .get("name")
                            .or_else(|| check.get("context"))
                            .and_then(Value::as_str)
                            .unwrap_or("check"),
                        "status": check
                            .get("status")
                            .or_else(|| check.get("state"))
                            .and_then(Value::as_str),
                        "conclusion": check
                            .get("conclusion")
                            .or_else(|| check.get("state"))
                            .and_then(Value::as_str),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some(json!({
        "number": number,
        "title": clip_text(text("title")),
        "state": text("state"),
        "url": url,
        "draft": raw.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
        "author": author,
        "base": text("baseRefName"),
        "head": text("headRefName"),
        "body": clip_text(text("body")),
        "comments": comments,
        "reviews": reviews,
        "checks": checks,
        "mergeable": raw.get("mergeable").and_then(Value::as_str),
        "merge_state": raw.get("mergeStateStatus").and_then(Value::as_str),
        "updated_at": raw.get("updatedAt").and_then(Value::as_str),
    }))
}

fn comment_author(item: &Value) -> Option<&str> {
    item.get("author").and_then(|author| {
        author
            .get("login")
            .and_then(Value::as_str)
            .or_else(|| author.as_str())
    })
}

/// Cuts by characters, never bytes, and marks that a cut happened.
fn clip_text(text: &str) -> String {
    if text.chars().count() <= MAX_PR_TEXT {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(MAX_PR_TEXT).collect();
    clipped.push('…');
    clipped
}

/// Classifies a failed `gh` run without ever copying its stderr into the error.
fn classify_gh_failure(outcome: &CommandOutcome) -> GitActionError {
    let stderr = outcome.stderr.to_ascii_lowercase();
    if stderr.contains("rate limit")
        || stderr.contains("rate-limited")
        || stderr.contains("abuse detection")
    {
        return GitActionError::GhRateLimited;
    }
    if stderr.contains("unauthenticated")
        || stderr.contains("bad credentials")
        || stderr.contains("not logged in")
        || stderr.contains("authentication")
    {
        return GitActionError::GhUnauthenticated;
    }
    // Exit 1 without auth-shaped stderr is a generic failure; naming it
    // "not authenticated" would invent a state `gh` never reported.
    GitActionError::GhFailed
}

/// The PR URL is the last URL-looking token in `gh` output; surrounding copy is ignored.
pub fn parse_pr_url(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .rev()
        .flat_map(|line| line.split_whitespace())
        .find(|token| {
            (token.starts_with("https://") || token.starts_with("http://"))
                && token.contains("/pull/")
        })
        .map(str::to_string)
}

/// Lexical `.`/`..` resolution for paths that do not exist yet (canonicalize would fail).
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

pub fn stage_all(cwd: &Path) -> Result<(), GitActionError> {
    GitActions::system().stage_all(cwd)
}

pub fn stage(cwd: &Path, path: &Path) -> Result<(), GitActionError> {
    GitActions::system().stage(cwd, path)
}

pub fn unstage(cwd: &Path, path: &Path) -> Result<(), GitActionError> {
    GitActions::system().unstage(cwd, path)
}

pub fn commit(cwd: &Path, message: &str) -> Result<(), GitActionError> {
    GitActions::system().commit(cwd, message)
}

pub fn push(cwd: &Path) -> Result<(), GitActionError> {
    GitActions::system().push(cwd)
}

pub fn pull(cwd: &Path) -> Result<(), GitActionError> {
    GitActions::system().pull(cwd)
}

pub fn sync(cwd: &Path) -> Result<(), GitActionError> {
    GitActions::system().sync(cwd)
}

/// Reads one pull request through the system `gh`; read-only.
pub fn pull_request(cwd: &Path, selector: &str) -> Result<Value, GitActionError> {
    GitActions::system().pull_request(cwd, selector)
}

pub fn create_pr(
    cwd: &Path,
    base: &str,
    title: &str,
    body: &str,
) -> Result<String, GitActionError> {
    GitActions::system().create_pr(cwd, base, title, body)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::rc::Rc;

    use super::*;

    fn raw_git(cwd: &Path, args: &[&str]) -> String {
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

    struct Fixture {
        base: PathBuf,
        repo: PathBuf,
        remote: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let base =
                std::env::temp_dir().join(format!("orion-git-actions-{}", uuid::Uuid::new_v4()));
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
            Fixture { base, repo, remote }
        }

        fn head(&self) -> String {
            raw_git(&self.repo, &["rev-parse", "HEAD"])
        }

        fn remote_head(&self) -> String {
            raw_git(&self.remote, &["rev-parse", "HEAD"])
        }

        fn index_state(&self) -> String {
            raw_git(&self.repo, &["diff", "--cached", "--name-status"])
        }

        fn log_subject(&self) -> String {
            raw_git(&self.repo, &["log", "-1", "--pretty=%s"])
        }

        fn commit_count(&self, from: &str, to: &str) -> String {
            raw_git(
                &self.repo,
                &["rev-list", "--count", &format!("{from}..{to}")],
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[derive(Clone, Debug)]
    struct Call {
        program: String,
        args: Vec<String>,
    }

    #[derive(Clone)]
    struct FakeRunner {
        calls: Rc<RefCell<Vec<Call>>>,
        outcome: CommandOutcome,
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, program: &str, args: &[String], _cwd: &Path) -> CommandOutcome {
            self.calls.borrow_mut().push(Call {
                program: program.to_string(),
                args: args.to_vec(),
            });
            self.outcome.clone()
        }
    }

    fn fake(outcome: CommandOutcome) -> (FakeRunner, Rc<RefCell<Vec<Call>>>) {
        let calls = Rc::new(RefCell::new(Vec::new()));
        (
            FakeRunner {
                calls: Rc::clone(&calls),
                outcome,
            },
            calls,
        )
    }

    /// Delegates git to the real system runner but fakes only gh.
    struct GhFaultRunner {
        gh_outcome: CommandOutcome,
    }

    impl CommandRunner for GhFaultRunner {
        fn run(&self, program: &str, args: &[String], cwd: &Path) -> CommandOutcome {
            if program == "gh" {
                self.gh_outcome.clone()
            } else {
                SystemCommandRunner::system().run(program, args, cwd)
            }
        }
    }

    /// Records every call, delegates git to the real runner, and fakes gh.
    struct GhReadRunner {
        calls: Rc<RefCell<Vec<Call>>>,
        gh_outcome: CommandOutcome,
    }

    impl CommandRunner for GhReadRunner {
        fn run(&self, program: &str, args: &[String], cwd: &Path) -> CommandOutcome {
            self.calls.borrow_mut().push(Call {
                program: program.to_string(),
                args: args.to_vec(),
            });
            if program == "gh" {
                self.gh_outcome.clone()
            } else {
                SystemCommandRunner::system().run(program, args, cwd)
            }
        }
    }

    fn pr_json() -> String {
        serde_json::json!({
            "number": 42,
            "title": "Add a read-only review",
            "state": "OPEN",
            "url": "https://github.com/noemarch/orion/pull/42",
            "isDraft": false,
            "author": { "login": "hamzrahraihan" },
            "baseRefName": "main",
            "headRefName": "feat/source-control",
            "body": "The plan's sixth gate.",
            "comments": [
                { "author": { "login": "reviewer" }, "body": "Looks right.", "createdAt": "2026-12-07T10:00:00Z" }
            ],
            "reviews": [
                { "author": { "login": "reviewer" }, "state": "APPROVED", "body": "Ship it." }
            ],
            "statusCheckRollup": [
                { "name": "cargo test", "status": "COMPLETED", "conclusion": "SUCCESS" }
            ],
            "mergeable": "MERGEABLE",
            "mergeStateStatus": "CLEAN",
            "updatedAt": "2026-12-07T10:00:00Z"
        })
        .to_string()
    }

    #[test]
    fn pull_request_reads_a_pr_through_gh_and_normalizes_it() {
        let fx = Fixture::new();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let runner = GhReadRunner {
            calls: Rc::clone(&calls),
            gh_outcome: CommandOutcome::success(pr_json()),
        };
        let value = GitActions::with_runner(runner)
            .pull_request(&fx.repo, "42")
            .expect("read the PR");
        println!("QA PR view: {value}");
        assert_eq!(value["number"], serde_json::json!(42));
        assert_eq!(value["title"], serde_json::json!("Add a read-only review"));
        assert_eq!(value["state"], serde_json::json!("OPEN"));
        assert_eq!(
            value["url"],
            serde_json::json!("https://github.com/noemarch/orion/pull/42")
        );
        assert_eq!(value["author"], serde_json::json!("hamzrahraihan"));
        assert_eq!(value["base"], serde_json::json!("main"));
        assert_eq!(value["head"], serde_json::json!("feat/source-control"));
        assert_eq!(value["draft"], serde_json::json!(false));
        assert_eq!(value["comments"].as_array().expect("comments").len(), 1);
        assert_eq!(
            value["comments"][0]["author"],
            serde_json::json!("reviewer")
        );
        assert_eq!(value["reviews"][0]["state"], serde_json::json!("APPROVED"));
        assert_eq!(
            value["checks"][0]["conclusion"],
            serde_json::json!("SUCCESS")
        );

        let calls = calls.borrow();
        let gh = calls
            .iter()
            .find(|call| call.program == "gh")
            .expect("gh ran");
        assert_eq!(gh.args[0], "pr");
        assert_eq!(gh.args[1], "view");
        assert_eq!(gh.args[2], "42");
        assert_eq!(gh.args[3], "--json");
        assert!(
            gh.args[4].contains("statusCheckRollup"),
            "the read asks for checks: {gh:?}"
        );
        assert!(
            calls
                .iter()
                .all(|call| call.program != "git" || call.args[0] != "commit"),
            "reading a PR never commits"
        );
    }

    #[test]
    fn pull_request_failure_keeps_the_token_out_of_the_error() {
        let fx = Fixture::new();
        let token = "ghp_ReadOnlyToken0123456789ABCDEF";
        let runner = GhFaultRunner {
            gh_outcome: CommandOutcome::failure(
                1,
                "",
                &format!("HTTP 401: Bad credentials ({token})"),
            ),
        };
        let err = GitActions::with_runner(runner)
            .pull_request(&fx.repo, "")
            .expect_err("unauthenticated gh fails");
        assert!(matches!(err, GitActionError::GhUnauthenticated));
        let text = err.to_string();
        assert!(!text.contains(token), "token leaked into error: {text}");
        assert!(
            !text.contains("http"),
            "host text leaked into error: {text}"
        );
    }

    #[test]
    fn stage_all_then_commit_creates_exactly_one_commit_with_the_message() {
        let fx = Fixture::new();
        let before = fx.head();
        std::fs::write(fx.repo.join("new.txt"), "hello\n").expect("new file");

        stage_all(&fx.repo).expect("stage all");
        commit(&fx.repo, "add new file").expect("commit");

        let after = fx.head();
        assert_ne!(after, before, "HEAD moved");
        assert_eq!(fx.log_subject(), "add new file");
        assert_eq!(fx.commit_count(&before, &after), "1");
        println!(
            "HEAD_BEFORE={before} HEAD_AFTER={after} SUBJECT={}",
            fx.log_subject()
        );
    }

    #[test]
    fn push_updates_the_remote_ref_to_the_local_head() {
        let fx = Fixture::new();
        let before_remote = fx.remote_head();
        std::fs::write(fx.repo.join("pushed.txt"), "x\n").expect("new file");
        stage_all(&fx.repo).expect("stage all");
        commit(&fx.repo, "push me").expect("commit");
        let local = fx.head();

        push(&fx.repo).expect("push");

        assert_eq!(fx.remote_head(), local, "remote ref equals local HEAD");
        assert_ne!(fx.remote_head(), before_remote, "remote ref moved");
        println!(
            "LOCAL_HEAD={local} REMOTE_REF={} BEFORE_REMOTE={before_remote}",
            fx.remote_head()
        );
    }

    #[test]
    fn pull_and_sync_succeed_without_moving_a_clean_head() {
        let fx = Fixture::new();
        let before = fx.head();

        pull(&fx.repo).expect("pull");
        sync(&fx.repo).expect("sync");

        assert_eq!(fx.head(), before, "clean HEAD is unchanged");
    }

    #[test]
    fn create_pr_passes_base_and_returns_only_the_parsed_url() {
        let (runner, calls) = fake(CommandOutcome::success(
            "Creating pull request...\nhttps://github.com/acme/widgets/pull/42\n",
        ));
        let actions = GitActions::with_runner(runner);

        let url = actions
            .create_pr(Path::new("/repo"), "main", "Title", "Body")
            .expect("pr url");

        assert_eq!(url, "https://github.com/acme/widgets/pull/42");
        println!("PR_URL={url}");
        let recorded = calls.borrow();
        assert_eq!(recorded.len(), 1, "exactly one gh invocation");
        assert_eq!(recorded[0].program, "gh");
        println!("PR_ARGS={:?}", recorded[0].args);
        assert!(
            recorded[0]
                .args
                .windows(2)
                .any(|pair| pair[0] == "--base" && pair[1] == "main"),
            "args carry --base main: {:?}",
            recorded[0].args
        );
        assert!(
            recorded[0].args.iter().any(|arg| arg == "pr")
                && recorded[0].args.iter().any(|arg| arg == "create"),
            "args are pr create: {:?}",
            recorded[0].args
        );
    }

    #[test]
    fn pr_url_parser_ignores_noise_and_returns_none_without_a_url() {
        assert_eq!(
            parse_pr_url("Creating...\nhttps://github.com/o/r/pull/7\nDone.\n"),
            Some("https://github.com/o/r/pull/7".to_string())
        );
        assert_eq!(parse_pr_url("no url here"), None);
    }

    #[test]
    fn stage_rejects_a_path_outside_the_repository_root_without_touching_index_or_head() {
        let fx = Fixture::new();
        let before_head = fx.head();
        let before_index = fx.index_state();
        let outside = fx.base.join("outside.txt");
        std::fs::write(&outside, "nope\n").expect("outside file");

        let err = stage(&fx.repo, &outside).expect_err("outside path rejected");

        assert!(matches!(err, GitActionError::InvalidPath { .. }), "{err:?}");
        assert_eq!(fx.head(), before_head, "HEAD unchanged");
        assert_eq!(fx.index_state(), before_index, "index unchanged");
    }

    #[test]
    fn unstage_rejects_a_traversal_path_that_escapes_the_repository_root() {
        let fx = Fixture::new();
        let before_head = fx.head();
        let before_index = fx.index_state();

        let err = unstage(&fx.repo, Path::new("../outside.txt")).expect_err("traversal rejected");

        assert!(matches!(err, GitActionError::InvalidPath { .. }), "{err:?}");
        assert_eq!(fx.head(), before_head, "HEAD unchanged");
        assert_eq!(fx.index_state(), before_index, "index unchanged");
    }

    #[test]
    fn commit_rejects_an_empty_message_before_spawning_git() {
        let (runner, calls) = fake(CommandOutcome::success(""));
        let actions = GitActions::with_runner(runner);

        let err = actions
            .commit(Path::new("/repo"), "   \n  ")
            .expect_err("empty message rejected");

        assert_eq!(err, GitActionError::EmptyMessage);
        assert!(calls.borrow().is_empty(), "no git process was spawned");
    }

    #[test]
    fn create_pr_reports_a_missing_gh_binary_as_a_distinct_error() {
        let fx = Fixture::new();
        let before_head = fx.head();
        let before_index = fx.index_state();
        let runner = GhFaultRunner {
            gh_outcome: CommandOutcome::spawn_failure(SpawnFailure::NotFound),
        };

        let err = GitActions::with_runner(runner)
            .create_pr(&fx.repo, "main", "Title", "Body")
            .expect_err("missing gh");

        assert_eq!(err, GitActionError::GhUnavailable);
        println!("GH_MISSING_ERROR={err}");
        assert_eq!(fx.head(), before_head);
        assert_eq!(fx.index_state(), before_index);
    }

    #[test]
    fn create_pr_never_leaks_a_token_from_a_failing_gh_exit() {
        let fx = Fixture::new();
        let before_head = fx.head();
        let before_index = fx.index_state();
        let token = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let runner = GhFaultRunner {
            gh_outcome: CommandOutcome::failure(
                1,
                "",
                &format!("error: Bad credentials for {token}\n"),
            ),
        };

        let err = GitActions::with_runner(runner)
            .create_pr(&fx.repo, "main", "Title", "Body")
            .expect_err("unauthenticated gh");

        assert_eq!(err, GitActionError::GhUnauthenticated);
        println!("GH_UNAUTH_ERROR={err}");
        let text = err.to_string();
        assert!(
            !text.contains(token),
            "error must not echo the token: {text}"
        );
        assert!(!text.contains("http"), "no URL is produced: {text}");
        assert_eq!(fx.head(), before_head);
        assert_eq!(fx.index_state(), before_index);
    }

    #[test]
    fn create_pr_classifies_rate_limit_stderr_as_a_distinct_error() {
        let fx = Fixture::new();
        let runner = GhFaultRunner {
            gh_outcome: CommandOutcome::failure(
                1,
                "",
                "API rate limit exceeded for 203.0.113.9. Try again later.",
            ),
        };

        let err = GitActions::with_runner(runner)
            .create_pr(&fx.repo, "main", "Title", "Body")
            .expect_err("rate limited gh");

        assert_eq!(err, GitActionError::GhRateLimited);
        println!("GH_RATELIMIT_ERROR={err}");
        assert_ne!(
            GitActionError::GhRateLimited,
            GitActionError::GhUnauthenticated
        );
        assert_ne!(
            GitActionError::GhUnavailable,
            GitActionError::GhUnauthenticated
        );
    }

    #[cfg(windows)]
    #[test]
    fn path_shim_gh_exit_never_leaks_a_token_or_url() {
        struct ShimGuard(PathBuf);
        impl Drop for ShimGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let token = "ghp_ShimToken0123456789ABCDEF";
        let dir = std::env::temp_dir().join(format!("orion-gh-shim-{}", uuid::Uuid::new_v4()));
        let _guard = ShimGuard(dir.clone());
        std::fs::create_dir_all(&dir).expect("shim dir");
        std::fs::write(
            dir.join("gh.cmd"),
            format!("@echo off\r\necho error: unauthenticated ({token}) 1>&2\r\nexit /b 1\r\n"),
        )
        .expect("shim file");
        let original = std::env::var("PATH").unwrap_or_default();
        let combined = format!("{};{}", dir.display(), original);
        let runner = SystemCommandRunner::with_path(PathBuf::from(combined));

        let err = GitActions::with_runner(runner)
            .create_pr(Path::new("."), "main", "Title", "Body")
            .expect_err("shim gh fails");

        // The variant a real `gh` produces depends on the host's binary and its
        // stderr wording, so this shim proves the security property instead: the
        // error text is one static sentence, never host output.
        let text = err.to_string();
        assert!(
            [
                "GitHub CLI is not installed or not on PATH",
                "GitHub CLI is not authenticated; sign in with gh auth login",
                "GitHub API rate limit reached; try again later",
                "GitHub CLI could not create the pull request",
            ]
            .contains(&text.as_str()),
            "the error is one static plain-language sentence: {text}"
        );
        assert!(!text.contains(token), "token leaked into error: {text}");
        assert!(!text.contains("http"), "URL leaked into error: {text}");
    }
}

/// Task 12 (git-integration-revamp): credential-safe boundary proof for `create_pr`.
/// Every test name here carries `create_pr_boundary` so the named-test gate and the cargo filter
/// select exactly this set. No test calls a live GitHub API or stores a token.
#[cfg(test)]
mod create_pr_boundary_tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::*;

    const TOKEN: &str = "ghp_BoundaryToken0123456789ABCDEF";

    fn raw_git(cwd: &Path, args: &[&str]) -> String {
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

    /// A real repository with one committed file and an upstream branch label. The fixture has no
    /// remote network access: `create_pr` only reads HEAD/index to prove no mutation happened.
    struct Fixture {
        base: PathBuf,
        repo: PathBuf,
        branch: String,
    }

    impl Fixture {
        fn new() -> Self {
            let base = std::env::temp_dir()
                .join(format!("orion-create-pr-boundary-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&base).expect("fixture dir");
            let repo = base.join("work");
            let repo_s = repo.to_string_lossy().to_string();
            raw_git(&base, &["init", "-q", "-b", "feature/pr-boundary", &repo_s]);
            raw_git(&repo, &["config", "user.email", "test@example.com"]);
            raw_git(&repo, &["config", "user.name", "Test"]);
            std::fs::write(repo.join("seed.txt"), "seed\n").expect("seed file");
            raw_git(&repo, &["add", "--", "seed.txt"]);
            raw_git(&repo, &["commit", "-q", "-m", "seed"]);
            let branch = raw_git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
            assert_eq!(branch, "feature/pr-boundary", "fixture branch is explicit");
            Fixture { base, repo, branch }
        }

        fn head(&self) -> String {
            raw_git(&self.repo, &["rev-parse", "HEAD"])
        }

        fn index(&self) -> String {
            raw_git(&self.repo, &["diff", "--cached", "--name-status"])
        }

        /// The label the UI projection reads from `GET /api/git/status`; a failed PR must leave
        /// this exact branch visible, never replace it with a guessed base or a token.
        fn projected_branch(&self) -> String {
            raw_git(&self.repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[derive(Clone, Debug)]
    struct Call {
        program: String,
        args: Vec<String>,
    }

    #[derive(Clone)]
    struct RecordingRunner {
        calls: std::rc::Rc<std::cell::RefCell<Vec<Call>>>,
        outcome: CommandOutcome,
    }

    impl CommandRunner for RecordingRunner {
        fn run(&self, program: &str, args: &[String], _cwd: &Path) -> CommandOutcome {
            self.calls.borrow_mut().push(Call {
                program: program.to_string(),
                args: args.to_vec(),
            });
            self.outcome.clone()
        }
    }

    fn recording(
        outcome: CommandOutcome,
    ) -> (RecordingRunner, std::rc::Rc<std::cell::RefCell<Vec<Call>>>) {
        let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        (
            RecordingRunner {
                calls: std::rc::Rc::clone(&calls),
                outcome,
            },
            calls,
        )
    }

    /// Delegates git to the real system runner but fakes only gh, so a real repository can be
    /// checked for mutation after the injected failure.
    struct GhOnlyFault {
        gh_outcome: CommandOutcome,
    }

    impl CommandRunner for GhOnlyFault {
        fn run(&self, program: &str, args: &[String], cwd: &Path) -> CommandOutcome {
            if program == "gh" {
                self.gh_outcome.clone()
            } else {
                SystemCommandRunner::system().run(program, args, cwd)
            }
        }
    }

    #[::core::prelude::v1::test]
    fn create_pr_boundary_exact_args_come_only_from_explicit_input() {
        let fx = Fixture::new();
        let (runner, calls) = recording(CommandOutcome::success(
            "https://example.invalid/acme/widgets/pull/1\n",
        ));
        let actions = GitActions::with_runner(runner);

        let url = actions
            .create_pr(
                &fx.repo,
                "release/2026-11",
                "Explicit title",
                "Explicit body\nsecond line",
            )
            .expect("pr url");

        assert_eq!(
            url, "https://example.invalid/acme/widgets/pull/1",
            "parsed URL only"
        );
        let recorded = calls.borrow();
        assert_eq!(recorded.len(), 1, "exactly one gh invocation");
        assert_eq!(
            recorded[0].program, "gh",
            "the agent CLI is gh, not a shell"
        );
        assert_eq!(
            recorded[0].args,
            vec![
                "pr".to_string(),
                "create".to_string(),
                "--base".to_string(),
                "release/2026-11".to_string(),
                "--title".to_string(),
                "Explicit title".to_string(),
                "--body".to_string(),
                "Explicit body\nsecond line".to_string(),
            ],
            "exact gh argument array: base/title/body are the caller's values"
        );
        assert_eq!(
            fx.projected_branch(),
            fx.branch,
            "explicit branch label survives a successful create-pr"
        );
        println!("QA create_pr_boundary exact args: {:?}", recorded[0].args);
    }

    #[::core::prelude::v1::test]
    fn create_pr_boundary_missing_gh_has_its_own_plain_language_state() {
        let fx = Fixture::new();
        let before_head = fx.head();
        let before_index = fx.index();
        let actions = GitActions::with_runner(GhOnlyFault {
            gh_outcome: CommandOutcome::spawn_failure(SpawnFailure::NotFound),
        });

        let err = actions
            .create_pr(&fx.repo, "main", "Title", "Body")
            .expect_err("missing gh");

        assert_eq!(err, GitActionError::GhUnavailable);
        assert_eq!(
            err.to_string(),
            "GitHub CLI is not installed or not on PATH",
            "plain-language state, no process output"
        );
        assert_ne!(err, GitActionError::GhUnauthenticated);
        assert_ne!(err, GitActionError::GhRateLimited);
        assert_eq!(fx.head(), before_head, "HEAD unchanged");
        assert_eq!(fx.index(), before_index, "index unchanged");
        assert_eq!(fx.projected_branch(), fx.branch, "branch label remains");
        println!("QA create_pr_boundary missing: {err}");
    }

    #[::core::prelude::v1::test]
    fn create_pr_boundary_unauthenticated_is_distinct_and_keeps_a_token_out() {
        let fx = Fixture::new();
        let before_head = fx.head();
        let before_index = fx.index();
        let stderr = format!("error: Bad credentials for {TOKEN}\n");
        let actions = GitActions::with_runner(GhOnlyFault {
            gh_outcome: CommandOutcome::failure(1, "", &stderr),
        });

        let err = actions
            .create_pr(&fx.repo, "main", "Title", "Body")
            .expect_err("unauthenticated gh");

        assert_eq!(err, GitActionError::GhUnauthenticated);
        assert_eq!(
            err.to_string(),
            "GitHub CLI is not authenticated; sign in with gh auth login"
        );
        assert!(!err.to_string().contains(TOKEN), "no token in error");
        assert!(!err.to_string().contains("http"), "no URL in error");
        assert_eq!(fx.head(), before_head, "HEAD unchanged");
        assert_eq!(fx.index(), before_index, "index unchanged");
        assert_eq!(fx.projected_branch(), fx.branch, "branch label remains");
        println!("QA create_pr_boundary unauthenticated: {err}");
    }

    #[::core::prelude::v1::test]
    fn create_pr_boundary_generic_failure_is_not_labelled_unauthenticated() {
        let fx = Fixture::new();
        let actions = GitActions::with_runner(GhOnlyFault {
            gh_outcome: CommandOutcome::failure(1, "", "error: HTTP 502\n"),
        });

        let err = actions
            .create_pr(&fx.repo, "main", "Title", "Body")
            .expect_err("failed gh");

        assert_eq!(err, GitActionError::GhFailed);
        assert_eq!(
            err.to_string(),
            "GitHub CLI could not create the pull request",
            "the copy names the failure it saw, not an invented auth state"
        );
        assert_ne!(err, GitActionError::GhUnauthenticated);
        println!("QA create_pr_boundary generic failure: {err}");
    }

    #[::core::prelude::v1::test]
    fn create_pr_boundary_rate_limited_is_distinct_and_keeps_a_token_out() {
        let fx = Fixture::new();
        let before_head = fx.head();
        let before_index = fx.index();
        let stderr = format!("API rate limit exceeded for {TOKEN}\n");
        let actions = GitActions::with_runner(GhOnlyFault {
            gh_outcome: CommandOutcome::failure(1, "", &stderr),
        });

        let err = actions
            .create_pr(&fx.repo, "main", "Title", "Body")
            .expect_err("rate-limited gh");

        assert_eq!(err, GitActionError::GhRateLimited);
        assert_eq!(
            err.to_string(),
            "GitHub API rate limit reached; try again later"
        );
        assert_ne!(err, GitActionError::GhUnauthenticated);
        assert_ne!(err, GitActionError::GhUnavailable);
        assert!(!err.to_string().contains(TOKEN), "no token in error");
        assert!(!err.to_string().contains("http"), "no URL in error");
        assert_eq!(fx.head(), before_head, "HEAD unchanged");
        assert_eq!(fx.index(), before_index, "index unchanged");
        assert_eq!(fx.projected_branch(), fx.branch, "branch label remains");
        println!("QA create_pr_boundary rate-limited: {err}");
    }

    #[cfg(windows)]
    #[test]
    fn create_pr_boundary_shim_token_stays_out_of_response_and_repo() {
        struct ShimGuard(PathBuf);
        impl Drop for ShimGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let fx = Fixture::new();
        let before_head = fx.head();
        let before_index = fx.index();
        let dir = std::env::temp_dir().join(format!(
            "orion-create-pr-boundary-shim-{}",
            uuid::Uuid::new_v4()
        ));
        let _guard = ShimGuard(dir.clone());
        std::fs::create_dir_all(&dir).expect("shim dir");
        std::fs::write(
            dir.join("gh.cmd"),
            format!("@echo off\r\necho error: unauthenticated ({TOKEN}) 1>&2\r\nexit /b 1\r\n"),
        )
        .expect("shim file");
        let original = std::env::var("PATH").unwrap_or_default();
        let combined = format!("{};{}", dir.display(), original);
        let runner = SystemCommandRunner::with_path(PathBuf::from(combined));

        let err = GitActions::with_runner(runner)
            .create_pr(&fx.repo, "main", "Title", "Body")
            .expect_err("shim gh fails");

        let response = err.to_string();
        let log_line = format!("QA create_pr_boundary shim: {response}");
        assert!(
            [
                "GitHub CLI is not installed or not on PATH",
                "GitHub CLI is not authenticated; sign in with gh auth login",
                "GitHub API rate limit reached; try again later",
                "GitHub CLI could not create the pull request",
            ]
            .contains(&response.as_str()),
            "the response is one static plain-language sentence: {response}"
        );
        assert!(!response.contains(TOKEN), "token in response: {response}");
        assert!(!log_line.contains(TOKEN), "token in QA log: {log_line}");
        assert!(!response.contains("http"), "URL in response: {response}");
        assert_eq!(fx.head(), before_head, "HEAD unchanged after shim failure");
        assert_eq!(
            fx.index(),
            before_index,
            "index unchanged after shim failure"
        );
        assert_eq!(fx.projected_branch(), fx.branch, "branch label remains");
        println!("{log_line}");
    }
}
