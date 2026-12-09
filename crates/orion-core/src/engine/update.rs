//! Manual, opt-in update check (Milestone 9).
//!
//! A user click in Settings POSTs here; exactly one background thread fetches
//! the latest GitHub release and caches the answer. `GET` only ever returns
//! the cache — it never touches the network. There is no automatic check, no
//! background daemon, and no download or self-replacement (see
//! `docs/adr/desktop-shell-ownership.md`): one outbound GET per explicit
//! click, nothing else ever leaves the machine for updates.
//!
//! The only thing the response body of GitHub's answer contributes is four
//! fields (`tag_name`, `prerelease`, `draft`, `html_url`); release notes are
//! discarded unread. Errors surfaced to the UI are fixed taxonomy strings
//! ([`ERROR_NETWORK`] and friends) — raw errors and URLs never leave this
//! module.

use std::cmp::Ordering;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

/// The repository whose latest release is checked.
///
/// This is the `git remote origin` slug (`https://github.com/noemarch/orion.git`).
/// The workspace `Cargo.toml` `repository` field still says `orion-ai/orion`
/// and is stale — do not "fix" this constant from it.
pub const GITHUB_REPO: &str = "noemarch/orion";

/// The most response body bytes a check will read. A release payload is a
/// few KiB of JSON; anything past this is not a release answer we trust.
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// Sanitized error taxonomy. These strings — and only these — may reach the
/// UI as an update-check failure reason.
pub const ERROR_NETWORK: &str = "network";
pub const ERROR_TIMEOUT: &str = "timeout";
pub const ERROR_RATE_LIMITED: &str = "rate_limited";
pub const ERROR_HTTP: &str = "http_error";
pub const ERROR_PARSE: &str = "parse";
pub const ERROR_NO_RELEASES: &str = "no_releases";

/// Whether `error` is one of the sanitized taxonomy strings.
pub fn is_known_error(error: &str) -> bool {
    matches!(
        error,
        ERROR_NETWORK
            | ERROR_TIMEOUT
            | ERROR_RATE_LIMITED
            | ERROR_HTTP
            | ERROR_PARSE
            | ERROR_NO_RELEASES
    )
}

/// The parsed, minimal slice of a GitHub "latest release" answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRelease {
    /// The release's `tag_name`, verbatim (usually `vX.Y.Z`).
    pub tag_name: String,
    /// Whether this release is newer than the running version and stable.
    pub update_available: bool,
    /// The release page URL, when GitHub sent a plausible `https://` one.
    pub release_url: Option<String>,
}

/// One completed check's cached answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateResult {
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    /// RFC 3339 seconds, UTC. On a failed check this keeps the last good
    /// check's stamp instead of pretending the failure was a fresh answer.
    pub checked_at: Option<String>,
    /// A taxonomy string from this module, never raw error text.
    pub error: Option<String>,
}

/// The cached check state behind the update routes: a single-flight flag
/// plus the last completed result.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UpdateState {
    pub pending: bool,
    pub result: Option<UpdateResult>,
}

impl UpdateState {
    /// Claims the single flight. Returns `false` when a check is already
    /// running, so a second click never starts a second fetch.
    pub fn begin(&mut self) -> bool {
        if self.pending {
            return false;
        }
        self.pending = true;
        true
    }

    /// Stores a finished check and frees the flight.
    ///
    /// A failed check keeps the last good answer's version, URL, and
    /// `checked_at` stamp, and always reports `update_available: false`:
    /// a network hiccup must not erase (or invent) what the last successful
    /// check learned.
    pub fn finish(&mut self, mut result: UpdateResult) {
        self.pending = false;
        if result.error.is_some() {
            result.update_available = false;
            if let Some(previous) = &self.result {
                if result.latest_version.is_none() {
                    result.latest_version = previous.latest_version.clone();
                }
                if result.release_url.is_none() {
                    result.release_url = previous.release_url.clone();
                }
                if previous.checked_at.is_some() {
                    result.checked_at = previous.checked_at.clone();
                }
            }
        }
        self.result = Some(result);
    }
}

/// Parses a dotted-numeric version (`v1.2.3`, `1.2`, `0.10.0`) into parts.
/// A leading `v` is stripped; every part must be non-empty ASCII digits
/// (leading zeros allowed). Anything else — suffixes, signs, blanks — is
/// unparseable.
pub fn parse_version(version: &str) -> Option<Vec<u64>> {
    let trimmed = version.trim();
    let stripped = trimmed.strip_prefix('v').unwrap_or(trimmed);
    if stripped.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for part in stripped.split('.') {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        parts.push(part.parse::<u64>().ok()?);
    }
    Some(parts)
}

