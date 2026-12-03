//! Time-window filtering and grouped usage aggregation for the Usage Ledger.
//!
//! Aggregates normalized [`UsageEvent`] deltas into [`UsageBucketReport`]s across
//! five windows (`Today`, `Week7d`, `Month30d`, `Quarter90d`, `All`), grouping totals
//! overall as well as by provider, `(provider, model)`, `(day, provider)`, and
//! `(provider, session_id)` with deterministic ordering.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};

use super::pricing::calculate_cost;
use super::pricing_catalog::PricingCatalog;
pub use super::pricing_catalog::calculate_cost_with_catalog;
use super::types::{
    DailyUsageRow, ModelUsageRow, ProviderUsageRow, SessionUsageRow, UsageAggregate,
    UsageBucketReport, UsageEvent, UsageLedgerSnapshot, UsageProvider, UsageWindow,
};

fn start_of_utc_day(now: DateTime<Utc>) -> DateTime<Utc> {
    now.date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("valid midnight")
        .and_utc()
}

/// Start of the calendar day containing `now` in timezone `tz`, converted to UTC.
pub fn start_of_day_in_tz<Tz: TimeZone>(now: DateTime<Utc>, tz: &Tz) -> DateTime<Utc> {
    let local_now = now.with_timezone(tz);
    let date = local_now.date_naive();
    let midnight = date.and_hms_opt(0, 0, 0).expect("valid midnight");
    match tz.from_local_datetime(&midnight) {
        chrono::LocalResult::Single(dt) => dt.with_timezone(&Utc),
        chrono::LocalResult::Ambiguous(earliest, _) => earliest.with_timezone(&Utc),
        chrono::LocalResult::None => (1..=180)
            .find_map(|mins| {
                let candidate = midnight + Duration::minutes(mins);
                tz.from_local_datetime(&candidate)
                    .earliest()
                    .map(|dt| dt.with_timezone(&Utc))
            })
            .unwrap_or_else(|| start_of_utc_day(now)),
    }
}

fn infer_offset_from_day_start(now: DateTime<Utc>, today_start: DateTime<Utc>) -> FixedOffset {
    let mut secs = (start_of_utc_day(now) - today_start)
        .num_seconds()
        .rem_euclid(86_400);
    if secs > 14 * 3_600 {
        secs -= 86_400;
    }
    FixedOffset::east_opt(secs as i32)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset"))
}

/// Returns `true` when an event with `timestamp` falls within `window` relative to `now`
/// using the supplied `today_start` boundary for [`UsageWindow::Today`].
pub fn window_contains_with_day_start(
    window: UsageWindow,
    timestamp: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
) -> bool {
    match window {
        UsageWindow::All => true,
        UsageWindow::Today => timestamp.is_some_and(|ts| ts >= today_start),
        UsageWindow::Week7d => timestamp.is_some_and(|ts| ts >= now - Duration::days(7)),
        UsageWindow::Month30d => timestamp.is_some_and(|ts| ts >= now - Duration::days(30)),
        UsageWindow::Quarter90d => timestamp.is_some_and(|ts| ts >= now - Duration::days(90)),
    }
}

/// Returns `true` when an event with `timestamp` falls within `window` relative to `now`
/// (using UTC midnight for [`UsageWindow::Today`]).
pub fn window_contains(
    window: UsageWindow,
    timestamp: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    window_contains_with_day_start(window, timestamp, now, start_of_utc_day(now))
}

/// Collapse events sharing the same `(provider, dedup_key)` across files or streams by
/// taking component-wise maximum token counts, preserving events without a `dedup_key`
/// untouched.
pub fn deduplicate_events<'a>(
    events: impl Iterator<Item = &'a UsageEvent>,
) -> Vec<Cow<'a, UsageEvent>> {
    let mut out: Vec<Cow<'a, UsageEvent>> = Vec::new();
    let mut seen: HashMap<(UsageProvider, String), usize> = HashMap::new();

    for event in events {
        if let Some(key) = event.dedup_key.as_deref() {
            let lookup_key = (event.provider, key.to_owned());
            if let Some(&idx) = seen.get(&lookup_key) {
                out[idx].to_mut().merge_duplicate(event);
            } else {
                let idx = out.len();
                out.push(Cow::Borrowed(event));
                seen.insert(lookup_key, idx);
            }
        } else {
            out.push(Cow::Borrowed(event));
        }
    }

    out
}

