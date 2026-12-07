//! Read-only source-control status for the Changes view.
//!
//! `status` answers one question — what is changed right now — from `git status --porcelain=v1
//! -z --branch --untracked-files=all`. Repository identity comes from [`super::diff::repository`],
//! so the branch and HEAD fields are the same ones the diff routes report. Nothing here writes to
//! the repository: every git invocation is a read, and the parser works on bytes already captured.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{json, Value};

use crate::engine::diff::repository;
use crate::process::silent_command;

/// The largest number of entries the list hands over. Beyond this the answer is truncated.
const MAX_FILES: usize = 2000;
/// The largest porcelain byte stream the list hands over.
const MAX_LIST_BYTES: usize = 1_048_576;
/// The patch cap echoed from the diff routes, so clients see one set of limits everywhere.
const MAX_PATCH_BYTES: usize = 262_144;

/// One changed path. `status` is git's own letter, `area` is which side of the index changed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    path: String,
    old_path: Option<String>,
    status: char,
    area: &'static str,
}

/// The parsed branch header and the porcelain entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Porcelain {
    upstream: Option<String>,
    ahead: Option<u32>,
    behind: Option<u32>,
    byte_len: usize,
    entries: Vec<Entry>,
}

/// Line counts for one entry. `None` means git did not report a number (binary or unreadable).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Counts {
    added: Option<u32>,
    deleted: Option<u32>,
    binary: bool,
}

fn git_bytes(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = silent_command("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("git is not available: {error}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            format!("git {} failed: {stderr}", args.join(" "))
        })
    }
}

fn git_text(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let bytes = git_bytes(cwd, args)?;
    String::from_utf8(bytes)
        .map_err(|error| format!("git {} printed invalid UTF-8: {error}", args.join(" ")))
}

/// `## main...origin/main [ahead 1, behind 2]` -> upstream and the two counts.
/// A synced branch prints no bracket (`## main...origin/main`), so a tracked
/// branch without counts is zero ahead and zero behind, not unknown. A detached
/// or unborn header has no `...`, and a `[gone]` upstream has no counts, so
/// their counts stay null rather than guessing zero.
fn parse_branch(header: &str) -> (Option<String>, Option<u32>, Option<u32>) {
    let tracking = header.split_once("...").map(|(_, rest)| rest);
    let upstream = tracking.map(|rest| {
        rest.split_once(" [")
            .map(|(name, _)| name)
            .unwrap_or(rest)
            .to_string()
    });
    let mut ahead = None;
    let mut behind = None;
    match header.split_once(" [") {
        Some((_, counts)) => {
            for part in counts.trim_end_matches(']').split(", ") {
                if let Some(value) = part.strip_prefix("ahead ") {
                    ahead = value.parse().ok();
                } else if let Some(value) = part.strip_prefix("behind ") {
                    behind = value.parse().ok();
                }
            }
        }
        None if tracking.is_some() => {
            ahead = Some(0);
            behind = Some(0);
        }
        None => {}
    }
    (upstream, ahead, behind)
}

