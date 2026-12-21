//! Multi-environment fleet usage & execution overview aggregation (`MIG-15`).

use std::collections::BTreeMap;

use super::usage_types::{
    FleetUsageAggregation, UsageBucket, UsageEnvironmentSummary, UsageFleetOverview,
    UsageFleetThreadState, UsageLimitAccount, UsageModelRow, UsageProviderAmount,
    UsageProviderKind, UsageTotals,
};

fn add_finite_nonneg(acc: f64, delta: f64) -> f64 {
    let clean = if delta.is_finite() && delta > 0.0 {
        delta
    } else {
        0.0
    };
    let sum = acc + clean;
    if sum.is_finite() { sum } else { f64::MAX }
}

/// Aggregates usage, quota limits, and fleet execution metrics across multiple environments.
pub fn aggregate_fleet_usage(
    environments: &[UsageEnvironmentSummary],
    overview: Option<&UsageFleetOverview>,
    now_epoch_ms: i64,
) -> FleetUsageAggregation {
    let mut totals = UsageTotals::default();
    let mut total_events: i64 = 0;
    let mut weighted_unpriced: f64 = 0.0;
    let mut connected_count: i32 = 0;

    let mut providers_map: BTreeMap<UsageProviderKind, UsageProviderAmount> = BTreeMap::new();
    let mut models_map: BTreeMap<String, UsageModelRow> = BTreeMap::new();
    let mut daily_map: BTreeMap<String, UsageBucket> = BTreeMap::new();
    let mut hourly_map: BTreeMap<String, UsageBucket> = BTreeMap::new();
    let mut merged_limits: BTreeMap<String, UsageLimitAccount> = BTreeMap::new();

    for env in environments {
        if env.connected {
            connected_count = connected_count.saturating_add(1);
        }
        totals.total_tokens = totals
            .total_tokens
            .saturating_add(env.totals.total_tokens.max(0));
        totals.cost_usd = add_finite_nonneg(totals.cost_usd, env.totals.cost_usd);
        totals.sessions = totals.sessions.saturating_add(env.totals.sessions.max(0));
        totals.cached_input_tokens = totals
            .cached_input_tokens
            .saturating_add(env.totals.cached_input_tokens.max(0));
        totals.uncached_input_tokens = totals
            .uncached_input_tokens
            .saturating_add(env.totals.uncached_input_tokens.max(0));
        totals.cache_creation_tokens = totals
            .cache_creation_tokens
            .saturating_add(env.totals.cache_creation_tokens.max(0));
        totals.output_tokens = totals
            .output_tokens
            .saturating_add(env.totals.output_tokens.max(0));
        totals.reasoning_tokens = totals
            .reasoning_tokens
            .saturating_add(env.totals.reasoning_tokens.max(0));
        totals.cache_savings_usd =
            add_finite_nonneg(totals.cache_savings_usd, env.totals.cache_savings_usd);
        let env_records_i32 = env.totals.records.max(0);
        totals.records = totals.records.saturating_add(env_records_i32);
        let env_records = i64::from(env_records_i32);
        total_events = total_events.saturating_add(env_records);
        let share = if env.totals.unpriced_share.is_finite() {
            env.totals.unpriced_share.clamp(0.0, 1.0)
        } else {
            0.0
        };
        weighted_unpriced = add_finite_nonneg(weighted_unpriced, share * (env_records as f64));

        for p in &env.providers {
            let entry = providers_map
                .entry(p.provider)
                .or_insert(UsageProviderAmount {
                    provider: p.provider,
                    total_tokens: 0,
                    cost_usd: 0.0,
                    sessions: 0,
                });
            entry.total_tokens = entry.total_tokens.saturating_add(p.total_tokens.max(0));
            entry.cost_usd = add_finite_nonneg(entry.cost_usd, p.cost_usd);
            entry.sessions = entry.sessions.saturating_add(p.sessions.max(0));
        }

        for m in &env.models {
            let entry = models_map
                .entry(m.id.clone())
                .or_insert_with(|| UsageModelRow {
                    id: m.id.clone(),
                    provider: m.provider,
                    model: m.model.clone(),
                    total_tokens: 0,
                    cost_usd: 0.0,
                });
            entry.total_tokens = entry.total_tokens.saturating_add(m.total_tokens.max(0));
            entry.cost_usd = add_finite_nonneg(entry.cost_usd, m.cost_usd);
        }

        merge_buckets(&mut daily_map, &env.daily);
        merge_buckets(&mut hourly_map, &env.hourly);

        for acct in &env.limits {
            let dedup_key = format!(
                "{}:{}",
                acct.provider.id(),
                acct.id.trim().to_ascii_lowercase()
            );
            match merged_limits.get_mut(&dedup_key) {
                None => {
                    merged_limits.insert(dedup_key, acct.clone());
                }
                Some(existing) => {
                    let existing_obs = existing.checked_at_epoch_ms.unwrap_or(0);
                    let incoming_obs = acct.checked_at_epoch_ms.unwrap_or(0);
                    let mut winner = if incoming_obs > existing_obs {
                        acct.clone()
                    } else {
                        existing.clone()
                    };
                    if winner.name.trim().is_empty() {
                        if !existing.name.trim().is_empty() {
                            winner.name = existing.name.clone();
                        } else if !acct.name.trim().is_empty() {
                            winner.name = acct.name.clone();
                        }
                    }
                    if winner.email.is_none() {
                        winner.email = existing.email.clone().or_else(|| acct.email.clone());
                    }
                    if winner.accent_hex.is_none() {
                        winner.accent_hex = existing
                            .accent_hex
                            .clone()
                            .or_else(|| acct.accent_hex.clone());
                    }
                    winner.aggregated =
                        existing.is_counted_for_widget() || acct.is_counted_for_widget();
                    for label in existing
                        .signed_in_labels
                        .iter()
                        .chain(acct.signed_in_labels.iter())
                    {
                        if !winner.signed_in_labels.contains(label) {
                            winner.signed_in_labels.push(label.clone());
                        }
                    }
                    *existing = winner;
                }
            }
        }
    }

    if total_events > 0 {
        totals.unpriced_share = (weighted_unpriced / (total_events as f64)).clamp(0.0, 1.0);
    }

    let mut providers: Vec<UsageProviderAmount> = providers_map.into_values().collect();
    providers.sort_by_key(|p| p.provider.display_rank());

    let mut models: Vec<UsageModelRow> = models_map.into_values().collect();
    models.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| a.id.cmp(&b.id))
    });

    let (
        machine_count,
        answering_count,
        disconnected_count,
        running_total,
        attention_total,
        active_cloud,
    ) = if let Some(ov) = overview {
        let machines = i32::try_from(ov.machines.len()).unwrap_or(i32::MAX);
        let answering =
            i32::try_from(ov.machines.iter().filter(|m| m.answering).count()).unwrap_or(0);
        let disconnected = machines.saturating_sub(answering);
        let machine_running: i32 = ov
            .machines
            .iter()
            .flat_map(|m| &m.threads)
            .filter(|t| t.state == UsageFleetThreadState::Running)
            .count()
            .try_into()
            .unwrap_or(i32::MAX);
        let attention: i32 = ov
            .machines
            .iter()
            .flat_map(|m| &m.threads)
            .filter(|t| t.state == UsageFleetThreadState::Attention)
            .count()
            .try_into()
            .unwrap_or(i32::MAX);
        let cloud_running: i32 = ov
            .cloud_runs
            .iter()
            .filter(|c| c.is_running)
            .count()
            .try_into()
            .unwrap_or(i32::MAX);
        (
            machines,
            answering,
            disconnected,
            machine_running.saturating_add(cloud_running),
            attention,
            cloud_running,
        )
    } else {
        (0, 0, 0, 0, 0, 0)
    };

    FleetUsageAggregation {
        environment_count: i32::try_from(environments.len()).unwrap_or(i32::MAX),
        connected_environment_count: connected_count,
        totals,
        providers,
        models,
        daily: daily_map.into_values().collect(),
        hourly: hourly_map.into_values().collect(),
        limits: merged_limits.into_values().collect(),
        machine_count,
        answering_machine_count: answering_count,
        disconnected_machine_count: disconnected_count,
        running_total,
        attention_total,
        active_cloud_run_count: active_cloud,
        computed_at_epoch_ms: now_epoch_ms,
    }
}

