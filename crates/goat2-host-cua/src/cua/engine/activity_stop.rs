//! Host-wide CUA activity tracking, human-input pause routing and lock-free emergency stop handle.

use super::*;
use std::ops::Deref;

pub(super) fn pause_all_cursors_with(
    phases_lock: &std::sync::RwLock<Option<ScreenCursorPhases>>,
    active_lock: &std::sync::Mutex<HashMap<(ThreadId, String), ScreenTargetRef>>,
    reason: CursorHideReason,
) {
    let targets: Vec<ScreenTargetRef> = active_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
        .map(|(_, target)| target)
        .collect();
    if targets.is_empty() {
        return;
    }
    if let Some(phases) = phases_lock
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        for target in &targets {
            phases.paused(target, reason);
        }
    }
}

pub(super) fn hide_active_overlay_with_reason(
    active_kill: &std::sync::Mutex<Option<DriverKillHandle>>,
    reason: &str,
) {
    if let Some(kill) = active_kill
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        kill.send_overlay_hide_with_reason(reason);
    }
}

pub(super) struct ActivityState {
    pub(super) in_flight_calls: Arc<std::sync::atomic::AtomicUsize>,
    pub(super) in_flight_threads: Arc<std::sync::Mutex<HashMap<ThreadId, usize>>>,
    pub(super) session_expiries: std::sync::Mutex<HashMap<ThreadId, tokio::time::Instant>>,
    pub(super) lease_expiries: std::sync::Mutex<HashMap<ThreadId, (tokio::time::Instant, i64)>>,
    pub(super) active_until: Arc<std::sync::atomic::AtomicI64>,
    pub(super) pause: Arc<std::sync::Mutex<ScreenPause>>,
    pub(super) session_locked: Arc<std::sync::atomic::AtomicBool>,
    pub(super) settings:
        Arc<std::sync::RwLock<Option<tokio::sync::watch::Receiver<goat2_contracts::HostSettings>>>>,
    pub(super) enabled_default: Arc<std::sync::atomic::AtomicBool>,
    pub(super) escape_tap_available: Arc<std::sync::atomic::AtomicBool>,
    pub(super) desk: Arc<dyn ApprovalDesk>,
    pub(super) activity_tx: tokio::sync::watch::Sender<CuaActivityState>,
    pub(super) expiry_task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub(super) live_frames_signal: Arc<crate::cua::live_frames::LiveStateSignal>,
    pub(super) foreground: foreground_mark::ForegroundSlot,
}

#[derive(Clone)]
pub(super) struct ActivityHandle(Arc<ActivityState>);

