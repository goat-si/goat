use super::*;

fn d(year: i32, month: u8, day: u8) -> LocalDate {
    LocalDate::new(year, month, day).unwrap()
}

fn rec(
    date: LocalDate,
    hour: u8,
    surface: &str,
    model: &str,
    id: &str,
    tokens: u64,
) -> ActivityRecord {
    ActivityRecord {
        thread_id: id.to_owned(),
        local_date: date,
        local_hour: hour,
        surface: surface.to_owned(),
        model: model.to_owned(),
        tokens,
    }
}

#[test]
fn iso_monday_weekly_streaks_cross_month_year_and_leap_boundaries() {
    // 2025-12-29 is Monday (2026-W01); 2026-01-01 (Thu) is the same ISO week.
    assert_eq!(d(2025, 12, 29).iso_weekday_mon0(), 0);
    assert_eq!(d(2026, 1, 1).iso_monday_week_start(), d(2025, 12, 29));
    assert_eq!(d(2026, 1, 1).iso_week_key(), "2026-W01");
    assert_eq!(d(2025, 12, 28).iso_monday_week_start(), d(2025, 12, 22));
    assert_eq!(d(2025, 12, 28).iso_week_key(), "2025-W52");

    // 4 consecutive ISO weeks across Dec 2025 -> Jan 2026, plus an earlier 2-week leap run in 2024.
    let records = vec![
        rec(d(2024, 2, 28), 9, "user", "claude-opus-4-6", "t0", 100),
        rec(d(2024, 2, 29), 10, "user", "claude-opus-4-6", "t1", 100),
        rec(d(2024, 3, 4), 10, "user", "claude-opus-4-6", "t2", 100),
        rec(d(2025, 12, 21), 22, "cli", "gpt-5.4", "t3", 200), // 2025-W51 (Sun)
        rec(d(2025, 12, 25), 14, "bot", "gpt-5.4", "t4", 300), // 2025-W52 (Thu)
        rec(d(2025, 12, 31), 23, "user", "gemini-4", "t5", 400), // 2026-W01 (Wed)
        rec(d(2026, 1, 1), 0, "user", "gemini-4", "t6", 500),  // 2026-W01 (Thu, same ISO week)
        rec(d(2026, 1, 5), 8, "worker", "gemini-4", "t7", 600), // 2026-W02 (Mon)
    ];

    let stats = compute_local_activity_stats(&records, d(2026, 1, 6), 14);
    assert_eq!(stats.streaks.current_weeks, 4);
    assert_eq!(stats.streaks.longest_weeks, 4);
    assert_eq!(stats.streaks.active_weeks, 6);
    assert!(stats.streaks.current_week_active);
    assert_eq!(stats.streaks.current_week_start, "2026-01-05");
    assert_eq!(stats.streaks.current_iso_week, "2026-W02");
    assert_eq!(stats.streaks.current_days, 1); // Jan 5 active, ref Jan 6 (grace = 1 day)
    assert_eq!(stats.streaks.longest_days, 2); // Feb 28-29 and Dec 31-Jan 1
    assert_eq!(stats.heatmap.start_date, "2025-12-24");
    assert_eq!(stats.heatmap.end_date, "2026-01-06");
    assert_eq!(stats.heatmap.days.len(), 14);
    assert_eq!(stats.heatmap.active_days, 4);

    // Grace period on Monday of W03 keeps 4-week streak; skipping W03 entirely resets to 0 in W04.
    let grace = compute_local_activity_stats(&records, d(2026, 1, 12), 14);
    assert_eq!(grace.streaks.current_weeks, 4);
    assert!(!grace.streaks.current_week_active);

    let broken = compute_local_activity_stats(&records, d(2026, 1, 19), 14);
    assert_eq!(broken.streaks.current_weeks, 0);
    assert_eq!(broken.streaks.longest_weeks, 4);
}

