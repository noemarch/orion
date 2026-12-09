//! Local provider usage parsing: pure functions over records the bound
//! transcript readers already ingest, plus the shapes those readers hand
//! back. Nothing here resolves a store, guesses a session, or touches the
//! network — binding stays with the reader that was opened for the pane.

use serde_json::{json, Value};

/// Session token totals, accumulated inside a reader's incremental ingest
/// (never derived from the retained turns, which are trimmed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_creation: u64,
}

impl TokenUsage {
    pub fn add(&mut self, other: TokenUsage) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_creation = self.cache_creation.saturating_add(other.cache_creation);
    }

    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_creation)
    }

    pub fn is_zero(&self) -> bool {
        self.total() == 0
    }

    pub fn to_wire(&self) -> Value {
        json!({
            "input": self.input,
            "output": self.output,
            "cache_read": self.cache_read,
            "cache_creation": self.cache_creation,
        })
    }
}

/// One Codex rate-limit window from the last `token_count` event.
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaWindow {
    pub key: &'static str,
    pub label: String,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
    pub window_minutes: Option<i64>,
}

impl QuotaWindow {
    pub fn to_wire(&self) -> Value {
        json!({
            "key": self.key,
            "label": self.label,
            "used_percent": self.used_percent,
            "resets_at": self.resets_at,
            "window_minutes": self.window_minutes,
        })
    }
}

fn as_u64(value: Option<&Value>) -> u64 {
    value.and_then(Value::as_u64).unwrap_or(0)
}

/// The tokens one Claude record reports, or zero when the record is a
/// sidechain/meta record the conversation ingest also excludes.
pub fn claude_entry_tokens(entry: &Value) -> TokenUsage {
    if entry.get("isSidechain").and_then(Value::as_bool) == Some(true)
        || entry.get("isMeta").and_then(Value::as_bool) == Some(true)
    {
        return TokenUsage::default();
    }
    let Some(usage) = entry.get("message").and_then(|m| m.get("usage")) else {
        return TokenUsage::default();
    };
    TokenUsage {
        input: as_u64(usage.get("input_tokens")),
        output: as_u64(usage.get("output_tokens")),
        cache_read: as_u64(usage.get("cache_read_input_tokens")),
        cache_creation: as_u64(usage.get("cache_creation_input_tokens")),
    }
}

/// The quota windows in one Codex `token_count` event, when it carries
/// rate limits. `payload.rate_limits.{primary,secondary}` only.
pub fn codex_quota_from_entry(entry: &Value) -> Option<Vec<QuotaWindow>> {
    if entry.get("type").and_then(Value::as_str) != Some("event_msg") {
        return None;
    }
    let payload = entry.get("payload")?;
    if payload.get("type").and_then(Value::as_str) != Some("token_count") {
        return None;
    }
    let limits = payload.get("rate_limits")?;
    let mut windows = Vec::new();
    for (key, label) in [("primary", "Primary"), ("secondary", "Secondary")] {
        let Some(window) = limits.get(key) else {
            continue;
        };
        let Some(used) = window
            .get("used_percent")
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite())
        else {
            continue;
        };
        windows.push(QuotaWindow {
            key: if key == "primary" {
                "primary"
            } else {
                "secondary"
            },
            label: label.to_string(),
            used_percent: used,
            resets_at: window.get("resets_at").and_then(Value::as_i64),
            window_minutes: window.get("window_minutes").and_then(Value::as_i64),
        });
    }
    (!windows.is_empty()).then_some(windows)
}