impl Deref for ActivityHandle {
    type Target = ActivityState;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ActivityHandle {
    pub(super) fn new(state: ActivityState) -> Self {
        Self(Arc::new(state))
    }

    pub(super) fn idle_window() -> Duration {
        Duration::from_millis(APP_LEASE_IDLE_MS.max(0) as u64)
    }

    /// Prunes expired per-thread sessions and leases using Tokio's monotonic clock, syncs the
    /// legacy `active_until` wall-ms high-water mark, and returns `(has_session, has_lease, earliest_expiry)`.
    pub(super) fn prune_and_max_expiry(
        &self,
        now: tokio::time::Instant,
    ) -> (bool, bool, Option<tokio::time::Instant>) {
        let (has_session, min_session) = {
            let mut map = self
                .session_expiries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.retain(|_, exp| *exp > now);
            (!map.is_empty(), map.values().copied().min())
        };
        let (has_lease, min_lease, max_wall_ms) = {
            let mut map = self
                .lease_expiries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.retain(|_, (exp, _)| *exp > now);
            let min_inst = map.values().map(|(exp, _)| *exp).min();
            let max_wall = map.values().map(|(_, wall)| *wall).max().unwrap_or(0);
            (!map.is_empty(), min_inst, max_wall)
        };
        self.active_until
            .store(max_wall_ms, std::sync::atomic::Ordering::Release);
        let next_expiry = match (min_session, min_lease) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        (has_session, has_lease, next_expiry)
    }

    pub(super) fn has_live_session_or_lease(&self) -> (bool, bool) {
        let (has_session, has_lease, _) = self.prune_and_max_expiry(tokio::time::Instant::now());
        (has_session, has_lease)
    }

    /// True iff `thread` currently has CUA activity (an in-flight call, live session, or live
    /// lease) matching the exact condition that arms physical Esc emergency stop.
    pub(super) fn is_thread_active(&self, thread: &ThreadId) -> bool {
        let in_flight = self
            .in_flight_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .copied()
            .unwrap_or(0)
            > 0;
        if in_flight {
            return true;
        }
        let now = tokio::time::Instant::now();
        let has_session = self
            .session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .is_some_and(|exp| *exp > now);
        if has_session {
            return true;
        }
        self.lease_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .is_some_and(|(exp, _)| *exp > now)
    }

    fn is_enabled(&self) -> bool {
        if let Some(rx) = self
            .settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return rx.borrow().computer_use_enabled;
        }
        self.enabled_default
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub(super) fn snapshot_with_next(&self) -> (CuaActivityState, Option<tokio::time::Instant>) {
        let (has_session, has_lease, next_expiry) =
            self.prune_and_max_expiry(tokio::time::Instant::now());
        let emergency_stopped = self
            .pause
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_emergency_stopped();
        let session_locked = self
            .session_locked
            .load(std::sync::atomic::Ordering::Acquire);
        let enabled = self.is_enabled();
        let in_flight = self
            .in_flight_calls
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        let active = enabled
            && !emergency_stopped
            && !session_locked
            && (in_flight || has_session || has_lease);
        self.foreground
            .publish(active, |thread| self.is_thread_active(thread));
        let state = CuaActivityState {
            active,
            emergency_stopped,
            session_locked,
            escape_tap_available: self
                .escape_tap_available
                .load(std::sync::atomic::Ordering::Acquire),
            audit_error: self.desk.audit_error_code(),
        };
        (state, next_expiry)
    }

    pub(super) fn snapshot(&self) -> CuaActivityState {
        self.snapshot_with_next().0
    }

    pub(super) fn send_state(&self, next: CuaActivityState) {
        self.activity_tx.send_if_modified(|cur| {
            if *cur != next {
                *cur = next;
                true
            } else {
                false
            }
        });
    }

    pub(super) fn schedule_expiry_timer(
        &self,
        next_expiry: Option<tokio::time::Instant>,
        abort_old: bool,
    ) {
        let mut slot = self.expiry_task.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = slot.take()
            && abort_old
        {
            old.abort();
        }
        if let Some(target) = next_expiry
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let handle = self.clone();
            *slot = Some(rt.spawn(async move {
                tokio::time::sleep_until(target + Duration::from_millis(1)).await;
                let (state, further) = handle.snapshot_with_next();
                handle.send_state(state);
                handle.live_frames_signal.bump();
                handle.schedule_expiry_timer(further, false);
            }));
        }
    }

    pub(super) fn publish(&self) {
        let (state, next_expiry) = self.snapshot_with_next();
        self.send_state(state);
        self.schedule_expiry_timer(next_expiry, true);
        self.live_frames_signal.bump();
    }

    pub(super) fn session_expiry(&self, thread: &ThreadId) -> Option<tokio::time::Instant> {
        self.session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .copied()
    }

    /// Puts back what [Self::session_expiry] read, so a read in between does not count as activity.
    pub(super) fn put_session_expiry(
        &self,
        thread: &ThreadId,
        expiry: Option<tokio::time::Instant>,
    ) {
        {
            let mut sessions = self
                .session_expiries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match expiry {
                Some(expiry) => sessions.insert(thread.clone(), expiry),
                None => sessions.remove(thread),
            };
        }
        self.publish();
    }