#[derive(Debug, Clone, Copy)]
struct EventCost {
    estimated_usd: Option<f64>,
    reported_usd: Option<f64>,
    effective_usd: Option<f64>,
}

fn event_cost(event: &UsageEvent, catalog: Option<&PricingCatalog>) -> EventCost {
    let cost = match catalog {
        Some(cat) => {
            calculate_cost_with_catalog(cat, &event.model, &event.tokens, event.reported_cost_usd)
        }
        None => calculate_cost(&event.model, &event.tokens, event.reported_cost_usd),
    };
    EventCost {
        estimated_usd: cost.estimated_usd,
        reported_usd: cost.reported_usd,
        effective_usd: cost.effective_usd,
    }
}

#[derive(Debug, Default)]
struct AggregateAcc {
    event_count: u64,
    input_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    estimated_cost_usd: f64,
    reported_cost_usd: Option<f64>,
    effective_cost_usd: f64,
    priced_event_count: u64,
    unpriced_event_count: u64,
}

impl AggregateAcc {
    fn add(&mut self, event: &UsageEvent, cost: EventCost) {
        self.event_count = self.event_count.saturating_add(1);
        self.input_tokens = self.input_tokens.saturating_add(event.tokens.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(event.tokens.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(event.tokens.cache_write_tokens);
        self.output_tokens = self
            .output_tokens
            .saturating_add(event.tokens.output_tokens);
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_add(event.tokens.reasoning_tokens);

        if let Some(est) = cost.estimated_usd {
            self.estimated_cost_usd += est;
        }
        if let Some(rep) = cost.reported_usd {
            self.reported_cost_usd = Some(self.reported_cost_usd.unwrap_or(0.0) + rep);
        }
        if let Some(eff) = cost.effective_usd {
            self.effective_cost_usd += eff;
            self.priced_event_count = self.priced_event_count.saturating_add(1);
        } else {
            self.unpriced_event_count = self.unpriced_event_count.saturating_add(1);
        }
    }

    fn finalize(self) -> UsageAggregate {
        let total_input = self
            .input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens);
        let total_tokens = total_input
            .saturating_add(self.output_tokens)
            .saturating_add(self.reasoning_tokens);
        let cache_hit_rate = if total_input == 0 {
            0.0
        } else {
            (self.cache_read_tokens as f64 / total_input as f64).clamp(0.0, 1.0)
        };

        UsageAggregate {
            event_count: self.event_count,
            input_tokens: self.input_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
            output_tokens: self.output_tokens,
            reasoning_tokens: self.reasoning_tokens,
            total_tokens,
            cache_hit_rate,
            estimated_cost_usd: self.estimated_cost_usd,
            reported_cost_usd: self.reported_cost_usd,
            effective_cost_usd: self.effective_cost_usd,
            priced_event_count: self.priced_event_count,
            unpriced_event_count: self.unpriced_event_count,
        }
    }
}

#[derive(Debug, Default)]
struct SessionAcc {
    models: BTreeSet<String>,
    first_seen: Option<DateTime<Utc>>,
    last_seen: Option<DateTime<Utc>>,
    aggregate: AggregateAcc,
}

impl SessionAcc {
    fn add(&mut self, event: &UsageEvent, cost: EventCost) {
        if !self.models.contains(&event.model) {
            self.models.insert(event.model.clone());
        }
        if let Some(ts) = event.timestamp {
            self.first_seen = Some(match self.first_seen {
                Some(existing) => existing.min(ts),
                None => ts,
            });
            self.last_seen = Some(match self.last_seen {
                Some(existing) => existing.max(ts),
                None => ts,
            });
        }
        self.aggregate.add(event, cost);
    }