/// Parse the NUL-separated porcelain stream. Any field that does not match git's
/// documented shape is an error: an empty-but-OK list would be a false success.
fn parse_porcelain(bytes: &[u8]) -> Result<Porcelain, String> {
    let text =
        std::str::from_utf8(bytes).map_err(|error| format!("porcelain is not UTF-8: {error}"))?;
    let mut fields = text.split('\0');
    let header = fields
        .next()
        .ok_or_else(|| "porcelain has no branch header".to_string())?;
    let header = header
        .strip_prefix("## ")
        .ok_or_else(|| format!("porcelain has no branch header: {header:?}"))?;
    let (upstream, ahead, behind) = parse_branch(header);

    let mut entries = Vec::new();
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        let raw = field.as_bytes();
        if raw.len() < 4 || raw[2] != b' ' {
            return Err(format!("malformed porcelain entry: {field:?}"));
        }
        let x = raw[0] as char;
        let y = raw[1] as char;
        let path = &field[3..];
        if path.is_empty() {
            return Err(format!("porcelain entry has no path: {field:?}"));
        }
        for code in [x, y] {
            if !matches!(
                code,
                ' ' | 'M' | 'A' | 'D' | 'R' | 'C' | 'U' | 'T' | '?' | '!'
            ) {
                return Err(format!("unknown porcelain status {code:?} in {field:?}"));
            }
        }
        if x == '!' && y == '!' {
            continue;
        }
        // With -z a rename or copy carries the old path in the field after the entry.
        let old_path = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            let old = fields
                .next()
                .ok_or_else(|| format!("rename {field:?} has no old path"))?;
            if old.is_empty() {
                return Err(format!("rename {field:?} has an empty old path"));
            }
            Some(old.to_string())
        } else {
            None
        };
        if x == '?' && y == '?' {
            entries.push(Entry {
                path: path.to_string(),
                old_path,
                status: '?',
                area: "untracked",
            });
            continue;
        }
        if !matches!(x, ' ' | '?' | '!') {
            entries.push(Entry {
                path: path.to_string(),
                old_path: old_path.clone(),
                status: x,
                area: "staged",
            });
        }
        if !matches!(y, ' ' | '?' | '!') {
            entries.push(Entry {
                path: path.to_string(),
                old_path,
                status: y,
                area: "unstaged",
            });
        }
    }
    Ok(Porcelain {
        upstream,
        ahead,
        behind,
        byte_len: bytes.len(),
        entries,
    })
}

/// `git diff --numstat -z` keyed by path. With `-z` git prints a rename or copy
/// as `added\tdeleted\t\0old\0new\0`, so the new path — the one porcelain also
/// names — is keyed directly and no brace-compressed `old => new` spelling (which
/// `-z` avoids for nested renames) has to be undone.
fn numstat_map(cwd: &Path, args: &[&str]) -> HashMap<String, Counts> {
    let Ok(text) = git_text(cwd, args) else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    let mut fields = text.split('\0');
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        let mut parts = field.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let counts = Counts {
            added: added.parse().ok(),
            deleted: deleted.parse().ok(),
            binary: added == "-" || deleted == "-",
        };
        if path.is_empty() {
            // A rename or copy: the next two fields are the old and the new path.
            let _old = fields.next();
            if let Some(new) = fields.next() {
                map.insert(new.to_string(), counts);
            }
        } else {
            map.insert(path.to_string(), counts);
        }
    }
    map
}

/// An untracked file has no diff against HEAD, so its added lines are counted
/// from the file itself. A NUL byte marks it binary and leaves the count null.
fn untracked_counts(root: &Path, entry: &Entry) -> Counts {
    let Ok(bytes) = std::fs::read(root.join(&entry.path)) else {
        return Counts::default();
    };
    if bytes.len() > MAX_LIST_BYTES {
        return Counts::default();
    }
    let binary = bytes.contains(&0);
    let added = if binary {
        None
    } else if bytes.is_empty() {
        Some(0)
    } else {
        let mut lines = bytes.iter().filter(|&&byte| byte == b'\n').count() as u32;
        if bytes.last() != Some(&b'\n') {
            lines += 1;
        }
        Some(lines)
    };
    Counts {
        added,
        deleted: Some(0),
        binary,
    }
}