    pub(super) fn touch_session(&self, thread: &ThreadId) {
        let exp = tokio::time::Instant::now() + Self::idle_window();
        self.session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread.clone(), exp);
        self.publish();
        self.live_frames_signal.bump();
    }

    pub(super) fn touch_lease(&self, thread: &ThreadId, wall_until: i64) {
        let exp = tokio::time::Instant::now() + Self::idle_window();
        {
            let mut map = self
                .lease_expiries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.entry(thread.clone())
                .and_modify(|(e, w)| {
                    *e = (*e).max(exp);
                    *w = (*w).max(wall_until);
                })
                .or_insert((exp, wall_until));
        }
        self.publish();
        self.live_frames_signal.bump();
    }

    pub(super) fn clear_thread(&self, thread: &ThreadId) {
        self.foreground.clear_thread(thread);
        self.session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.lease_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.publish();
        self.live_frames_signal.bump();
    }

    pub(super) fn clear_all(&self) {
        self.session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.lease_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.active_until
            .store(0, std::sync::atomic::Ordering::Release);
        self.publish();
        self.live_frames_signal.bump();
    }
}

pub(super) struct MonitoredHumanEvent {
    pub(super) now: i64,
    pub(super) at: i64,
    /// The kinds the event may be: one on macOS, both for a single-clock source (Linux, Windows).
    pub(super) kinds: &'static [crate::cua::input_log::InputKind],
}

/// Routes a human-input event observed by `InputMonitor` into `ScreenPause`, enforcing the
/// active lease window. Pre-monitor-start filtering is enforced monotonically inside `PolledKind`
/// (immune to backward wall-clock steps).
pub(super) fn record_monitored_human_input(
    pause: &std::sync::Mutex<ScreenPause>,
    window_yield: &super::window_yield::WindowYield,
    cursor_phases: &std::sync::RwLock<Option<ScreenCursorPhases>>,
    active_cursor_targets: &std::sync::Mutex<HashMap<(ThreadId, String), ScreenTargetRef>>,
    active_until: &std::sync::atomic::AtomicI64,
    live_control_state: &crate::cua::live_control::DesktopLiveControlState,
    event: MonitoredHumanEvent,
) -> bool {
    if event.now > active_until.load(std::sync::atomic::Ordering::Acquire)
        && !live_control_state.has_any_lease()
    {
        return false;
    }
    let noted = {
        let mut pause = pause.lock().unwrap_or_else(|e| e.into_inner());
        let judged = pause.human_input_of_kinds(event.now, &[(event.at, event.kinds)]);
        if judged == crate::cua::leases::HumanInput::Paused {
            // A single-clock source (Linux, Windows) reports both kinds: the yield treats it as unknown.
            let kind = match event.kinds {
                [kind] => Some(*kind),
                _ => None,
            };
            window_yield.note_human(super::window_yield::human_kind(kind));
            true
        } else {
            false
        }
    };
    if noted {
        // Privacy Rule 4: local desktop keyboard/pointer input ALWAYS wins over remote live view.
        live_control_state.revoke_remote();
        pause_all_cursors_with(
            cursor_phases,
            active_cursor_targets,
            CursorHideReason::HumanInput,
        );
    }
    noted
}

pub(super) struct EngineStopState {
    pub(super) inner: Arc<tokio::sync::Mutex<Inner>>,
    pub(super) ready: Arc<std::sync::Mutex<Option<(std::time::Instant, AppReadiness)>>>,
    pub(super) ready_invalidation: Arc<std::sync::Mutex<ReadinessInvalidation>>,
    pub(super) pending_approval_count: Arc<std::sync::atomic::AtomicUsize>,
    pub(super) embedded_callbacks: Arc<std::sync::Mutex<Option<DriverCallbacks>>>,
    pub(super) active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
    pub(super) capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
    pub(super) unconfirmed_stop_fenced: Arc<std::sync::atomic::AtomicBool>,
    pub(super) control_observer: Arc<std::sync::RwLock<Option<ControlStateObserver>>>,
    pub(super) cursor_phases: Arc<std::sync::RwLock<Option<ScreenCursorPhases>>>,
    pub(super) active_cursor_targets:
        Arc<std::sync::Mutex<HashMap<(ThreadId, String), ScreenTargetRef>>>,
    pub(super) overlay_bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
    pub(super) activity: ActivityHandle,
    pub(super) live_control_state: Arc<crate::cua::live_control::DesktopLiveControlState>,
    pub(super) self_ui_leases:
        std::sync::RwLock<Arc<crate::cua::self_ui_lease::SelfUiLeaseBoundary>>,
    pub(super) window_yield: Arc<super::window_yield::WindowYield>,
}

