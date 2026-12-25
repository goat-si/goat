//! Unit tests for [`super`] (moved out of `aggregate.rs` to keep it under the line budget).

use super::*;
use crate::providers::usage_ledger::types::TokenCounts;

fn parse_utc(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .expect("valid RFC3339 timestamp")
        .with_timezone(&Utc)
}

fn assert_approx(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-12,
        "expected {expected}, got {actual}"
    );
}

fn make_event(
    provider: UsageProvider,
    model: &str,
    session_id: &str,
    timestamp: Option<&str>,
    tokens: TokenCounts,
    reported_cost_usd: Option<f64>,
) -> UsageEvent {
    UsageEvent {
        provider,
        model: model.to_owned(),
        session_id: session_id.to_owned(),
        dedup_key: None,
        timestamp: timestamp.map(parse_utc),
        tokens,
        reported_cost_usd,
        accepted: true,
        credential_header_id: None,
    }
}

#[test]
fn window_contains_respects_boundaries_and_missing_timestamps() {
    let now = parse_utc("2026-11-30T15:30:00Z");

    // None timestamp is only included in All.
    assert!(!window_contains(UsageWindow::Today, None, now));
    assert!(!window_contains(UsageWindow::Week7d, None, now));
    assert!(!window_contains(UsageWindow::Month30d, None, now));
    assert!(!window_contains(UsageWindow::Quarter90d, None, now));
    assert!(window_contains(UsageWindow::All, None, now));

    // Exact UTC midnight boundary.
    let midnight = Some(parse_utc("2026-11-30T00:00:00Z"));
    let before_midnight = Some(parse_utc("2026-11-29T23:59:59.999999999Z"));
    assert!(window_contains(UsageWindow::Today, midnight, now));
    assert!(!window_contains(UsageWindow::Today, before_midnight, now));
    assert!(window_contains(UsageWindow::Week7d, before_midnight, now));

    // Exact 7-day rolling boundary.
    let at_7d = Some(parse_utc("2026-11-23T15:30:00Z"));
    let before_7d = Some(parse_utc("2026-11-23T15:29:59Z"));
    assert!(window_contains(UsageWindow::Week7d, at_7d, now));
    assert!(!window_contains(UsageWindow::Week7d, before_7d, now));
    assert!(window_contains(UsageWindow::Month30d, before_7d, now));

    // Exact 30-day rolling boundary.
    let at_30d = Some(parse_utc("2026-10-31T15:30:00Z"));
    let before_30d = Some(parse_utc("2026-10-31T15:29:59Z"));
    assert!(window_contains(UsageWindow::Month30d, at_30d, now));
    assert!(!window_contains(UsageWindow::Month30d, before_30d, now));
    assert!(window_contains(UsageWindow::Quarter90d, before_30d, now));

    // Exact 90-day rolling boundary (2026-11-30 minus 90 days = 2026-09-01).
    let at_90d = Some(parse_utc("2026-09-01T15:30:00Z"));
    let before_90d = Some(parse_utc("2026-09-01T15:29:59Z"));
    assert!(window_contains(UsageWindow::Quarter90d, at_90d, now));
    assert!(!window_contains(UsageWindow::Quarter90d, before_90d, now));
    assert!(window_contains(UsageWindow::All, before_90d, now));
}

