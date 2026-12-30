//! The fleet, fleet summary and fleet usage feeds.

use super::*;

struct CachedPlannedFleet {
    plans_gen: u64,
    offload_enabled: bool,
    snapshot: Arc<goat2_contracts::FleetSnapshot>,
}

struct CachedFleetEntry {
    status_gen: u64,
    base: Arc<goat2_contracts::FleetSnapshot>,
    /// Lazily attached offload plans tracked with their own `plans_gen` so changes to
    /// `offload_target_facts` on an unchanged `base` snapshot refresh plans once per tick while
    /// reusing the previous `Arc` when computed plans are value-identical.
    with_plans: Option<CachedPlannedFleet>,
}

/// Shared per-router `Arc<FleetSnapshot>` cache keyed monotonically by `watch_host_status()`'s
/// generation counter so concurrent `subscribe_fleet` and `subscribe_fleet_summary` tasks share
/// one `host.fleet()` build and one `attach_plans` pass per status tick.
#[derive(Default)]
pub(super) struct FleetCache {
    entry: std::sync::Mutex<Option<CachedFleetEntry>>,
}

impl FleetCache {
    pub(super) fn get(
        &self,
        host: &dyn WsHost,
        status_gen: u64,
        attach_plans: bool,
    ) -> Option<Result<Arc<goat2_contracts::FleetSnapshot>, String>> {
        let policy = attach_plans.then(goat2_host_service::offload_fleet::policy);
        let offload_enabled = policy.as_ref().is_some_and(|p| p.enabled);

        // Bypass cache when `status_gen == 0` (startup before first tick, or tests mutating mock
        // fleet state without bumping `watch_host_status`).
        if status_gen == 0 {
            return host.fleet().map(|res| {
                res.map(|mut snapshot| {
                    if let Some(policy) = &policy {
                        goat2_host_service::offload_fleet::attach_plans(
                            &mut snapshot,
                            |node| host.offload_target_facts(node),
                            policy,
                        );
                    }
                    Arc::new(snapshot)
                })
            });
        }

        // Fast path: cache hit for exact `status_gen`.
        let base_hit = {
            let guard = self.entry.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(cached) = guard.as_ref().filter(|c| c.status_gen == status_gen) {
                if !attach_plans {
                    return Some(Ok(Arc::clone(&cached.base)));
                }
                if let Some(planned) = &cached.with_plans
                    && planned.plans_gen == status_gen
                    && planned.offload_enabled == offload_enabled
                {
                    return Some(Ok(Arc::clone(&planned.snapshot)));
                }
                Some(Arc::clone(&cached.base))
            } else {
                None
            }
        };

        let base = if let Some(base) = base_hit {
            base
        } else {
            // Never cache `None` or `Some(Err(..))` so startup/transient errors stay fresh.
            let fresh = match host.fleet() {
                Some(Ok(snapshot)) => snapshot,
                Some(Err(err)) => return Some(Err(err)),
                None => return None,
            };
            let mut guard = self.entry.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(cached) = guard.as_mut() {
                if cached.status_gen > status_gen {
                    // Stale concurrent build: never overwrite a newer cached generation.
                    drop(guard);
                    let mut snapshot = fresh;
                    if let Some(policy) = &policy {
                        goat2_host_service::offload_fleet::attach_plans(
                            &mut snapshot,
                            |node| host.offload_target_facts(node),
                            policy,
                        );
                    }
                    return Some(Ok(Arc::new(snapshot)));
                }
                if cached.status_gen == status_gen {
                    Arc::clone(&cached.base)
                } else if *cached.base == fresh {
                    // Value-identical snapshot at a newer tick: advance `status_gen` and reuse
                    // the existing `Arc` so subscribers' `Arc::ptr_eq` stays exact.
                    cached.status_gen = status_gen;
                    Arc::clone(&cached.base)
                } else {
                    let arc = Arc::new(fresh);
                    *cached = CachedFleetEntry {
                        status_gen,
                        base: Arc::clone(&arc),
                        with_plans: None,
                    };
                    arc
                }
            } else {
                let arc = Arc::new(fresh);
                *guard = Some(CachedFleetEntry {
                    status_gen,
                    base: Arc::clone(&arc),
                    with_plans: None,
                });
                arc
            }
        };

        let Some(policy) = &policy else {
            return Some(Ok(base));
        };

        // Check if another subscriber already populated `with_plans` for this exact `status_gen`.
        {
            let guard = self.entry.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(cached) = guard.as_ref().filter(|c| c.status_gen == status_gen)
                && let Some(planned) = &cached.with_plans
                && planned.plans_gen == status_gen
                && planned.offload_enabled == offload_enabled
            {
                return Some(Ok(Arc::clone(&planned.snapshot)));
            }
        }

        let mut planned = (*base).clone();
        goat2_host_service::offload_fleet::attach_plans(
            &mut planned,
            |node| host.offload_target_facts(node),
            policy,
        );
        let mut guard = self.entry.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(cached) = guard.as_mut().filter(|c| c.status_gen == status_gen) {
            if let Some(existing) = cached.with_plans.as_mut() {
                if existing.plans_gen == status_gen && existing.offload_enabled == offload_enabled {
                    return Some(Ok(Arc::clone(&existing.snapshot)));
                }
                if existing.offload_enabled == offload_enabled && *existing.snapshot == planned {
                    existing.plans_gen = status_gen;
                    return Some(Ok(Arc::clone(&existing.snapshot)));
                }
            }
            let planned_arc = Arc::new(planned);
            cached.with_plans = Some(CachedPlannedFleet {
                plans_gen: status_gen,
                offload_enabled,
                snapshot: Arc::clone(&planned_arc),
            });
            return Some(Ok(planned_arc));
        }
        Some(Ok(Arc::new(planned)))
    }
}