#[derive(Clone)]
pub(super) struct EngineStopHandle(Arc<EngineStopState>);

impl Deref for EngineStopHandle {
    type Target = EngineStopState;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl EngineStopHandle {
    pub(super) fn new(state: EngineStopState) -> Self {
        Self(Arc::new(state))
    }

    pub(super) fn is_stop_trigger_active(&self) -> bool {
        let in_flight = self
            .activity
            .in_flight_calls
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        let (has_session, within_lease) = self.activity.has_live_session_or_lease();
        let has_pending_approval = self
            .pending_approval_count
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        in_flight || within_lease || has_session || has_pending_approval
    }

    pub(super) fn execute_emergency_stop(&self, reason: &str, abort_recordings: bool) {
        let (_now, normalized, newly_stopped, inflight_threads) =
            self.trigger_emergency_stop_now(reason);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let cleanup = self.clone();
            rt.spawn(async move {
                if abort_recordings {
                    crate::cua::helper::HelperServiceManager::global()
                        .abort_all_recordings(&normalized)
                        .await;
                }
                let halted = {
                    let mut locked = cleanup.inner.lock().await;
                    if abort_recordings {
                        let _ = locked.active_recordings.take_active();
                        locked.snapshot_deltas.clear();
                        locked.ephemeral_frames.purge_all();
                    }
                    cleanup
                        .finish_cleanup_locked(&mut locked, inflight_threads)
                        .await
                };
                if newly_stopped {
                    cleanup
                        .record_emergency_stop_for(&halted, &normalized)
                        .await;
                }
            });
        }
    }

    pub(super) fn handle_human_input(
        &self,
        at: i64,
        kind: Option<crate::cua::input_log::InputKind>,
    ) {
        let has_live_lease = self.live_control_state.has_any_lease();
        if !ORDINARY_INPUT_PAUSES && !has_live_lease {
            return;
        }
        let now = now_ms();
        let in_flight = self
            .activity
            .in_flight_calls
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        let (_, within_lease) = self.activity.has_live_session_or_lease();
        if !within_lease && !in_flight && !has_live_lease {
            return;
        }
        let noted = {
            let mut pause = self
                .activity
                .pause
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let judged = pause.human_input(now, &[(at, kind)]);
            if judged == crate::cua::leases::HumanInput::Paused {
                self.window_yield
                    .note_human(super::window_yield::human_kind(kind));
                true
            } else {
                false
            }
        };
        if noted {
            // Privacy Rule 4: local desktop human input ALWAYS wins over remote live view.
            self.live_control_state.revoke_remote();
            pause_all_cursors_with(
                &self.cursor_phases,
                &self.active_cursor_targets,
                CursorHideReason::HumanInput,
            );
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            bridge.clear_active_for_suppression();
            hide_active_overlay_with_reason(&self.active_kill, "human_input");
            self.activity.live_frames_signal.bump();
        }
    }