    fn finalize(self, provider: UsageProvider, session_id: String) -> SessionUsageRow {
        SessionUsageRow {
            provider,
            session_id,
            models: self.models.into_iter().collect(),
            first_seen: self.first_seen,
            last_seen: self.last_seen,
            aggregate: self.aggregate.finalize(),
        }
    }
}

#[derive(Debug)]
struct BucketAcc {
    window: UsageWindow,
    totals: AggregateAcc,
    by_provider: BTreeMap<UsageProvider, AggregateAcc>,
    by_model: BTreeMap<UsageProvider, BTreeMap<String, AggregateAcc>>,
    by_day: BTreeMap<(String, UsageProvider), AggregateAcc>,
    by_session: BTreeMap<UsageProvider, BTreeMap<String, SessionAcc>>,
}

impl BucketAcc {
    fn new(window: UsageWindow) -> Self {
        Self {
            window,
            totals: AggregateAcc::default(),
            by_provider: BTreeMap::new(),
            by_model: BTreeMap::new(),
            by_day: BTreeMap::new(),
            by_session: BTreeMap::new(),
        }
    }

    fn add<Tz: TimeZone>(&mut self, event: &UsageEvent, cost: EventCost, tz: &Tz) {
        self.totals.add(event, cost);
        self.by_provider
            .entry(event.provider)
            .or_default()
            .add(event, cost);

        let models = self.by_model.entry(event.provider).or_default();
        if let Some(acc) = models.get_mut(&event.model) {
            acc.add(event, cost);
        } else {
            let mut acc = AggregateAcc::default();
            acc.add(event, cost);
            models.insert(event.model.clone(), acc);
        }

        if let Some(ts) = event.timestamp {
            let day = ts
                .with_timezone(tz)
                .date_naive()
                .format("%Y-%m-%d")
                .to_string();
            self.by_day
                .entry((day, event.provider))
                .or_default()
                .add(event, cost);
        }

        let sessions = self.by_session.entry(event.provider).or_default();
        if let Some(acc) = sessions.get_mut(&event.session_id) {
            acc.add(event, cost);
        } else {
            let mut acc = SessionAcc::default();
            acc.add(event, cost);
            sessions.insert(event.session_id.clone(), acc);
        }
    }

