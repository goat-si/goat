//! Time-window filtering and grouped usage aggregation for the Usage Ledger.
//!
//! Aggregates normalized [`UsageEvent`] deltas into [`UsageBucketReport`]s across
//! five windows (`Today`, `Week7d`, `Month30d`, `Quarter90d`, `All`), grouping totals
//! overall as well as by provider, `(provider, model)`, `(day, provider)`, and
//! `(provider, session_id)` with deterministic ordering.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};

use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};

use super::pricing::calculate_cost;
use super::pricing_catalog::PricingCatalog;
pub use super::pricing_catalog::calculate_cost_with_catalog;
use super::types::{
    DailyUsageRow, HourlyUsageRow, ModelUsageRow, ProviderUsageRow, SessionUsageRow,
    UsageAggregate, UsageBucketReport, UsageEvent, UsageLedgerSnapshot, UsageProvider, UsageWindow,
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

pub(crate) fn infer_offset_from_day_start(
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
) -> FixedOffset {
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

/// Fixed-point USD scaling factor (pico-dollars: 1 USD = 1e12 pico-dollars).
/// Makes cost summation associative and order-independent across raw scans and materialized rollups
/// while keeping every per-token pricing rate exact to 12 decimal places.
pub(crate) const USD_PICO_SCALE: f64 = 1_000_000_000_000.0;

pub(crate) fn usd_to_pico(usd: f64) -> i128 {
    if !usd.is_finite() {
        return 0;
    }
    let scaled = (usd * USD_PICO_SCALE).round();
    if scaled >= i128::MAX as f64 {
        i128::MAX
    } else if scaled <= i128::MIN as f64 {
        i128::MIN
    } else {
        scaled as i128
    }
}

pub(crate) fn pico_to_usd(pico: i128) -> f64 {
    pico as f64 / USD_PICO_SCALE
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct EventCost {
    pub(crate) estimated_usd: Option<f64>,
    pub(crate) reported_usd: Option<f64>,
    pub(crate) effective_usd: Option<f64>,
}

pub(crate) fn event_cost(event: &UsageEvent, catalog: Option<&PricingCatalog>) -> EventCost {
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

/// One pre-aggregated `(bucket_30m, provider, session_id, model)` row loaded from SQLite rollups.
#[derive(Debug, Clone)]
pub(crate) struct RollupBucketRow {
    pub(crate) bucket_30m: i64,
    pub(crate) provider: UsageProvider,
    pub(crate) session_id: String,
    pub(crate) model: String,
    pub(crate) first_seen: Option<DateTime<Utc>>,
    pub(crate) last_seen: Option<DateTime<Utc>>,
    pub(crate) event_count: u64,
    pub(crate) input_tokens: u64,
    pub(crate) cache_read_tokens: u64,
    pub(crate) cache_write_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) estimated_cost_pico: i128,
    pub(crate) reported_cost_pico: Option<i128>,
    pub(crate) effective_cost_pico: i128,
    pub(crate) priced_event_count: u64,
    pub(crate) unpriced_event_count: u64,
}

#[derive(Debug, Default)]
struct AggregateAcc {
    event_count: u64,
    input_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    estimated_cost_pico: i128,
    reported_cost_pico: Option<i128>,
    effective_cost_pico: i128,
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
            self.estimated_cost_pico = self.estimated_cost_pico.saturating_add(usd_to_pico(est));
        }
        if let Some(rep) = cost.reported_usd {
            self.reported_cost_pico = Some(
                self.reported_cost_pico
                    .unwrap_or(0)
                    .saturating_add(usd_to_pico(rep)),
            );
        }
        if let Some(eff) = cost.effective_usd {
            self.effective_cost_pico = self.effective_cost_pico.saturating_add(usd_to_pico(eff));
            self.priced_event_count = self.priced_event_count.saturating_add(1);
        } else {
            self.unpriced_event_count = self.unpriced_event_count.saturating_add(1);
        }
    }

    fn add_rollup(&mut self, row: &RollupBucketRow) {
        self.event_count = self.event_count.saturating_add(row.event_count);
        self.input_tokens = self.input_tokens.saturating_add(row.input_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(row.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(row.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(row.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(row.reasoning_tokens);
        self.estimated_cost_pico = self
            .estimated_cost_pico
            .saturating_add(row.estimated_cost_pico);
        if let Some(rep) = row.reported_cost_pico {
            self.reported_cost_pico =
                Some(self.reported_cost_pico.unwrap_or(0).saturating_add(rep));
        }
        self.effective_cost_pico = self
            .effective_cost_pico
            .saturating_add(row.effective_cost_pico);
        self.priced_event_count = self
            .priced_event_count
            .saturating_add(row.priced_event_count);
        self.unpriced_event_count = self
            .unpriced_event_count
            .saturating_add(row.unpriced_event_count);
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
            estimated_cost_usd: pico_to_usd(self.estimated_cost_pico),
            reported_cost_usd: self.reported_cost_pico.map(pico_to_usd),
            effective_cost_usd: pico_to_usd(self.effective_cost_pico),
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

    fn add_rollup(&mut self, row: &RollupBucketRow) {
        if !self.models.contains(&row.model) {
            self.models.insert(row.model.clone());
        }
        if let Some(ts) = row.first_seen {
            self.first_seen = Some(match self.first_seen {
                Some(existing) => existing.min(ts),
                None => ts,
            });
        }
        if let Some(ts) = row.last_seen {
            self.last_seen = Some(match self.last_seen {
                Some(existing) => existing.max(ts),
                None => ts,
            });
        }
        self.aggregate.add_rollup(row);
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

/// One `(day or hour, provider)` slot: its aggregate and the distinct sessions that used it. Sessions
/// are kept as 64-bit hashes of their ids, so a long history holds no copies of the id strings.
#[derive(Debug, Default)]
struct SlotAcc {
    aggregate: AggregateAcc,
    sessions: HashSet<u64>,
}

fn session_hash(session_id: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    session_id.hash(&mut hasher);
    hasher.finish()
}

fn local_day_key<Tz: TimeZone>(ts: DateTime<Utc>, tz: &Tz) -> String {
    ts.with_timezone(tz)
        .date_naive()
        .format("%Y-%m-%d")
        .to_string()
}

fn local_hour_key<Tz: TimeZone>(ts: DateTime<Utc>, tz: &Tz) -> String {
    ts.with_timezone(tz)
        .naive_local()
        .format("%Y-%m-%dT%H")
        .to_string()
}

#[derive(Debug)]
struct BucketAcc {
    window: UsageWindow,
    totals: AggregateAcc,
    by_provider: BTreeMap<UsageProvider, AggregateAcc>,
    by_model: BTreeMap<UsageProvider, BTreeMap<String, AggregateAcc>>,
    by_day: BTreeMap<(String, UsageProvider), SlotAcc>,
    /// Filled for [UsageWindow::Today] only: the hours of the current local day.
    by_hour: BTreeMap<(String, UsageProvider), SlotAcc>,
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
            by_hour: BTreeMap::new(),
            by_session: BTreeMap::new(),
        }
    }

    fn hourly(&self) -> bool {
        self.window == UsageWindow::Today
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
            let session = session_hash(&event.session_id);
            let slot = self
                .by_day
                .entry((local_day_key(ts, tz), event.provider))
                .or_default();
            slot.aggregate.add(event, cost);
            slot.sessions.insert(session);
            if self.hourly() {
                let slot = self
                    .by_hour
                    .entry((local_hour_key(ts, tz), event.provider))
                    .or_default();
                slot.aggregate.add(event, cost);
                slot.sessions.insert(session);
            }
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

    fn add_rollup<Tz: TimeZone>(&mut self, row: &RollupBucketRow, tz: &Tz) {
        self.totals.add_rollup(row);
        self.by_provider
            .entry(row.provider)
            .or_default()
            .add_rollup(row);

        let models = self.by_model.entry(row.provider).or_default();
        if let Some(acc) = models.get_mut(&row.model) {
            acc.add_rollup(row);
        } else {
            let mut acc = AggregateAcc::default();
            acc.add_rollup(row);
            models.insert(row.model.clone(), acc);
        }

        if let Some(ts) = row.first_seen {
            let session = session_hash(&row.session_id);
            let slot = self
                .by_day
                .entry((local_day_key(ts, tz), row.provider))
                .or_default();
            slot.aggregate.add_rollup(row);
            slot.sessions.insert(session);
            if self.hourly() {
                let slot = self
                    .by_hour
                    .entry((local_hour_key(ts, tz), row.provider))
                    .or_default();
                slot.aggregate.add_rollup(row);
                slot.sessions.insert(session);
            }
        }

        let sessions = self.by_session.entry(row.provider).or_default();
        if let Some(acc) = sessions.get_mut(&row.session_id) {
            acc.add_rollup(row);
        } else {
            let mut acc = SessionAcc::default();
            acc.add_rollup(row);
            sessions.insert(row.session_id.clone(), acc);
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
            .map(|((day, provider), slot)| DailyUsageRow {
                day,
                provider,
                session_count: slot.sessions.len() as u64,
                aggregate: slot.aggregate.finalize(),
            })
            .collect();

        let by_hour: Vec<HourlyUsageRow> = self
            .by_hour
            .into_iter()
            .map(|((hour, provider), slot)| HourlyUsageRow {
                hour,
                provider,
                session_count: slot.sessions.len() as u64,
                aggregate: slot.aggregate.finalize(),
            })
            .collect();

        UsageBucketReport {
            window: self.window,
            totals: self.totals.finalize(),
            by_provider,
            by_model,
            by_day,
            by_session,
            by_hour,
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
    let mut acc = WindowAccumulator::new(window, now, today_start, tz, catalog);
    for event in deduplicate_events(events.iter()) {
        acc.add(&event);
    }
    acc.finish()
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
    let mut acc = WindowAccumulator::new(window, now, today_start, &offset, catalog);
    for event in deduplicate_events(events.iter()) {
        acc.add(&event);
    }
    acc.finish()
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
    let mut acc = SnapshotAccumulator::new(now, today_start, tz, catalog);
    for event in deduplicate_events(events) {
        acc.add(&event);
    }
    acc.finish()
}

/// Multi-window snapshot built one already-deduplicated event at a time, so a caller that streams
/// events (the SQLite-backed ledger) never holds them all. Feeding it the output of
/// [`deduplicate_events`] in order gives exactly the snapshot of the slice and iterator builders.
pub(crate) struct SnapshotAccumulator<'a, Tz: TimeZone> {
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    week_cutoff: DateTime<Utc>,
    month_cutoff: DateTime<Utc>,
    quarter_cutoff: DateTime<Utc>,
    tz: &'a Tz,
    catalog: Option<&'a PricingCatalog>,
    today: BucketAcc,
    week_7d: BucketAcc,
    month_30d: BucketAcc,
    quarter_90d: BucketAcc,
    all: BucketAcc,
}

impl<'a, Tz: TimeZone> SnapshotAccumulator<'a, Tz> {
    pub(crate) fn new(
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        tz: &'a Tz,
        catalog: Option<&'a PricingCatalog>,
    ) -> Self {
        Self {
            now,
            today_start,
            week_cutoff: now - Duration::days(7),
            month_cutoff: now - Duration::days(30),
            quarter_cutoff: now - Duration::days(90),
            tz,
            catalog,
            today: BucketAcc::new(UsageWindow::Today),
            week_7d: BucketAcc::new(UsageWindow::Week7d),
            month_30d: BucketAcc::new(UsageWindow::Month30d),
            quarter_90d: BucketAcc::new(UsageWindow::Quarter90d),
            all: BucketAcc::new(UsageWindow::All),
        }
    }

    pub(crate) fn add(&mut self, event: &UsageEvent) {
        let tz = self.tz;
        let cost = event_cost(event, self.catalog);
        self.all.add(event, cost, tz);
        if let Some(ts) = event.timestamp {
            if ts >= self.today_start {
                self.today.add(event, cost, tz);
            }
            if ts >= self.week_cutoff {
                self.week_7d.add(event, cost, tz);
            }
            if ts >= self.month_cutoff {
                self.month_30d.add(event, cost, tz);
            }
            if ts >= self.quarter_cutoff {
                self.quarter_90d.add(event, cost, tz);
            }
        }
    }

    pub(crate) fn add_rollup_to_window(&mut self, window: UsageWindow, row: &RollupBucketRow) {
        let tz = self.tz;
        match window {
            UsageWindow::All => self.all.add_rollup(row, tz),
            UsageWindow::Today => self.today.add_rollup(row, tz),
            UsageWindow::Week7d => self.week_7d.add_rollup(row, tz),
            UsageWindow::Month30d => self.month_30d.add_rollup(row, tz),
            UsageWindow::Quarter90d => self.quarter_90d.add_rollup(row, tz),
        }
    }

    pub(crate) fn cutoffs(&self) -> (DateTime<Utc>, DateTime<Utc>, DateTime<Utc>, DateTime<Utc>) {
        (
            self.today_start,
            self.week_cutoff,
            self.month_cutoff,
            self.quarter_cutoff,
        )
    }

    pub(crate) fn tz(&self) -> &'a Tz {
        self.tz
    }

    pub(crate) fn finish(self) -> UsageLedgerSnapshot {
        UsageLedgerSnapshot {
            generated_at: self.now,
            today: self.today.finalize(),
            week_7d: self.week_7d.finalize(),
            month_30d: self.month_30d.finalize(),
            quarter_90d: self.quarter_90d.finalize(),
            all: self.all.finalize(),
        }
    }
}

/// Single-window report built one already-deduplicated event at a time (see [`SnapshotAccumulator`]).
pub(crate) struct WindowAccumulator<'a, Tz: TimeZone> {
    window: UsageWindow,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    tz: &'a Tz,
    catalog: Option<&'a PricingCatalog>,
    bucket: BucketAcc,
}

impl<'a, Tz: TimeZone> WindowAccumulator<'a, Tz> {
    pub(crate) fn new(
        window: UsageWindow,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        tz: &'a Tz,
        catalog: Option<&'a PricingCatalog>,
    ) -> Self {
        Self {
            window,
            now,
            today_start,
            tz,
            catalog,
            bucket: BucketAcc::new(window),
        }
    }

    pub(crate) fn add(&mut self, event: &UsageEvent) {
        if window_contains_with_day_start(self.window, event.timestamp, self.now, self.today_start)
        {
            let cost = event_cost(event, self.catalog);
            self.bucket.add(event, cost, self.tz);
        }
    }

    pub(crate) fn add_rollup(&mut self, row: &RollupBucketRow) {
        self.bucket.add_rollup(row, self.tz);
    }

    pub(crate) fn tz(&self) -> &'a Tz {
        self.tz
    }

    pub(crate) fn finish(self) -> UsageBucketReport {
        self.bucket.finalize()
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
#[path = "aggregate_tests.rs"]
mod tests;