#[test]
fn hamilton_rounding_strictly_sums_to_100_with_deterministic_ties() {
    // 3-way exact tie (33.33% each) -> 34/33/33 in deterministic label order.
    let three = hamilton_shares(&[("gamma", 1), ("alpha", 1), ("beta", 1)]);
    assert_eq!(three.iter().map(|s| u16::from(s.percent)).sum::<u16>(), 100);
    assert_eq!(
        three
            .iter()
            .map(|s| (s.label.as_str(), s.percent))
            .collect::<Vec<_>>(),
        vec![("alpha", 34), ("beta", 33), ("gamma", 33)]
    );

    // 7-way uneven counts + zero-count filtered out.
    let uneven = hamilton_shares(&[
        ("a", 7),
        ("b", 7),
        ("c", 7),
        ("d", 3),
        ("e", 2),
        ("f", 1),
        ("g", 1),
        ("zero", 0),
    ]);
    assert_eq!(uneven.len(), 7);
    assert_eq!(
        uneven.iter().map(|s| u16::from(s.percent)).sum::<u16>(),
        100
    );

    // More than 100 items of count 1 still sums strictly to 100.
    let many: Vec<(String, u64)> = (0..137).map(|i| (format!("m-{i:03}"), 1)).collect();
    let many_shares = hamilton_shares(&many);
    assert_eq!(many_shares.len(), 137);
    assert_eq!(
        many_shares
            .iter()
            .map(|s| u16::from(s.percent))
            .sum::<u16>(),
        100
    );

    // Empty / all-zero returns empty.
    assert!(hamilton_shares::<&str>(&[]).is_empty());
    assert!(hamilton_shares(&[("x", 0)]).is_empty());
}

#[test]
fn peak_hour_rhythm_and_local_offset_conversion() {
    // 2026-12-31T15:30:00Z in +09:00 is 2027-01-01 00:30 local (crosses year boundary!).
    let utc_ms = crate::time::parse_rfc3339_ms("2026-12-31T15:30:00Z").unwrap();
    let (local_date, local_hour) = local_date_and_hour_from_utc_ms(utc_ms, 9 * 3600);
    assert_eq!(local_date, d(2027, 1, 1));
    assert_eq!(local_hour, 0);

    let records = vec![
        rec(d(2027, 1, 1), 14, "user", "m1", "t1", 10),
        rec(d(2027, 1, 1), 14, "user", "m1", "t2", 20),
        rec(d(2027, 1, 1), 9, "bot", "m2", "t3", 30),
        rec(d(2027, 1, 1), 21, "cli", "m2", "t4", 40),
    ];
    let stats = compute_local_activity_stats(&records, d(2027, 1, 1), 7);
    assert_eq!(stats.rhythm.peak_hour, Some(14));
    assert_eq!(stats.rhythm.peak_hour_count, 2);
    assert_eq!(
        stats
            .rhythm
            .period_shares
            .iter()
            .map(|s| u16::from(s.percent))
            .sum::<u16>(),
        100
    );
    assert_eq!(
        stats
            .surface_shares
            .iter()
            .map(|s| u16::from(s.percent))
            .sum::<u16>(),
        100
    );
    assert_eq!(
        stats
            .model_shares
            .iter()
            .map(|s| u16::from(s.percent))
            .sum::<u16>(),
        100
    );
}

