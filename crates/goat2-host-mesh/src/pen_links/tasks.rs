//! Background tasks: relay sampling, the idle reaper, status monitor, unlinked probes and member loops.

use super::*;

#[cfg(test)]
#[path = "relay_sample_s3_tests.rs"]
mod relay_sample_s3_tests;

#[cfg(test)]
#[path = "idle_timer_tests.rs"]
mod idle_timer_tests;

/// Pen reports traffic every two minutes.
const RELAY_SAMPLE_INTERVAL: Duration = Duration::from_secs(120);

/// Samples Pen's relay traffic at once and every [RELAY_SAMPLE_INTERVAL] while someone can see the
/// figure: it is only served on fleet feeds, which hold an observer ([PenLinks::has_active_observer]).
/// With no observer the loop waits on the observer, subscriber and state signals with no timer
/// (Perf-R7); an observer that arrives after a skipped sample gets one at once.
pub(super) async fn relay_sample_loop(links: Weak<PenLinks>, node: PenNode) {
    let Some((mut observer_rx, mut subscriber_rx, mut state_rx)) = links.upgrade().map(|l| {
        (
            l.observer_tx.subscribe(),
            l.links.hub().watch_subscribers(),
            l.state_tx.subscribe(),
        )
    }) else {
        return;
    };
    let mut due = tokio::time::Instant::now();
    loop {
        loop {
            observer_rx.borrow_and_update();
            subscriber_rx.borrow_and_update();
            state_rx.borrow_and_update();
            {
                let Some(this) = links.upgrade() else { return };
                if this.stopped.load(Ordering::SeqCst) {
                    return;
                }
                if this.has_active_observer() {
                    break;
                }
            }
            let closed = tokio::select! {
                res = observer_rx.changed() => res.is_err(),
                res = subscriber_rx.changed() => res.is_err(),
                res = state_rx.changed() => res.is_err(),
            };
            if closed {
                return;
            }
        }
        if tokio::time::Instant::now() < due {
            tokio::time::sleep_until(due).await;
            let Some(this) = links.upgrade() else { return };
            #[cfg(test)]
            this.timer_wakes.fetch_add(1, Ordering::Relaxed);
            if !this.has_active_observer() {
                continue;
            }
        }
        due = tokio::time::Instant::now() + RELAY_SAMPLE_INTERVAL;
        #[cfg(test)]
        if let Some(this) = links.upgrade() {
            this.relay_samples.fetch_add(1, Ordering::Relaxed);
        }
        let timed = tokio::time::timeout(
            Duration::from_secs(5),
            goat2_mesh::pen::relay_bytes_24h(&node),
        )
        .await;
        // Retain the last valid sample on errors and timeouts; session stop clears it.
        let Ok(Ok(report)) = timed else {
            continue;
        };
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
            *cached = Some(report);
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
/// The tick is armed only while [PenLinks::reaper_has_work] (Perf-R7); a new link or pooled stream
/// notifies `work_wake`, which arms it at once.
pub(super) async fn idle_reaper(
    links: Weak<PenLinks>,
    interval: Duration,
    work_wake: Arc<tokio::sync::Notify>,
    mut subscriber_rx: watch::Receiver<u64>,
    mut observer_rx: watch::Receiver<u64>,
) {
    let mut tick_at: Option<tokio::time::Instant> = None;
    loop {
        {
            let Some(this) = links.upgrade() else {
                return;
            };
            tick_at = this
                .reaper_has_work()
                .then(|| tick_at.unwrap_or_else(|| tokio::time::Instant::now() + interval));
        }
        let ticked = tokio::select! {
            () = sleep_until_armed(tick_at), if tick_at.is_some() => {
                tick_at = None;
                true
            }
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
        #[cfg(test)]
        if ticked {
            links.timer_wakes.fetch_add(1, Ordering::Relaxed);
        }
        links.reconcile_working();
        if ticked {
            let _ = links.evict_idle_links();
        }
    }
}

/// Periodically refreshes live [PeerHostStatus] while a remote machine has elevated UI interest.
/// Holds only a [Weak] reference so it never prevents [PenLinks] from dropping when a Pen session ends.
///
/// While the member is not connected there is nothing to refresh, so the loop waits on the state
/// signal with no timer (Perf-R7). A connect fetches the status itself, so the next refresh comes
/// one [STATUS_REFRESH_INTERVAL] after it.
///
/// A machine whose statuses stay quiet is refreshed less often ([STATUS_REFRESH_QUIET]) unless it
/// is in focus; putting it in focus wakes the wait, so the next refresh comes at most
/// [STATUS_REFRESH_INTERVAL] after the last one.
pub(super) async fn status_monitor(links: Weak<PenLinks>, pen_node_id: String, device_id: String) {
    let Some((mut state_rx, mut focus_rx)) = links
        .upgrade()
        .map(|l| (l.state_tx.subscribe(), l.focus_tx.subscribe()))
    else {
        return;
    };
    let mut due = tokio::time::Instant::now();
    let mut last_fetch: Option<tokio::time::Instant> = None;
    let mut was_connected = true;
    loop {
        state_rx.borrow_and_update();
        let Some(this) = links.upgrade() else {
            return;
        };
        if !this.is_member_connected(&pen_node_id) {
            drop(this);
            was_connected = false;
            if state_rx.changed().await.is_err() {
                return;
            }
            continue;
        }
        let now = tokio::time::Instant::now();
        if !was_connected {
            was_connected = true;
            // The connect fetched the status: the next refresh is one interval after it, whatever
            // slower cadence was set before the machine went away.
            due = now + STATUS_REFRESH_INTERVAL;
            last_fetch = Some(now);
        }
        if now >= due {
            let _ = this
                .fetch_host_status_for_member_inner(&pen_node_id, &device_id, false)
                .await;
            #[cfg(test)]
            this.status_refreshes.fetch_add(1, Ordering::Relaxed);
            // Slower for a machine whose statuses stay quiet and that no one has in focus.
            let fetched = tokio::time::Instant::now();
            last_fetch = Some(fetched);
            due = fetched + this.status_refresh_interval_for(&pen_node_id);
        }
        drop(this);
        // A focus tick is only marked seen by `changed()` below, so one that came while the
        // cadence was read (or before) still shortens the wait.
        tokio::select! {
            () = tokio::time::sleep_until(due) => {}
            changed = focus_rx.changed() => {
                if changed.is_err() {
                    return;
                }
                if let Some(this) = links.upgrade()
                    && let Some(at) = last_fetch
                    && this.focus_pen_nodes().contains(&pen_node_id)
                {
                    due = due.min(at + STATUS_REFRESH_INTERVAL);
                }
                continue;
            }
        }
        #[cfg(test)]
        if let Some(this) = links.upgrade() {
            this.timer_wakes.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Sleeps until an armed deadline; an unarmed one never fires (its select arm is also disabled).
async fn sleep_until_armed(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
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

impl PenLinks {
    /// Clears Plane-1 unlinked and detached retained inbox entries for bound members Pen now
    /// reports offline (and not linked/connected), upholding B-F08 on Pen offline transitions.
    pub(super) fn clear_offline_inboxes(&self) {
        let offline_devices: Vec<String> = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            held.iter()
                .filter(|(_, m)| !m.info.online && !m.connected)
                .filter_map(|(node_id, _)| self.bindings.device_of(node_id))
                .collect()
        };
        for device_id in offline_devices {
            self.links.hub().clear_unlinked_inbox(&device_id);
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
/// A machine that answers no probe is probed less often ([super::probe_wait]).
///
/// Holds only a [Weak] reference across sleeps so it never prevents [PenLinks] from dropping.
pub(super) async fn unlinked_probe_loop(
    links: Weak<PenLinks>,
    interval: Duration,
    wake: Arc<tokio::sync::Notify>,
    mut subscriber_rx: watch::Receiver<u64>,
    mut observer_rx: watch::Receiver<u64>,
) {
    let Some(mut state_rx) = links.upgrade().map(|l| l.state_tx.subscribe()) else {
        return;
    };
    let mut sweep_at: Option<tokio::time::Instant> = None;
    let mut arrivals_seen = 0;
    let mut last_observer_sweep: Option<tokio::time::Instant> = None;
    let observer_sweep_cooldown = interval.min(Duration::from_secs(5));
    if let Some(this) = links.upgrade() {
        this.clear_offline_inboxes();
    }
    loop {
        // Client-Gated Star (P0-2) with no timer (Perf-R7): periodic sweeps are armed only while
        // someone observes; an observer, a subscriber or a state change (a host hold) re-checks at once.
        state_rx.borrow_and_update();
        {
            let Some(this) = links.upgrade() else {
                return;
            };
            let armed = !this.config.client_gated || this.has_active_observer();
            sweep_at =
                armed.then(|| sweep_at.unwrap_or_else(|| tokio::time::Instant::now() + interval));
        }
        let was_observed = sweep_at.is_some();
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum WakeKind {
            Timer,
            Targeted,
            Subscriber,
            Observer,
            State,
        }
        let wake_kind = tokio::select! {
            () = sleep_until_armed(sweep_at), if sweep_at.is_some() => {
                sweep_at = None;
                #[cfg(test)]
                if let Some(this) = links.upgrade() {
                    this.timer_wakes.fetch_add(1, Ordering::Relaxed);
                }
                WakeKind::Timer
            }
            _ = wake.notified() => WakeKind::Targeted,
            res = subscriber_rx.changed() => {
                if res.is_err() {
                    return;
                }
                WakeKind::Subscriber
            }
            res = observer_rx.changed() => {
                if res.is_err() {
                    return;
                }
                WakeKind::Observer
            }
            res = state_rx.changed() => {
                if res.is_err() {
                    return;
                }
                // Clears offline peer inboxes immediately; if unobserved, a host hold may now observe.
                WakeKind::State
            }
        };
        let Some(links) = links.upgrade() else {
            return;
        };
        if links.stopped.load(Ordering::SeqCst) {
            return;
        }
        if wake_kind == WakeKind::State {
            links.clear_offline_inboxes();
            if was_observed {
                continue;
            }
        }
        let full_sweep = wake_kind != WakeKind::Targeted;
        // Client-Gated Star (P0-2): headless hosts with zero UI/phone subscribers and no
        // explicit interest/holds skip periodic full-mesh status probes completely.
        if full_sweep && !links.has_active_observer() {
            continue;
        }
        let arrivals = links.observer_arrivals.load(Ordering::Relaxed);
        let observer_arrived = arrivals != arrivals_seen;
        // An observer departure while another observer stays active must NOT trigger a full sweep.
        if wake_kind == WakeKind::Observer && was_observed && !observer_arrived {
            continue;
        }
        let now = tokio::time::Instant::now();
        let is_arrival_wake = matches!(
            wake_kind,
            WakeKind::Subscriber | WakeKind::Observer | WakeKind::State
        );
        let new_observer = !was_observed || observer_arrived || wake_kind == WakeKind::Subscriber;
        if is_arrival_wake && new_observer {
            arrivals_seen = arrivals;
            // Coalesce multi-subscription bursts (e.g. page load subscribing to cards + inbox +
            // fleet feeds at once) into a single sweep instead of repeated clear_all storms.
            if was_observed
                && last_observer_sweep
                    .is_some_and(|at| now.saturating_duration_since(at) < observer_sweep_cooldown)
            {
                continue;
            }
            last_observer_sweep = Some(now);
            links.probe_waits().clear_all();
            sweep_at = None;
        } else if full_sweep {
            sweep_at = None;
        }
        #[cfg(test)]
        if full_sweep {
            links.probe_sweeps.fetch_add(1, Ordering::Relaxed);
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
                    if links.links.has_link(&device_id)
                        || !links.probe_waits().due(node_id, m.member_gen, now)
                    {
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
                                answered = &mut probe => {
                                    let mut waits = links.probe_waits();
                                    match answered {
                                        Some(true) => waits.clear(&nid),
                                        Some(false) => waits.failed(&nid, generation, interval, tokio::time::Instant::now()),
                                        None => {}
                                    }
                                    break;
                                }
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
    let mut bindings_rx = weak.upgrade().map(|links| links.bindings.watch_changes());
    let mut state_rx = weak.upgrade().map(|links| links.state_tx.subscribe());
    let mut failures = 0u32;
    let mut refused_attempts = 0u32;
    let mut last_refusal: Option<Refusal> = None;
    loop {
        enum NextWait {
            WaitOnline,
            Dial(Duration),
            Refused {
                delay: Duration,
                refusal: Refusal,
                claimed: String,
                claimed_holder: Option<String>,
                self_device: Option<String>,
            },
        }
        let next_wait = {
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
            // Do not dial an offline unbound Pen member in a backoff loop: wait silently on
            // `state_rx` until Pen reports `online: true` (or this incarnation ends).
            if let Some(rx) = state_rx.as_mut() {
                rx.borrow_and_update();
            }
            let online = {
                let held = links.members.lock().unwrap_or_else(|p| p.into_inner());
                let Some(m) = held
                    .get(&info.node_id)
                    .filter(|m| m.member_gen == member_gen && m.info.noise_pub == info.noise_pub)
                else {
                    return;
                };
                m.info.online
            };
            if !online {
                NextWait::WaitOnline
            } else {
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
                        failures = 0;
                        let claimed = hello.machine.node_id.clone();
                        let (decision, changed, claimed_holder, self_device) = {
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
                                        m.member_gen == member_gen
                                            && m.info.noise_pub == info.noise_pub
                                    });
                            if !still_current {
                                return;
                            }
                            if let Some(rx) = &mut bindings_rx {
                                rx.borrow_and_update();
                            }
                            let claimed_holder = links.bindings.node_of(&claimed);
                            let self_device = links.bindings.device_of(&info.node_id);
                            let now = chrono::Utc::now()
                                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                            let names = |node: &str| links.member_name(node);
                            let (decision, changed) = decide_with_change(
                                &links.bindings,
                                &links.alerts,
                                &info.node_id,
                                &hello,
                                &now,
                                names,
                                last_refusal.as_ref(),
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
                            (decision, changed, claimed_holder, self_device)
                        };
                        match decision {
                            Decision::Link(_) => {
                                links.notify_change();
                                links.probe_new_member(&info.node_id);
                                return;
                            }
                            Decision::Refused(refusal) => {
                                if changed {
                                    links.notify_change();
                                }
                                refused_attempts = refused_attempts.saturating_add(1);
                                last_refusal = Some(refusal.clone());
                                NextWait::Refused {
                                    delay: refused_retry_delay(refused_attempts),
                                    refusal,
                                    claimed,
                                    claimed_holder,
                                    self_device,
                                }
                            }
                        }
                    }
                    None => {
                        failures = failures.saturating_add(1);
                        NextWait::Dial(goat2_mesh::connect::retry_delay(
                            f64::from(failures - 1),
                            rand::random(),
                            false,
                        ))
                    }
                }
            }
        };
        match next_wait {
            NextWait::WaitOnline => {
                failures = 0;
                let Some(rx) = state_rx.as_mut() else {
                    return;
                };
                if rx.changed().await.is_err() {
                    return;
                }
            }
            NextWait::Dial(sleep_for) => tokio::time::sleep(sleep_for).await,
            NextWait::Refused {
                delay,
                refusal,
                claimed,
                claimed_holder,
                self_device,
            } => {
                let sleep = tokio::time::sleep(delay);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = &mut sleep => break,
                        res = async {
                            match &mut bindings_rx {
                                Some(rx) => rx.changed().await,
                                None => std::future::pending().await,
                            }
                        } => {
                            if res.is_err() {
                                return;
                            }
                            let relevant = {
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
                                match &refusal {
                                    Refusal::DeviceHeld { .. } => {
                                        links.bindings.node_of(&claimed) != claimed_holder
                                            || links.bindings.device_of(&info.node_id)
                                                != self_device
                                    }
                                    Refusal::NodeChanged { .. } => {
                                        links.bindings.device_of(&info.node_id) != self_device
                                    }
                                    Refusal::Full => {
                                        links.bindings.len() < 1000
                                            || links.bindings.device_of(&info.node_id)
                                                != self_device
                                    }
                                    Refusal::NotSaved => true,
                                    Refusal::Invalid => false,
                                }
                            };
                            if relevant {
                                refused_attempts = 0;
                                last_refusal = None;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod p1_probe_storm_tests {
    use super::*;

    const NODE_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const TS: &str = "2026-12-29T00:00:00Z";

    struct CountingRefuse(Arc<AtomicU64>);
    impl PeerTransport for CountingRefuse {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(LinkError::Refused) })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn observer_burst_and_departure_do_not_cause_probe_storms() {
        let opens = Arc::new(AtomicU64::new(0));
        let bindings = Arc::new(Bindings::in_memory());
        bindings.check_and_bind("device-a", NODE_A, TS).unwrap();
        let pen = PenLinks::with_transport(
            Arc::new(CountingRefuse(opens.clone())),
            "self".into(),
            RemoteLinks::new(),
            bindings,
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.sync(&[SnapshotMember {
            node_id: NODE_A.into(),
            noise_pub: "x".into(),
            name: "Peer A".into(),
            online: true,
        }]);

        let _obs1 = pen.acquire_observer();
        // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(opens.load(Ordering::SeqCst), 1, "initial observer sweep");

        // Rapid burst of 8 observer/subscriber arrivals + departures within 100ms must coalesce
        // instead of clearing probe_waits and probing 8+ times in a row.
        let mut guards = Vec::new();
        for _ in 0..8 {
            guards.push(pen.acquire_observer());
            let _sub = pen.links.hub().subscribe();
            // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        drop(guards);
        // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
        tokio::time::sleep(Duration::from_secs(1)).await;
        let total = opens.load(Ordering::SeqCst);
        assert!(
            total <= 2,
            "observer burst/departure must not storm probes: got {total} opens"
        );
        pen.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn offline_unbound_member_does_not_dial_until_online() {
        let opens = Arc::new(AtomicU64::new(0));
        let pen = PenLinks::with_transport(
            Arc::new(CountingRefuse(opens.clone())),
            "self".into(),
            RemoteLinks::new(),
            Arc::new(Bindings::in_memory()),
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.sync(&[SnapshotMember {
            node_id: NODE_A.into(),
            noise_pub: "x".into(),
            name: "Offline Unbound".into(),
            online: false,
        }]);
        // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(
            opens.load(Ordering::SeqCst),
            0,
            "offline unbound member must not dial in a backoff loop"
        );

        // Once Pen reports it online, it wakes immediately and dials.
        pen.sync(&[SnapshotMember {
            node_id: NODE_A.into(),
            noise_pub: "x".into(),
            name: "Offline Unbound".into(),
            online: true,
        }]);
        // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(
            opens.load(Ordering::SeqCst) >= 1,
            "member must dial once Pen marks it online"
        );
        pen.stop();
    }

    #[tokio::test]
    async fn pen_offline_sync_clears_unlinked_and_detached_inbox_items() {
        let bindings = Arc::new(Bindings::in_memory());
        bindings.check_and_bind("device-a", NODE_A, TS).unwrap();
        let remote = RemoteLinks::new();
        let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        card.id = goat2_contracts::ThreadId::new("thr-off");
        card.status = goat2_contracts::ThreadStatus::NeedsYou;
        card.needs_you = Some(goat2_contracts::NeedsYou {
            kind: goat2_contracts::RequestKind::Approval,
            summary: "Approve".into(),
            request_id: None,
        });
        card.needs_you_at = Some(TS.into());
        card.open_asks = 1;
        remote
            .hub()
            .hydrate_detached(
                MachineRef {
                    node_id: "device-a".into(),
                    name: "Peer A".into(),
                },
                goat2_contracts::Epoch::new("ep"),
                1,
                vec![card.clone()],
            )
            .unwrap();
        remote.hub().set_unlinked_inbox(
            MachineRef {
                node_id: "device-a".into(),
                name: "Peer A".into(),
            },
            vec![Arc::new(card)],
            0,
        );
        assert_eq!(remote.hub().inbox_snapshot().len(), 1);

        let pen = PenLinks::with_transport(
            Arc::new(CountingRefuse(Arc::new(AtomicU64::new(0)))),
            "self".into(),
            remote.clone(),
            bindings,
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.sync(&[SnapshotMember {
            node_id: NODE_A.into(),
            noise_pub: "x".into(),
            name: "Peer A".into(),
            online: false,
        }]);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !remote.hub().inbox_snapshot().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("Pen offline sync must clear detached and unlinked inbox items (B-F08)");
        pen.stop();
    }
}