#[test]
fn aggregate_window_computes_tokens_cache_rate_and_costs() {
    let now = parse_utc("2026-11-30T12:00:00Z");

    let known_tokens = TokenCounts {
        input_tokens: 600,
        cache_read_tokens: 400,
        cache_write_tokens: 0,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens: 150,
        reasoning_tokens: 100,
    };
    let reported_only_tokens = TokenCounts {
        input_tokens: 300,
        cache_read_tokens: 100,
        cache_write_tokens: 100,
        cache_write_5m_tokens: Some(100),
        cache_write_1h_tokens: None,
        output_tokens: 50,
        reasoning_tokens: 0,
    };
    let unpriced_tokens = TokenCounts {
        input_tokens: 100,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens: 50,
        reasoning_tokens: 0,
    };

    let events = [
        make_event(
            UsageProvider::Codex,
            "gpt-5.4",
            "sess-1",
            Some("2026-11-30T10:00:00Z"),
            known_tokens,
            None,
        ),
        make_event(
            UsageProvider::Claude,
            "vendor/mystery-model",
            "sess-2",
            Some("2026-11-30T10:05:00Z"),
            reported_only_tokens,
            Some(0.05),
        ),
        make_event(
            UsageProvider::Claude,
            "custom-local-unpriced",
            "sess-2",
            Some("2026-11-30T10:10:00Z"),
            unpriced_tokens,
            None,
        ),
    ];

    let report = aggregate_window(&events, UsageWindow::Today, now);
    assert_eq!(report.window, UsageWindow::Today);
    assert_eq!(report.totals.event_count, 3);
    assert_eq!(report.totals.input_tokens, 1000);
    assert_eq!(report.totals.cache_read_tokens, 500);
    assert_eq!(report.totals.cache_write_tokens, 100);
    assert_eq!(report.totals.output_tokens, 250);
    assert_eq!(report.totals.reasoning_tokens, 100);
    assert_eq!(report.totals.total_tokens, 1950);
    // cache_read / total_input = 500 / (1000 + 500 + 100) = 500 / 1600 = 0.3125
    assert_approx(report.totals.cache_hit_rate, 0.3125);

    let expected_known = calculate_cost("gpt-5.4", &known_tokens, None);
    let expected_reported =
        calculate_cost("vendor/mystery-model", &reported_only_tokens, Some(0.05));
    let expected_unpriced = calculate_cost("custom-local-unpriced", &unpriced_tokens, None);

    let expected_est = expected_known.estimated_usd.unwrap_or(0.0)
        + expected_reported.estimated_usd.unwrap_or(0.0)
        + expected_unpriced.estimated_usd.unwrap_or(0.0);
    let expected_eff = expected_known.effective_usd.unwrap_or(0.0)
        + expected_reported.effective_usd.unwrap_or(0.0)
        + expected_unpriced.effective_usd.unwrap_or(0.0);

    assert_approx(report.totals.estimated_cost_usd, expected_est);
    assert_approx(
        report.totals.reported_cost_usd.expect("reported cost"),
        0.05,
    );
    assert_approx(report.totals.effective_cost_usd, expected_eff);

    let expected_priced = u64::from(expected_known.effective_usd.is_some())
        + u64::from(expected_reported.effective_usd.is_some())
        + u64::from(expected_unpriced.effective_usd.is_some());
    assert_eq!(report.totals.priced_event_count, expected_priced);
    assert_eq!(report.totals.unpriced_event_count, 3 - expected_priced);

    // Session 2 has two distinct models sorted alphabetically and accurate first/last seen.
    let sess_2 = report
        .by_session
        .iter()
        .find(|s| s.session_id == "sess-2")
        .expect("sess-2 present");
    assert_eq!(
        sess_2.models,
        vec![
            "custom-local-unpriced".to_owned(),
            "vendor/mystery-model".to_owned(),
        ]
    );
    assert_eq!(sess_2.first_seen, Some(parse_utc("2026-11-30T10:05:00Z")));
    assert_eq!(sess_2.last_seen, Some(parse_utc("2026-11-30T10:10:00Z")));
}

