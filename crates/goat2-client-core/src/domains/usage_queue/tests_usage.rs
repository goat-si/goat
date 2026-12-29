//! Red-first & regression unit tests for `MIG-15` usage/quota/fleet/widget projections.

use serde_json::json;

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
    let widget =
        ops.project_widget_summary(now_ms, "goat2://settings/usage?tab=limits", 6, true, None);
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
    assert_eq!(providers[0].windows[0].resets_at_epoch_ms, Some(reset_ms));
    assert!(providers[0].windows[0].is_upcoming_reset);
    assert!(providers[0].windows[0].reset.ends_with(" UTC"));
    assert_eq!(providers[0].windows[0].accounts.len(), 2);

    // Passing explicit timezone offset (+09:00 = 540 min) formats local time without UTC suffix.
    let kst_widget = ops.project_widget_summary(
        now_ms,
        "goat2://settings/usage?tab=limits",
        6,
        true,
        Some(540),
    );
    let kst_providers = kst_widget.providers.expect("kst providers");
    assert_eq!(
        kst_providers[0].windows[0].reset,
        "Next reset Dec 20, 11:00 PM"
    );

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

#[test]
fn cgate_regression_rfc3339_century_leap_years_and_leap_second() {
    assert!(parse_rfc3339_epoch_ms("1900-02-29T00:00:00Z").is_err());
    assert!(parse_rfc3339_epoch_ms("2000-02-29T00:00:00Z").is_ok());
    let leap_sec = parse_rfc3339_epoch_ms("2026-12-20T23:59:60Z").expect("leap second");
    let prev_sec = parse_rfc3339_epoch_ms("2026-12-20T23:59:59Z").expect("59s");
    assert_eq!(leap_sec, prev_sec);
}

#[test]
fn cgate_regression_ledger_models_dedup_null_restores_and_blank_account_key() {
    let now_ms = parse_rfc3339_epoch_ms("2026-12-20T12:00:00Z").expect("now");
    let raw = serde_json::json!({
        "today": {
            "totals": { "totalTokens": 3000, "effectiveCostUsd": 0.30, "eventCount": 2 },
            "byModel": [
                { "provider": "openai", "model": "gpt-5", "aggregate": { "totalTokens": 1000, "effectiveCostUsd": 0.10 } },
                { "provider": "codex", "model": "gpt-5", "aggregate": { "totalTokens": 2000, "effectiveCostUsd": 0.20 } }
            ]
        },
        "limits": [
            {
                "accountKey": "   ",
                "id": "real-id",
                "provider": "codex",
                "name": "Primary",
                "status": "ready",
                "checkedAt": "2026-12-20T11:59:00Z",
                "windows": [{
                    "id": "5h",
                    "label": "5-hour",
                    "kind": "session",
                    "usedPercent": 10.0,
                    "restoresPercent": null
                }]
            }
        ]
    })
    .to_string();
    let fallback = serde_json::json!([
        {
            "accountKey": "REAL-ID",
            "provider": "codex",
            "name": "Duplicate Different Case",
            "status": "ready",
            "windows": []
        },
        {
            "accountKey": "real-id",
            "provider": "claude",
            "name": "Different Provider Same Id",
            "status": "ready",
            "windows": []
        }
    ])
    .to_string();

    let summary = project_usage_environment_ledger(
        "env-1",
        "Mac",
        &raw,
        "2026-12-20",
        "2026-12-20",
        now_ms,
        Some(&fallback),
    )
    .expect("summary");
    assert_eq!(summary.models.len(), 1);
    assert_eq!(summary.models[0].id, "codex:gpt-5");
    assert_eq!(summary.models[0].total_tokens, 3000);
    assert!((summary.models[0].cost_usd - 0.30).abs() < 1e-9);
    assert_eq!(summary.limits.len(), 2);
    assert_eq!(summary.limits[0].id, "real-id");
    assert_eq!(summary.limits[0].windows[0].restores_percent, None);
    assert_eq!(summary.limits[1].provider, UsageProviderKind::Claude);
}

