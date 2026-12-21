use super::super::usage::{format_quota_usage, format_usage_label, UsageWindow};
use serde_json::{json, Value};

crate::orion_test!(
    fn usage_labels_are_self_labeling_with_exact_aria_figures(cx: &mut gpui_kit::TestAppContext) {
        let _ = cx;
        // Codex quota: the window and reset are named, never a bare %.
        let (display, aria) = format_usage_label(&json!({
            "status": "quota", "kind": "quota", "provider": "codex", "session_id": "s1",
            "windows": [
                {"key":"primary","label":"Primary","used_percent":42.0,"resets_at":1767225600,"window_minutes":300},
                {"key":"secondary","label":"Secondary","used_percent":7.5,"resets_at":1767225600,"window_minutes":10080},
            ],
        }));
        let display = display.expect("quota display");
        assert!(
            display.starts_with("Codex 5h · 42% used · resets "),
            "{display}"
        );
        let aria = aria.expect("quota aria");
        assert!(aria.contains("primary 42% used"), "{aria}");
        assert!(aria.contains("secondary 7.5% used"), "{aria}");
        assert!(aria.contains("10080 min window"), "{aria}");

        // Claude tokens are session tokens, explicitly not quota.
        let (display, aria) = format_usage_label(&json!({
            "status": "ok", "kind": "tokens", "provider": "claude", "session_id": "s2",
            "tokens": {"input":1200000,"output":34567,"cache_read":1000,"cache_creation":2000},
            "cost_usd": null,
        }));
        let display = display.expect("claude display");
        assert!(
            display.starts_with("Claude session · 1.2M tok"),
            "{display}"
        );
        assert!(display.ends_with("(not quota)"), "{display}");
        assert!(!display.contains('$'), "{display}");
        assert!(
            !display.contains('%') && !display.contains("resets in"),
            "token answers never gain a percent or a countdown: {display}"
        );
        let aria = aria.expect("claude aria");
        assert!(aria.contains("1200000 input"), "{aria}");

        // OpenCode tokens carry cost only when the store reported one.
        let (display, aria) = format_usage_label(&json!({
            "status": "ok", "kind": "tokens", "provider": "opencode", "session_id": "s3",
            "tokens": {"input":84000,"output":0,"cache_read":0,"cache_creation":0},
            "cost_usd": 1.23,
        }));
        let display = display.expect("opencode display");
        assert_eq!(display, "OpenCode session · 84k tok · $1.23");
        assert!(aria.expect("opencode aria").contains("cost $1.23"));

        // Unavailable answers never become figures.
        for body in [
            json!({"status":"unavailable","reason":"unsupported_provider"}),
            json!({"status":"unavailable","reason":"no_session_bound"}),
            Value::Null,
        ] {
            assert_eq!(format_usage_label(&body), (None, None));
        }
    }
);

#[::core::prelude::v1::test]
fn quota_countdown_counts_to_the_reset_and_falls_back_to_the_clock() {
    let window = |resets_at: Option<i64>| UsageWindow {
        key: "primary".to_string(),
        used_percent: 42.0,
        resets_at,
        window_minutes: Some(300),
        label: "Primary".to_string(),
    };
    let now = 1_767_200_000;

    let (display, aria) = format_quota_usage(&[window(Some(now + 2 * 3600 + 48 * 60))], now)
        .expect("a future reset formats");
    assert_eq!(display, "Codex 5h · 42% used · resets in 2h 48m");
    assert!(
        aria.starts_with("Codex quota: primary 42% used (resets "),
        "aria keeps the exact clock time: {aria}"
    );
    assert!(aria.ends_with("[300 min window]"), "{aria}");

    let (display, _) =
        format_quota_usage(&[window(Some(now + 25 * 60))], now).expect("a sub-hour reset formats");
    assert!(
        display.ends_with("resets in 25m"),
        "under an hour the countdown is whole minutes: {display}"
    );

    // At or past the reset the countdown is gone and the clock time
    // says it instead — never a negative or zero countdown.
    let (display, _) =
        format_quota_usage(&[window(Some(now - 3600))], now).expect("a past reset still formats");
    assert!(!display.contains("resets in"), "{display}");
    assert!(display.contains(" · resets "), "{display}");

    let (display, _) = format_quota_usage(&[window(None)], now).expect("no reset still formats");
    assert_eq!(display, "Codex 5h · 42% used");

    // The tick's contract: recomputing 30s later inside the same
    // displayed minute changes nothing; recomputing a couple of
    // minutes later moves the countdown.
    let resets = now + 2 * 3600 + 48 * 60;
    let early = format_quota_usage(&[window(Some(resets))], now + 1).expect("formats");
    let soon = format_quota_usage(&[window(Some(resets))], now + 31).expect("formats");
    let later = format_quota_usage(&[window(Some(resets))], now + 150).expect("formats");
    assert_eq!(early, soon, "same displayed minute, no repaint");
    assert_ne!(early, later, "the countdown moves as the reset nears");
}

#[::core::prelude::v1::test]
fn quota_label_from_a_body_counts_to_a_future_reset() {
    let resets_at = chrono::Utc::now().timestamp() + 2 * 3600 + 48 * 60;
    let (display, aria) = format_usage_label(&json!({
        "status": "quota", "kind": "quota", "provider": "codex", "session_id": "s1",
        "windows": [
            {"key":"primary","label":"Primary","used_percent":42.0,"resets_at":resets_at,"window_minutes":300},
        ],
    }));
    let display = display.expect("quota display");
    assert!(
        display.ends_with("resets in 2h 48m"),
        "the body path counts down too: {display}"
    );
    assert!(
        aria.expect("quota aria").contains("(resets "),
        "aria keeps HH:MM"
    );
}
