//! Reclaim a healthy driver after uninterrupted inactivity.
use super::*;
use crate::cua::leases::IdleReclaimTracker;

/// How often the idle loop looks again at open app approval prompts. Nothing tells the engine
/// that a run ended, and a prompt its run left open is never retried, so the loop itself drops
/// prompts whose thread has no active run; otherwise one forgotten prompt would keep the driver
/// busy until the host restarts.
const PENDING_APPROVAL_RECHECK: Duration = Duration::from_secs(30);

pub(super) struct ReclaimActivity {
    calls: std::sync::Mutex<usize>,
    gate: Arc<tokio::sync::RwLock<()>>,
    signal: Arc<crate::cua::live_frames::LiveStateSignal>,
    #[cfg(test)]
    stop_completed: tokio::sync::Notify,
    #[cfg(test)]
    pub(super) pause_before_stop: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    pub(super) before_stop: tokio::sync::Notify,
    #[cfg(test)]
    pub(super) resume_stop: tokio::sync::Notify,
    #[cfg(test)]
    pub(super) decision_completed: tokio::sync::Notify,
}

impl ReclaimActivity {
    pub(super) fn new(signal: Arc<crate::cua::live_frames::LiveStateSignal>) -> Self {
        Self {
            calls: std::sync::Mutex::new(0),
            gate: Arc::new(tokio::sync::RwLock::new(())),
            signal,
            #[cfg(test)]
            stop_completed: tokio::sync::Notify::new(),
            #[cfg(test)]
            pause_before_stop: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            before_stop: tokio::sync::Notify::new(),
            #[cfg(test)]
            resume_stop: tokio::sync::Notify::new(),
            #[cfg(test)]
            decision_completed: tokio::sync::Notify::new(),
        }
    }

    pub(super) async fn enter(self: &Arc<Self>) -> ReclaimCall {
        let gate = self.gate.clone().read_owned().await;
        *self.calls.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.signal.bump();
        ReclaimCall {
            activity: self.clone(),
            _admission: gate,
        }
    }

    fn count(&self) -> usize {
        *self.calls.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Only the unix idle-reclaim tests drive a fake driver to a stop.
    #[cfg(all(test, unix))]
    pub(super) async fn wait_stop_completed(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.stop_completed.notified())
            .await
            .expect("idle reclaim stop did not complete");
    }
}

/// One admitted call: counted for the idle loop, and holding the admission gate so a reclaim can
/// never stop the driver under it.
pub(super) struct ReclaimCall {
    activity: Arc<ReclaimActivity>,
    _admission: tokio::sync::OwnedRwLockReadGuard<()>,
}

impl Drop for ReclaimCall {
    fn drop(&mut self) {
        let mut calls = self
            .activity
            .calls
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *calls -= 1;
        drop(calls);
        self.activity.signal.bump();
    }
}