/// Turn a parse result into the wire shape. A parse error becomes `unavailable`
/// with no entries, never an empty list that looks like a clean repository.
fn status_payload(
    repository: Value,
    parsed: Result<Porcelain, String>,
    counts: &HashMap<(String, String), Counts>,
) -> Value {
    let mut unavailable = Value::Null;
    let mut porcelain = None;
    match parsed {
        Ok(value) => porcelain = Some(value),
        Err(reason) => unavailable = json!(reason),
    }
    let mut upstream = Value::Null;
    let mut ahead = Value::Null;
    let mut behind = Value::Null;
    let mut total = 0usize;
    let mut truncated = false;
    let mut entries = Vec::new();
    if let Some(parsed) = porcelain {
        upstream = parsed.upstream.map(Value::String).unwrap_or(Value::Null);
        ahead = parsed
            .ahead
            .map(|value| json!(value))
            .unwrap_or(Value::Null);
        behind = parsed
            .behind
            .map(|value| json!(value))
            .unwrap_or(Value::Null);
        total = parsed.entries.len();
        truncated = total > MAX_FILES || parsed.byte_len > MAX_LIST_BYTES;
        for entry in parsed.entries.into_iter().take(MAX_FILES) {
            let count = counts
                .get(&(entry.area.to_string(), entry.path.clone()))
                .cloned();
            let added = count.as_ref().and_then(|count| count.added);
            let deleted = count.as_ref().and_then(|count| count.deleted);
            let binary = count.as_ref().is_some_and(|count| count.binary);
            entries.push(json!({
                "path": entry.path,
                "old_path": entry.old_path,
                "status": entry.status.to_string(),
                "area": entry.area,
                "added": added,
                "deleted": deleted,
                "binary": if binary { json!(true) } else { Value::Null },
            }));
        }
    }
    json!({
        "repository": repository,
        "entries": entries,
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
        "total": total,
        "truncated": truncated,
        "unavailable": unavailable,
        "limits": {
            "max_files": MAX_FILES,
            "max_list_bytes": MAX_LIST_BYTES,
            "max_patch_bytes": MAX_PATCH_BYTES,
        },
    })
}

/// The newest commits a history view lists.
pub const MAX_COMMITS: usize = 100;

/// The working tree's source-control state. Every git call is a read; the
/// repository is never staged, committed, or otherwise changed.
pub fn status(cwd: &Path) -> Value {
    let repository = repository(cwd);
    let root = repository["root"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd.to_path_buf());
    let bytes = match git_bytes(
        cwd,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--untracked-files=all",
        ],
    ) {
        Ok(bytes) => bytes,
        Err(reason) => return status_payload(repository, Err(reason), &HashMap::new()),
    };
    let parsed = parse_porcelain(&bytes);
    let mut counts = HashMap::new();
    if let Ok(ref porcelain) = parsed {
        let staged = numstat_map(cwd, &["diff", "--cached", "--numstat", "-z"]);
        let unstaged = numstat_map(cwd, &["diff", "--numstat", "-z"]);
        for entry in &porcelain.entries {
            let count = match entry.area {
                "staged" => staged.get(&entry.path).cloned(),
                "unstaged" => unstaged.get(&entry.path).cloned(),
                _ => Some(untracked_counts(&root, entry)),
            };
            if let Some(count) = count {
                counts.insert((entry.area.to_string(), entry.path.clone()), count);
            }
        }
    }
    status_payload(repository, parsed, &counts)
}

/// Parses `git log --pretty` lines into commit objects, newest first.
fn parse_log(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\u{1f}');
            let sha = fields.next()?.trim();
            let short = fields.next()?;
            let author = fields.next()?;
            let date = fields.next()?;
            let subject = fields.next().unwrap_or("");
            if sha.is_empty() {
                return None;
            }
            Some(json!({
                "sha": sha,
                "short": short,
                "author": author,
                "date": date,
                "subject": subject,
            }))
        })
        .collect()
}

fn log_args(limit: usize, range: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "log".to_string(),
        format!("--max-count={limit}"),
        "--pretty=format:%H\u{1f}%h\u{1f}%an\u{1f}%aI\u{1f}%s".to_string(),
        "--no-color".to_string(),
    ];
    if let Some(range) = range {
        args.push(range.to_string());
    }
    args
}

/// The newest local commits, newest first. A read: `git log` changes nothing.
pub fn history(cwd: &Path, limit: usize) -> Value {
    let repository = repository(cwd);
    let requested = limit.clamp(1, MAX_COMMITS);
    let args = log_args(requested, None);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let text = match git_text(cwd, &args) {
        Ok(text) => text,
        Err(reason) => {
            return json!({
                "repository": repository,
                "commits": [],
                "total": 0,
                "truncated": false,
                "unavailable": reason,
                "limits": { "max_commits": MAX_COMMITS },
            });
        }
    };
    let commits = parse_log(&text);
    let total = git_text(cwd, &["rev-list", "--count", "HEAD"])
        .ok()
        .and_then(|count| count.trim().parse::<usize>().ok())
        .unwrap_or(commits.len());
    json!({
        "repository": repository,
        "commits": commits,
        "total": total,
        "truncated": total > commits.len(),
        "unavailable": Value::Null,
        "limits": { "max_commits": MAX_COMMITS },
    })
}