    pub(super) fn mark_unconfirmed_stop_locked(&self, inner: &mut Inner) {
        invalidate_readiness_state(&self.ready, &self.ready_invalidation);
        *self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_active_for_suppression();
        hide_active_overlay_with_reason(&self.active_kill, "stop_unconfirmed");
        let targets: Vec<ScreenTargetRef> = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, target)| target)
            .collect();
        if let Some(phases) = self
            .cursor_phases
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            for target in &targets {
                phases.ended(target, CursorHideReason::Ended);
            }
        }
        let released = inner.leases.release_all();
        inner.foreground_window_leases.clear();
        let now = now_ms();
        {
            let mut pause = self
                .activity
                .pause
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for thread in &released {
                pause.owner_ended(thread.as_str(), now);
            }
        }
        inner.monitor = None;
        inner.cursor_synced = None;
        inner.secret_fill_host_key = None;
        inner.unconfirmed_stop_fence = true;
        self.unconfirmed_stop_fenced
            .store(true, std::sync::atomic::Ordering::SeqCst);
        for bound in inner.bound.values_mut() {
            retire_driver_reads(bound);
        }
        self.activity.live_frames_signal.bump();
    }

    pub(super) fn publish_state(&self, state: goat2_contracts::ComputerUseControlState) {
        if let Some(observer) = self
            .control_observer
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            observer(state);
        }
        self.activity.publish();
    }

    /// Immediately records emergency stop, kills/aborts the active driver without waiting for
    /// `inner`, clears readiness cache, and notifies live control-state observers.
    pub(super) fn trigger_emergency_stop_now(
        &self,
        reason: &str,
    ) -> (i64, String, bool, Vec<ThreadId>) {
        let now = now_ms();
        let normalized = if reason.trim().is_empty() {
            EMERGENCY_STOP_ESC_REASON.to_owned()
        } else {
            reason.trim().to_owned()
        };
        let newly_stopped = {
            let mut pause = self
                .activity
                .pause
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let was_stopped = pause.is_emergency_stopped();
            pause.emergency_stop(now, normalized.clone());
            !was_stopped
        };
        self.self_ui_leases
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .revoke_all();
        let inflight_threads: Vec<ThreadId> = self
            .activity
            .in_flight_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        if let Some(mut kill) = self
            .active_kill
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            kill.kill_now();
        }
        self.activity.clear_all();
        invalidate_readiness_state(&self.ready, &self.ready_invalidation);
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_active_for_suppression();
        pause_all_cursors_with(
            &self.cursor_phases,
            &self.active_cursor_targets,
            CursorHideReason::Ended,
        );
        self.publish_state(goat2_contracts::ComputerUseControlState {
            emergency_stopped: true,
            reason: Some(normalized.clone()),
            stopped_at: Some(now.max(0) as u64),
        });
        self.live_control_state.revoke_all();
        self.activity.live_frames_signal.bump();
        (now, normalized, newly_stopped, inflight_threads)
    }

    pub(super) async fn finish_cleanup_locked(
        &self,
        inner: &mut Inner,
        extra_threads: Vec<ThreadId>,
    ) -> Vec<ThreadId> {
        let mut halted: BTreeSet<ThreadId> = inner.leases.release_all().into_iter().collect();
        inner.foreground_window_leases.clear();
        for thread in extra_threads {
            halted.insert(thread);
        }
        for (thread, _) in inner.bound.keys() {
            halted.insert(thread.clone());
        }
        for (thread, _) in &inner.pending_approvals {
            halted.insert(thread.clone());
        }
        inner.resume_cards.clear();
        inner.pending_approvals.clear();
        self.pending_approval_count
            .store(0, std::sync::atomic::Ordering::Release);
        *self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let confirmed = CuaAppEngine::stop_driver_and_monitor(
            &self.active_kill,
            &self.capture_cancel_dirty,
            &self.unconfirmed_stop_fenced,
            Duration::from_secs(5),
            inner,
        )
        .await;
        if !confirmed {
            inner.unconfirmed_stop_fence = true;
            self.unconfirmed_stop_fenced
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_active_for_suppression();
            hide_active_overlay_with_reason(&self.active_kill, "stop_unconfirmed");
            pause_all_cursors_with(
                &self.cursor_phases,
                &self.active_cursor_targets,
                CursorHideReason::Ended,
            );
            self.activity.live_frames_signal.bump();
        }
        self.activity.clear_all();
        halted.into_iter().collect()
    }

    pub(super) async fn record_emergency_stop_for(&self, halted: &[ThreadId], reason: &str) {
        for thread in halted {
            self.activity
                .desk
                .record_emergency_stop(thread, reason)
                .await;
        }
    }
}
