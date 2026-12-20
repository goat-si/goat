//! Red-first & regression unit tests for `MIG-15` usage/quota/fleet/widget projections.

use super::*;

#[test]
fn provider_alias_normalization_covers_ios_and_android_maps() {
    assert_eq!(
        UsageProviderKind::parse_alias("openai"),
        Some(UsageProviderKind::Codex)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("openai-codex"),
        Some(UsageProviderKind::Codex)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("claude_code"),
        Some(UsageProviderKind::Claude)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("claudeAgent"),
        Some(UsageProviderKind::Claude)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("anthropic"),
        Some(UsageProviderKind::Claude)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("grok_build"),
        Some(UsageProviderKind::Grok)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("xai"),
        Some(UsageProviderKind::Grok)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("gemini"),
        Some(UsageProviderKind::Antigravity)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("google"),
        Some(UsageProviderKind::Antigravity)
    );
    assert_eq!(
        UsageProviderKind::parse_alias("muse_code"),
        Some(UsageProviderKind::Muse)
    );
    assert_eq!(UsageProviderKind::parse_alias("unknown-provider"), None);
}

#[test]
fn rfc3339_parser_handles_utc_offsets_fractionals_and_leap_years() {
    assert_eq!(
        parse_rfc3339_epoch_ms("1970-01-01T00:00:00Z").expect("epoch"),
        0
    );
    assert_eq!(
        parse_rfc3339_epoch_ms("2026-12-20T15:30:45.123Z").expect("millis"),
        1_797_780_645_123
    );
    // +09:00 offset equals 9 hours earlier in UTC.
    assert_eq!(
        parse_rfc3339_epoch_ms("2026-12-21T00:30:45.123+09:00").expect("kst"),
        1_797_780_645_123
    );
    // Leap day valid in 2024, invalid in 2025.
    assert!(parse_rfc3339_epoch_ms("2024-02-29T12:00:00Z").is_ok());
    assert!(parse_rfc3339_epoch_ms("2025-02-29T12:00:00Z").is_err());
    assert!(parse_rfc3339_epoch_ms("not-a-timestamp").is_err());
}

#[test]
fn reset_countdown_clamps_backward_clock_skew_and_computes_even_pace() {
    let observed_ms = parse_rfc3339_epoch_ms("2026-12-20T12:00:00Z").expect("obs");
    let resets_ms = "2026-12-20T15:00:00Z"; // 3 hours after observed
    // Simulate backward wall-clock jump (1 hour before observed_ms).
    let skewed_now = observed_ms - 3_600_000;
    let cd = calculate_reset_countdown(
        Some(resets_ms),
        None,
        skewed_now,
        Some(observed_ms),
        Some(300), // 5-hour session window
    )
    .expect("countdown");
    assert!(!cd.is_expired);
    // Clamped to observed_ms -> 3h remaining, NOT 4h!
    assert_eq!(cd.delay_ms, 3 * 3_600_000);
    assert_eq!(cd.duration_label, "3h 0m");
    assert_eq!(cd.quota_reset_suffix, "↻ 3h 0m");
    assert_eq!(cd.even_pace_remaining_pct, Some(60));

    // Sub-minute remaining shows "<1m".
    let sub_min = calculate_reset_countdown(
        None,
        Some(observed_ms + 30_000),
        observed_ms,
        Some(observed_ms),
        None,
    )
    .expect("sub-min");
    assert_eq!(sub_min.quota_reset_suffix, "↻ <1m");

    // Expired reset shows "0m" and is_expired = true.
    let expired = calculate_reset_countdown(
        None,
        Some(observed_ms - 1_000),
        observed_ms,
        None,
        Some(300),
    )
    .expect("expired");
    assert!(expired.is_expired);
    assert_eq!(expired.delay_ms, 0);
    assert_eq!(expired.quota_reset_suffix, "↻ 0m");
    assert_eq!(expired.even_pace_remaining_pct, Some(0));
}

