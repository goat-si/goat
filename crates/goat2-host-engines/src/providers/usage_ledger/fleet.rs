//! Multi-host Pen Fleet usage rollup and deterministic wire aggregation.
//!
//! Combines wire [`UsageLedgerBucket`]s and [`UsageLedgerSnapshot`]s across multiple hosts
//! without averaging ratios (recomputing `cache_hit_rate` strictly from summed token counts),
//! clamping all counts to [`MAX_SAFE_WIRE_INTEGER`], and preserving unreachable or unsupported
//! host entries alongside their diagnostic errors.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
use goat2_contracts::{
    MachineRef, UsageLedgerAggregate as WireAggregate, UsageLedgerBucket as WireBucket,
    UsageLedgerDailyRow as WireDailyRow, UsageLedgerHourlyRow as WireHourlyRow,
    UsageLedgerMachineReport, UsageLedgerMachineStatus, UsageLedgerModelRow as WireModelRow,
    UsageLedgerProvider as WireProvider, UsageLedgerProviderRow as WireProviderRow,
    UsageLedgerScopeReport, UsageLedgerSessionRow as WireSessionRow,
    UsageLedgerSnapshot as WireSnapshot, UsageLedgerWindow as WireWindow, UsageLedgerWindowTotals,
};
use serde::{Deserialize, Serialize};

use super::service::{MAX_WIRE_SESSIONS, cap_wire_days, cap_wire_hours};

/// Reachability classification for a fleet host during a usage rollup query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetUsageReachability {
    Reachable,
    Unreachable,
    Unsupported,
}

/// Per-host entry in a [`FleetUsageRollup`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetHostUsageEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub machine: MachineRef,
    pub reachability: FleetUsageReachability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<WireBucket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<WireSnapshot>,
}

/// Combined fleet-wide usage report across reachable and unreachable hosts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetUsageRollup {
    pub generated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WireWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combined_bucket: Option<WireBucket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combined_snapshot: Option<WireSnapshot>,
    pub hosts: Vec<FleetHostUsageEntry>,
    pub reachable_hosts: usize,
    pub unreachable_hosts: usize,
    pub omitted_hosts: usize,
}

fn clamp_wire_u64(v: u64) -> u64 {
    v.min(MAX_SAFE_WIRE_INTEGER)
}

fn sanitize_non_neg(v: f64) -> f64 {
    if v.is_finite() && v >= 0.0 {
        v + 0.0
    } else {
        0.0
    }
}

fn provider_sort_rank(provider: &WireProvider) -> (u8, &str) {
    let rank = match provider {
        WireProvider::Codex => 0,
        WireProvider::Claude => 1,
        WireProvider::Gemini => 2,
        WireProvider::Antigravity => 3,
        WireProvider::OpenCode => 4,
        WireProvider::Cursor => 5,
        WireProvider::Grok => 6,
        WireProvider::Pi => 7,
        WireProvider::Omo => 8,
        WireProvider::Other => 9,
        WireProvider::Unknown(_) => 10,
    };
    (rank, provider.as_str())
}

fn cmp_wire_provider(a: &WireProvider, b: &WireProvider) -> std::cmp::Ordering {
    provider_sort_rank(a).cmp(&provider_sort_rank(b))
}

#[derive(Debug, Default)]
struct WireAggregateAcc {
    event_count: u64,
    input_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    total_tokens: u64,
    estimated_cost_usd: f64,
    reported_cost_usd: Option<f64>,
    effective_cost_usd: f64,
    priced_event_count: u64,
    unpriced_event_count: u64,
}