#[test]
fn cgate_regression_duplicate_account_blank_name_fleet_clamp_and_widget_edge_cases() {
    let now_ms = parse_rfc3339_epoch_ms("2026-12-20T12:00:00Z").expect("now");
    let obs_ms = now_ms - 60_000;
    let reset_ms = now_ms + 3_600_000;

    let env1 = UsageEnvironmentSummary {
        environment_id: "e1".to_owned(),
        label: "A".to_owned(),
        connected: true,
        enabled: true,
        totals: UsageTotals {
            total_tokens: -500,
            cost_usd: f64::NAN,
            sessions: -2,
            records: -1,
            ..UsageTotals::default()
        },
        limits: vec![UsageLimitAccount {
            id: "shared".to_owned(),
            provider: UsageProviderKind::Codex,
            name: "   ".to_owned(), // blank name on existing winner!
            email: None,
            plan: None,
            status: UsageLimitStatus::Ready,
            release_at_epoch_ms: None,
            note: None,
            windows: vec![UsageLimitWindow {
                id: "5h".to_owned(),
                label: "5-hour".to_owned(),
                kind: UsageLimitWindowKind::Session,
                used_percent: 20.0,
                remaining_percent: 80,
                resets_at_epoch_ms: Some(reset_ms),
                window_duration_mins: Some(300),
                restores_percent: None,
                observed_at_epoch_ms: Some(obs_ms),
                exhausted: None,
                countdown: None,
            }],
            reset_credits: None,
            signed_in_labels: vec!["A".to_owned()],
            source_label: Some("A".to_owned()),
            zero_spend_cap: None,
            checked_at_epoch_ms: Some(obs_ms),
            aggregated: true,
            accent_hex: None,
        }],
        ..UsageEnvironmentSummary::default()
    };

    let mut env2 = env1.clone();
    env2.environment_id = "e2".to_owned();
    env2.totals.total_tokens = 1000;
    env2.totals.cost_usd = f64::MAX;
    env2.limits[0].name = "Recovered Name".to_owned();
    env2.limits[0].signed_in_labels = vec!["B".to_owned()];

    let mut env3 = env2.clone();
    env3.environment_id = "e3".to_owned();
    env3.totals.cost_usd = f64::MAX; // overflow guard -> stays finite f64::MAX, never INF!

    let fleet = aggregate_fleet_usage(&[env1.clone(), env2.clone(), env3], None, now_ms);
    assert_eq!(fleet.totals.total_tokens, 2000);
    assert!(fleet.totals.cost_usd.is_finite());
    assert_eq!(fleet.limits.len(), 1);
    assert_eq!(fleet.limits[0].name, "Recovered Name");
    assert_eq!(fleet.limits[0].signed_in_labels, vec!["A", "B"]);

    // Widget empty/disconnected returns providers: None.
    let empty_widget = project_widget_summary(&[], now_ms, "goat2://settings/usage", 6, true);
    assert!(empty_widget.providers.is_none());
    let mut disconnected = env1.clone();
    disconnected.connected = false;
    disconnected.limits.clear();
    let disc_widget =
        project_widget_summary(&[disconnected], now_ms, "goat2://settings/usage", 6, true);
    assert!(disc_widget.providers.is_none());

    // Expired widget snapshot (now >= checked_at + SNAPSHOT_MAX_AGE_MS) shows refresh message.
    let expired_widget = project_widget_summary(
        &[env1.clone(), env2.clone()],
        obs_ms + SNAPSHOT_MAX_AGE_MS + 1,
        "goat2://settings/usage",
        6,
        true,
    );
    let exp_providers = expired_widget.providers.expect("providers");
    assert_eq!(exp_providers[0].detail, "Open GOAT to refresh");
    assert!(exp_providers[0].windows.is_empty());

    // Paused / Reauth accounts excluded from widget counts.
    let mut paused = env2;
    paused.limits[0].status = UsageLimitStatus::Paused;
    let paused_widget =
        project_widget_summary(&[paused], now_ms, "goat2://settings/usage", 6, true);
    let paused_providers = paused_widget.providers.expect("paused providers");
    assert_eq!(paused_providers[0].detail, "No limits available");
}