impl CuaAppEngine {
    pub(super) fn ensure_idle_reclaim_task(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut task = self
            .idle_reclaim_task
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let inner = self.inner.clone();
        let activity = self.activity_handle();
        let calls = self.idle_reclaim.clone();
        let desk = self.desk.clone();
        let hub = self.live_frames_hub.clone();
        let control = self.live_control_state.clone();
        let pending = self.pending_approval_count.clone();
        let active_kill = self.active_kill.clone();
        let dirty = self.capture_cancel_dirty.clone();
        let fenced = self.unconfirmed_stop_fenced.clone();
        let stop_handle = self.stop_handle();
        *task = Some(runtime.spawn(async move {
            let mut tracker = IdleReclaimTracker::default();
            let mut last_generation = calls.signal.generation();
            loop {
                let notified = calls.signal.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let generation = calls.signal.generation();
                if generation != last_generation { tracker.reset(); last_generation = generation; }
                let now = tokio::time::Instant::now();
                activity.ax_pid_leases.reap_expired(now.into_std());
                let _ = activity.ax_pid_leases.evict_exited_or_reused(
                    &crate::cua::pid_ownership::SystemProcessInspector,
                );
                let (session, lease, expiry) = activity.prune_and_max_expiry(now);
                if calls.count() > 0 || activity.in_flight_calls.load(std::sync::atomic::Ordering::Acquire) > 0 {
                    tracker.reset();
                    notified.await;
                    continue;
                }
                let viewers = hub.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
                    .is_some_and(|hub| hub.viewer_count() > 0);
                let Ok(mut guard) = inner.try_lock() else {
                    tracker.reset();
                    tokio::select! {
                        biased;
                        _ = &mut notified => {},
                        guard = inner.lock() => drop(guard),
                    }
                    continue;
                };
                if pending.load(std::sync::atomic::Ordering::Acquire) > 0 {
                    // Same test call admission uses for a stale app lease (gate.rs): a thread with
                    // no active run will never answer or retry its prompt.
                    let mut threads: Vec<ThreadId> = Vec::new();
                    for (thread, _) in &guard.pending_approvals {
                        if !threads.contains(thread) {
                            threads.push(thread.clone());
                        }
                    }
                    let mut ended = Vec::new();
                    for thread in threads {
                        if !desk.run_active(&thread).await {
                            ended.push(thread);
                        }
                    }
                    if !ended.is_empty() {
                        guard.pending_approvals.retain(|(thread, _)| !ended.contains(thread));
                        pending.store(
                            guard.pending_approvals.len(),
                            std::sync::atomic::Ordering::Release,
                        );
                    }
                }
                let busy = calls.count() > 0
                    || activity.in_flight_calls.load(std::sync::atomic::Ordering::Acquire) > 0
                    || pending.load(std::sync::atomic::Ordering::Acquire) > 0
                    || session || lease || viewers || control.has_any_lease()
                    || guard.driver.is_none();
                let wall_now = now_ms();
                let leases = guard.leases.active_thread_count(wall_now);
                let lease_deadline = guard.leases.next_expiry(wall_now).map(|until| {
                    now + Duration::from_millis(until.saturating_sub(wall_now).max(0) as u64 + 1)
                });
                let reclaim = tracker.observe(now.into_std(), usize::from(busy), leases);
                if reclaim && calls.count() == 0 && calls.signal.generation() == generation {
                    drop(guard);
                    let capture_hub = hub.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
                    if let Some(capture_hub) = capture_hub {
                        let settled = tokio::select! {
                            _ = &mut notified => { tracker.reset(); continue; }
                            result = tokio::time::timeout(
                                crate::cua::live_frames::CAPTURE_STOP_DEADLINE,
                                capture_hub.wait_capture_idle(),
                            ) => result.is_ok(),
                        };
                        if !settled {
                            capture_hub.abandon_capture_wait().await;
                            tracing::warn!("live frames capture did not settle before idle reclaim");
                        }
                    }
                    let Ok(mut guard) = inner.try_lock() else {
                        tracker.reset();
                        tokio::select! {
                            biased;
                            _ = &mut notified => {},
                            guard = inner.lock() => drop(guard),
                        }
                        continue;
                    };
                    #[cfg(test)]
                    if calls.pause_before_stop.load(std::sync::atomic::Ordering::SeqCst) {
                        calls.before_stop.notify_one();
                        calls.resume_stop.notified().await;
                    }
                    let Ok(_admission_gate) = calls.gate.try_write() else {
                        tracker.reset();
                        #[cfg(test)]
                        calls.decision_completed.notify_one();
                        continue;
                    };
                    let (session, lease) = activity.has_live_session_or_lease();
                    let viewers = hub.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
                        .is_some_and(|hub| hub.viewer_count() > 0);
                    if calls.count() != 0 || calls.signal.generation() != generation
                        || activity.in_flight_calls.load(std::sync::atomic::Ordering::Acquire) != 0
                        || pending.load(std::sync::atomic::Ordering::Acquire) != 0
                        || session || lease || viewers || control.has_any_lease()
                        || guard.leases.active_thread_count(now_ms()) != 0
                        || guard.driver.is_none()
                    {
                        tracker.reset();
                        continue;
                    }
                    let healthy = guard.driver.as_ref().is_some_and(|d| !d.is_connection_lost())
                        && !guard.timeout_suspect && !guard.session_recycle_pending
                        && !dirty.load(std::sync::atomic::Ordering::SeqCst);
                    let confirmed = CuaAppEngine::stop_driver_and_monitor(
                        &active_kill, &dirty, &fenced, Duration::from_secs(5), &mut guard,
                    ).await;
                    activity.ax_pid_leases.force_release_all();
                    if confirmed && healthy { guard.reconfigure_restart_pending = true; }
                    if !confirmed { stop_handle.mark_unconfirmed_stop_locked(&mut guard); }
                    #[cfg(test)]
                    {
                        calls.stop_completed.notify_one();
                        calls.decision_completed.notify_one();
                    }
                    tracker.reset();
                    continue;
                }
                drop(guard);
                let deadline = tracker.deadline().map(tokio::time::Instant::from_std);
                let next = match (deadline, expiry) {
                    (Some(a), Some(b)) => Some(a.min(b + Duration::from_millis(1))),
                    (a, b) => a.or(b.map(|v| v + Duration::from_millis(1))),
                };
                let next = match (next, lease_deadline) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                let recheck = (pending.load(std::sync::atomic::Ordering::Acquire) > 0)
                    .then(|| tokio::time::Instant::now() + PENDING_APPROVAL_RECHECK);
                let next = match (next, recheck) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                let ax_deadline = activity
                    .ax_pid_leases
                    .next_release_deadline()
                    .map(tokio::time::Instant::from_std);
                let next = match (next, ax_deadline) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                if let Some(next) = next {
                    tokio::select! { _ = &mut notified => {}, _ = tokio::time::sleep_until(next) => {} }
                } else { notified.await; }
            }
        }));
    }
}
