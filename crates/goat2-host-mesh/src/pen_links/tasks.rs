//! Background tasks: relay sampling, the idle reaper, status monitor, unlinked probes and member loops.

use super::*;

/// Pen reports traffic every two minutes; sample once per session, immediately and thereafter.
pub(super) async fn relay_sample_loop(links: Weak<PenLinks>, node: PenNode) {
    let mut tick = tokio::time::interval(Duration::from_secs(120));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let timed = tokio::time::timeout(
            Duration::from_secs(5),
            goat2_mesh::pen::relay_bytes_24h(&node),
        )
        .await;
        // Retain the last valid 24h usage across a transient 5s timeout instead of wiping the
        // Relay summary to "not reported" for two minutes; explicit Pen errors still clear it.
        let Ok(res) = timed else {
            continue;
        };
        let report = res.ok();
        let Some(links) = links.upgrade() else { return };
        if links.stopped.load(Ordering::SeqCst) {
            return;
        }
        let before = links.fleet_relay_usage();
        {
            let mut cached = links
                .relay_day_bytes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if links.stopped.load(Ordering::SeqCst) {
                return;
            }
            *cached = report;
        }
        if before != links.fleet_relay_usage() {
            links.notify_change();
        }
    }
}

/// Periodically reaps idle non-`Focus` links and pooled multiplexed streams (R5).
/// Holds only a [Weak] reference so it never prevents [PenLinks] from dropping when a session ends.
///
/// It also re-checks which machines are working (fleet scale F1): at once when a status starts or stops showing
/// running or waiting threads (`work_wake`), and on every tick for machines whose [WORK_GRACE] ran out.
pub(super) async fn idle_reaper(
    links: Weak<PenLinks>,
    interval: Duration,
    work_wake: Arc<tokio::sync::Notify>,
    mut subscriber_rx: watch::Receiver<u64>,
    mut observer_rx: watch::Receiver<u64>,
) {
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let ticked = tokio::select! {
            _ = tick.tick() => true,
            _ = work_wake.notified() => false,
            res = subscriber_rx.changed() => {
                if res.is_err() {
                    return;
                }
                false
            }
            res = observer_rx.changed() => {
                if res.is_err() {
                    return;
                }
                false
            }
        };
        let Some(links) = links.upgrade() else {
            return;
        };
        links.reconcile_working();
        if ticked {
            let _ = links.evict_idle_links();
        }
    }
}

/// Periodically refreshes live [PeerHostStatus] while a remote machine has elevated UI interest.
/// Holds only a [Weak] reference so it never prevents [PenLinks] from dropping when a Pen session ends.
pub(super) async fn status_monitor(links: Weak<PenLinks>, pen_node_id: String, device_id: String) {
    let mut tick = tokio::time::interval(STATUS_REFRESH_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let Some(links) = links.upgrade() else {
            return;
        };
        if links.is_member_connected(&pen_node_id) {
            let _ = links
                .fetch_host_status_for_member_inner(&pen_node_id, &device_id, false)
                .await;
        }
    }
}

impl Drop for ProbeReservations {
    fn drop(&mut self) {
        if let Some(links) = self.links.upgrade() {
            links
                .active_rechecks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|_, owner| *owner != self.generation);
        }
    }
}