#[test]
fn antigravity_limits_keep_only_the_gemini_windows() {
    let now_ms = parse_rfc3339_epoch_ms("2026-12-26T12:00:00Z").expect("now");
    let limits = |head: serde_json::Value, claude_used: f64| {
        let mut row = json!({
            "accountKey": "a",
            "windows": [
                { "id": "gemini-weekly", "label": "Gemini Models · Weekly", "kind": "weekly", "usedPercent": 14.0 },
                { "id": "gemini-5h", "label": "Gemini Models · 5-hour", "kind": "session", "usedPercent": 57.0 },
                { "id": "3p-weekly", "label": "Claude and GPT models · Weekly", "kind": "weekly", "usedPercent": claude_used },
                { "id": "3p-5h", "label": "Claude and GPT models · 5-hour", "kind": "session", "usedPercent": 98.0 }
            ]
        });
        for (key, value) in head.as_object().expect("head") {
            row[key] = value.clone();
        }
        project_usage_environment_ledger(
            "env-1",
            "Mac",
            &json!({ "limits": [row] }).to_string(),
            "2026-12-26",
            "2026-12-26",
            now_ms,
            None,
        )
        .expect("ledger")
        .limits
        .remove(0)
    };
    let ids = |account: &UsageLimitAccount| -> Vec<String> {
        account.windows.iter().map(|w| w.id.clone()).collect()
    };

    for head in [
        json!({ "provider": "antigravity" }),
        json!({ "driver": " Antigravity " }),
        json!({ "provider": "google", "driver": "antigravity" }),
        json!({ "providerInstanceId": "antigravity" }),
    ] {
        let account = limits(head.clone(), 100.0);
        assert_eq!(ids(&account), ["gemini-weekly", "gemini-5h"], "{head}");
        // A used up Claude and GPT pool does not block the account.
        assert_eq!(account.status, UsageLimitStatus::Ready, "{head}");
    }
    for head in [
        json!({ "provider": "gemini" }),
        json!({ "provider": "google" }),
        json!({ "provider": "codex", "providerInstanceId": "antigravity" }),
    ] {
        let account = limits(head.clone(), 100.0);
        assert_eq!(account.windows.len(), 4, "{head}");
        assert_eq!(account.status, UsageLimitStatus::Blocked, "{head}");
    }
}

#[test]
fn aside_limits_suppress_builtin_subscription_windows() {
    let now_ms = parse_rfc3339_epoch_ms("2026-12-29T12:00:00Z").expect("now");
    let project = |row: serde_json::Value| {
        project_usage_environment_ledger(
            "env-1",
            "Mac",
            &json!({ "limits": [row] }).to_string(),
            "2026-12-29",
            "2026-12-29",
            now_ms,
            None,
        )
        .expect("ledger")
        .limits
    };

    for driver in [
        "aside",
        " Aside ",
        "aside_acp",
        "aside-acp",
        "aside-2",
        "aside_2",
        "aside:2",
    ] {
        let accounts = project(json!({
            "accountKey": "aside-claude",
            "provider": "anthropic",
            "driver": driver,
            "status": "ready",
            "windows": [
                {
                    "id": "weekly",
                    "label": "Free · Weekly",
                    "kind": "weekly",
                    "usedPercent": 100.0,
                    "exhausted": true,
                    "resetsAt": "2027-01-01T00:00:00Z"
                }
            ]
        }));
        assert_eq!(accounts.len(), 1, "{driver}");
        assert!(accounts[0].windows.is_empty(), "{driver}");
        assert_eq!(accounts[0].status, UsageLimitStatus::Ready, "{driver}");
    }

    // Numbered Aside accounts identified via providerInstanceId (without driver) and explicit
    // blocked/exhausted/limited status must never stay Blocked.
    for (instance_id, raw_status) in [
        ("aside-2", "blocked"),
        ("aside-3", "exhausted"),
        ("aside_2", "limited"),
        ("aside:2", "blocked"),
        (" Aside-4 ", "blocked"),
    ] {
        let accounts = project(json!({
            "accountKey": instance_id,
            "provider": "anthropic",
            "providerInstanceId": instance_id,
            "status": raw_status,
            "windows": [
                {
                    "id": "weekly",
                    "label": "Free · Weekly",
                    "kind": "weekly",
                    "usedPercent": 100.0,
                    "exhausted": true
                }
            ]
        }));
        assert_eq!(accounts.len(), 1, "{instance_id}/{raw_status}");
        assert!(accounts[0].windows.is_empty(), "{instance_id}/{raw_status}");
        assert_eq!(
            accounts[0].status,
            UsageLimitStatus::Ready,
            "{instance_id}/{raw_status}"
        );
    }

    // Non-quota account statuses (paused, reauth) remain preserved for Aside rows.
    for (raw_status, expected) in [
        ("paused", UsageLimitStatus::Paused),
        ("reauth", UsageLimitStatus::Reauth),
    ] {
        let accounts = project(json!({
            "accountKey": "aside-2",
            "provider": "anthropic",
            "driver": "aside",
            "status": raw_status,
            "windows": [
                { "id": "weekly", "label": "Free · Weekly", "kind": "weekly", "usedPercent": 100.0 }
            ]
        }));
        assert_eq!(accounts.len(), 1, "{raw_status}");
        assert!(accounts[0].windows.is_empty(), "{raw_status}");
        assert_eq!(accounts[0].status, expected, "{raw_status}");
    }

    // Native Claude/Anthropic rows remain untouched, even if providerInstanceId looks like Aside
    // when an explicit non-Aside driver is present.
    let claude = project(json!({
        "accountKey": "claude-native",
        "provider": "anthropic",
        "driver": "claudeAgent",
        "providerInstanceId": "aside-2",
        "status": "ready",
        "windows": [
            {
                "id": "weekly",
                "label": "Weekly",
                "kind": "weekly",
                "usedPercent": 100.0,
                "exhausted": true
            }
        ]
    }));
    assert_eq!(claude.len(), 1);
    assert_eq!(claude[0].windows.len(), 1);
    assert_eq!(claude[0].status, UsageLimitStatus::Blocked);
}