    fn finalize(self) -> UsageBucketReport {
        let mut by_provider: Vec<ProviderUsageRow> = self
            .by_provider
            .into_iter()
            .map(|(provider, acc)| ProviderUsageRow {
                provider,
                aggregate: acc.finalize(),
            })
            .collect();
        by_provider.sort_by(|a, b| {
            b.aggregate
                .effective_cost_usd
                .total_cmp(&a.aggregate.effective_cost_usd)
                .then_with(|| b.aggregate.total_tokens.cmp(&a.aggregate.total_tokens))
                .then_with(|| a.provider.cmp(&b.provider))
        });

        let mut by_model: Vec<ModelUsageRow> = self
            .by_model
            .into_iter()
            .flat_map(|(provider, models)| {
                models.into_iter().map(move |(model, acc)| ModelUsageRow {
                    provider,
                    model,
                    aggregate: acc.finalize(),
                })
            })
            .collect();
        by_model.sort_by(|a, b| {
            b.aggregate
                .effective_cost_usd
                .total_cmp(&a.aggregate.effective_cost_usd)
                .then_with(|| b.aggregate.total_tokens.cmp(&a.aggregate.total_tokens))
                .then_with(|| a.provider.cmp(&b.provider))
                .then_with(|| a.model.cmp(&b.model))
        });

        let mut by_session: Vec<SessionUsageRow> = self
            .by_session
            .into_iter()
            .flat_map(|(provider, sessions)| {
                sessions
                    .into_iter()
                    .map(move |(session_id, acc)| acc.finalize(provider, session_id))
            })
            .collect();
        by_session.sort_by(|a, b| {
            b.last_seen
                .cmp(&a.last_seen)
                .then_with(|| {
                    b.aggregate
                        .effective_cost_usd
                        .total_cmp(&a.aggregate.effective_cost_usd)
                })
                .then_with(|| b.aggregate.total_tokens.cmp(&a.aggregate.total_tokens))
                .then_with(|| a.provider.cmp(&b.provider))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });

        let by_day: Vec<DailyUsageRow> = self
            .by_day
            .into_iter()
            .map(|((day, provider), acc)| DailyUsageRow {
                day,
                provider,
                aggregate: acc.finalize(),
            })
            .collect();

        UsageBucketReport {
            window: self.window,
            totals: self.totals.finalize(),
            by_provider,
            by_model,
            by_day,
            by_session,
        }
    }
}

/// Aggregate all deduplicated events falling inside a single [`UsageWindow`] using the supplied
/// timezone `tz` and [`PricingCatalog`].
pub fn aggregate_window_with_tz_and_catalog<Tz: TimeZone>(
    events: &[UsageEvent],
    window: UsageWindow,
    now: DateTime<Utc>,
    tz: &Tz,
    catalog: Option<&PricingCatalog>,
) -> UsageBucketReport {
    let today_start = start_of_day_in_tz(now, tz);
    let mut bucket = BucketAcc::new(window);
    for event in deduplicate_events(events.iter()) {
        if window_contains_with_day_start(window, event.timestamp, now, today_start) {
            let cost = event_cost(&event, catalog);
            bucket.add(&event, cost, tz);
        }
    }
    bucket.finalize()
}

/// Aggregate all deduplicated events falling inside a single [`UsageWindow`] using the supplied
/// timezone `tz` for both [`UsageWindow::Today`] and `by_day` calendar dates.
pub fn aggregate_window_with_tz<Tz: TimeZone>(
    events: &[UsageEvent],
    window: UsageWindow,
    now: DateTime<Utc>,
    tz: &Tz,
) -> UsageBucketReport {
    aggregate_window_with_tz_and_catalog(events, window, now, tz, None)
}

/// Aggregate all deduplicated events falling inside a single [`UsageWindow`] using a
/// caller-supplied `today_start` boundary and [`PricingCatalog`].
pub fn aggregate_window_with_day_start_and_catalog(
    events: &[UsageEvent],
    window: UsageWindow,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    catalog: Option<&PricingCatalog>,
) -> UsageBucketReport {
    let offset = infer_offset_from_day_start(now, today_start);
    let mut bucket = BucketAcc::new(window);
    for event in deduplicate_events(events.iter()) {
        if window_contains_with_day_start(window, event.timestamp, now, today_start) {
            let cost = event_cost(&event, catalog);
            bucket.add(&event, cost, &offset);
        }
    }
    bucket.finalize()
}

/// Aggregate all deduplicated events falling inside a single [`UsageWindow`] using a
/// caller-supplied `today_start` boundary (e.g., local-timezone midnight converted to UTC).
pub fn aggregate_window_with_day_start(
    events: &[UsageEvent],
    window: UsageWindow,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
) -> UsageBucketReport {
    aggregate_window_with_day_start_and_catalog(events, window, now, today_start, None)
}

/// Aggregate all deduplicated events falling inside a single [`UsageWindow`] (UTC day)
/// using `catalog`.
pub fn aggregate_window_with_catalog(
    events: &[UsageEvent],
    window: UsageWindow,
    now: DateTime<Utc>,
    catalog: &PricingCatalog,
) -> UsageBucketReport {
    aggregate_window_with_tz_and_catalog(events, window, now, &Utc, Some(catalog))
}

/// Aggregate all deduplicated events falling inside a single [`UsageWindow`] (UTC day).
pub fn aggregate_window(
    events: &[UsageEvent],
    window: UsageWindow,
    now: DateTime<Utc>,
) -> UsageBucketReport {
    aggregate_window_with_tz(events, window, now, &Utc)
}

/// Build a full multi-window [`UsageLedgerSnapshot`] with cross-file deduplication using the
/// supplied timezone `tz` and optional [`PricingCatalog`].
pub fn build_snapshot_from_iter_with_tz_and_catalog<'a, Tz: TimeZone>(
    events: impl Iterator<Item = &'a UsageEvent>,
    now: DateTime<Utc>,
    tz: &Tz,
    catalog: Option<&PricingCatalog>,
) -> UsageLedgerSnapshot {
    let today_start = start_of_day_in_tz(now, tz);
    build_snapshot_from_iter_inner(events, now, today_start, tz, catalog)
}