#[test]
fn ledger_projection_parses_buckets_totals_limits_and_fallback_merge() {
    let now_ms = parse_rfc3339_epoch_ms("2026-12-20T12:00:00Z").expect("now");
    let raw_ledger = serde_json::json!({
        "usageLedger": {
            "week7d": {
                "totals": {
                    "totalTokens": 125000,
                    "effectiveCostUsd": 1.75,
                    "estimatedCostUsd": 2.0,
                    "cacheReadTokens": 40000,
                    "inputTokens": 50000,
                    "cacheWriteTokens": 5000,
                    "outputTokens": 25000,
                    "reasoningTokens": 5000,
                    "eventCount": 10,
                    "unpricedEventCount": 2
                },
                "bySession": [{}, {}, {}],
                "byProvider": [
                    { "provider": "anthropic", "aggregate": { "totalTokens": 75000, "effectiveCostUsd": 1.25 } },
                    { "provider": "openai", "aggregate": { "totalTokens": 50000, "estimatedCostUsd": 0.50 } }
                ],
                "byModel": [
                    { "provider": "claude_code", "model": "claude-opus-4-6", "aggregate": { "totalTokens": 75000, "effectiveCostUsd": 1.25 } }
                ],
                "byDay": [
                    { "day": "2026-12-19", "provider": "codex", "sessionCount": 1, "aggregate": { "totalTokens": 50000, "estimatedCostUsd": 0.5 } },
                    { "day": "2026-12-20", "provider": "claude", "sessionCount": 2, "aggregate": { "totalTokens": 75000, "effectiveCostUsd": 1.25 } },
                    { "day": "2026-12-01", "provider": "codex", "sessionCount": 1, "aggregate": { "totalTokens": 99999, "estimatedCostUsd": 9.9 } }
                ]
            },
            "today": {
                "byHour": [
                    { "hour": "2026-12-20T11", "provider": "claude", "sessionCount": 2, "aggregate": { "totalTokens": 75000, "effectiveCostUsd": 1.25 } }
                ]
            },
            "limits": [
                {
                    "accountKey": "codex-work",
                    "provider": "openai",
                    "name": "Work Codex",
                    "email": "dev@example.com",
                    "status": "ready",
                    "checkedAt": "2026-12-20T11:58:00Z",
                    "windows": [
                        {
                            "id": "5h",
                            "label": "5-hour",
                            "kind": "session",
                            "usedPercent": 82.4,
                            "resetsAt": "2026-12-20T14:00:00Z",
                            "windowDurationMins": 300,
                            "observedAt": "2026-12-20T11:58:00Z"
                        }
                    ]
                }
            ]
        }
    })
    .to_string();

    let fallback_limits = serde_json::json!([
        {
            "accountKey": "codex-work",
            "provider": "codex",
            "name": "Duplicate Ignored",
            "status": "unknown",
            "windows": []
        },
        {
            "accountKey": "claude-pro",
            "provider": "claude_code",
            "name": "Claude Pro",
            "status": "ready",
            "checkedAt": "2026-12-20T11:59:00Z",
            "windows": [
                {
                    "id": "weekly",
                    "label": "Weekly",
                    "kind": "weekly",
                    "usedPercent": 100.0,
                    "exhausted": true,
                    "resetsAt": "2026-12-24T00:00:00Z",
                    "observedAt": "2026-12-20T11:59:00Z"
                }
            ]
        }
    ])
    .to_string();

    let summary = project_usage_environment_ledger(
        "env-mac-studio",
        "Mac Studio",
        &raw_ledger,
        "2026-12-14",
        "2026-12-20",
        now_ms,
        Some(&fallback_limits),
    )
    .expect("ledger summary");

    assert_eq!(summary.environment_id, "env-mac-studio");
    assert!(summary.has_summary);
    assert_eq!(summary.totals.total_tokens, 125_000);
    assert!((summary.totals.cost_usd - 1.75).abs() < 1e-9);
    assert_eq!(summary.totals.sessions, 3);
    assert!((summary.totals.unpriced_share - 0.2).abs() < 1e-9);
    // Providers sorted in canonical DISPLAY_ORDER (Codex before Claude).
    assert_eq!(summary.providers.len(), 2);
    assert_eq!(summary.providers[0].provider, UsageProviderKind::Codex);
    assert_eq!(summary.providers[1].provider, UsageProviderKind::Claude);
    // Out-of-range day 2026-12-01 filtered out.
    assert_eq!(summary.daily.len(), 2);
    assert_eq!(summary.hourly.len(), 1);
    assert_eq!(summary.hourly[0].key, "2026-12-20T11:00:00.000Z");
    // Primary + deduplicated fallback limits merged; exhausted window elevates status to Blocked.
    assert_eq!(summary.limits.len(), 2);
    assert_eq!(summary.limits[0].id, "codex-work");
    assert_eq!(summary.limits[0].status, UsageLimitStatus::Ready);
    assert_eq!(summary.limits[0].windows[0].remaining_percent, 18);
    assert!(summary.limits[0].windows[0].countdown.is_some());
    assert_eq!(summary.limits[1].id, "claude-pro");
    assert_eq!(summary.limits[1].status, UsageLimitStatus::Blocked);
}