#[test]
fn widget_reset_dates_use_the_offset_in_force_on_each_date() {
    // New York moves from UTC-5 to UTC-4 at 2027-03-14T07:00:00Z.
    let dst_start_ms = 1_805_007_600_000;
    let now_ms = 1_805_000_400_000; // 2027-03-14T05:00:00Z
    let env = project_usage_environment_ledger(
        "env-1",
        "Mac",
        &json!({ "limits": [{
            "accountKey": "a", "provider": "codex", "name": "Main", "status": "ready",
            "checkedAt": "2027-03-14T04:59:00Z",
            "windows": [
                { "id": "5h", "label": "5-hour", "kind": "session", "usedPercent": 10.0,
                  "resetsAt": "2027-03-14T06:30:00Z" },
                { "id": "week", "label": "Weekly", "kind": "weekly", "usedPercent": 20.0,
                  "resetsAt": "2027-03-18T16:00:00Z" }
            ]
        }] })
        .to_string(),
        "2027-03-14",
        "2027-03-14",
        now_ms,
        None,
    )
    .expect("ledger");
    let resets = |clock: WidgetClock<'_>| -> Vec<String> {
        project_widget_summary_with_clock(
            std::slice::from_ref(&env),
            now_ms,
            "goat2://settings/usage",
            6,
            false,
            clock,
        )
        .providers
        .expect("providers")
        .into_iter()
        .flat_map(|p| p.windows)
        .map(|w| w.reset)
        .collect()
    };

    // Spans may arrive in any order.
    let new_york = ZoneOffsets::new(vec![
        UtcOffsetSpan {
            from_epoch_ms: dst_start_ms,
            offset_seconds: -4 * 3_600,
        },
        UtcOffsetSpan {
            from_epoch_ms: now_ms,
            offset_seconds: -5 * 3_600,
        },
    ])
    .expect("offsets");
    assert_eq!(
        resets(WidgetClock::Zone(&new_york)),
        vec!["Next reset Mar 14, 1:30 AM", "Next reset Mar 18, 12:00 PM"]
    );
    // One offset for both dates is an hour off after the change.
    assert_eq!(
        resets(WidgetClock::FixedOffsetMinutes(-300))[1],
        "Next reset Mar 18, 11:00 AM"
    );

    // The new offset starts exactly at the change, and the first span covers earlier instants.
    assert_eq!(
        new_york.format_widget_timestamp(dst_start_ms - 1),
        "Mar 14, 1:59 AM"
    );
    assert_eq!(
        new_york.format_widget_timestamp(dst_start_ms),
        "Mar 14, 3:00 AM"
    );
    assert_eq!(new_york.format_widget_timestamp(0), "Dec 31, 7:00 PM");

    let kathmandu = ZoneOffsets::new(vec![UtcOffsetSpan {
        from_epoch_ms: 0,
        offset_seconds: 20_700,
    }])
    .expect("offset with minutes");
    assert_eq!(kathmandu.format_widget_timestamp(0), "Jan 1, 5:45 AM");
}

#[test]
fn zone_offsets_refuse_unusable_input() {
    let span = |from_epoch_ms, offset_seconds| UtcOffsetSpan {
        from_epoch_ms,
        offset_seconds,
    };
    for spans in [
        vec![],
        vec![span(5, 0), span(5, 3_600)],
        vec![span(0, 18 * 3_600 + 1)],
        vec![span(0, i32::MIN)],
    ] {
        assert!(matches!(
            ZoneOffsets::new(spans),
            Err(UsageQueueError::InvalidInput { .. })
        ));
    }
    assert!(ZoneOffsets::new(vec![span(i64::MIN, -18 * 3_600), span(i64::MAX, 0)]).is_ok());
}