/// Periodically probes bound, Pen-online, unlinked peers via one-shot `/mesh/host_status` so:
/// 1. A Summary or LRU-evicted peer whose GOAT host is down (at startup or later) flips to `GoatOff`
///    automatically without waiting for an explicit status query.
/// 2. A peer whose Pen came online before GOAT finished starting after a reboot automatically
///    recovers to `Online` once GOAT listens.
/// 3. Reboot recheck wakeups from `sync()` run through this same bounded concurrency-4 worker and
///    coalesce per node across repeated flaps.
///
/// Holds only a [Weak] reference across sleeps so it never prevents [PenLinks] from dropping.
pub(super) async fn unlinked_probe_loop(
    links: Weak<PenLinks>,
    interval: Duration,
    wake: Arc<tokio::sync::Notify>,
    mut subscriber_rx: watch::Receiver<u64>,
) {
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let full_sweep = tokio::select! {
            _ = tick.tick() => true,
            _ = wake.notified() => false,
            res = subscriber_rx.changed() => {
                if res.is_err() {
                    return;
                }
                true
            }
        };
        let Some(links) = links.upgrade() else {
            return;
        };
        if links.stopped.load(Ordering::SeqCst) {
            return;
        }
        // Client-Gated Star (P0-2): headless hosts with zero UI/phone subscribers and no
        // explicit interest/holds skip periodic full-mesh status probes completely.
        if full_sweep && !links.has_active_observer() {
            continue;
        }
        let reservation_gen = links.next_gen();
        let targets: Vec<(String, String)> = {
            let mut active = links
                .active_rechecks
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let targets: Vec<(String, String)> = if full_sweep {
                let mut pending: HashMap<String, String> = links
                    .pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .drain()
                    .collect();
                let held = links.members.lock().unwrap_or_else(|p| p.into_inner());
                for (node_id, m) in held.iter() {
                    if !m.info.online || m.connected || links.alerts.claimed(node_id).is_some() {
                        continue;
                    }
                    let Some(device_id) = links.bindings.device_of(node_id) else {
                        continue;
                    };
                    if links.links.has_link(&device_id) {
                        continue;
                    }
                    pending.insert(node_id.clone(), device_id);
                }
                pending.into_iter().collect()
            } else {
                links
                    .pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .drain()
                    .collect()
            };
            targets
                .into_iter()
                .filter(|(node, _)| {
                    if active.contains_key(node) {
                        false
                    } else {
                        active.insert(node.clone(), reservation_gen);
                        true
                    }
                })
                .collect()
        };
        if targets.is_empty() {
            continue;
        }
        let _reservations = ProbeReservations {
            links: Arc::downgrade(&links),
            generation: reservation_gen,
        };
        futures_util::stream::iter(targets)
            .for_each_concurrent(4, |(nid, did)| {
                let links = links.clone();
                async move {
                    let mut changed = links.state_tx.subscribe();
                    let generation = links.members.lock().unwrap_or_else(|p| p.into_inner()).get(&nid).map(|m| (m.member_gen, m.link_gen));
                    if let Some((generation, link_gen)) = generation
                        && links.is_valid_rpc_incarnation(&nid, &did, generation)
                    {
                        let probe = links.probe_unlinked_host_status(&nid, &did);
                        tokio::pin!(probe);
                        loop {
                            tokio::select! {
                                _ = &mut probe => break,
                                result = changed.changed() => if result.is_err() || !links.is_valid_rpc_incarnation(&nid, &did, generation) { break; },
                            }
                        }
                        if links.alerts.claimed(&nid).is_some() {
                            links.set_probe_link_status(&nid, &did, generation, link_gen, idle_link_status());
                        }
                    }
                    let mut active = links.active_rechecks.lock().unwrap_or_else(|p| p.into_inner());
                    if active.get(&nid) == Some(&reservation_gen) { active.remove(&nid); }
                }
            })
            .await;
    }
}

/// Upper bound on an unbound `member()` probe's randomized initial jitter.
///
/// Small meshes (`peers < 4`) return `Duration::ZERO` so interactive single-peer pairing stays
/// immediate; larger fleets spread simultaneous probes over `0..=FIRST_DIAL_JITTER * min(peers/4, 16)`
/// (up to 4 s at 64+ peers) to avoid stampeding `DialGate`.
pub(super) fn member_probe_initial_jitter_max(peer_count: usize) -> Duration {
    let scale = (peer_count / 4).min(16) as u32;
    goat2_mesh::link::FIRST_DIAL_JITTER.saturating_mul(scale)
}

pub(super) fn member_probe_initial_jitter(peer_count: usize, random: f64) -> Duration {
    let max = member_probe_initial_jitter_max(peer_count);
    if max.is_zero() {
        return Duration::ZERO;
    }
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    max.mul_f64(r)
}