fn merge_buckets(target: &mut BTreeMap<String, UsageBucket>, incoming: &[UsageBucket]) {
    for bucket in incoming {
        let entry = target
            .entry(bucket.key.clone())
            .or_insert_with(|| UsageBucket {
                key: bucket.key.clone(),
                total_tokens: 0,
                cost_usd: 0.0,
                sessions: 0,
                by_provider: Vec::new(),
            });
        entry.total_tokens = entry
            .total_tokens
            .saturating_add(bucket.total_tokens.max(0));
        entry.cost_usd = add_finite_nonneg(entry.cost_usd, bucket.cost_usd);
        entry.sessions = entry.sessions.saturating_add(bucket.sessions.max(0));
        for slice in &bucket.by_provider {
            if let Some(existing) = entry
                .by_provider
                .iter_mut()
                .find(|p| p.provider == slice.provider)
            {
                existing.total_tokens = existing
                    .total_tokens
                    .saturating_add(slice.total_tokens.max(0));
                existing.cost_usd = add_finite_nonneg(existing.cost_usd, slice.cost_usd);
                existing.sessions = existing.sessions.saturating_add(slice.sessions.max(0));
            } else {
                entry.by_provider.push(UsageProviderAmount {
                    provider: slice.provider,
                    total_tokens: slice.total_tokens.max(0),
                    cost_usd: add_finite_nonneg(0.0, slice.cost_usd),
                    sessions: slice.sessions.max(0),
                });
            }
        }
        entry.by_provider.sort_by_key(|p| p.provider.display_rank());
    }
}
