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