impl WireAggregateAcc {
    fn add(&mut self, agg: &WireAggregate) {
        self.event_count = clamp_wire_u64(self.event_count.saturating_add(agg.event_count));
        self.input_tokens = clamp_wire_u64(self.input_tokens.saturating_add(agg.input_tokens));
        self.cache_read_tokens =
            clamp_wire_u64(self.cache_read_tokens.saturating_add(agg.cache_read_tokens));
        self.cache_write_tokens = clamp_wire_u64(
            self.cache_write_tokens
                .saturating_add(agg.cache_write_tokens),
        );
        self.output_tokens = clamp_wire_u64(self.output_tokens.saturating_add(agg.output_tokens));
        self.reasoning_tokens =
            clamp_wire_u64(self.reasoning_tokens.saturating_add(agg.reasoning_tokens));
        self.total_tokens = clamp_wire_u64(self.total_tokens.saturating_add(agg.total_tokens));

        self.estimated_cost_usd =
            sanitize_non_neg(self.estimated_cost_usd + sanitize_non_neg(agg.estimated_cost_usd));
        if let Some(rep) = agg.reported_cost_usd {
            let clean = sanitize_non_neg(rep);
            self.reported_cost_usd = Some(sanitize_non_neg(
                self.reported_cost_usd.unwrap_or(0.0) + clean,
            ));
        }
        self.effective_cost_usd =
            sanitize_non_neg(self.effective_cost_usd + sanitize_non_neg(agg.effective_cost_usd));

        self.priced_event_count = clamp_wire_u64(
            self.priced_event_count
                .saturating_add(agg.priced_event_count),
        );
        self.unpriced_event_count = clamp_wire_u64(
            self.unpriced_event_count
                .saturating_add(agg.unpriced_event_count),
        );
    }

    fn finalize(self) -> WireAggregate {
        // Recompute cache_hit_rate from summed token totals — never average host percentages.
        let total_input: u128 = u128::from(self.input_tokens)
            + u128::from(self.cache_read_tokens)
            + u128::from(self.cache_write_tokens);
        let cache_hit_rate = if total_input == 0 {
            0.0
        } else {
            (self.cache_read_tokens as f64 / total_input as f64).clamp(0.0, 1.0)
        };

        WireAggregate {
            event_count: self.event_count,
            input_tokens: self.input_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
            output_tokens: self.output_tokens,
            reasoning_tokens: self.reasoning_tokens,
            total_tokens: self.total_tokens,
            cache_hit_rate,
            estimated_cost_usd: sanitize_non_neg(self.estimated_cost_usd),
            reported_cost_usd: self.reported_cost_usd.map(sanitize_non_neg),
            effective_cost_usd: sanitize_non_neg(self.effective_cost_usd),
            priced_event_count: self.priced_event_count,
            unpriced_event_count: self.unpriced_event_count,
        }
    }
}

/// Deterministically merge multiple wire [`WireAggregate`]s into a single aggregate.
///
/// Recomputes `cache_hit_rate` strictly from summed `cache_read_tokens` divided by summed
/// `input_tokens + cache_read_tokens + cache_write_tokens`, clamps integer totals to
/// [`MAX_SAFE_WIRE_INTEGER`], and sanitizes all floating-point USD sums.
pub fn merge_wire_aggregates(aggregates: &[&WireAggregate]) -> WireAggregate {
    let mut acc = WireAggregateAcc::default();
    for agg in aggregates {
        acc.add(agg);
    }
    acc.finalize()
}

type ParsedTimestamp = (Option<DateTime<Utc>>, String);

#[derive(Debug, Default)]
struct WireSessionAcc {
    models: BTreeSet<String>,
    first_seen: Option<ParsedTimestamp>,
    last_seen: Option<ParsedTimestamp>,
    aggregate: WireAggregateAcc,
}

