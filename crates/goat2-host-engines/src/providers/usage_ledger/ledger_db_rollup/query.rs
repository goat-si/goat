//! Fast rollup-backed snapshot/window queries and frozen-bucket folding.

use chrono::{DateTime, Duration, TimeZone, Utc};
use rusqlite::{Connection, params};

use super::bucket::{BucketTable, SELECT_RESOLVED_KEYS_BY_BUCKET, read_rollup_row};
use super::{NO_TS_BUCKET, bucket_bounds_secs, bucket_for_ts};
use crate::providers::usage_ledger::aggregate::{
    RollupBucketRow, SnapshotAccumulator, WindowAccumulator,
};
use crate::providers::usage_ledger::ledger_db_query::{EVENT_COLUMNS, read_event};
use crate::providers::usage_ledger::pricing_catalog::PricingCatalog;
use crate::providers::usage_ledger::types::{
    UsageBucketReport, UsageEvent, UsageLedgerSnapshot, UsageWindow,
};

fn spans_local_day<Tz: TimeZone>(row: &RollupBucketRow, tz: &Tz) -> bool {
    match (row.first_seen, row.last_seen) {
        (Some(a), Some(b)) => a.with_timezone(tz).date_naive() != b.with_timezone(tz).date_naive(),
        _ => false,
    }
}

fn straddles_cutoff(row: &RollupBucketRow, cutoff: DateTime<Utc>) -> bool {
    match (row.first_seen, row.last_seen) {
        (Some(first), Some(last)) => first < cutoff && last >= cutoff,
        _ => false,
    }
}

fn add_row_to_snapshot_windows<Tz: TimeZone>(
    acc: &mut SnapshotAccumulator<'_, Tz>,
    row: &RollupBucketRow,
    cutoffs: (DateTime<Utc>, DateTime<Utc>, DateTime<Utc>, DateTime<Utc>),
) {
    let (today_cutoff, week_cutoff, month_cutoff, quarter_cutoff) = cutoffs;
    acc.add_rollup_to_window(UsageWindow::All, row);
    if let Some(first) = row.first_seen {
        if first >= today_cutoff {
            acc.add_rollup_to_window(UsageWindow::Today, row);
        }
        if first >= week_cutoff {
            acc.add_rollup_to_window(UsageWindow::Week7d, row);
        }
        if first >= month_cutoff {
            acc.add_rollup_to_window(UsageWindow::Month30d, row);
        }
        if first >= quarter_cutoff {
            acc.add_rollup_to_window(UsageWindow::Quarter90d, row);
        }
    }
}

fn visit_exact_bucket_events(
    conn: &Connection,
    bucket_30m: i64,
    f: &mut dyn FnMut(&UsageEvent),
) -> rusqlite::Result<()> {
    if let Some((start, end)) = bucket_bounds_secs(bucket_30m) {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events
             WHERE ts_secs >= ?1 AND ts_secs < ?2 AND dedup_key IS NULL"
        ))?;
        let mut rows = stmt.query(params![start, end])?;
        while let Some(row) = rows.next()? {
            f(&read_event(row, 0)?);
        }
    } else {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events WHERE ts_secs IS NULL AND dedup_key IS NULL"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            f(&read_event(row, 0)?);
        }
    }

    let mut stmt = conn.prepare_cached(SELECT_RESOLVED_KEYS_BY_BUCKET)?;
    let mut rows = stmt.query([bucket_30m])?;
    while let Some(row) = rows.next()? {
        f(&read_event(row, 0)?);
    }
    Ok(())
}

/// Streams `rollup_session_buckets` (all rows when `min_bucket` is `None`, or `bucket_30m >= min`
/// when `Some`), forwarding non-straddling buckets directly to `on_rollup` and replaying only
/// boundary buckets where `needs_exact` returns `true` through exact raw/resolved events.
fn stream_live_buckets<A>(
    conn: &Connection,
    min_bucket: Option<i64>,
    acc: &mut A,
    needs_exact: impl Fn(&A, &RollupBucketRow) -> bool,
    mut on_rollup: impl FnMut(&mut A, &RollupBucketRow),
    mut on_exact: impl FnMut(&mut A, &UsageEvent),
) -> rusqlite::Result<()> {
    let mut exact_buckets: Vec<i64> = Vec::new();
    let mut cur_bucket: Option<i64> = None;
    let mut cur_rows: Vec<RollupBucketRow> = Vec::new();
    let mut cur_needs_exact = false;

    let mut flush_bucket =
        |bucket_id: i64, rows: &mut Vec<RollupBucketRow>, is_exact: bool, acc: &mut A| {
            if is_exact {
                exact_buckets.push(bucket_id);
                rows.clear();
                return;
            }
            for row in rows.drain(..) {
                on_rollup(acc, &row);
            }
        };

    {
        let mut stmt = conn.prepare_cached(match min_bucket {
            Some(_) => BucketTable::Live.select_from_bucket_sql(),
            None => BucketTable::Live.select_all_sql(),
        })?;
        let mut rows = match min_bucket {
            Some(min) => stmt.query([min])?,
            None => stmt.query([])?,
        };
        while let Some(raw) = rows.next()? {
            let row = read_rollup_row(raw, BucketTable::Live)?;
            if cur_bucket != Some(row.bucket_30m) {
                if let Some(prev) = cur_bucket {
                    flush_bucket(prev, &mut cur_rows, cur_needs_exact, acc);
                }
                cur_bucket = Some(row.bucket_30m);
                cur_needs_exact = false;
            }
            if !cur_needs_exact {
                if needs_exact(acc, &row) {
                    cur_needs_exact = true;
                    cur_rows.clear();
                } else {
                    cur_rows.push(row);
                }
            }
        }
        if let Some(prev) = cur_bucket {
            flush_bucket(prev, &mut cur_rows, cur_needs_exact, acc);
        }
    }

    for bucket_30m in exact_buckets {
        visit_exact_bucket_events(conn, bucket_30m, &mut |ev| on_exact(acc, ev))?;
    }
    Ok(())
}

