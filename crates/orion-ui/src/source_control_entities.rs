//! Typed projection of the source-control status payload (todo 1) and the pure
//! action/draft rules used by the Source Control panel.
//!
//! This module is a model only: it parses JSON and answers questions from the
//! values it was given. It never calls the network, starts a process, or
//! dispatches an action. Anything the server did not report stays `None`,
//! `Unknown`, or an explicit unavailable copy.

use crate::files_entities::{RepoDiffLimits, RepoDiffRepository, RepoDiffStatus};
use serde::Deserialize;
use serde_json::Value;

/// Which side of the index a changed path is on. A future wire area is kept as
/// [`SourceControlArea::Unknown`], never folded into a known area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceControlArea {
    Staged,
    Unstaged,
    Untracked,
    #[serde(other)]
    #[default]
    Unknown,
}

impl SourceControlArea {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceControlArea::Staged => "staged",
            SourceControlArea::Unstaged => "unstaged",
            SourceControlArea::Untracked => "untracked",
            SourceControlArea::Unknown => "unknown",
        }
    }
}

/// Map git's porcelain status letter onto the shared diff status vocabulary.
/// An unrecognised letter is [`RepoDiffStatus::Unknown`].
pub fn status_from_letter(letter: char) -> RepoDiffStatus {
    match letter {
        'A' => RepoDiffStatus::Added,
        'D' => RepoDiffStatus::Deleted,
        'M' => RepoDiffStatus::Modified,
        'R' => RepoDiffStatus::Renamed,
        'C' => RepoDiffStatus::Copied,
        'T' => RepoDiffStatus::TypeChanged,
        'U' => RepoDiffStatus::Unmerged,
        '?' => RepoDiffStatus::Untracked,
        _ => RepoDiffStatus::Unknown,
    }
}

fn status_from_wire(raw: &str) -> RepoDiffStatus {
    match serde_json::from_value::<RepoDiffStatus>(Value::String(raw.to_string())) {
        Ok(status) if status != RepoDiffStatus::Unknown => status,
        _ => status_from_letter(raw.chars().next().unwrap_or('\0')),
    }
}

fn deserialize_status<'de, D>(deserializer: D) -> Result<RepoDiffStatus, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    Ok(status_from_wire(&raw))
}

/// One entry from `GET /api/git/status`. Status comes from the same enum the
/// diff list uses, so its mark and colour are shared with the changes list.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct SourceControlEntry {
    pub path: String,
    #[serde(default)]
    pub old_path: Option<String>,
    #[serde(default, deserialize_with = "deserialize_status")]
    pub status: RepoDiffStatus,
    #[serde(default)]
    pub area: SourceControlArea,
    #[serde(default)]
    pub added: Option<u64>,
    #[serde(default)]
    pub deleted: Option<u64>,
    #[serde(default)]
    pub binary: Option<bool>,
}

/// `+added -deleted`, or the explicit reason the server gave no counts.
pub fn count_label(entry: &SourceControlEntry) -> String {
    if entry.binary == Some(true) {
        return "binary".to_string();
    }
    match (entry.added, entry.deleted) {
        (Some(added), Some(deleted)) => format!("+{added} -{deleted}"),
        _ => "no counts".to_string(),
    }
}

/// The typed `GET /api/git/status` payload. Every field the server may omit is
/// optional; an `unavailable` string is kept verbatim, never replaced with an
/// empty-but-OK repository. Unknown JSON fields are ignored by serde.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct SourceControlStatus {
    #[serde(default)]
    pub repository: RepoDiffRepository,
    #[serde(default)]
    pub entries: Vec<SourceControlEntry>,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub ahead: Option<u64>,
    #[serde(default)]
    pub behind: Option<u64>,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub unavailable: Option<String>,
    #[serde(default)]
    pub limits: RepoDiffLimits,
}

impl SourceControlStatus {
    pub fn parse(value: &Value) -> Result<Self, String> {
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())
    }

    /// False when the server said status was unavailable or never named a root.
    pub fn has_repository(&self) -> bool {
        self.unavailable.is_none() && !self.repository.root.is_empty()
    }

    /// Copy for an explicit unavailable state. A server reason wins verbatim;
    /// otherwise a missing repository, upstream or tracking count is named,
    /// and nothing is guessed in its place.
    pub fn unavailable_copy(&self) -> Option<&str> {
        if let Some(reason) = self.unavailable.as_deref() {
            return Some(reason);
        }
        if !self.has_repository() {
            return Some("No repository");
        }
        if self.upstream.is_none() {
            return Some("No upstream configured");
        }
        if self.ahead.is_none() || self.behind.is_none() {
            return Some("Upstream counts unavailable");
        }
        None
    }
}

