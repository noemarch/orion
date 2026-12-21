//! Usage and quota formatting: the status bar's self-labeling usage text, the
//! tiny quota meter, and the reset countdown.

use serde_json::Value;

/// Width of the status bar's tiny quota meter (px).
pub(super) const USAGE_BAR_WIDTH_PX: f32 = 48.0;

/// One parsed quota window from a `/api/pane/usage` answer. Cached on the
/// shell so the reset countdown can be recomputed as time passes without
/// re-reading the figures.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct UsageWindow {
    pub(super) key: String,
    pub(super) used_percent: f64,
    pub(super) resets_at: Option<i64>,
    pub(super) window_minutes: Option<i64>,
    pub(super) label: String,
}

impl UsageWindow {
    pub(super) fn primary(windows: &[UsageWindow]) -> Option<&UsageWindow> {
        windows
            .iter()
            .find(|window| window.key == "primary")
            .or_else(|| windows.first())
    }
}

/// Parse a quota answer's windows. The primary window must carry figures —
/// without them there is no honest quota line at all, exactly as before.
/// Windows without figures are left out of the aria list, as before.
fn parse_usage_windows(body: &Value) -> Option<Vec<UsageWindow>> {
    let windows = body.get("windows").and_then(Value::as_array)?;
    let primary = windows
        .iter()
        .find(|w| w.get("key").and_then(Value::as_str) == Some("primary"))
        .or_else(|| windows.first())?;
    primary.get("used_percent").and_then(Value::as_f64)?;
    let parsed: Vec<UsageWindow> = windows
        .iter()
        .filter_map(|window| {
            Some(UsageWindow {
                key: window
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or("window")
                    .to_string(),
                used_percent: window.get("used_percent").and_then(Value::as_f64)?,
                resets_at: window.get("resets_at").and_then(Value::as_i64),
                window_minutes: window.get("window_minutes").and_then(Value::as_i64),
                label: window
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("limit")
                    .to_string(),
            })
        })
        .collect();
    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

/// A window length like `5h` / `7d` from Codex's `window_minutes`.
fn usage_window_label(window: &UsageWindow) -> String {
    match window.window_minutes {
        Some(minutes) if minutes > 0 && minutes % 10080 == 0 => {
            format!("{}d", minutes / 10080)
        }
        Some(minutes) if minutes > 0 && minutes % 1440 == 0 => {
            format!("{}d", minutes / 1440)
        }
        Some(minutes) if minutes > 0 && minutes % 60 == 0 => format!("{}h", minutes / 60),
        Some(minutes) if minutes > 0 => format!("{minutes}m"),
        _ => window.label.to_ascii_lowercase(),
    }
}

/// `resets_at` epoch seconds as a plain local `HH:MM`, when it parses.
fn usage_reset_time(secs: Option<i64>) -> Option<String> {
    let stamp = chrono::DateTime::from_timestamp(secs?, 0)?;
    Some(
        stamp
            .with_timezone(&chrono::Local)
            .format("%H:%M")
            .to_string(),
    )
}

/// Time until `resets_at` from `now` (both epoch seconds), Orca-style:
/// `2h 48m` at or above an hour, whole minutes below it. `None` once the
/// reset is at or behind `now`, where the clock time says it instead.
fn usage_countdown(resets_at: i64, now: i64) -> Option<String> {
    let remaining = resets_at.checked_sub(now)?;
    if remaining <= 0 {
        return None;
    }
    let minutes = remaining / 60;
    let (hours, mins) = (minutes / 60, minutes % 60);
    if hours > 0 {
        Some(format!("{hours}h {mins}m"))
    } else {
        Some(format!("{mins}m"))
    }
}

/// The quota display and aria lines from parsed windows at `now` (epoch
/// seconds). The visible line gains a reset countdown while the reset is
/// still ahead; the aria always carries the exact figures and clock times.
pub(super) fn format_quota_usage(windows: &[UsageWindow], now: i64) -> Option<(String, String)> {
    let primary = UsageWindow::primary(windows)?;
    let mut display = format!(
        "Codex {} · {}% used",
        usage_window_label(primary),
        usage_percent(primary.used_percent)
    );
    match primary
        .resets_at
        .and_then(|resets| usage_countdown(resets, now).map(|left| format!("resets in {left}")))
    {
        Some(countdown) => display.push_str(&format!(" · {countdown}")),
        None => {
            if let Some(reset) = usage_reset_time(primary.resets_at) {
                display.push_str(&format!(" · resets {reset}"));
            }
        }
    }
    let mut aria_parts = Vec::new();
    for window in windows {
        let mut part = format!(
            "{} {}% used",
            window.key,
            usage_percent(window.used_percent)
        );
        if let Some(reset) = usage_reset_time(window.resets_at) {
            part.push_str(&format!(" (resets {reset})"));
        }
        if let Some(minutes) = window.window_minutes {
            part.push_str(&format!(" [{minutes} min window]"));
        }
        aria_parts.push(part);
    }
    if aria_parts.is_empty() {
        return None;
    }
    Some((display, format!("Codex quota: {}", aria_parts.join(", "))))
}

pub(super) fn usage_percent(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn usage_abbrev(count: u64) -> String {
    if count >= 1_000_000 {
        let text = format!("{:.1}M", count as f64 / 1_000_000.0);
        text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
    } else if count >= 1_000 {
        format!("{}k", count / 1_000)
    } else {
        count.to_string()
    }
}

/// The footer's usage text from a `/api/pane/usage` answer: a short
/// self-labeling line for display and the exact figures for aria.
/// Anything that is not a figure-bearing answer is `(None, None)`, which
/// the bar renders as the explicit local-unavailable fallback — a bare
/// `%` or `$` with no label is never produced.
#[cfg(test)]
pub(super) fn format_usage_label(body: &Value) -> (Option<String>, Option<String>) {
    let (display, aria, _) = format_usage_label_with_windows(body);
    (display, aria)
}

/// As [`format_usage_label`], also returning the parsed quota windows when
/// the answer is a quota, so the shell can cache them for the countdown
/// tick and the usage bar. Token and unavailable answers return `None`
/// windows — they never gain a percent or a bar.
pub(super) fn format_usage_label_with_windows(
    body: &Value,
) -> (Option<String>, Option<String>, Option<Vec<UsageWindow>>) {
    match body.get("status").and_then(Value::as_str) {
        Some("quota") => {
            let Some(windows) = parse_usage_windows(body) else {
                return (None, None, None);
            };
            match format_quota_usage(&windows, chrono::Utc::now().timestamp()) {
                Some((display, aria)) => (Some(display), Some(aria), Some(windows)),
                None => (None, None, None),
            }
        }
        Some("ok") => {
            let Some(tokens) = body.get("tokens") else {
                return (None, None, None);
            };
            let count = |name: &str| tokens.get(name).and_then(Value::as_u64).unwrap_or(0);
            let (input, output, cache_read, cache_creation) = (
                count("input"),
                count("output"),
                count("cache_read"),
                count("cache_creation"),
            );
            let total = input + output + cache_read + cache_creation;
            let provider = body.get("provider").and_then(Value::as_str).unwrap_or("");
            let cost = if provider == "opencode" {
                body.get("cost_usd").and_then(Value::as_f64)
            } else {
                None
            };
            let cost_text = cost.map(|cost| format!(" · ${cost:.2}"));
            let name = match provider {
                "claude" => "Claude session",
                "opencode" => "OpenCode session",
                _ => return (None, None, None),
            };
            let suffix = if provider == "claude" {
                " (not quota)"
            } else {
                ""
            };
            let display = format!(
                "{name} · {} tok{}{suffix}",
                usage_abbrev(total),
                cost_text.as_deref().unwrap_or("")
            );
            let mut aria = format!(
                "{name} tokens: {input} input, {output} output, {cache_read} cache read, {cache_creation} cache creation (not a quota)"
            );
            if let Some(cost) = cost {
                aria.push_str(&format!(", cost ${cost:.2}"));
            }
            (Some(display), Some(aria), None)
        }
        _ => (None, None, None),
    }
}
