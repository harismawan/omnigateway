//! Kimi's usage probe. Two shapes are accepted because which one api.kimi.com
//! returns today is unmeasured:
//!
//! - Kimi Code 2.8.1's `parseQuotaUsages` (`usages.limit_5h` / `limit_7d` /
//!   `limit_month_total` / `limit_month_code`, each `{used_ratio, reset_time}`,
//!   plus `boosterWallet`). The fixtures below are synthetic, modelled on the
//!   shipped parser, not a captured answer.
//! - The older top-level `usage`, pinned against the kimi cases in
//!   `packages/control/test/oauth/usage.test.ts`: one weekly plan window whose
//!   counters arrive as strings, no invented duration, and the sibling
//!   per-minute `limits` array never read as the plan window.

use omni_providers::quota::usage;
use serde_json::json;

const NOW: f64 = 1_755_000_000_000.0;

#[test]
fn kimi_reports_one_plan_window_whose_counters_are_strings() {
    let rows = usage(
        "kimi",
        &json!({
            "user": {"id": "u1"},
            "usage": {"limit": "100", "used": "92", "remaining": "8", "resetTime": "2026-08-15T00:00:00.000Z"},
            "limits": [{"detail": {"limit": 60, "remaining": 12}}]
        }),
        NOW,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["windowType"], "weekly");
    assert_eq!(rows[0]["used"], 92.0);
    assert_eq!(rows[0]["limit"], 100.0);
    // `Date.parse("2026-08-15T00:00:00.000Z")`.
    assert_eq!(rows[0]["resetsAt"], 1_786_752_000_000.0);
}

#[test]
fn kimi_reports_no_window_duration() {
    // Kimi states none, and inventing a duration from the bucket name would
    // be a claim it never made.
    let rows = usage(
        "kimi",
        &json!({"usage": {"limit": "100", "used": "92"}}),
        NOW,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["windowMs"], serde_json::Value::Null);
}

#[test]
fn kimi_weekly_window_type_is_pinned_even_with_a_duration_key() {
    // `windowFrom(root.usage ?? root.Usage, "weekly", now)`: a stray
    // `window_seconds` must neither reclassify the window nor give it a
    // duration.
    let rows = usage(
        "kimi",
        &json!({"usage": {"limit": "100", "used": "92", "window_seconds": 3600}}),
        NOW,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["windowType"], "weekly");
    assert_eq!(rows[0]["windowMs"], serde_json::Value::Null);
}

#[test]
fn kimi_per_minute_rate_limits_are_not_read_as_the_plan_window() {
    // `limits` describes request bursts the breaker already reacts to.
    // Treating one as the subscription would park an account over a minute
    // of throttling.
    let rows = usage(
        "kimi",
        &json!({"limits": [{"detail": {"limit": 60, "remaining": 0}}]}),
        NOW,
    );
    assert!(rows.is_empty());
}

#[test]
fn kimi_reads_the_capitalized_usage_key_as_a_fallback() {
    // `root.usage ?? root.Usage`.
    let rows = usage(
        "kimi",
        &json!({"Usage": {"limit": "100", "used": "92"}}),
        NOW,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["windowType"], "weekly");
    assert_eq!(rows[0]["used"], 92.0);
    assert_eq!(rows[0]["limit"], 100.0);
}

/// A synthetic 2.8.1 answer: every window `parseQuotaUsages` reads, extra
/// fields the client ignores, and a booster wallet in fixed-point units.
fn new_shape() -> serde_json::Value {
    json!({
        "usages": {
            "limit_5h": {"used_ratio": 0.25, "reset_time": "2026-08-12T17:00:00Z", "name": "5h"},
            "limit_7d": {"used_ratio": "0.92", "reset_time": "2026-08-15T00:00:00.000Z"},
            "limit_month_total": {"used_ratio": 0.4, "reset_time": "2026-09-01T00:00:00Z"},
            "limit_month_code": {"used_ratio": 0.1, "reset_time": "2026-09-01T00:00:00Z"}
        },
        "boosterWallet": {
            "balance": {"type": "BOOSTER", "amount": 10_000_000_000_i64, "amountLeft": 7_500_000_000_i64},
            "monthlyChargeLimitEnabled": true,
            "monthlyChargeLimit": {"priceInCents": 5000, "currency": "USD"},
            "monthlyUsed": {"priceInCents": 250, "currency": "USD"}
        }
    })
}

#[test]
fn kimi_reads_the_2_8_1_five_hour_and_weekly_windows_as_percent() {
    let rows = usage("kimi", &new_shape(), NOW);
    // Monthly windows have no window type and the wallet no place in the
    // model: exactly the two plan windows.
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["windowType"], "fiveHour");
    assert_eq!(rows[0]["used"], 25.0);
    assert_eq!(rows[0]["limit"], 100.0);
    // `Date.parse("2026-08-12T17:00:00Z")`.
    assert_eq!(rows[0]["resetsAt"], 1_786_554_000_000.0);
    assert_eq!(rows[0]["windowMs"], serde_json::Value::Null);
    assert_eq!(rows[1]["windowType"], "weekly");
    // A numeric string, as `ratioValue` accepts.
    assert_eq!(rows[1]["used"], 92.0);
    assert_eq!(rows[1]["limit"], 100.0);
    assert_eq!(rows[1]["resetsAt"], 1_786_752_000_000.0);
    assert_eq!(rows[1]["windowMs"], serde_json::Value::Null);
}

