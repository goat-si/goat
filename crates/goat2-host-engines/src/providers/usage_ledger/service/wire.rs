//! Bounded wire-snapshot conversion helpers for [`super::UsageLedgerService`].

use chrono::{SecondsFormat, Utc};
use goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
use goat2_contracts::{
    UsageLedgerAggregate as WireAggregate, UsageLedgerBucket as WireBucket,
    UsageLedgerDailyRow as WireDailyRow, UsageLedgerHourlyRow as WireHourlyRow,
    UsageLedgerModelRow as WireModelRow, UsageLedgerProvider as WireProvider,
    UsageLedgerProviderRow as WireProviderRow, UsageLedgerSessionRow as WireSessionRow,
    UsageLedgerSnapshot as WireSnapshot, UsageLedgerWindow as WireWindow,
};

use super::super::UsageLedger;
use super::super::types::{
    DailyUsageRow, HourlyUsageRow, ModelUsageRow, ProviderUsageRow, SessionUsageRow,
    UsageAggregate, UsageBucketReport, UsageLedgerSnapshot, UsageProvider, UsageWindow,
};

/// Maximum sessions included per window bucket on the wire to keep WS frames small and bounded.
pub const MAX_WIRE_SESSIONS: usize = 50;

/// Most distinct days a bucket's `by_day` carries on the wire: two years and a day, enough for the
/// all-time calendar while a long history keeps frames bounded. Totals still cover every day.
pub const MAX_WIRE_DAYS: usize = 731;

/// Keeps the rows of the latest [MAX_WIRE_DAYS] distinct days. `rows` is sorted by day.
pub fn cap_wire_days(mut rows: Vec<WireDailyRow>) -> Vec<WireDailyRow> {
    let mut seen = 0usize;
    let mut previous: Option<&str> = None;
    let mut first_kept = 0usize;
    for (index, row) in rows.iter().enumerate().rev() {
        if previous != Some(row.day.as_str()) {
            seen += 1;
            previous = Some(row.day.as_str());
        }
        if seen > MAX_WIRE_DAYS {
            first_kept = index + 1;
            break;
        }
    }
    rows.drain(..first_kept);
    rows
}

/// Keeps the latest [goat2_contracts::MAX_USAGE_LEDGER_HOURLY_ROWS] rows. `rows` is sorted by hour.
pub fn cap_wire_hours(mut rows: Vec<WireHourlyRow>) -> Vec<WireHourlyRow> {
    let excess = rows
        .len()
        .saturating_sub(goat2_contracts::MAX_USAGE_LEDGER_HOURLY_ROWS);
    rows.drain(..excess);
    rows
}

/// Empty wire snapshot with zeroed aggregates across all four windows.
pub fn empty_wire_snapshot() -> WireSnapshot {
    WireSnapshot {
        generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        today: empty_wire_bucket(WireWindow::Today),
        week_7d: empty_wire_bucket(WireWindow::Week7d),
        month_30d: empty_wire_bucket(WireWindow::Month30d),
        quarter_90d: Some(empty_wire_bucket(WireWindow::Quarter90d)),
        all: empty_wire_bucket(WireWindow::All),
    }
}

pub fn empty_wire_bucket(window: WireWindow) -> WireBucket {
    WireBucket {
        window,
        totals: WireAggregate {
            event_count: 0,
            input_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            output_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 0,
            cache_hit_rate: 0.0,
            estimated_cost_usd: 0.0,
            reported_cost_usd: None,
            effective_cost_usd: 0.0,
            priced_event_count: 0,
            unpriced_event_count: 0,
        },
        by_provider: Vec::new(),
        by_model: Vec::new(),
        by_day: Vec::new(),
        by_session: Vec::new(),
        by_hour: Vec::new(),
    }
}

pub(super) fn snapshots_data_equal(a: &WireSnapshot, b: &WireSnapshot) -> bool {
    a.today == b.today
        && a.week_7d == b.week_7d
        && a.month_30d == b.month_30d
        && a.quarter_90d == b.quarter_90d
        && a.all == b.all
}

fn clamp_u64(v: u64) -> u64 {
    v.min(MAX_SAFE_WIRE_INTEGER)
}