/// Build a full multi-window [`UsageLedgerSnapshot`] with cross-file deduplication using the
/// supplied timezone `tz` for both [`UsageWindow::Today`] and `by_day` calendar dates.
pub fn build_snapshot_from_iter_with_tz<'a, Tz: TimeZone>(
    events: impl Iterator<Item = &'a UsageEvent>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> UsageLedgerSnapshot {
    build_snapshot_from_iter_with_tz_and_catalog(events, now, tz, None)
}

fn build_snapshot_from_iter_inner<'a, Tz: TimeZone>(
    events: impl Iterator<Item = &'a UsageEvent>,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    tz: &Tz,
    catalog: Option<&PricingCatalog>,
) -> UsageLedgerSnapshot {
    let week_cutoff = now - Duration::days(7);
    let month_cutoff = now - Duration::days(30);
    let quarter_cutoff = now - Duration::days(90);

    let mut today = BucketAcc::new(UsageWindow::Today);
    let mut week_7d = BucketAcc::new(UsageWindow::Week7d);
    let mut month_30d = BucketAcc::new(UsageWindow::Month30d);
    let mut quarter_90d = BucketAcc::new(UsageWindow::Quarter90d);
    let mut all = BucketAcc::new(UsageWindow::All);

    for event in deduplicate_events(events) {
        let cost = event_cost(&event, catalog);
        all.add(&event, cost, tz);
        if let Some(ts) = event.timestamp {
            if ts >= today_start {
                today.add(&event, cost, tz);
            }
            if ts >= week_cutoff {
                week_7d.add(&event, cost, tz);
            }
            if ts >= month_cutoff {
                month_30d.add(&event, cost, tz);
            }
            if ts >= quarter_cutoff {
                quarter_90d.add(&event, cost, tz);
            }
        }
    }

    UsageLedgerSnapshot {
        generated_at: now,
        today: today.finalize(),
        week_7d: week_7d.finalize(),
        month_30d: month_30d.finalize(),
        quarter_90d: quarter_90d.finalize(),
        all: all.finalize(),
    }
}

/// Build a full multi-window [`UsageLedgerSnapshot`] with cross-file deduplication,
/// a caller-supplied `today_start` boundary, and optional [`PricingCatalog`].
pub fn build_snapshot_from_iter_with_day_start_and_catalog<'a>(
    events: impl Iterator<Item = &'a UsageEvent>,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    catalog: Option<&PricingCatalog>,
) -> UsageLedgerSnapshot {
    let offset = infer_offset_from_day_start(now, today_start);
    build_snapshot_from_iter_inner(events, now, today_start, &offset, catalog)
}

/// Build a full multi-window [`UsageLedgerSnapshot`] with cross-file deduplication and
/// a caller-supplied `today_start` boundary (e.g., local-timezone midnight converted to UTC).
pub fn build_snapshot_from_iter_with_day_start<'a>(
    events: impl Iterator<Item = &'a UsageEvent>,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
) -> UsageLedgerSnapshot {
    build_snapshot_from_iter_with_day_start_and_catalog(events, now, today_start, None)
}

/// Build a full multi-window [`UsageLedgerSnapshot`] in a single pass over `events` (UTC day)
/// using `catalog`.
pub fn build_snapshot_from_iter_with_catalog<'a>(
    events: impl Iterator<Item = &'a UsageEvent>,
    now: DateTime<Utc>,
    catalog: &PricingCatalog,
) -> UsageLedgerSnapshot {
    build_snapshot_from_iter_with_tz_and_catalog(events, now, &Utc, Some(catalog))
}

/// Build a full multi-window [`UsageLedgerSnapshot`] in a single pass over `events` (UTC day).
pub fn build_snapshot_from_iter<'a>(
    events: impl Iterator<Item = &'a UsageEvent>,
    now: DateTime<Utc>,
) -> UsageLedgerSnapshot {
    build_snapshot_from_iter_with_tz(events, now, &Utc)
}

/// Build a full multi-window [`UsageLedgerSnapshot`] from a slice of usage events.
pub fn build_snapshot(events: &[UsageEvent], now: DateTime<Utc>) -> UsageLedgerSnapshot {
    build_snapshot_from_iter(events.iter(), now)
}

#[cfg(test)]
mod tests {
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
}