#[test]
fn kimi_2_8_1_entries_without_a_ratio_are_absent_and_a_missing_reset_is_unknown() {
    let rows = usage(
        "kimi",
        &json!({"usages": {
            // `parseQuotaEntry`: no finite `used_ratio`, no entry.
            "limit_5h": {"reset_time": "2026-08-12T17:00:00Z"},
            // A ratio without a reset: the reset stays unknown, never 0.
            "limit_7d": {"used_ratio": 0.5}
        }}),
        NOW,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["windowType"], "weekly");
    assert_eq!(rows[0]["used"], 50.0);
    assert_eq!(rows[0]["resetsAt"], serde_json::Value::Null);

    // An unreadable reset and a non-numeric ratio.
    let rows = usage(
        "kimi",
        &json!({"usages": {
            "limit_5h": {"used_ratio": 0.3, "reset_time": "soon"},
            "limit_7d": {"used_ratio": "most", "reset_time": "2026-08-15T00:00:00Z"}
        }}),
        NOW,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["windowType"], "fiveHour");
    assert_eq!(rows[0]["resetsAt"], serde_json::Value::Null);
}

#[test]
fn kimi_prefers_the_2_8_1_shape_when_both_are_present() {
    let mut both = new_shape();
    both["usage"] = json!({"limit": "100", "used": "7", "resetTime": "2026-08-20T00:00:00.000Z"});
    let rows = usage("kimi", &both, NOW);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["windowType"], "weekly");
    assert_eq!(rows[1]["used"], 92.0);
}

#[test]
fn kimi_falls_back_to_the_older_shape_when_usages_yields_nothing() {
    // `usages` present but carrying no readable entry: the older `usage`
    // still answers rather than the account reading as unknown.
    let rows = usage(
        "kimi",
        &json!({
            "usages": {"limit_5h": {}, "limit_month_total": {"used_ratio": 0.9}},
            "usage": {"limit": "100", "used": "92"}
        }),
        NOW,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["windowType"], "weekly");
    assert_eq!(rows[0]["used"], 92.0);
    assert_eq!(rows[0]["limit"], 100.0);
}

#[test]
fn kimi_garbage_is_no_window_never_an_unlimited_one() {
    // No window means unknown to the router; an invented row with a null
    // limit or zero use would read as headroom.
    for body in [
        json!(null),
        json!([]),
        json!("usages"),
        json!({}),
        json!({"usages": null}),
        json!({"usages": []}),
        json!({"usages": {"limit_5h": "0.5", "limit_7d": [0.5]}}),
        json!({"usages": {"limit_5h": {"used_ratio": null}, "limit_7d": {"used_ratio": true}}}),
        json!({"usages": {"limit_month_total": {"used_ratio": 1}}}),
        json!({"boosterWallet": {"balance": {"type": "BOOSTER", "amount": 1}}}),
    ] {
        assert!(usage("kimi", &body, NOW).is_empty(), "{body}");
    }
}

#[test]
fn kimi_ratio_edges_clamp_to_the_percent_ceiling() {
    let rows = usage(
        "kimi",
        &json!({"usages": {"limit_5h": {"used_ratio": 0}, "limit_7d": {"used_ratio": 1}}}),
        NOW,
    );
    assert_eq!(rows[0]["used"], 0.0);
    assert_eq!(rows[1]["used"], 100.0);
    assert_eq!(rows[1]["limit"], 100.0);

    // Over one is capped at the ceiling (spent, not over-spent); below zero
    // reads as nothing used — the client's `safeUsageRatio`.
    let rows = usage(
        "kimi",
        &json!({"usages": {"limit_5h": {"used_ratio": 1.7}, "limit_7d": {"used_ratio": -0.2}}}),
        NOW,
    );
    assert_eq!(rows[0]["used"], 100.0);
    assert_eq!(rows[1]["used"], 0.0);

    // A whole percent, so SQLite and Postgres (BIGINT `used`) store the same
    // row; floored, so an almost-spent week is not parked as spent.
    let rows = usage(
        "kimi",
        &json!({"usages": {"limit_5h": {"used_ratio": 0.333}, "limit_7d": {"used_ratio": 0.996}}}),
        NOW,
    );
    assert_eq!(rows[0]["used"], 33.0);
    assert_eq!(rows[1]["used"], 99.0);
    let rows = usage(
        "kimi",
        &json!({"usages": {"limit_7d": {"used_ratio": 1}}}),
        NOW,
    );
    assert_eq!(rows[0]["used"], 100.0);
}