#[test]
fn deterministic_sorting_and_none_last_seen_ordering() {
    let now = parse_utc("2026-11-30T12:00:00Z");
    let small = TokenCounts {
        input_tokens: 10,
        output_tokens: 10,
        ..Default::default()
    };
    let large = TokenCounts {
        input_tokens: 500,
        output_tokens: 500,
        ..Default::default()
    };

    let events = [
        // Unpriced with no timestamp -> must sort last in by_session.
        make_event(
            UsageProvider::Other,
            "local-a",
            "sess-none",
            None,
            large,
            None,
        ),
        // Same cost (0.10), fewer tokens, earlier timestamp.
        make_event(
            UsageProvider::Claude,
            "unknown-z",
            "sess-early",
            Some("2026-11-30T08:00:00Z"),
            small,
            Some(0.10),
        ),
        // Same cost (0.10), more tokens, later timestamp.
        make_event(
            UsageProvider::Codex,
            "unknown-a",
            "sess-late",
            Some("2026-11-30T11:00:00Z"),
            large,
            Some(0.10),
        ),
        // Higher cost (0.25), middle timestamp.
        make_event(
            UsageProvider::Gemini,
            "unknown-b",
            "sess-mid",
            Some("2026-11-30T09:00:00Z"),
            small,
            Some(0.25),
        ),
    ];

    let report = aggregate_window(&events, UsageWindow::All, now);

    // by_provider: cost desc (Gemini 0.25), then tied 0.10 -> tokens desc
    // (Codex 1000 > Claude 20), then Other (0.0).
    let provider_order: Vec<UsageProvider> =
        report.by_provider.iter().map(|r| r.provider).collect();
    assert_eq!(
        provider_order,
        vec![
            UsageProvider::Gemini,
            UsageProvider::Codex,
            UsageProvider::Claude,
            UsageProvider::Other,
        ]
    );

    // by_model follows the same ordering.
    let model_order: Vec<&str> = report.by_model.iter().map(|r| r.model.as_str()).collect();
    assert_eq!(
        model_order,
        vec!["unknown-b", "unknown-a", "unknown-z", "local-a"]
    );

    // by_session: last_seen desc, with None last.
    let session_order: Vec<&str> = report
        .by_session
        .iter()
        .map(|r| r.session_id.as_str())
        .collect();
    assert_eq!(
        session_order,
        vec!["sess-late", "sess-mid", "sess-early", "sess-none"]
    );
}

#[test]
fn build_snapshot_matches_individual_window_aggregations() {
    let now = parse_utc("2026-11-30T15:00:00Z");
    let tokens = TokenCounts {
        input_tokens: 100,
        cache_read_tokens: 50,
        output_tokens: 25,
        ..Default::default()
    };

    let events = [
        make_event(
            UsageProvider::Codex,
            "unknown-m1",
            "s-today",
            Some("2026-11-30T01:00:00Z"),
            tokens,
            Some(0.01),
        ),
        make_event(
            UsageProvider::Claude,
            "unknown-m2",
            "s-3d",
            Some("2026-11-27T12:00:00Z"),
            tokens,
            Some(0.02),
        ),
        make_event(
            UsageProvider::Claude,
            "unknown-m2",
            "s-15d",
            Some("2026-11-15T12:00:00Z"),
            tokens,
            Some(0.03),
        ),
        make_event(
            UsageProvider::Other,
            "unknown-m3",
            "s-old",
            Some("2026-09-01T00:00:00Z"),
            tokens,
            None,
        ),
        make_event(
            UsageProvider::Other,
            "unknown-m3",
            "s-none",
            None,
            tokens,
            None,
        ),
    ];

    let snap = build_snapshot(&events, now);
    assert_eq!(snap.generated_at, now);
    assert_eq!(
        snap.today,
        aggregate_window(&events, UsageWindow::Today, now)
    );
    assert_eq!(
        snap.week_7d,
        aggregate_window(&events, UsageWindow::Week7d, now)
    );
    assert_eq!(
        snap.month_30d,
        aggregate_window(&events, UsageWindow::Month30d, now)
    );
    assert_eq!(
        snap.quarter_90d,
        aggregate_window(&events, UsageWindow::Quarter90d, now)
    );
    assert_eq!(snap.all, aggregate_window(&events, UsageWindow::All, now));

    assert_eq!(snap.today.totals.event_count, 1);
    assert_eq!(snap.week_7d.totals.event_count, 2);
    assert_eq!(snap.month_30d.totals.event_count, 3);
    // s-old is 2026-09-01T00:00:00Z which is 15h before 90-day cutoff (2026-09-01T15:00:00Z).
    assert_eq!(snap.quarter_90d.totals.event_count, 3);
    assert_eq!(snap.all.totals.event_count, 5);
}