/// Compares two parsed versions, zero-padding the shorter one, so
/// `1.2 == 1.2.0` and `0.10.0 > 0.9.0`.
pub fn compare_versions(left: &[u64], right: &[u64]) -> Ordering {
    let len = left.len().max(right.len());
    for index in 0..len {
        let ordering = left
            .get(index)
            .copied()
            .unwrap_or(0)
            .cmp(&right.get(index).copied().unwrap_or(0));
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

/// Whether `latest_tag` offers an update over `current`.
///
/// Prerelease and draft releases are never an update, whatever their tag
/// says. Returns `None` for an unparseable tag (or current version), which
/// the caller reports as a [`ERROR_PARSE`] failure.
pub fn update_available(
    current: &str,
    latest_tag: &str,
    prerelease: bool,
    draft: bool,
) -> Option<bool> {
    if prerelease || draft {
        return Some(false);
    }
    let current_parts = parse_version(current)?;
    let latest_parts = parse_version(latest_tag)?;
    Some(compare_versions(&latest_parts, &current_parts) == Ordering::Greater)
}

fn bool_field(release: &Value, name: &str) -> Result<bool, &'static str> {
    match release.get(name) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(ERROR_PARSE),
    }
}

/// Parses the four fields this check needs out of a GitHub release answer.
/// Everything else in the payload (notes, assets, author, …) is discarded.
///
/// `bytes` must already be size-capped by the caller.
pub fn parse_release(bytes: &[u8], current_version: &str) -> Result<ParsedRelease, &'static str> {
    let release: Value = serde_json::from_slice(bytes).map_err(|_| ERROR_PARSE)?;
    let tag_name = release
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .ok_or(ERROR_PARSE)?
        .to_string();
    let prerelease = bool_field(&release, "prerelease")?;
    let draft = bool_field(&release, "draft")?;
    let available =
        update_available(current_version, &tag_name, prerelease, draft).ok_or(ERROR_PARSE)?;
    // Only ever hand the UI an https URL on github.com; anything else the
    // payload claims is dropped rather than sanitized into shape.
    let release_url = release
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|url| url.starts_with("https://github.com/"))
        .map(str::to_string);
    Ok(ParsedRelease {
        tag_name,
        update_available: available,
        release_url,
    })
}

fn taxonomy_for_status(status: u16) -> &'static str {
    match status {
        200 => ERROR_PARSE, // unreachable in the fetch path; kept total
        403 | 429 => ERROR_RATE_LIMITED,
        404 => ERROR_NO_RELEASES,
        _ => ERROR_HTTP,
    }
}

/// The production fetcher: one unauthenticated GET of the latest release,
/// `reqwest` blocking + rustls (the same client shape as push delivery),
/// ~3s to connect and ~10s overall, body capped at [`MAX_RESPONSE_BYTES`].
///
/// No auth header, no query parameters, no identifiers — the request names
/// only the public repository slug. Failures map onto the taxonomy strings
/// above; the raw `reqwest` error is used only to pick the bucket and is
/// then dropped.
pub fn fetch_latest_release(current_version: &str) -> Result<ParsedRelease, &'static str> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        // GitHub's API refuses requests without a User-Agent. This names the
        // action, not a user or a machine: no identity rides along.
        .user_agent("orion-update-check")
        .build()
        .map_err(|_| ERROR_NETWORK)?;
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let response = client.get(&url).send().map_err(|error| {
        if error.is_timeout() {
            ERROR_TIMEOUT
        } else {
            ERROR_NETWORK
        }
    })?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(taxonomy_for_status(status));
    }
    let mut body = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut {
                ERROR_TIMEOUT
            } else {
                ERROR_NETWORK
            }
        })?;
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(ERROR_PARSE);
    }
    parse_release(&body, current_version)
}

/// The injectable fetch seam: production is [`fetch_latest_release`], tests
/// substitute a canned answer so no test ever touches the network.
pub type UpdateFetcher = Arc<dyn Fn(&str) -> Result<ParsedRelease, &'static str> + Send + Sync>;