fn sanitize_fraction(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_non_neg(v: f64) -> f64 {
    if v.is_finite() && v >= 0.0 { v } else { 0.0 }
}

fn to_wire_provider(provider: UsageProvider) -> WireProvider {
    match provider {
        UsageProvider::Codex => WireProvider::Codex,
        UsageProvider::Claude => WireProvider::Claude,
        UsageProvider::Gemini => WireProvider::Gemini,
        UsageProvider::Antigravity => WireProvider::Antigravity,
        UsageProvider::OpenCode => WireProvider::OpenCode,
        UsageProvider::Cursor => WireProvider::Cursor,
        UsageProvider::Grok => WireProvider::Grok,
        UsageProvider::Pi => WireProvider::Pi,
        UsageProvider::Omo => WireProvider::Omo,
        UsageProvider::Other => WireProvider::Other,
    }
}

fn to_wire_window(window: UsageWindow) -> WireWindow {
    match window {
        UsageWindow::Today => WireWindow::Today,
        UsageWindow::Week7d => WireWindow::Week7d,
        UsageWindow::Month30d => WireWindow::Month30d,
        UsageWindow::Quarter90d => WireWindow::Quarter90d,
        UsageWindow::All => WireWindow::All,
    }
}

fn to_wire_aggregate(agg: &UsageAggregate) -> WireAggregate {
    WireAggregate {
        event_count: clamp_u64(agg.event_count),
        input_tokens: clamp_u64(agg.input_tokens),
        cache_read_tokens: clamp_u64(agg.cache_read_tokens),
        cache_write_tokens: clamp_u64(agg.cache_write_tokens),
        output_tokens: clamp_u64(agg.output_tokens),
        reasoning_tokens: clamp_u64(agg.reasoning_tokens),
        total_tokens: clamp_u64(agg.total_tokens),
        cache_hit_rate: sanitize_fraction(agg.cache_hit_rate),
        estimated_cost_usd: sanitize_non_neg(agg.estimated_cost_usd),
        reported_cost_usd: agg.reported_cost_usd.map(sanitize_non_neg),
        effective_cost_usd: sanitize_non_neg(agg.effective_cost_usd),
        priced_event_count: clamp_u64(agg.priced_event_count),
        unpriced_event_count: clamp_u64(agg.unpriced_event_count),
    }
}

fn to_wire_bucket(bucket: &UsageBucketReport) -> WireBucket {
    WireBucket {
        window: to_wire_window(bucket.window),
        totals: to_wire_aggregate(&bucket.totals),
        by_provider: bucket
            .by_provider
            .iter()
            .map(|row: &ProviderUsageRow| WireProviderRow {
                provider: to_wire_provider(row.provider),
                aggregate: to_wire_aggregate(&row.aggregate),
            })
            .collect(),
        by_model: bucket
            .by_model
            .iter()
            .map(|row: &ModelUsageRow| WireModelRow {
                provider: to_wire_provider(row.provider),
                model: row.model.clone(),
                aggregate: to_wire_aggregate(&row.aggregate),
            })
            .collect(),
        by_day: cap_wire_days(
            bucket
                .by_day
                .iter()
                .map(|row: &DailyUsageRow| WireDailyRow {
                    day: row.day.clone(),
                    provider: to_wire_provider(row.provider),
                    session_count: Some(clamp_u64(row.session_count)),
                    aggregate: to_wire_aggregate(&row.aggregate),
                })
                .collect(),
        ),
        by_hour: cap_wire_hours(
            bucket
                .by_hour
                .iter()
                .map(|row: &HourlyUsageRow| WireHourlyRow {
                    hour: row.hour.clone(),
                    provider: to_wire_provider(row.provider),
                    session_count: clamp_u64(row.session_count),
                    aggregate: to_wire_aggregate(&row.aggregate),
                })
                .collect(),
        ),
        by_session: bucket
            .by_session
            .iter()
            .take(MAX_WIRE_SESSIONS)
            .map(|row: &SessionUsageRow| WireSessionRow {
                provider: to_wire_provider(row.provider),
                session_id: row.session_id.clone(),
                models: row.models.clone(),
                first_seen: row
                    .first_seen
                    .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true)),
                last_seen: row
                    .last_seen
                    .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true)),
                aggregate: to_wire_aggregate(&row.aggregate),
            })
            .collect(),
    }
}

/// Convert an internal [`UsageLedgerSnapshot`] into the bounded wire [`WireSnapshot`].
pub fn to_wire_snapshot(snapshot: &UsageLedgerSnapshot) -> WireSnapshot {
    WireSnapshot {
        generated_at: snapshot
            .generated_at
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        today: to_wire_bucket(&snapshot.today),
        week_7d: to_wire_bucket(&snapshot.week_7d),
        month_30d: to_wire_bucket(&snapshot.month_30d),
        quarter_90d: Some(to_wire_bucket(&snapshot.quarter_90d)),
        all: to_wire_bucket(&snapshot.all),
    }
}

/// Helper to build a local-timezone snapshot from an existing [`UsageLedger`].
pub fn snapshot_in_local_tz(ledger: &UsageLedger) -> UsageLedgerSnapshot {
    ledger.snapshot_local()
}