/// One commit in `GET /api/git/history` or `GET /api/git/compare`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct GitCommit {
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub short: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub subject: String,
}

impl GitCommit {
    /// The short hash, or the first seven characters of the full hash when the
    /// server did not supply one.
    pub fn short_sha(&self) -> &str {
        if self.short.is_empty() {
            self.sha.get(..7).unwrap_or(&self.sha)
        } else {
            &self.short
        }
    }
}

/// The typed `GET /api/git/history` payload.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct CommitHistory {
    #[serde(default)]
    pub repository: RepoDiffRepository,
    #[serde(default)]
    pub commits: Vec<GitCommit>,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub unavailable: Option<String>,
    #[serde(default)]
    pub limits: RepoDiffLimits,
}

impl CommitHistory {
    pub fn parse(value: &Value) -> Result<Self, String> {
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())
    }

    /// Why the commit list is empty, or `None` when it is genuinely empty.
    pub fn unavailable_copy(&self) -> Option<&str> {
        self.unavailable.as_deref()
    }
}

/// The typed `GET /api/git/compare` payload: how the checked-out branch sits
/// against a base branch, and the commits it has that the base does not.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct BranchCompare {
    #[serde(default)]
    pub repository: RepoDiffRepository,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub base_sha: Option<String>,
    #[serde(default)]
    pub merge_base: Option<String>,
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub ahead: Option<u64>,
    #[serde(default)]
    pub behind: Option<u64>,
    #[serde(default)]
    pub commits: Vec<GitCommit>,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub unavailable: Option<String>,
    #[serde(default)]
    pub limits: RepoDiffLimits,
}

impl BranchCompare {
    pub fn parse(value: &Value) -> Result<Self, String> {
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())
    }

    /// `2 ahead · 1 behind`, or the explicit reason the comparison is missing.
    pub fn summary(&self) -> String {
        match (self.ahead, self.behind) {
            (Some(ahead), Some(behind)) => format!("{ahead} ahead · {behind} behind"),
            _ => "counts unavailable".to_string(),
        }
    }
}

/// A comment on a pull request, as `gh pr view --json comments` reports it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct PrComment {
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub created_at: String,
}

/// A review on a pull request.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct PrReview {
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub body: String,
}

/// One check attached to a pull request.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct PrCheck {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: String,
}

/// The typed `GET /api/git/pr` payload. It is read-only: the panel shows the
/// title, state, link, author, branches and body, and never posts a review.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct PullRequestView {
    #[serde(default)]
    pub number: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub comments: Vec<PrComment>,
    #[serde(default)]
    pub reviews: Vec<PrReview>,
    #[serde(default)]
    pub checks: Vec<PrCheck>,
    #[serde(default)]
    pub mergeable: Option<String>,
    #[serde(default)]
    pub merge_state: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl PullRequestView {
    pub fn parse(value: &Value) -> Result<Self, String> {
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())
    }

    /// `#42 · OPEN · draft`, the line above the title.
    pub fn state_label(&self) -> String {
        let state = self.state.to_uppercase();
        if self.draft {
            format!("#{} · {state} · draft", self.number)
        } else {
            format!("#{} · {state}", self.number)
        }
    }

    /// `title → base` or an explicit empty copy.
    pub fn branches(&self) -> String {
        match (self.head.is_empty(), self.base.is_empty()) {
            (false, false) => format!("{} → {}", self.head, self.base),
            _ => "branches unavailable".to_string(),
        }
    }

    /// Checks are summarised by how many passed, failed or are still running.
    pub fn checks_label(&self) -> String {
        if self.checks.is_empty() {
            return "no checks".to_string();
        }
        let failed = self
            .checks
            .iter()
            .filter(|check| {
                matches!(
                    check.conclusion.as_str(),
                    "failure" | "timed_out" | "cancelled"
                )
            })
            .count();
        let running = self
            .checks
            .iter()
            .filter(|check| check.status != "COMPLETED")
            .count();
        if failed > 0 {
            format!("{} checks · {failed} failed", self.checks.len())
        } else if running > 0 {
            format!("{} checks · {running} running", self.checks.len())
        } else {
            format!("{} checks · all passed", self.checks.len())
        }
    }
}