/// Minimum pacing interval for full `subscribe_fleet` snapshots when push pacing (`set_push`) is
/// active on the connection. Desktop negotiates `set_push { coalesceMs: 100 }` for streaming text
/// and cards, which would otherwise resend every machine's full `FleetSnapshot` up to 10 Hz; compact
/// `subscribe_fleet_summary` deltas remain at the connection's `policy.pace()`.
const FULL_FLEET_MIN_PACE: Duration = Duration::from_secs(2);

/// The whole fleet at subscribe and after every change (lane C's fleet frame; never stored).
/// Wakes with the host status (each machine reading and admission change); an unchanged
/// snapshot is not resent, so an idle machine costs one frame per changed reading.
pub(super) async fn fleet(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    policy: Arc<push::PushPolicy>,
    cache: Arc<FleetCache>,
) {
    let mut last: Option<Arc<goat2_contracts::FleetSnapshot>> = None;
    loop {
        let status_gen = *rx.borrow_and_update();
        let fleet = cache.get(host.as_ref(), status_gen, true);
        match fleet {
            Some(Ok(snapshot))
                if last
                    .as_ref()
                    .is_none_or(|prev| !Arc::ptr_eq(prev, &snapshot) && **prev != *snapshot) =>
            {
                send(
                    &tx,
                    HostFrame::Fleet {
                        sub_id: sub_id.clone(),
                        snapshot: (*snapshot).clone(),
                    },
                );
                last = Some(snapshot);
                if let Some(window) = policy.window() {
                    tokio::time::sleep(window.max(FULL_FLEET_MIN_PACE)).await;
                }
            }
            // The feed is off on this host: refuse once with the reason, as an unserved feed does.
            Some(Err(reason)) => {
                error(&tx, Some(sub_id), None, "not_available", &reason);
                return;
            }
            _ => {}
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Pure projection from a full [goat2_contracts::FleetSnapshot] to compact per-machine summaries
/// (sorted deterministically by `machine.node_id`) and the snapshot's alert count.
/// Unknown counts stay `None` (never fabricated as a measured 0).
pub(crate) fn project_fleet_summary(
    snapshot: &goat2_contracts::FleetSnapshot,
) -> (Vec<goat2_contracts::FleetMachineSummary>, u32) {
    let mut machines: Vec<goat2_contracts::FleetMachineSummary> = snapshot
        .machines
        .iter()
        .map(|m| {
            let running = m
                .work
                .as_ref()
                .map(|w| w.running)
                .or_else(|| m.sample.as_ref().map(|s| s.admission.running));
            let waiting = m
                .work
                .as_ref()
                .map(|w| w.attention)
                .or_else(|| m.sample.as_ref().map(|s| s.admission.waiting));
            let threads = m
                .work
                .as_ref()
                .map(|w| w.running.saturating_add(w.attention))
                .or_else(|| {
                    m.sample
                        .as_ref()
                        .map(|s| s.admission.running.saturating_add(s.admission.waiting))
                });
            let agents = m.work.as_ref().map(|w| w.agents.len() as u32);
            let cached = m.cached.filter(|c| *c);
            goat2_contracts::FleetMachineSummary {
                machine: m.status.machine.clone(),
                state: m.status.state.clone(),
                path: m.status.path.clone(),
                running,
                waiting,
                threads,
                agents,
                cached,
                last_seen_at: m.status.last_seen_at.clone(),
                version: m.status.version.clone(),
                enabled: m.status.enabled,
                hidden: m.status.hidden,
                counters: m.work.as_ref().and_then(|w| w.counters.clone()),
                live_heads: m.live_heads.clone(),
            }
        })
        .collect();
    machines.sort_by(|a, b| a.machine.node_id.cmp(&b.machine.node_id));
    (machines, snapshot.alerts.len() as u32)
}

/// Compare two compact machine summaries ignoring `last_seen_at` ticks alone so periodic
/// status refreshes that only bump the heartbeat timestamp never trigger spurious deltas.
/// The thread counters (P1) count: a new `(storeEpoch, counterSeq)` is a delta.
pub(super) fn summary_eq_for_delta(
    a: &goat2_contracts::FleetMachineSummary,
    b: &goat2_contracts::FleetMachineSummary,
) -> bool {
    a.machine == b.machine
        && a.state == b.state
        && a.path == b.path
        && a.running == b.running
        && a.waiting == b.waiting
        && a.threads == b.threads
        && a.agents == b.agents
        && a.cached == b.cached
        && a.version == b.version
        && a.enabled == b.enabled
        && a.hidden == b.hidden
        && a.counters == b.counters
        && a.live_heads == b.live_heads
}

/// Pure incremental diff between two compact fleet summaries. Returns `None` when nothing in the
/// compact summary changed (zero churn on telemetry-only or `lastSeenAt`-only ticks).
pub(crate) fn diff_fleet_summary(
    prev_machines: &BTreeMap<String, goat2_contracts::FleetMachineSummary>,
    prev_alert_count: u32,
    next_machines: &BTreeMap<String, goat2_contracts::FleetMachineSummary>,
    next_alert_count: u32,
) -> Option<(
    Vec<goat2_contracts::FleetMachineSummary>,
    Vec<String>,
    Option<u32>,
)> {
    let updated: Vec<goat2_contracts::FleetMachineSummary> = next_machines
        .iter()
        .filter(|(id, summary)| {
            prev_machines
                .get(*id)
                .is_none_or(|prev| !summary_eq_for_delta(prev, summary))
        })
        .map(|(_, summary)| summary.clone())
        .collect();
    let removed: Vec<String> = prev_machines
        .keys()
        .filter(|id| !next_machines.contains_key(*id))
        .cloned()
        .collect();
    let alert_count = (next_alert_count != prev_alert_count).then_some(next_alert_count);
    if updated.is_empty() && removed.is_empty() && alert_count.is_none() {
        None
    } else {
        Some((updated, removed, alert_count))
    }
}

struct FleetSummaryState {
    machines: BTreeMap<String, goat2_contracts::FleetMachineSummary>,
    alerts: u32,
    home: Option<String>,
    seq: u64,
}

/// Compact fleet feed (`subscribe_fleet_summary`): sends `fleet_summary` on the first snapshot,
/// then incremental `fleet_delta` frames when machine summaries, membership, alert count or Home change.
pub(super) async fn fleet_summary(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    policy: Arc<push::PushPolicy>,
    cache: Arc<FleetCache>,
) {
    let mut state: Option<FleetSummaryState> = None;
    loop {
        let status_gen = *rx.borrow_and_update();
        match cache.get(host.as_ref(), status_gen, false) {
            Some(Ok(snapshot)) => {
                let (machines, alert_count) = project_fleet_summary(&snapshot);
                let home = snapshot
                    .home
                    .as_ref()
                    .map(|home| home.node_id.clone())
                    .or_else(|| {
                        snapshot
                            .control_plane
                            .as_ref()
                            .and_then(|plane| plane.home_node_id.clone())
                    });
                let next_map: BTreeMap<String, goat2_contracts::FleetMachineSummary> = machines
                    .iter()
                    .cloned()
                    .map(|m| (m.machine.node_id.clone(), m))
                    .collect();
                match &mut state {
                    None => {
                        send(
                            &tx,
                            HostFrame::FleetSummary {
                                home_node_id: home.clone(),
                                sub_id: sub_id.clone(),
                                seq: 1,
                                machines,
                                alert_count,
                            },
                        );
                        state = Some(FleetSummaryState {
                            machines: next_map,
                            alerts: alert_count,
                            home,
                            seq: 1,
                        });
                    }
                    Some(previous) => {
                        let changed_home = (previous.home != home).then(|| home.clone());
                        let delta = diff_fleet_summary(
                            &previous.machines,
                            previous.alerts,
                            &next_map,
                            alert_count,
                        );
                        if delta.is_some() || changed_home.is_some() {
                            let (updated, removed, delta_alert_count) = delta.unwrap_or_default();
                            previous.seq = previous.seq.saturating_add(1);
                            send(
                                &tx,
                                HostFrame::FleetDelta {
                                    home_node_id: changed_home,
                                    sub_id: sub_id.clone(),
                                    seq: previous.seq,
                                    updated,
                                    removed,
                                    alert_count: delta_alert_count,
                                },
                            );
                            previous.machines = next_map;
                            previous.alerts = alert_count;
                            previous.home = home;
                            policy.pace().await;
                        }
                    }
                }
            }
            Some(Err(reason)) => {
                error(&tx, Some(sub_id), None, "not_available", &reason);
                return;
            }
            None => {}
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Every machine's provider limits (lane goat2_p6_fleet_usage): `fleet_usage` once, then a
/// `fleet_usage_delta` with only the machines whose readings changed (or left). Wakes with host
/// status (each machine's 15 s status read) and this machine's providers list; a wake that changes
/// no reading sends nothing, so CPU samples and last-seen ticks cost no frame. Paced like the
/// fleet feeds.
pub(super) async fn fleet_usage(
    host: Arc<dyn WsHost>,
    mut status: tokio::sync::watch::Receiver<u64>,
    mut providers: tokio::sync::watch::Receiver<crate::providers::ProviderList>,
    tx: Tx,
    sub_id: String,
    policy: Arc<push::PushPolicy>,
) {
    let mut sent: Option<(BTreeMap<String, goat2_contracts::FleetMachineUsage>, u64)> = None;
    loop {
        status.borrow_and_update();
        providers.borrow_and_update();
        match host.fleet_usage() {
            Some(Ok(machines)) => {
                let next = goat2_fleet::usage::by_node(machines);
                match &mut sent {
                    None => {
                        send(
                            &tx,
                            HostFrame::FleetUsage {
                                sub_id: sub_id.clone(),
                                seq: 1,
                                machines: next.values().cloned().collect(),
                            },
                        );
                        sent = Some((next, 1));
                        policy.pace().await;
                    }
                    Some((prev, seq)) => {
                        if let Some((updated, removed)) = goat2_fleet::usage::diff(prev, &next) {
                            *seq = seq.saturating_add(1);
                            send(
                                &tx,
                                HostFrame::FleetUsageDelta {
                                    sub_id: sub_id.clone(),
                                    seq: *seq,
                                    updated,
                                    removed,
                                },
                            );
                            *prev = next;
                            policy.pace().await;
                        }
                    }
                }
            }
            Some(Err(reason)) => {
                error(&tx, Some(sub_id), None, "not_available", &reason);
                return;
            }
            None => {}
        }
        tokio::select! {
            changed = status.changed() => if changed.is_err() { return },
            changed = providers.changed() => if changed.is_err() { return },
        }
    }
}