#[test]
fn fleet_aggregation_and_widget_projection_match_mobile_contracts() {
    let now_ms = parse_rfc3339_epoch_ms("2026-12-20T12:00:00Z").expect("now");
    let obs_ms = now_ms - 60_000;
    let reset_ms = now_ms + 2 * 3_600_000;

    let mut ops = UsageAndQueueOps::new();
    let ledger_a = serde_json::json!({
        "today": {
            "totals": { "totalTokens": 10000, "effectiveCostUsd": 0.40, "eventCount": 2 },
            "byProvider": [{ "provider": "codex", "aggregate": { "totalTokens": 10000, "effectiveCostUsd": 0.40 } }],
            "byDay": [{ "day": "2026-12-20", "provider": "codex", "sessionCount": 1, "aggregate": { "totalTokens": 10000, "effectiveCostUsd": 0.40 } }]
        },
        "limits": [{
            "accountKey": "acct-a",
            "provider": "codex",
            "name": "Alpha",
            "status": "ready",
            "checkedAt": "2026-12-20T11:59:00Z",
            "accentHex": "#3366FF",
            "windows": [
                { "id": "s1", "label": "5-hour", "kind": "session", "usedPercent": 20.0, "resetsAt": "2026-12-20T14:00:00Z", "observedAt": "2026-12-20T11:59:00Z" },
                { "id": "w1", "label": "Weekly", "kind": "weekly", "usedPercent": 100.0, "resetsAt": "2026-12-25T00:00:00Z", "observedAt": "2026-12-20T11:59:00Z" }
            ]
        }]
    })
    .to_string();
    let ledger_b = serde_json::json!({
        "today": {
            "totals": { "totalTokens": 20000, "effectiveCostUsd": 0.80, "eventCount": 4 },
            "byProvider": [{ "provider": "codex", "aggregate": { "totalTokens": 20000, "effectiveCostUsd": 0.80 } }],
            "byDay": [{ "day": "2026-12-20", "provider": "codex", "sessionCount": 2, "aggregate": { "totalTokens": 20000, "effectiveCostUsd": 0.80 } }]
        },
        "limits": [{
            "accountKey": "acct-b",
            "provider": "codex",
            "name": "Beta",
            "status": "ready",
            "checkedAt": "2026-12-20T11:59:00Z",
            "windows": [
                { "id": "s1", "label": "5-hour", "kind": "session", "usedPercent": 40.0, "resetsAt": "2026-12-20T15:00:00Z", "observedAt": "2026-12-20T11:59:00Z" },
                { "id": "w1", "label": "Weekly", "kind": "weekly", "usedPercent": 50.0, "resetsAt": "2026-12-25T00:00:00Z", "observedAt": "2026-12-20T11:59:00Z" }
            ]
        }]
    })
    .to_string();

    ops.record_environment_usage(
        "env-a",
        "Host A",
        &ledger_a,
        "2026-12-20",
        "2026-12-20",
        now_ms,
        None,
    )
    .expect("env-a");
    ops.record_environment_usage(
        "env-b",
        "Host B",
        &ledger_b,
        "2026-12-20",
        "2026-12-20",
        now_ms,
        None,
    )
    .expect("env-b");

    let overview = UsageFleetOverview {
        machines: vec![
            UsageFleetMachine {
                id: "m1".to_owned(),
                environment_id: Some("env-a".to_owned()),
                label: "Host A".to_owned(),
                answering: true,
                connection_label: "Pen".to_owned(),
                threads: vec![UsageFleetThread {
                    thread_id: "t1".to_owned(),
                    environment_id: Some("env-a".to_owned()),
                    title: "Build".to_owned(),
                    state: UsageFleetThreadState::Running,
                    agent_label: "Codex".to_owned(),
                    subagent_count: 1,
                    provider: UsageProviderKind::Codex,
                }],
            },
            UsageFleetMachine {
                id: "m2".to_owned(),
                environment_id: Some("env-b".to_owned()),
                label: "Host B".to_owned(),
                answering: false,
                connection_label: "Offline".to_owned(),
                threads: vec![UsageFleetThread {
                    thread_id: "t2".to_owned(),
                    environment_id: Some("env-b".to_owned()),
                    title: "Approve".to_owned(),
                    state: UsageFleetThreadState::Attention,
                    agent_label: "Claude".to_owned(),
                    subagent_count: 0,
                    provider: UsageProviderKind::Claude,
                }],
            },
        ],
        cloud_runs: vec![UsageFleetCloudRun {
            id: "cr1".to_owned(),
            thread_id: None,
            environment_id: None,
            provider_label: "Codex".to_owned(),
            title: "Cloud".to_owned(),
            status_label: "Running".to_owned(),
            is_running: true,
        }],
        ssh_launch_count: 0,
        checking_remote_hosts: false,
    };

    let fleet = ops.aggregate_fleet_usage(Some(&overview), now_ms);
    assert_eq!(fleet.environment_count, 2);
    assert_eq!(fleet.totals.total_tokens, 30_000);
    assert!((fleet.totals.cost_usd - 1.20).abs() < 1e-9);
    assert_eq!(fleet.machine_count, 2);
    assert_eq!(fleet.answering_machine_count, 1);
    assert_eq!(fleet.disconnected_machine_count, 1);
    assert_eq!(fleet.running_total, 2); // 1 machine running + 1 cloud run
    assert_eq!(fleet.attention_total, 1);
    assert_eq!(fleet.active_cloud_run_count, 1);

    // Widget projection: Alpha's weekly is 100% spent -> cascades onto Alpha's session (100% used).
    // Pooled session avg used = (100 + 40) / 2 = 70% -> 30% remaining!
    let widget = ops.project_widget_summary(now_ms, "goat2://settings/usage?tab=limits", 6, true);
    assert_eq!(widget.url, "goat2://settings/usage?tab=limits");
    assert_eq!(widget.checked_at, obs_ms);
    let providers = widget.providers.expect("providers");
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].name, "Codex");
    assert_eq!(providers[0].detail, "2 accounts · pooled");
    assert_eq!(
        providers[0].expires_at,
        (obs_ms + SNAPSHOT_MAX_AGE_MS).min(reset_ms)
    );
    assert_eq!(providers[0].windows[0].kind, UsageLimitWindowKind::Session);
    assert_eq!(providers[0].windows[0].remaining, 30);
    assert_eq!(providers[0].windows[0].accounts.len(), 2);

    // Deep link sanitization rejects traversal, unknown schemes, and arbitrary queries.
    assert_eq!(
        sanitize_widget_deep_link("https://evil.com/settings/usage"),
        ""
    );
    assert_eq!(sanitize_widget_deep_link("goat2://settings/../usage"), "");
    assert_eq!(
        sanitize_widget_deep_link("goat2://settings/usage?tab=evil"),
        ""
    );
    assert_eq!(
        sanitize_widget_deep_link("goat2-native://settings/usage?tab=limits"),
        "goat2-native://settings/usage?tab=limits"
    );
}