#[test]
fn warm_cache_hits_on_matching_epoch_and_invalidates_on_change() {
    let mut cache = ActivityStatsWarmCache::default();
    let mut computes = 0usize;
    let ref_date = d(2027, 1, 2);
    let r1 = vec![rec(ref_date, 10, "user", "m1", "t1", 500)];

    let (first, hit1) = cache.get_or_compute("epoch-1", "UTC+0", 84, ref_date, || {
        computes += 1;
        compute_local_activity_stats(&r1, ref_date, 84)
    });
    assert!(!hit1);
    assert_eq!(first.total_events, 1);
    assert_eq!(computes, 1);

    let (second, hit2) = cache.get_or_compute("epoch-1", "UTC+0", 84, ref_date, || {
        computes += 1;
        compute_local_activity_stats(&[], ref_date, 84)
    });
    assert!(hit2);
    assert_eq!(second.total_events, 1);
    assert_eq!(computes, 1);

    // Changing timezone invalidates cache even when epoch, window, and local date match.
    assert!(
        cache
            .get("epoch-1", "Asia/Seoul|+32400", 84, ref_date)
            .is_none()
    );

    // Changing epoch, window, or reference date invalidates cache.
    let r2 = vec![
        rec(ref_date, 10, "user", "m1", "t1", 500),
        rec(ref_date, 11, "bot", "m2", "t2", 700),
    ];
    let (third, hit3) = cache.get_or_compute("epoch-2", "UTC+0", 84, ref_date, || {
        computes += 1;
        compute_local_activity_stats(&r2, ref_date, 84)
    });
    assert!(!hit3);
    assert_eq!(third.total_events, 2);
    assert_eq!(computes, 2);

    assert!(cache.get("epoch-2", "UTC+0", 30, ref_date).is_none());
    assert!(cache.get("epoch-2", "UTC+0", 84, d(2027, 1, 3)).is_none());
    assert!(cache.get("", "UTC+0", 84, ref_date).is_none());
}

#[test]
fn turn_telemetry_normalizes_chronologically_with_deterministic_ties() {
    let mk = |ts: Option<i64>,
              nanos: u32,
              seq: i64,
              sess: &str,
              turn: &str,
              rowid: i64,
              pt: u64,
              dk: Option<&str>| {
        TurnPromptTokenRecord {
            session_id: sess.to_owned(),
            turn_id: turn.to_owned(),
            provider: Some("codex".to_owned()),
            model: Some("gpt-5.4".to_owned()),
            timestamp_ms: ts,
            timestamp_subms_nanos: nanos,
            turn_seq: seq,
            source_rowid: rowid,
            dedup_key: dk.map(str::to_owned),
            prompt_tokens: pt,
            input_tokens: pt,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            output_tokens: 10,
            reasoning_tokens: 0,
        }
    };

    let raw = vec![
        mk(None, 0, 1, "s1", "t-null", 9, 50, None),
        mk(Some(1000), 0, 2, "s1", "t-b", 4, 200, None),
        mk(Some(1000), 0, 2, "s1", "t-a", 5, 150, None),
        mk(Some(1000), 0, 1, "s1", "t-1", 3, 100, Some("dup-1")),
        mk(Some(1000), 0, 1, "s1", "t-1", 8, 125, Some("dup-1")),
    ];
    let normalized = normalize_turn_telemetry(raw);
    let ids: Vec<(&str, u64)> = normalized
        .iter()
        .map(|r| (r.turn_id.as_str(), r.prompt_tokens))
        .collect();
    assert_eq!(
        ids,
        vec![("t-1", 125), ("t-a", 150), ("t-b", 200), ("t-null", 50)]
    );
    let summary = summarize_turn_telemetry(&normalized);
    assert_eq!(summary.turns, 4);
    assert_eq!(summary.total_prompt_tokens, 525);
    assert_eq!(summary.max_prompt_tokens, 200);
    // Latest timed turn wins over trailing undated row.
    assert_eq!(summary.latest_prompt_tokens, Some(200));

    // Merging duplicate breakdown fields uses element-wise max and recomputes prompt total.
    let mut split_a = mk(Some(2000), 0, 1, "s2", "t-split", 1, 100, Some("dup-split"));
    split_a.input_tokens = 100;
    split_a.cache_read_tokens = 0;
    let mut split_b = mk(Some(2000), 0, 1, "s2", "t-split", 2, 100, Some("dup-split"));
    split_b.input_tokens = 0;
    split_b.cache_read_tokens = 100;
    let merged = normalize_turn_telemetry(vec![split_a, split_b]);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].input_tokens, 100);
    assert_eq!(merged[0].cache_read_tokens, 100);
    assert_eq!(merged[0].prompt_tokens, 200);
}