#[test]
fn zero_input_yields_zero_cache_hit_rate_and_overflow_saturates() {
    let now = parse_utc("2026-11-30T12:00:00Z");
    let output_only = make_event(
        UsageProvider::Other,
        "unknown-zero",
        "s-zero",
        Some("2026-11-30T11:00:00Z"),
        TokenCounts {
            output_tokens: 42,
            ..Default::default()
        },
        None,
    );
    let report = aggregate_window(&[output_only], UsageWindow::Today, now);
    assert_approx(report.totals.cache_hit_rate, 0.0);
    assert_eq!(report.totals.reported_cost_usd, None);

    let huge = TokenCounts {
        input_tokens: u64::MAX - 5,
        cache_read_tokens: 100,
        output_tokens: 100,
        ..Default::default()
    };
    let e1 = make_event(
        UsageProvider::Other,
        "unknown-huge",
        "s-huge",
        Some("2026-11-30T11:00:00Z"),
        huge,
        None,
    );
    let e2 = e1.clone();
    let saturated = aggregate_window(&[e1, e2], UsageWindow::Today, now);
    assert_eq!(saturated.totals.input_tokens, u64::MAX);
    assert_eq!(saturated.totals.total_tokens, u64::MAX);
    assert!((0.0..=1.0).contains(&saturated.totals.cache_hit_rate));
}

#[test]
fn by_day_groups_and_sorts_deterministically_with_timezone() {
    let now = parse_utc("2026-12-01T01:00:00Z"); // 2026-12-01 10:00 KST (+09:00)
    let kst = FixedOffset::east_opt(9 * 3600).unwrap();
    let tokens = TokenCounts {
        input_tokens: 100,
        output_tokens: 50,
        ..Default::default()
    };
    let events = [
        // 2026-11-30 16:00Z == 2026-12-01 01:00 KST (today in KST, yesterday in UTC)
        make_event(
            UsageProvider::Claude,
            "unknown-m",
            "s1",
            Some("2026-11-30T16:00:00Z"),
            tokens,
            Some(0.02),
        ),
        // 2026-11-30 16:30Z == 2026-12-01 01:30 KST
        make_event(
            UsageProvider::Codex,
            "unknown-m",
            "s2",
            Some("2026-11-30T16:30:00Z"),
            tokens,
            Some(0.01),
        ),
        // 2026-11-30 14:00Z == 2026-11-30 23:00 KST (yesterday in KST)
        make_event(
            UsageProvider::Codex,
            "unknown-m",
            "s3",
            Some("2026-11-30T14:00:00Z"),
            tokens,
            Some(0.03),
        ),
        // Missing timestamp is excluded from by_day but kept in All totals.
        make_event(UsageProvider::Other, "unknown-m", "s4", None, tokens, None),
    ];

    // UTC grouping: all 3 timestamped events fall on 2026-11-30.
    let utc_all = aggregate_window(&events, UsageWindow::All, now);
    assert_eq!(utc_all.totals.event_count, 4);
    assert_eq!(utc_all.by_day.len(), 2);
    assert_eq!(utc_all.by_day[0].day, "2026-11-30");
    assert_eq!(utc_all.by_day[0].provider, UsageProvider::Codex);
    assert_eq!(utc_all.by_day[0].aggregate.event_count, 2);
    assert_eq!(utc_all.by_day[1].day, "2026-11-30");
    assert_eq!(utc_all.by_day[1].provider, UsageProvider::Claude);
    assert_eq!(utc_all.by_day[1].aggregate.event_count, 1);

    // KST grouping: 14:00Z -> 2026-11-30; 16:00Z & 16:30Z -> 2026-12-01 (and included in Today!).
    let kst_snap = build_snapshot_from_iter_with_tz(events.iter(), now, &kst);
    assert_eq!(kst_snap.today.totals.event_count, 2);
    assert_eq!(kst_snap.today.by_day.len(), 2);
    assert_eq!(kst_snap.today.by_day[0].day, "2026-12-01");
    assert_eq!(kst_snap.today.by_day[0].provider, UsageProvider::Codex);
    assert_eq!(kst_snap.today.by_day[1].day, "2026-12-01");
    assert_eq!(kst_snap.today.by_day[1].provider, UsageProvider::Claude);

    assert_eq!(kst_snap.all.by_day.len(), 3);
    assert_eq!(kst_snap.all.by_day[0].day, "2026-11-30");
    assert_eq!(kst_snap.all.by_day[0].provider, UsageProvider::Codex);
    assert_eq!(kst_snap.all.by_day[1].day, "2026-12-01");
    assert_eq!(kst_snap.all.by_day[1].provider, UsageProvider::Codex);
    assert_eq!(kst_snap.all.by_day[2].day, "2026-12-01");
    assert_eq!(kst_snap.all.by_day[2].provider, UsageProvider::Claude);
}