/// The current UTC time as RFC 3339 seconds — the `checked_at` stamp shape.
pub fn now_rfc3339() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_json(tag: &str, prerelease: bool, draft: bool) -> Vec<u8> {
        serde_json::json!({
            "tag_name": tag,
            "prerelease": prerelease,
            "draft": draft,
            "html_url": "https://github.com/noemarch/orion/releases/tag/v9.9.9",
            "body": "release notes that must be discarded",
            "author": { "login": "someone" },
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn update_version_compare_pads_and_orders_numerically() {
        // Zero-padding: missing parts compare as zero.
        assert_eq!(compare_versions(&[1, 2], &[1, 2, 0]), Ordering::Equal);
        assert_eq!(compare_versions(&[1, 2, 1], &[1, 2]), Ordering::Greater);
        // Numeric, not lexical: 10 > 9 even though "10" < "9" as text.
        assert_eq!(
            update_available("0.9.0", "v0.10.0", false, false),
            Some(true)
        );
        assert_eq!(
            update_available("0.10.0", "v0.9.0", false, false),
            Some(false)
        );
        // Equal or older is never an update.
        assert_eq!(
            update_available("1.2.3", "v1.2.3", false, false),
            Some(false)
        );
        assert_eq!(update_available("1.2.3", "1.2", false, false), Some(false));
        assert_eq!(
            update_available("1.2.3", "v1.2.4", false, false),
            Some(true)
        );
    }

    #[test]
    fn update_version_parse_accepts_plain_dotted_numbers_only() {
        assert_eq!(parse_version("v1.2.3"), Some(vec![1, 2, 3]));
        assert_eq!(parse_version("0.10.0"), Some(vec![0, 10, 0]));
        assert_eq!(parse_version(" 1.02 "), Some(vec![1, 2]));
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("v"), None);
        assert_eq!(parse_version("1..2"), None);
        assert_eq!(parse_version("1.2.x"), None);
        assert_eq!(parse_version("1.2.3-rc1"), None);
        assert_eq!(parse_version("-1.2.3"), None);
        assert_eq!(parse_version("+1.2.3"), None);
    }

    #[test]
    fn update_prerelease_or_draft_is_never_available() {
        assert_eq!(
            update_available("1.0.0", "v2.0.0", true, false),
            Some(false)
        );
        assert_eq!(
            update_available("1.0.0", "v2.0.0", false, true),
            Some(false)
        );
        // Even a tag whose suffix a version parser would choke on: the
        // prerelease flag decides first, so this is "not available",
        // not a parse failure.
        assert_eq!(
            update_available("1.0.0", "v2.0.0-rc1", true, false),
            Some(false)
        );
    }

    #[test]
    fn update_unparseable_tag_is_a_parse_error() {
        assert_eq!(update_available("1.0.0", "latest", false, false), None);
        assert_eq!(
            parse_release(&release_json("latest", false, false), "1.0.0"),
            Err(ERROR_PARSE)
        );
        assert_eq!(parse_release(b"not json", "1.0.0"), Err(ERROR_PARSE));
        assert_eq!(
            parse_release(br#"{"prerelease":false}"#, "1.0.0"),
            Err(ERROR_PARSE),
            "a release answer without a tag_name cannot be checked"
        );
        assert_eq!(
            parse_release(br#"{"tag_name":"v2.0.0","prerelease":"yes"}"#, "1.0.0"),
            Err(ERROR_PARSE),
            "a non-boolean prerelease flag is a malformed answer"
        );
    }

    #[test]
    fn update_parse_release_keeps_only_the_four_fields() {
        let parsed = parse_release(&release_json("v2.0.0", false, false), "1.0.0")
            .expect("a well-formed stable release parses");
        assert_eq!(parsed.tag_name, "v2.0.0");
        assert!(parsed.update_available);
        assert_eq!(
            parsed.release_url.as_deref(),
            Some("https://github.com/noemarch/orion/releases/tag/v9.9.9")
        );

        let parsed = parse_release(&release_json("v0.9.0", false, false), "1.0.0")
            .expect("an older release parses");
        assert!(!parsed.update_available);

        // A non-github or non-https URL is dropped, never passed through.
        let foreign = br#"{"tag_name":"v2.0.0","html_url":"https://example.com/x"}"#;
        let parsed = parse_release(foreign, "1.0.0").expect("the release parses");
        assert_eq!(parsed.release_url, None);
    }

    #[test]
    fn update_status_taxonomy_maps_http_statuses() {
        assert_eq!(taxonomy_for_status(403), ERROR_RATE_LIMITED);
        assert_eq!(taxonomy_for_status(429), ERROR_RATE_LIMITED);
        assert_eq!(taxonomy_for_status(404), ERROR_NO_RELEASES);
        assert_eq!(taxonomy_for_status(500), ERROR_HTTP);
        assert_eq!(taxonomy_for_status(301), ERROR_HTTP);
        for known in [
            ERROR_NETWORK,
            ERROR_TIMEOUT,
            ERROR_RATE_LIMITED,
            ERROR_HTTP,
            ERROR_PARSE,
            ERROR_NO_RELEASES,
        ] {
            assert!(is_known_error(known), "{known} is in the taxonomy");
        }
        assert!(!is_known_error("connection reset by peer"));
    }

    #[test]
    fn update_state_single_flight_and_error_preserves_last_good() {
        let mut state = UpdateState::default();
        assert!(state.begin(), "the first claim starts the flight");
        assert!(!state.begin(), "a second claim while pending is refused");

        state.finish(UpdateResult {
            latest_version: Some("v2.0.0".to_string()),
            update_available: true,
            release_url: Some("https://github.com/noemarch/orion/releases/tag/v2.0.0".to_string()),
            checked_at: Some("2026-12-09T00:00:00Z".to_string()),
            error: None,
        });
        assert!(!state.pending, "finishing frees the flight");
        assert!(state.begin(), "a later check may run again");

        state.finish(UpdateResult {
            latest_version: None,
            update_available: false,
            release_url: None,
            checked_at: Some("2026-12-09T01:00:00Z".to_string()),
            error: Some(ERROR_NETWORK.to_string()),
        });
        let result = state.result.expect("the failed check is cached");
        assert_eq!(result.error.as_deref(), Some(ERROR_NETWORK));
        assert!(!result.update_available, "a failure never offers an update");
        assert_eq!(
            result.checked_at.as_deref(),
            Some("2026-12-09T00:00:00Z"),
            "a failure preserves the last good checked_at"
        );
        assert_eq!(
            result.latest_version.as_deref(),
            Some("v2.0.0"),
            "a failure keeps the last good version"
        );
    }
}