fn parse_rfc3339_utc(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn cmp_timestamp_opt(
    a: &Option<ParsedTimestamp>,
    b: &Option<ParsedTimestamp>,
) -> std::cmp::Ordering {
    match (a, b) {
        (Some((Some(da), _)), Some((Some(db), _))) => da.cmp(db),
        (Some((_, sa)), Some((_, sb))) => sa.cmp(sb),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

impl WireSessionAcc {
    fn add(&mut self, row: &WireSessionRow) {
        for model in &row.models {
            self.models.insert(model.clone());
        }
        if let Some(ref fs) = row.first_seen {
            let incoming = (parse_rfc3339_utc(fs), fs.clone());
            let replace = match &self.first_seen {
                None => true,
                Some(existing) => {
                    cmp_timestamp_opt(&Some(incoming.clone()), &Some(existing.clone()))
                        == std::cmp::Ordering::Less
                }
            };
            if replace {
                self.first_seen = Some(incoming);
            }
        }
        if let Some(ref ls) = row.last_seen {
            let incoming = (parse_rfc3339_utc(ls), ls.clone());
            let replace = match &self.last_seen {
                None => true,
                Some(existing) => {
                    cmp_timestamp_opt(&Some(incoming.clone()), &Some(existing.clone()))
                        == std::cmp::Ordering::Greater
                }
            };
            if replace {
                self.last_seen = Some(incoming);
            }
        }
        self.aggregate.add(&row.aggregate);
    }
}

/// A day or hour slot merged across hosts: the summed aggregate and the summed session counts. The
/// count is absent as soon as one host's row lacks it (an older host), so it never undercounts.
#[derive(Debug)]
struct WireSlotAcc {
    aggregate: WireAggregateAcc,
    sessions: Option<u64>,
}

impl Default for WireSlotAcc {
    fn default() -> Self {
        Self {
            aggregate: WireAggregateAcc::default(),
            sessions: Some(0),
        }
    }
}

impl WireSlotAcc {
    fn add(&mut self, aggregate: &WireAggregate, sessions: Option<u64>) {
        self.aggregate.add(aggregate);
        self.sessions = match (self.sessions, sessions) {
            (Some(sum), Some(more)) => Some(clamp_wire_u64(sum.saturating_add(more))),
            _ => None,
        };
    }
}

/// Deterministically merge multiple wire [`WireBucket`]s for a given [`WireWindow`].
///
/// Merges `totals`, `by_provider`, `by_model`, `by_day`, `by_hour` and `by_session` (capped at
/// [`MAX_WIRE_SESSIONS`]) using the same deterministic tie-breaking order as `aggregate.rs`. Hours
/// keep each host's own local date, so hosts in other time zones stay separate rows.
pub fn merge_wire_buckets(window: WireWindow, buckets: &[&WireBucket]) -> WireBucket {
    let mut totals = WireAggregateAcc::default();
    let mut by_provider_map: HashMap<WireProvider, WireAggregateAcc> = HashMap::new();
    let mut by_model_map: HashMap<(WireProvider, String), WireAggregateAcc> = HashMap::new();
    let mut by_day_map: HashMap<(String, WireProvider), WireSlotAcc> = HashMap::new();
    let mut by_hour_map: HashMap<(String, WireProvider), WireSlotAcc> = HashMap::new();
    let mut by_session_map: HashMap<(WireProvider, String), WireSessionAcc> = HashMap::new();

    for bucket in buckets {
        totals.add(&bucket.totals);

        for row in &bucket.by_provider {
            by_provider_map
                .entry(row.provider.clone())
                .or_default()
                .add(&row.aggregate);
        }

        for row in &bucket.by_model {
            by_model_map
                .entry((row.provider.clone(), row.model.clone()))
                .or_default()
                .add(&row.aggregate);
        }

        for row in &bucket.by_day {
            by_day_map
                .entry((row.day.clone(), row.provider.clone()))
                .or_default()
                .add(&row.aggregate, row.session_count);
        }

        for row in &bucket.by_hour {
            by_hour_map
                .entry((row.hour.clone(), row.provider.clone()))
                .or_default()
                .add(&row.aggregate, Some(row.session_count));
        }

        for row in &bucket.by_session {
            by_session_map
                .entry((row.provider.clone(), row.session_id.clone()))
                .or_default()
                .add(row);
        }
    }

    let mut by_provider: Vec<WireProviderRow> = by_provider_map
        .into_iter()
        .map(|(provider, acc)| WireProviderRow {
            provider,
            aggregate: acc.finalize(),
        })
        .collect();
    by_provider.sort_by(|a, b| {
        b.aggregate
            .effective_cost_usd
            .total_cmp(&a.aggregate.effective_cost_usd)
            .then_with(|| b.aggregate.total_tokens.cmp(&a.aggregate.total_tokens))
            .then_with(|| cmp_wire_provider(&a.provider, &b.provider))
    });

    let mut by_model: Vec<WireModelRow> = by_model_map
        .into_iter()
        .map(|((provider, model), acc)| WireModelRow {
            provider,
            model,
            aggregate: acc.finalize(),
        })
        .collect();
    by_model.sort_by(|a, b| {
        b.aggregate
            .effective_cost_usd
            .total_cmp(&a.aggregate.effective_cost_usd)
            .then_with(|| b.aggregate.total_tokens.cmp(&a.aggregate.total_tokens))
            .then_with(|| cmp_wire_provider(&a.provider, &b.provider))
            .then_with(|| a.model.cmp(&b.model))
    });

    let mut by_day: Vec<WireDailyRow> = by_day_map
        .into_iter()
        .map(|((day, provider), slot)| WireDailyRow {
            day,
            provider,
            session_count: slot.sessions,
            aggregate: slot.aggregate.finalize(),
        })
        .collect();
    by_day.sort_by(|a, b| {
        a.day
            .cmp(&b.day)
            .then_with(|| cmp_wire_provider(&a.provider, &b.provider))
    });
    let by_day = cap_wire_days(by_day);

    let mut by_hour: Vec<WireHourlyRow> = by_hour_map
        .into_iter()
        .map(|((hour, provider), slot)| WireHourlyRow {
            hour,
            provider,
            session_count: slot.sessions.unwrap_or(0),
            aggregate: slot.aggregate.finalize(),
        })
        .collect();
    by_hour.sort_by(|a, b| {
        a.hour
            .cmp(&b.hour)
            .then_with(|| cmp_wire_provider(&a.provider, &b.provider))
    });
    let by_hour = cap_wire_hours(by_hour);
    // A host before hourly rows sends none: when one of the merged buckets has usage but no hours, the merged hours
    // would cover only the newer hosts while the totals cover all of them, so the merge sends no hours at all (the
    // page then shows the day as one column instead of a partial hourly chart).
    let hours_complete = buckets
        .iter()
        .all(|bucket| !bucket.by_hour.is_empty() || bucket.totals.total_tokens == 0);
    let by_hour = if hours_complete { by_hour } else { Vec::new() };

    let mut sessions_with_ts: Vec<(Option<ParsedTimestamp>, WireSessionRow)> = by_session_map
        .into_iter()
        .map(|((provider, session_id), acc)| {
            let first_seen = acc.first_seen.map(|(_, s)| s);
            let last_seen_key = acc.last_seen.clone();
            let last_seen = acc.last_seen.map(|(_, s)| s);
            (
                last_seen_key,
                WireSessionRow {
                    provider,
                    session_id,
                    models: acc.models.into_iter().collect(),
                    first_seen,
                    last_seen,
                    aggregate: acc.aggregate.finalize(),
                },
            )
        })
        .collect();
    sessions_with_ts.sort_by(|(a_ts, a), (b_ts, b)| {
        cmp_timestamp_opt(b_ts, a_ts)
            .then_with(|| {
                b.aggregate
                    .effective_cost_usd
                    .total_cmp(&a.aggregate.effective_cost_usd)
            })
            .then_with(|| b.aggregate.total_tokens.cmp(&a.aggregate.total_tokens))
            .then_with(|| cmp_wire_provider(&a.provider, &b.provider))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    let by_session: Vec<WireSessionRow> = sessions_with_ts
        .into_iter()
        .take(MAX_WIRE_SESSIONS)
        .map(|(_, row)| row)
        .collect();

    WireBucket {
        window,
        totals: totals.finalize(),
        by_provider,
        by_model,
        by_day,
        by_session,
        by_hour,
    }
}

/// Deterministically merge multiple multi-window wire [`WireSnapshot`]s across hosts.
pub fn merge_wire_snapshots(generated_at: String, snapshots: &[&WireSnapshot]) -> WireSnapshot {
    let today_buckets: Vec<&WireBucket> = snapshots.iter().map(|s| &s.today).collect();
    let week_buckets: Vec<&WireBucket> = snapshots.iter().map(|s| &s.week_7d).collect();
    let month_buckets: Vec<&WireBucket> = snapshots.iter().map(|s| &s.month_30d).collect();
    let quarter_buckets: Vec<&WireBucket> = snapshots
        .iter()
        .filter_map(|s| s.quarter_90d.as_ref())
        .collect();
    let all_buckets: Vec<&WireBucket> = snapshots.iter().map(|s| &s.all).collect();

    let quarter_90d = if snapshots.is_empty() || !quarter_buckets.is_empty() {
        Some(merge_wire_buckets(WireWindow::Quarter90d, &quarter_buckets))
    } else {
        None
    };

    WireSnapshot {
        generated_at,
        today: merge_wire_buckets(WireWindow::Today, &today_buckets),
        week_7d: merge_wire_buckets(WireWindow::Week7d, &week_buckets),
        month_30d: merge_wire_buckets(WireWindow::Month30d, &month_buckets),
        quarter_90d,
        all: merge_wire_buckets(WireWindow::All, &all_buckets),
    }
}

fn bucket_from_snapshot(snapshot: &WireSnapshot, window: WireWindow) -> Option<&WireBucket> {
    match window {
        WireWindow::Today => Some(&snapshot.today),
        WireWindow::Week7d => Some(&snapshot.week_7d),
        WireWindow::Month30d => Some(&snapshot.month_30d),
        WireWindow::Quarter90d => snapshot.quarter_90d.as_ref(),
        WireWindow::All => Some(&snapshot.all),
    }
}

/// Build a [`FleetUsageRollup`] combining all [`FleetUsageReachability::Reachable`] hosts
/// while preserving [`FleetUsageReachability::Unreachable`] and
/// [`FleetUsageReachability::Unsupported`] host rows with their errors.
pub fn build_fleet_rollup(
    generated_at: String,
    window: Option<WireWindow>,
    hosts: Vec<FleetHostUsageEntry>,
    omitted_hosts: usize,
) -> FleetUsageRollup {
    let mut reachable_hosts = 0usize;
    let mut unreachable_hosts = 0usize;
    let mut reachable_snapshots: Vec<&WireSnapshot> = Vec::new();
    let mut reachable_buckets: Vec<&WireBucket> = Vec::new();

    for entry in &hosts {
        match entry.reachability {
            FleetUsageReachability::Reachable => {
                reachable_hosts += 1;
                if let Some(ref snap) = entry.snapshot {
                    reachable_snapshots.push(snap);
                }
                if let Some(w) = window {
                    if let Some(ref bucket) = entry.bucket {
                        reachable_buckets.push(bucket);
                    } else if let Some(ref snap) = entry.snapshot
                        && let Some(bucket) = bucket_from_snapshot(snap, w)
                    {
                        reachable_buckets.push(bucket);
                    }
                }
            }
            FleetUsageReachability::Unreachable => {
                unreachable_hosts += 1;
            }
            FleetUsageReachability::Unsupported => {}
        }
    }

    let combined_bucket = window.map(|w| merge_wire_buckets(w, &reachable_buckets));
    let combined_snapshot = if !reachable_snapshots.is_empty() || window.is_none() {
        Some(merge_wire_snapshots(
            generated_at.clone(),
            &reachable_snapshots,
        ))
    } else {
        None
    };

    FleetUsageRollup {
        generated_at,
        window,
        combined_bucket,
        combined_snapshot,
        hosts,
        reachable_hosts,
        unreachable_hosts,
        omitted_hosts,
    }
}

/// One machine's answer to a scoped ledger read ([build_scoped_ledger]).
#[derive(Debug, Clone, PartialEq)]
pub enum MachineLedgerAnswer {
    /// The machine sent its ledger.
    Reporting(Box<WireSnapshot>),
    /// The machine did not answer (not connected, timed out); the text says why.
    Unreachable(String),
    /// The machine runs a build that does not serve its ledger to peers; the text says why.
    Unsupported(String),
}

/// The totals of every window of `snapshot`.
pub fn window_totals(snapshot: &WireSnapshot) -> UsageLedgerWindowTotals {
    UsageLedgerWindowTotals {
        today: snapshot.today.totals.clone(),
        week_7d: snapshot.week_7d.totals.clone(),
        month_30d: snapshot.month_30d.totals.clone(),
        quarter_90d: snapshot.quarter_90d.as_ref().map(|b| b.totals.clone()),
        all: snapshot.all.totals.clone(),
    }
}

/// The merged ledger and the scope report of a `query_usage` with `fleet: true`.
///
/// `machines` lists the connected host first, then its peers; the report keeps the host first and
/// orders the peers by name (then node id), at most [goat2_contracts::MAX_USAGE_LEDGER_SCOPE_MACHINES]
/// entries, counting the rest in `omitted_machines` with `omitted`. The merged ledger sums the
/// machines that report; a single reporting machine's ledger is passed through unchanged.
pub fn build_scoped_ledger(
    generated_at: String,
    machines: Vec<(MachineRef, MachineLedgerAnswer)>,
    omitted: usize,
) -> (WireSnapshot, UsageLedgerScopeReport) {
    let mut machines = machines;
    if machines.len() > 1 {
        machines[1..].sort_by(|(a, _), (b, _)| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.node_id.cmp(&b.node_id))
        });
    }
    let cap = goat2_contracts::MAX_USAGE_LEDGER_SCOPE_MACHINES;
    let dropped = machines.len().saturating_sub(cap);
    machines.truncate(cap);

    let mut reports = Vec::with_capacity(machines.len());
    let mut reporting: Vec<&WireSnapshot> = Vec::new();
    for (machine, answer) in &machines {
        let report = match answer {
            MachineLedgerAnswer::Reporting(snapshot) => {
                reporting.push(snapshot.as_ref());
                UsageLedgerMachineReport {
                    machine: machine.clone(),
                    status: UsageLedgerMachineStatus::Reporting,
                    generated_at: Some(snapshot.generated_at.clone()),
                    totals: Some(window_totals(snapshot)),
                    detail: None,
                }
            }
            MachineLedgerAnswer::Unreachable(why) | MachineLedgerAnswer::Unsupported(why) => {
                UsageLedgerMachineReport {
                    machine: machine.clone(),
                    status: if matches!(answer, MachineLedgerAnswer::Unsupported(_)) {
                        UsageLedgerMachineStatus::Unsupported
                    } else {
                        UsageLedgerMachineStatus::Unreachable
                    },
                    generated_at: None,
                    totals: None,
                    detail: goat2_contracts::sanitize_usage_status_detail(Some(why.clone())),
                }
            }
        };
        reports.push(report);
    }

    let snapshot = match reporting.as_slice() {
        [only] => (*only).clone(),
        many => merge_wire_snapshots(generated_at, many),
    };
    let report = UsageLedgerScopeReport {
        machines: reports,
        omitted_machines: clamp_wire_u64(omitted.saturating_add(dropped) as u64),
    };
    (snapshot, report)
}

#[cfg(test)]
#[path = "fleet_tests.rs"]
mod tests;