/// One member: learn and check its machine (a probe dial through the gate, unless its binding is known);
/// once bound, reconcile against UI interest (a refused member is tried again later and stays refused until forgotten).
/// Holds only a [Weak] reference across sleeps so it never prevents [PenLinks] from dropping.
pub(super) async fn member(
    weak: Weak<PenLinks>,
    info: SnapshotMember,
    member_gen: u64,
    peer_count: usize,
) {
    let target = ServiceTarget {
        node_id: info.node_id.clone(),
        noise_pub: info.noise_pub.clone(),
    };
    let initial_wait = weak.upgrade().and_then(|links| {
        if links.stopped.load(Ordering::SeqCst) || links.bindings.device_of(&info.node_id).is_some()
        {
            return None;
        }
        let jitter = member_probe_initial_jitter(peer_count, rand::random());
        if jitter.is_zero() {
            None
        } else {
            Some((jitter, links.state_tx.subscribe()))
        }
    });
    if let Some((jitter, mut changed)) = initial_wait {
        let sleep = tokio::time::sleep(jitter);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => break,
                res = changed.changed() => {
                    if res.is_err() {
                        return;
                    }
                    let Some(links) = weak.upgrade() else {
                        return;
                    };
                    if links.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    let still_current = links
                        .members
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(&info.node_id)
                        .is_some_and(|m| m.member_gen == member_gen);
                    if !still_current {
                        return;
                    }
                    if links.bindings.device_of(&info.node_id).is_some() {
                        break;
                    }
                }
            }
        }
    }
    let mut failures = 0u32;
    loop {
        let sleep_for = {
            let Some(links) = weak.upgrade() else {
                return;
            };
            if links.stopped.load(Ordering::SeqCst) {
                return;
            }
            if links.bindings.device_of(&info.node_id).is_some() {
                links.reconcile_links();
                links.notify_change();
                return;
            }
            let probe = async {
                let rank = links.dial_rank_for_node(&info.node_id);
                let _slot = links.links.gate().admit(rank).await;
                tokio::time::timeout(OPEN_MACHINE_TIMEOUT, async {
                    let (mut socket, session_path) =
                        dial_path_with(&links.transport, &target, PEER_CARDS_PATH)
                            .await
                            .ok()?;
                    if let Some(path_watch) = session_path
                        && let Some(seen) = path_watch.borrow().clone()
                    {
                        links.record_observed_path_hint(&info.node_id, &seen);
                    }
                    read_hello(&mut socket, &HelloCheck::default()).await.ok()
                })
                .await
                .ok()
                .flatten()
            };
            match probe.await {
                Some(hello) => {
                    let decision = {
                        let _reconcile = links
                            .reconcile_lock
                            .lock()
                            .unwrap_or_else(|p| p.into_inner());
                        let still_current = !links.stopped.load(Ordering::SeqCst)
                            && links
                                .members
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .get(&info.node_id)
                                .is_some_and(|m| {
                                    m.member_gen == member_gen && m.info.noise_pub == info.noise_pub
                                });
                        if !still_current {
                            return;
                        }
                        let now =
                            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                        let names = |node: &str| links.member_name(node);
                        let decision = decide(
                            &links.bindings,
                            &links.alerts,
                            &info.node_id,
                            &hello,
                            &now,
                            names,
                        );
                        if matches!(decision, Decision::Link(_)) {
                            {
                                let mut held =
                                    links.members.lock().unwrap_or_else(|p| p.into_inner());
                                if let Some(m) = held.get_mut(&info.node_id) {
                                    m.last_hello = Some(hello);
                                    m.last_seen_at = Some(now);
                                }
                            }
                            links.reconcile_links_locked();
                        }
                        decision
                    };
                    match decision {
                        Decision::Link(_) => {
                            links.notify_change();
                            return;
                        }
                        Decision::Refused(_) => {
                            links.notify_change();
                            REFUSED_RETRY
                        }
                    }
                }
                None => {
                    failures = failures.saturating_add(1);
                    goat2_mesh::connect::retry_delay(f64::from(failures - 1), rand::random(), false)
                }
            }
        };
        tokio::time::sleep(sleep_for).await;
    }
}