/// Fast snapshot query backed by `rollup_session_buckets` (typically < 2ms even on 250k+ events).
/// Caller must ensure `is_rollup_valid(conn, catalog)` is true and `direct` contains no keyed
/// events (keyed direct events fall back to `visit_deduped`).
pub(in crate::providers::usage_ledger) fn query_snapshot_from_rollups<Tz: TimeZone>(
    conn: &Connection,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    tz: &Tz,
    catalog: &PricingCatalog,
    direct: &[UsageEvent],
) -> rusqlite::Result<UsageLedgerSnapshot> {
    let mut acc = SnapshotAccumulator::new(now, today_start, tz, Some(catalog));
    let cutoffs = acc.cutoffs();
    let (today_cutoff, week_cutoff, month_cutoff, quarter_cutoff) = cutoffs;

    stream_live_buckets(
        conn,
        None,
        &mut acc,
        |acc, row| {
            spans_local_day(row, acc.tz())
                || straddles_cutoff(row, today_cutoff)
                || straddles_cutoff(row, week_cutoff)
                || straddles_cutoff(row, month_cutoff)
                || straddles_cutoff(row, quarter_cutoff)
        },
        |acc, row| add_row_to_snapshot_windows(acc, row, cutoffs),
        |acc, ev| acc.add(ev),
    )?;
    fold_frozen_into_snapshot(conn, &mut acc)?;
    for ev in direct {
        acc.add(ev);
    }
    Ok(acc.finish())
}

/// Fast single-window query backed by `rollup_session_buckets`.
pub(in crate::providers::usage_ledger) fn query_bucket_from_rollups<Tz: TimeZone>(
    conn: &Connection,
    window: UsageWindow,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    tz: &Tz,
    catalog: &PricingCatalog,
    direct: &[UsageEvent],
) -> rusqlite::Result<UsageBucketReport> {
    let mut acc = WindowAccumulator::new(window, now, today_start, tz, Some(catalog));
    let cutoff: Option<DateTime<Utc>> = match window {
        UsageWindow::All => None,
        UsageWindow::Today => Some(today_start),
        UsageWindow::Week7d => Some(now - Duration::days(7)),
        UsageWindow::Month30d => Some(now - Duration::days(30)),
        UsageWindow::Quarter90d => Some(now - Duration::days(90)),
    };
    let min_bucket = cutoff.map_or(NO_TS_BUCKET, |c| bucket_for_ts(Some(c)));

    stream_live_buckets(
        conn,
        Some(min_bucket),
        &mut acc,
        |acc, row| {
            spans_local_day(row, acc.tz()) || cutoff.is_some_and(|c| straddles_cutoff(row, c))
        },
        |acc, row| {
            let include = match cutoff {
                None => true,
                Some(c) => row.first_seen.is_some_and(|first| first >= c),
            };
            if include {
                acc.add_rollup(row);
            }
        },
        |acc, ev| acc.add(ev),
    )?;
    fold_frozen_into_bucket(conn, cutoff, &mut acc)?;
    for ev in direct {
        acc.add(ev);
    }
    Ok(acc.finish())
}

/// Folds durable `rollup_frozen_buckets` into a multi-window [`SnapshotAccumulator`] using exact
/// window cutoff checks (never invoking `visit_exact_bucket_events`, because frozen rows have no
/// underlying raw `events` rows).
pub(in crate::providers::usage_ledger) fn fold_frozen_into_snapshot<Tz: TimeZone>(
    conn: &Connection,
    acc: &mut SnapshotAccumulator<'_, Tz>,
) -> rusqlite::Result<()> {
    let cutoffs = acc.cutoffs();
    let mut stmt = conn.prepare_cached(BucketTable::Frozen.select_all_sql())?;
    let mut rows = stmt.query([])?;
    while let Some(raw) = rows.next()? {
        let row = read_rollup_row(raw, BucketTable::Frozen)?;
        add_row_to_snapshot_windows(acc, &row, cutoffs);
    }
    Ok(())
}

/// Folds durable `rollup_frozen_buckets` matching `cutoff` into a single-window [`WindowAccumulator`].
pub(in crate::providers::usage_ledger) fn fold_frozen_into_bucket<Tz: TimeZone>(
    conn: &Connection,
    cutoff: Option<DateTime<Utc>>,
    acc: &mut WindowAccumulator<'_, Tz>,
) -> rusqlite::Result<()> {
    visit_frozen_buckets_for_window(conn, cutoff, &mut |row| acc.add_rollup(row))
}

/// Visits every `rollup_frozen_buckets` row included in a window with `cutoff` (`None` = `All`).
pub(in crate::providers::usage_ledger) fn visit_frozen_buckets_for_window(
    conn: &Connection,
    cutoff: Option<DateTime<Utc>>,
    f: &mut dyn FnMut(&RollupBucketRow),
) -> rusqlite::Result<()> {
    let min_bucket = cutoff.map_or(NO_TS_BUCKET, |c| bucket_for_ts(Some(c)));
    let mut stmt = conn.prepare_cached(BucketTable::Frozen.select_from_bucket_sql())?;
    let mut rows = stmt.query([min_bucket])?;
    while let Some(raw) = rows.next()? {
        let row = read_rollup_row(raw, BucketTable::Frozen)?;
        let include = match cutoff {
            None => true,
            Some(c) => row.first_seen.is_some_and(|first| first >= c),
        };
        if include {
            f(&row);
        }
    }
    Ok(())
}