fn tokens(input: u64) -> TokenCounts {
    TokenCounts {
        input_tokens: input,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens: 0,
        reasoning_tokens: 0,
    }
}

#[test]
fn today_bucket_carries_local_hourly_rows_with_distinct_session_counts() {
    // 2026-11-30 12:00 UTC is 21:00 in UTC+9: the local day started at 2026-11-29T15:00Z.
    let now = parse_utc("2026-11-30T12:00:00Z");
    let tz = FixedOffset::east_opt(9 * 3600).expect("offset");
    let events = [
        // Yesterday locally (14:59Z = 23:59 local on 11-29): in the week, not in today.
        make_event(
            UsageProvider::Codex,
            "m",
            "s0",
            Some("2026-11-29T14:59:00Z"),
            tokens(1),
            None,
        ),
        // 00:10 local, two events of one session and one of another.
        make_event(
            UsageProvider::Codex,
            "m",
            "s1",
            Some("2026-11-29T15:10:00Z"),
            tokens(10),
            None,
        ),
        make_event(
            UsageProvider::Codex,
            "m",
            "s1",
            Some("2026-11-29T15:40:00Z"),
            tokens(20),
            None,
        ),
        make_event(
            UsageProvider::Codex,
            "m",
            "s2",
            Some("2026-11-29T15:50:00Z"),
            tokens(30),
            None,
        ),
        // 20:05 local, a second provider and the same session id as Codex (other provider, own count).
        make_event(
            UsageProvider::Claude,
            "c",
            "s1",
            Some("2026-11-30T11:05:00Z"),
            tokens(40),
            None,
        ),
    ];
    let snapshot = build_snapshot_from_iter_with_tz(events.iter(), now, &tz);

    let hours: Vec<(String, UsageProvider, u64, u64)> = snapshot
        .today
        .by_hour
        .iter()
        .map(|row| {
            (
                row.hour.clone(),
                row.provider,
                row.session_count,
                row.aggregate.total_tokens,
            )
        })
        .collect();
    assert_eq!(
        hours,
        vec![
            ("2026-11-30T00".to_owned(), UsageProvider::Codex, 2, 60),
            ("2026-11-30T20".to_owned(), UsageProvider::Claude, 1, 40),
        ]
    );
    // Only the today bucket carries hours.
    assert!(snapshot.week_7d.by_hour.is_empty());
    assert!(snapshot.all.by_hour.is_empty());

    // Daily rows count distinct sessions per (day, provider), in the same local zone.
    let days: Vec<(String, UsageProvider, u64)> = snapshot
        .week_7d
        .by_day
        .iter()
        .map(|row| (row.day.clone(), row.provider, row.session_count))
        .collect();
    assert_eq!(
        days,
        vec![
            ("2026-11-29".to_owned(), UsageProvider::Codex, 1),
            ("2026-11-30".to_owned(), UsageProvider::Codex, 2),
            ("2026-11-30".to_owned(), UsageProvider::Claude, 1),
        ]
    );
}

#[test]
fn single_window_today_report_carries_hours() {
    let now = parse_utc("2026-11-30T12:00:00Z");
    let events = vec![make_event(
        UsageProvider::Codex,
        "m",
        "s1",
        Some("2026-11-30T03:15:00Z"),
        tokens(5),
        None,
    )];
    let today = aggregate_window(&events, UsageWindow::Today, now);
    assert_eq!(today.by_hour.len(), 1);
    assert_eq!(today.by_hour[0].hour, "2026-11-30T03");
    let week = aggregate_window(&events, UsageWindow::Week7d, now);
    assert!(week.by_hour.is_empty());
    assert_eq!(week.by_day[0].session_count, 1);
}