/// The complete set of primary actions the panel may offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryAction {
    StageAll,
    Commit,
    Push,
    Pull,
    Sync,
    CreatePr,
    None,
}

impl PrimaryAction {
    pub fn label(self) -> &'static str {
        match self {
            PrimaryAction::StageAll => "Stage All",
            PrimaryAction::Commit => "Commit",
            PrimaryAction::Push => "Push",
            PrimaryAction::Pull => "Pull",
            PrimaryAction::Sync => "Sync",
            PrimaryAction::CreatePr => "Create PR",
            PrimaryAction::None => "",
        }
    }
}

/// Panel state: the parsed status plus the locally held commit draft.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceControlState {
    pub status: SourceControlStatus,
    pub message: String,
}

impl SourceControlState {
    pub fn from_status(status: SourceControlStatus) -> Self {
        Self {
            status,
            message: String::new(),
        }
    }

    pub fn with_message(mut self, message: &str) -> Self {
        self.message = message.to_string();
        self
    }
}

/// Pure decision: the one primary action for this state. Unavailable status,
/// an absent upstream, or unreported tracking counts never produce CreatePr.
pub fn primary_action(state: &SourceControlState) -> PrimaryAction {
    let status = &state.status;
    if !status.has_repository() || status.unavailable.is_some() {
        return PrimaryAction::None;
    }
    if status
        .entries
        .iter()
        .any(|entry| entry.area != SourceControlArea::Staged)
    {
        return PrimaryAction::StageAll;
    }
    if !status.entries.is_empty() {
        return if state.message.trim().is_empty() {
            PrimaryAction::None
        } else {
            PrimaryAction::Commit
        };
    }
    let (Some(_upstream), Some(ahead), Some(behind)) =
        (status.upstream.as_deref(), status.ahead, status.behind)
    else {
        return PrimaryAction::None;
    };
    match (ahead > 0, behind > 0) {
        (true, true) => PrimaryAction::Sync,
        (false, true) => PrimaryAction::Pull,
        (true, false) => PrimaryAction::Push,
        (false, false) => PrimaryAction::CreatePr,
    }
}

/// Outcome passed to [`draft_after_action`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionResult {
    Failed,
    Succeeded,
}