/// The current branch measured against a base branch: how far apart the two are,
/// the merge base they share, and the commits this branch added.
///
/// The base is the caller's choice, then the branch's upstream, then `origin/HEAD`.
/// A read: `merge-base` and `rev-list` change nothing.
pub fn compare(cwd: &Path, base: Option<&str>) -> Value {
    let repository = repository(cwd);
    let head_name = repository["branch"].as_str().unwrap_or("HEAD").to_string();
    let head_sha = repository["head"].clone();
    let explicit = base.map(str::trim).filter(|base| !base.is_empty());
    let base_name = explicit
        .map(str::to_string)
        .or_else(|| git_text(cwd, &["rev-parse", "--abbrev-ref", "@{upstream}"]).ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            git_text(
                cwd,
                &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
            )
            .ok()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
        });
    let Some(base_name) = base_name else {
        return json!({
            "repository": repository,
            "base": Value::Null,
            "base_sha": Value::Null,
            "merge_base": Value::Null,
            "head": head_name,
            "head_sha": head_sha,
            "ahead": Value::Null,
            "behind": Value::Null,
            "commits": [],
            "total": 0,
            "truncated": false,
            "unavailable": "No base branch. Name one, or set an upstream.",
            "limits": { "max_commits": MAX_COMMITS },
        });
    };

    let fail = |reason: String| {
        json!({
            "repository": repository.clone(),
            "base": base_name.clone(),
            "base_sha": Value::Null,
            "merge_base": Value::Null,
            "head": head_name.clone(),
            "head_sha": head_sha.clone(),
            "ahead": Value::Null,
            "behind": Value::Null,
            "commits": [],
            "total": 0,
            "truncated": false,
            "unavailable": reason,
            "limits": { "max_commits": MAX_COMMITS },
        })
    };

    let base_sha = match git_text(
        cwd,
        &["rev-parse", "--verify", &format!("{base_name}^{{commit}}")],
    ) {
        Ok(sha) => sha.trim().to_string(),
        Err(reason) => return fail(reason),
    };
    let merge_base = match git_text(cwd, &["merge-base", &base_sha, "HEAD"]) {
        Ok(sha) => sha.trim().to_string(),
        Err(reason) => return fail(reason),
    };
    let counts = match git_text(
        cwd,
        &[
            "rev-list",
            "--left-right",
            "--count",
            &format!("{base_sha}...HEAD"),
        ],
    ) {
        Ok(counts) => counts,
        Err(reason) => return fail(reason),
    };
    let mut sides = counts.split_whitespace();
    let behind = sides.next().and_then(|value| value.parse::<usize>().ok());
    let ahead = sides.next().and_then(|value| value.parse::<usize>().ok());
    let range = format!("{merge_base}..HEAD");
    let args = log_args(MAX_COMMITS, Some(&range));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let commits = git_text(cwd, &args)
        .map(|text| parse_log(&text))
        .unwrap_or_default();
    json!({
        "repository": repository,
        "base": base_name,
        "base_sha": base_sha,
        "merge_base": merge_base,
        "head": head_name,
        "head_sha": head_sha,
        "ahead": ahead,
        "behind": behind,
        "commits": commits,
        "total": ahead.unwrap_or(0),
        "truncated": ahead.is_some_and(|ahead| ahead > commits.len()),
        "unavailable": Value::Null,
        "limits": { "max_commits": MAX_COMMITS },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    struct TempRepo {
        path: PathBuf,
    }

    impl TempRepo {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("orion-sc-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).expect("repo dir");
            let repo = TempRepo { path };
            repo.git(&["init", "-q"]);
            repo.git(&["config", "user.email", "test@example.com"]);
            repo.git(&["config", "user.name", "Test"]);
            for name in ["a.txt", "b.txt", "d.txt"] {
                std::fs::write(repo.path.join(name), "one\n").expect("seed");
            }
            std::fs::write(repo.path.join("bin.dat"), [0u8, 1, 2]).expect("seed binary");
            repo.git(&["add", "."]);
            repo.git(&["commit", "-q", "-m", "seed"]);
            repo
        }

        fn git(&self, args: &[&str]) {
            let output = Command::new("git")
                .args(args)
                .current_dir(&self.path)
                .output()
                .expect("git runs");
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        fn write(&self, name: &str, contents: &str) {
            std::fs::write(self.path.join(name), contents).expect("write");
        }

        fn porcelain(&self) -> Vec<u8> {
            Command::new("git")
                .args([
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--branch",
                    "--untracked-files=all",
                ])
                .current_dir(&self.path)
                .output()
                .expect("git runs")
                .stdout
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn entry<'a>(value: &'a Value, path: &str, area: &str) -> &'a Value {
        value["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .find(|item| item["path"] == json!(path) && item["area"] == json!(area))
            .unwrap_or_else(|| panic!("entry {path}/{area} missing in {value}"))
    }

    #[test]
    fn status_reads_staged_unstaged_untracked_and_rename() {
        let repo = TempRepo::new();
        repo.write("a.txt", "one\ntwo\n");
        repo.git(&["add", "a.txt"]);
        repo.write("b.txt", "one\nthree\n");
        repo.write("c.txt", "new\n");
        repo.git(&["mv", "d.txt", "e.txt"]);

        let value = status(&repo.path);
        println!("QA real-repo status: {value}");
        assert_eq!(
            value["unavailable"],
            Value::Null,
            "status is available: {value}"
        );
        assert_eq!(value["truncated"], json!(false));
        assert_eq!(value["total"], json!(4));
        assert_eq!(value["entries"].as_array().expect("entries").len(), 4);
        assert!(
            value["repository"]["branch"].is_string(),
            "branch identity reused: {value}"
        );
        assert!(
            value["repository"]["head"].is_string(),
            "head identity reused: {value}"
        );
        assert_eq!(value["limits"]["max_files"], json!(2000));
        assert_eq!(value["limits"]["max_list_bytes"], json!(1048576));
        assert_eq!(value["limits"]["max_patch_bytes"], json!(262144));

        let staged = entry(&value, "a.txt", "staged");
        assert_eq!(staged["status"], json!("M"));
        assert_eq!(staged["added"], json!(1));
        assert_eq!(staged["deleted"], json!(0));

        let unstaged = entry(&value, "b.txt", "unstaged");
        assert_eq!(unstaged["status"], json!("M"));
        assert_eq!(unstaged["added"], json!(1));

        let untracked = entry(&value, "c.txt", "untracked");
        assert_eq!(untracked["status"], json!("?"));
        assert_eq!(untracked["added"], json!(1));
        assert_eq!(untracked["deleted"], json!(0));

        let renamed = entry(&value, "e.txt", "staged");
        assert_eq!(renamed["status"], json!("R"));
        assert_eq!(renamed["old_path"], json!("d.txt"));
    }

    #[test]
    fn binary_change_is_flagged() {
        let repo = TempRepo::new();
        std::fs::write(repo.path.join("bin.dat"), [0u8, 1, 2, 3]).expect("binary edit");

        let value = status(&repo.path);
        let changed = entry(&value, "bin.dat", "unstaged");
        assert_eq!(changed["status"], json!("M"));
        assert_eq!(changed["binary"], json!(true));
        assert_eq!(changed["added"], Value::Null);
    }

    #[test]
    fn nested_rename_counts_are_keyed_by_new_path() {
        let repo = TempRepo::new();
        std::fs::create_dir_all(repo.path.join("src")).expect("src dir");
        repo.write("src/old.rs", "line\n");
        repo.git(&["add", "src/old.rs"]);
        repo.git(&["commit", "-q", "-m", "nested seed"]);
        repo.git(&["mv", "src/old.rs", "src/new.rs"]);

        let value = status(&repo.path);
        println!("QA nested-rename status: {value}");
        let renamed = entry(&value, "src/new.rs", "staged");
        assert_eq!(renamed["status"], json!("R"));
        assert_eq!(renamed["old_path"], json!("src/old.rs"));
        assert_eq!(renamed["added"], json!(0));
        assert_eq!(renamed["deleted"], json!(0));
    }

    #[test]
    fn conflict_letter_is_preserved() {
        let parsed = parse_porcelain(b"## main\0UU conflict.txt\0\0").expect("parse");
        let value = status_payload(json!({}), Ok(parsed), &HashMap::new());
        let entries = value["entries"].as_array().expect("entries");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["status"], json!("U"));
        assert_eq!(entries[0]["area"], json!("staged"));
        assert_eq!(entries[1]["status"], json!("U"));
        assert_eq!(entries[1]["area"], json!("unstaged"));
    }

    #[test]
    fn corrupt_porcelain_is_unavailable_not_an_empty_ok_list() {
        let parsed = parse_porcelain(b"this is not porcelain\0");
        assert!(parsed.is_err(), "corrupt bytes are rejected");
        let value = status_payload(json!({ "root": "/r" }), parsed, &HashMap::new());
        println!("QA corrupt-porcelain status: {value}");
        assert!(
            value["unavailable"].is_string(),
            "unavailable names the parse error: {value}"
        );
        assert_eq!(value["entries"].as_array().expect("entries").len(), 0);
        assert_eq!(value["total"], json!(0));
        assert_eq!(value["truncated"], json!(false));
    }

    #[test]
    fn non_repository_cwd_is_unavailable() {
        let dir = std::env::temp_dir().join(format!("orion-sc-norepo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let value = status(&dir);
        assert!(
            value["unavailable"].is_string(),
            "outside a repo is unavailable: {value}"
        );
        assert_eq!(value["entries"].as_array().expect("entries").len(), 0);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn more_than_two_thousand_entries_are_truncated() {
        let mut bytes = b"## main\0".to_vec();
        for index in 0..2001 {
            bytes.extend_from_slice(format!("M  file{index:04}.txt\0").as_bytes());
        }
        let parsed = parse_porcelain(&bytes).expect("parse");
        let value = status_payload(json!({}), Ok(parsed), &HashMap::new());
        println!(
            "QA 2001-entry status: total={} truncated={} entries={}",
            value["total"],
            value["truncated"],
            value["entries"].as_array().expect("entries").len()
        );
        assert_eq!(value["total"], json!(2001));
        assert_eq!(value["truncated"], json!(true));
        assert_eq!(value["entries"].as_array().expect("entries").len(), 2000);
    }

    #[test]
    fn oversized_porcelain_bytes_are_truncated() {
        let mut bytes = b"## main\0M  ".to_vec();
        bytes.extend(std::iter::repeat_n(b'x', 1_048_577));
        bytes.push(0);
        let parsed = parse_porcelain(&bytes).expect("parse");
        let value = status_payload(json!({}), Ok(parsed), &HashMap::new());
        assert_eq!(value["truncated"], json!(true));
    }

    #[test]
    fn branch_tracking_counts_are_parsed() {
        let parsed =
            parse_porcelain(b"## main...origin/main [ahead 2, behind 3]\0").expect("parse");
        let value = status_payload(json!({}), Ok(parsed), &HashMap::new());
        println!("QA branch-tracking status: {value}");
        assert_eq!(value["upstream"], json!("origin/main"));
        assert_eq!(value["ahead"], json!(2));
        assert_eq!(value["behind"], json!(3));

        let plain = parse_porcelain(b"## main\0").expect("parse");
        let plain = status_payload(json!({}), Ok(plain), &HashMap::new());
        assert_eq!(plain["upstream"], Value::Null);
        assert_eq!(plain["ahead"], Value::Null);
        assert_eq!(plain["behind"], Value::Null);

        // A synced branch prints no bracket. That is zero ahead and zero behind,
        // not an unknown count, so the panel can offer Create PR on a real sync.
        let synced = parse_porcelain(b"## main...origin/main\0").expect("parse");
        let synced = status_payload(json!({}), Ok(synced), &HashMap::new());
        assert_eq!(synced["upstream"], json!("origin/main"));
        assert_eq!(synced["ahead"], json!(0));
        assert_eq!(synced["behind"], json!(0));
        println!("QA synced branch: {synced}");

        // A gone upstream has no counts to report; null stays null.
        let gone = parse_porcelain(b"## main...origin/main [gone]\0").expect("parse");
        let gone = status_payload(json!({}), Ok(gone), &HashMap::new());
        assert_eq!(gone["upstream"], json!("origin/main"));
        assert_eq!(gone["ahead"], Value::Null);
        assert_eq!(gone["behind"], Value::Null);
    }

    #[test]
    fn reading_status_does_not_mutate_the_repository() {
        let repo = TempRepo::new();
        repo.write("a.txt", "one\ntwo\n");
        let before = repo.porcelain();
        let value = status(&repo.path);
        assert_eq!(value["unavailable"], Value::Null);
        assert_eq!(before, repo.porcelain(), "status is read-only");
    }

    #[test]
    fn history_lists_newest_commits_first_and_caps_at_one_hundred() {
        let repo = TempRepo::new();
        repo.write("a.txt", "one\ntwo\n");
        repo.git(&["add", "a.txt"]);
        repo.git(&["commit", "-q", "-m", "second"]);

        let value = history(&repo.path, 10);
        println!("QA real-repo history: {value}");
        assert_eq!(value["unavailable"], Value::Null, "history is available");
        assert_eq!(value["total"], json!(2));
        assert_eq!(value["truncated"], json!(false));
        let commits = value["commits"].as_array().expect("commits");
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0]["subject"], json!("second"));
        assert_eq!(commits[1]["subject"], json!("seed"));
        assert!(
            commits[0]["sha"]
                .as_str()
                .is_some_and(|sha| sha.len() == 40),
            "full sha: {value}"
        );
        assert!(
            commits[0]["short"]
                .as_str()
                .is_some_and(|sha| sha.len() >= 7),
            "short sha: {value}"
        );
        assert_eq!(value["limits"]["max_commits"], json!(100));

        let limited = history(&repo.path, 1);
        assert_eq!(limited["total"], json!(2));
        assert_eq!(limited["truncated"], json!(true));
        assert_eq!(limited["commits"].as_array().expect("commits").len(), 1);

        let clamped = history(&repo.path, 10_000);
        assert_eq!(clamped["commits"].as_array().expect("commits").len(), 2);
    }

    #[test]
    fn compare_reports_both_sides_and_the_merge_base() {
        let repo = TempRepo::new();
        repo.git(&["branch", "-m", "main"]);
        repo.git(&["checkout", "-q", "-b", "feature"]);
        repo.write("a.txt", "one\nfeature\n");
        repo.git(&["add", "a.txt"]);
        repo.git(&["commit", "-q", "-m", "feature work"]);
        repo.git(&["checkout", "-q", "main"]);
        repo.write("b.txt", "one\nmain\n");
        repo.git(&["add", "b.txt"]);
        repo.git(&["commit", "-q", "-m", "main work"]);
        repo.git(&["checkout", "-q", "feature"]);

        let value = compare(&repo.path, Some("main"));
        println!("QA real-repo compare: {value}");
        assert_eq!(value["unavailable"], Value::Null, "compare is available");
        assert_eq!(value["base"], json!("main"));
        assert_eq!(value["head"], json!("feature"));
        assert_eq!(value["ahead"], json!(1));
        assert_eq!(value["behind"], json!(1));
        assert_eq!(value["total"], json!(1));
        let commits = value["commits"].as_array().expect("commits");
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0]["subject"], json!("feature work"));
        let merge_base = value["merge_base"].as_str().expect("merge base");
        let expected =
            git_text(&repo.path, &["merge-base", "main", "feature"]).expect("merge base sha");
        assert_eq!(merge_base, expected.trim());
        assert!(value["base_sha"].is_string());
        assert!(value["head_sha"].is_string());

        // No base and no upstream: an explanation, not an empty diff.
        let repo_without_upstream = TempRepo::new();
        let missing = compare(&repo_without_upstream.path, None);
        assert!(
            missing["unavailable"].is_string(),
            "no base is explained: {missing}"
        );
    }
}