/// The last quota recorded in a block of rollout lines (tail scans stop at
/// the first `token_count` from the end, which is this value).
pub fn last_codex_quota_in_lines<'a>(
    lines: impl Iterator<Item = &'a str>,
) -> Option<Vec<QuotaWindow>> {
    let mut found = None;
    for line in lines {
        let line = line.trim();
        if line.is_empty() || !line.contains("token_count") {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(windows) = codex_quota_from_entry(&entry) {
            found = Some(windows);
        }
    }
    found
}

/// The tokens one OpenCode assistant record reports (`tokens` object in the
/// row's `data`). Reasoning tokens are not part of the wire shape.
pub fn opencode_entry_tokens(data: &Value) -> TokenUsage {
    let Some(tokens) = data.get("tokens") else {
        return TokenUsage::default();
    };
    let cache = tokens.get("cache");
    TokenUsage {
        input: as_u64(tokens.get("input")),
        output: as_u64(tokens.get("output")),
        cache_read: cache.map_or(0, |c| as_u64(c.get("read"))),
        cache_creation: cache.map_or(0, |c| as_u64(c.get("write"))),
    }
}

/// A stored OpenCode session cost, defensively: a finite, non-negative
/// number only. Claude/Codex never reach this (no pricing anywhere).
pub fn opencode_cost_from_value(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_usage_sums_main_turns_and_excludes_sidechain_and_meta() {
        let mut total = TokenUsage::default();
        for entry in [
            json!({"type":"assistant","message":{"usage":{"input_tokens":100,"output_tokens":40,"cache_read_input_tokens":10,"cache_creation_input_tokens":5}}}),
            json!({"type":"assistant","isSidechain":true,"message":{"usage":{"input_tokens":999,"output_tokens":999}}}),
            json!({"type":"assistant","isMeta":true,"message":{"usage":{"input_tokens":888,"output_tokens":888}}}),
            json!({"type":"assistant","message":{"usage":{"input_tokens":200,"output_tokens":60,"cache_read_input_tokens":0,"cache_creation_input_tokens":7}}}),
            json!({"type":"user","message":{"content":"no usage here"}}),
        ] {
            total.add(claude_entry_tokens(&entry));
        }
        assert_eq!(
            total,
            TokenUsage {
                input: 300,
                output: 100,
                cache_read: 10,
                cache_creation: 12,
            }
        );
    }

    #[test]
    fn codex_quota_last_token_count_wins_with_both_windows() {
        let text = [
            json!({"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":10.0,"resets_at":111,"window_minutes":300}}}}).to_string(),
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"hi"}}).to_string(),
            json!({"type":"event_msg","payload":{"type":"token_count","rate_limits":{
                "primary":{"used_percent":42.0,"resets_at":222,"window_minutes":300},
                "secondary":{"used_percent":7.5,"resets_at":333,"window_minutes":10080},
            }}}).to_string(),
        ]
        .join("\n");
        let windows = last_codex_quota_in_lines(text.lines()).expect("quota");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].key, "primary");
        assert_eq!(windows[0].used_percent, 42.0);
        assert_eq!(windows[0].resets_at, Some(222));
        assert_eq!(windows[0].window_minutes, Some(300));
        assert_eq!(windows[1].key, "secondary");
        assert_eq!(windows[1].used_percent, 7.5);
        assert_eq!(windows[1].window_minutes, Some(10080));
    }

    #[test]
    fn codex_quota_without_token_count_is_none_never_zero() {
        let text = json!({"type":"event_msg","payload":{"type":"agent_message","message":"hi"}})
            .to_string();
        assert!(last_codex_quota_in_lines(text.lines()).is_none());
        let no_limits = json!({"type":"event_msg","payload":{"type":"token_count"}}).to_string();
        assert!(last_codex_quota_in_lines(no_limits.lines()).is_none());
    }

    #[test]
    fn opencode_tokens_and_cost_map_from_row_values() {
        let data =
            json!({"tokens":{"input":10,"output":5,"reasoning":3,"cache":{"read":100,"write":2}}});
        assert_eq!(
            opencode_entry_tokens(&data),
            TokenUsage {
                input: 10,
                output: 5,
                cache_read: 100,
                cache_creation: 2,
            }
        );
        assert_eq!(opencode_cost_from_value(&json!(1.23)), Some(1.23));
        assert_eq!(opencode_cost_from_value(&Value::Null), None);
        assert_eq!(opencode_cost_from_value(&json!(-1.0)), None);
        assert_eq!(opencode_cost_from_value(&json!("1.23")), None);
    }
}