/// The Message draft after an action finished: byte-for-byte unchanged when the
/// action failed, cleared when it succeeded so the next commit starts empty.
pub fn draft_after_action(draft: &str, result: ActionResult) -> &str {
    match result {
        ActionResult::Failed => draft,
        ActionResult::Succeeded => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_entities::RepoDiffStatus;
    use serde_json::{json, Value};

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

    fn status_payload(
        entries: Value,
        upstream: Value,
        ahead: Value,
        behind: Value,
        unavailable: Value,
    ) -> Value {
        json!({
            "repository": {
                "root": "/repo",
                "branch": "main",
                "head": "abc123",
                "detached": false,
                "unborn": false,
            },
            "entries": entries,
            "upstream": upstream,
            "ahead": ahead,
            "behind": behind,
            "total": 0,
            "truncated": false,
            "unavailable": unavailable,
            "limits": {
                "max_files": 2000,
                "max_list_bytes": 1048576,
                "max_patch_bytes": 262144,
            },
        })
    }

    fn parse(payload: &Value) -> SourceControlStatus {
        SourceControlStatus::parse(payload).expect("payload parses")
    }

    fn qa(name: &str, state: &SourceControlState, status: &SourceControlStatus) {
        println!(
            "QA {name}: action={:?} entries={} upstream={:?} ahead={:?} behind={:?} unavailable={:?}",
            primary_action(state),
            status.entries.len(),
            status.upstream,
            status.ahead,
            status.behind,
            status.unavailable_copy(),
        );
    }

    #[::core::prelude::v1::test]
    fn primary_action_dirty_unstaged_selects_stage_all() {
        let payload = status_payload(
            json!([entry("src/a.rs", "unstaged", "M", json!(3), json!(1))]),
            json!("origin/main"),
            json!(0),
            json!(0),
            Value::Null,
        );
        let status = parse(&payload);
        let state = SourceControlState::from_status(status.clone());
        assert_eq!(status.entries[0].status, RepoDiffStatus::Modified);
        assert_eq!(status.entries[0].area, SourceControlArea::Unstaged);
        assert_eq!(count_label(&status.entries[0]), "+3 -1");
        qa("dirty-unstaged", &state, &status);
        assert_eq!(primary_action(&state), PrimaryAction::StageAll);
    }

    #[::core::prelude::v1::test]
    fn primary_action_all_staged_with_message_selects_commit() {
        let payload = status_payload(
            json!([
                entry("src/a.rs", "staged", "M", json!(3), json!(1)),
                entry("src/b.rs", "staged", "A", json!(5), json!(0)),
            ]),
            json!("origin/main"),
            json!(0),
            json!(0),
            Value::Null,
        );
        let status = parse(&payload);
        let state = SourceControlState::from_status(status.clone()).with_message("fix parsing");
        assert!(status
            .entries
            .iter()
            .all(|e| e.area == SourceControlArea::Staged));
        assert_eq!(status.entries[1].status, RepoDiffStatus::Added);
        assert_eq!(count_label(&status.entries[1]), "+5 -0");
        qa("all-staged-with-message", &state, &status);
        assert_eq!(primary_action(&state), PrimaryAction::Commit);
    }

    #[::core::prelude::v1::test]
    fn primary_action_clean_behind_selects_pull() {
        let payload = status_payload(
            json!([]),
            json!("origin/main"),
            json!(0),
            json!(2),
            Value::Null,
        );
        let status = parse(&payload);
        let state = SourceControlState::from_status(status.clone());
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!(status.behind, Some(2));
        qa("clean-behind", &state, &status);
        assert_eq!(primary_action(&state), PrimaryAction::Pull);
    }

    #[::core::prelude::v1::test]
    fn primary_action_clean_ahead_selects_push() {
        let payload = status_payload(
            json!([]),
            json!("origin/main"),
            json!(3),
            json!(0),
            Value::Null,
        );
        let status = parse(&payload);
        let state = SourceControlState::from_status(status.clone());
        assert_eq!(status.ahead, Some(3));
        qa("clean-ahead", &state, &status);
        assert_eq!(primary_action(&state), PrimaryAction::Push);
    }

    #[::core::prelude::v1::test]
    fn primary_action_clean_ahead_and_behind_selects_sync() {
        let payload = status_payload(
            json!([]),
            json!("origin/main"),
            json!(3),
            json!(2),
            Value::Null,
        );
        let status = parse(&payload);
        let state = SourceControlState::from_status(status.clone());
        assert_eq!((status.ahead, status.behind), (Some(3), Some(2)));
        qa("clean-ahead-and-behind", &state, &status);
        assert_eq!(primary_action(&state), PrimaryAction::Sync);
    }

    #[::core::prelude::v1::test]
    fn primary_action_clean_synced_selects_create_pr() {
        let payload = status_payload(
            json!([]),
            json!("origin/main"),
            json!(0),
            json!(0),
            Value::Null,
        );
        let status = parse(&payload);
        let state = SourceControlState::from_status(status.clone());
        assert_eq!(status.unavailable_copy(), None);
        qa("clean-synced", &state, &status);
        assert_eq!(primary_action(&state), PrimaryAction::CreatePr);
    }

    #[::core::prelude::v1::test]
    fn primary_action_missing_upstream_selects_none_with_unavailable_copy() {
        let payload = status_payload(
            json!([]),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
        );
        let status = parse(&payload);
        let state = SourceControlState::from_status(status.clone());
        assert_eq!(status.upstream, None);
        assert_eq!(status.unavailable_copy(), Some("No upstream configured"));
        qa("missing-upstream", &state, &status);
        assert_eq!(primary_action(&state), PrimaryAction::None);
    }

    #[::core::prelude::v1::test]
    fn no_repository_is_unavailable_without_a_guessed_pr() {
        let payload = status_payload(
            json!([]),
            Value::Null,
            Value::Null,
            Value::Null,
            json!("git status failed: not a git repository"),
        );
        let status = parse(&payload);
        let state = SourceControlState::from_status(status.clone());
        assert!(!status.has_repository());
        assert_eq!(
            status.unavailable_copy(),
            Some("git status failed: not a git repository")
        );
        assert_eq!(primary_action(&state), PrimaryAction::None);
    }

    #[::core::prelude::v1::test]
    fn unknown_extra_field_still_parses() {
        let mut payload = status_payload(
            json!([]),
            json!("origin/main"),
            json!(0),
            json!(0),
            Value::Null,
        );
        payload["protocol_extension"] = json!({"future": [1, 2, 3]});
        let status = parse(&payload);
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!(
            primary_action(&SourceControlState::from_status(status)),
            PrimaryAction::CreatePr
        );
    }

    #[::core::prelude::v1::test]
    fn unknown_status_letter_maps_to_unknown_mark() {
        let payload = status_payload(
            json!([entry("src/z.rs", "unstaged", "Z", Value::Null, Value::Null)]),
            json!("origin/main"),
            json!(0),
            json!(0),
            Value::Null,
        );
        let status = parse(&payload);
        assert_eq!(status.entries[0].status, RepoDiffStatus::Unknown);
        assert_eq!(
            status.entries[0].status.mark(),
            RepoDiffStatus::Unknown.mark()
        );
        assert_eq!(count_label(&status.entries[0]), "no counts");
    }

    #[::core::prelude::v1::test]
    fn status_letters_keep_their_git_letters_and_theme_colors() {
        let theme = crate::theme::Theme::dark();
        for (letter, expected_mark) in [
            ('A', "A"),
            ('D', "D"),
            ('M', "M"),
            ('R', "R"),
            ('C', "C"),
            ('T', "T"),
            ('U', "U"),
            ('?', "?"),
        ] {
            let status = status_from_letter(letter);
            assert_eq!(
                status.mark(),
                expected_mark,
                "the wire letter {letter} keeps its mark"
            );
        }
        assert_eq!(
            RepoDiffStatus::Added.mark_color(&theme),
            theme.text_primary(),
            "added reads with the neutral new-content ink"
        );
        assert_eq!(
            RepoDiffStatus::Deleted.mark_color(&theme),
            theme.text_faint,
            "deleted reads with the neutral removed-content ink"
        );
        assert_eq!(
            RepoDiffStatus::Unmerged.mark_color(&theme),
            theme.text_primary(),
            "unmerged reads with the neutral attention ink, not a state color"
        );
        assert_eq!(
            RepoDiffStatus::Modified.mark_color(&theme),
            theme.token_text_muted(),
            "modified reads with the neutral changed-content ink"
        );
    }

    #[::core::prelude::v1::test]
    fn count_label_formats_counts_binary_and_missing() {
        let counted = entry("a", "staged", "M", json!(12), json!(4));
        let counted: SourceControlEntry = serde_json::from_value(counted).expect("entry");
        assert_eq!(count_label(&counted), "+12 -4");

        let mut binary = entry("b", "unstaged", "M", Value::Null, Value::Null);
        binary["binary"] = json!(true);
        let binary: SourceControlEntry = serde_json::from_value(binary).expect("entry");
        assert_eq!(count_label(&binary), "binary");

        let untracked = entry("c", "untracked", "?", json!(7), json!(0));
        let untracked: SourceControlEntry = serde_json::from_value(untracked).expect("entry");
        assert_eq!(count_label(&untracked), "+7 -0");

        // An untracked file with no reported counts never borrows the avoided
        // status synonym "new file"; it names the missing counts plainly.
        let uncounted = entry("d", "untracked", "?", Value::Null, Value::Null);
        let uncounted: SourceControlEntry = serde_json::from_value(uncounted).expect("entry");
        assert_eq!(count_label(&uncounted), "no counts");
    }

    #[::core::prelude::v1::test]
    fn unknown_area_is_explicit_not_a_guess() {
        let payload = status_payload(
            json!([entry("a", "future-area", "M", json!(1), json!(0))]),
            json!("origin/main"),
            json!(0),
            json!(0),
            Value::Null,
        );
        let status = parse(&payload);
        assert_eq!(status.entries[0].area, SourceControlArea::Unknown);
        assert_eq!(status.entries[0].area.as_str(), "unknown");
        assert_eq!(
            primary_action(&SourceControlState::from_status(status)),
            PrimaryAction::StageAll
        );
    }

    #[::core::prelude::v1::test]
    fn message_survives_failed_action_bytes_unchanged() {
        let draft = "fix parsing";
        assert_eq!(draft_after_action(draft, ActionResult::Failed), draft);
        assert_eq!(draft_after_action(draft, ActionResult::Succeeded), "");
    }

    #[::core::prelude::v1::test]
    fn primary_action_labels_are_plain_language() {
        assert_eq!(PrimaryAction::StageAll.label(), "Stage All");
        assert_eq!(PrimaryAction::Commit.label(), "Commit");
        assert_eq!(PrimaryAction::Push.label(), "Push");
        assert_eq!(PrimaryAction::Pull.label(), "Pull");
        assert_eq!(PrimaryAction::Sync.label(), "Sync");
        assert_eq!(PrimaryAction::CreatePr.label(), "Create PR");
        assert_eq!(PrimaryAction::None.label(), "");
    }
}
