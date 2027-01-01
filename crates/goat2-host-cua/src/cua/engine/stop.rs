//! Disable, shutdown, emergency stop, driver drop, the stop fence and the typed refusals they answer.

use super::*;

impl CuaAppEngine {
    /// Bound each shutdown stage. Stop frame capture, driver and input monitor without
    /// persisting changes, then stop shared helper services and their drivers so they cannot
    /// outlive app replacement.
    pub async fn shutdown(&self) {
        let hub = self
            .live_frames_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .upgrade();
        if let Some(hub) = hub {
            hub.shutdown().await;
        }
        let stop = async {
            self.stop_for_disabled().await;
            crate::cua::helper::HelperServiceManager::global()
                .shutdown_all()
                .await;
        };
        if tokio::time::timeout(ENGINE_SHUTDOWN_BUDGET, stop)
            .await
            .is_err()
        {
            tracing::warn!("computer use engine did not stop within its shutdown budget");
        }
    }
}

/// How long [CuaAppEngine::shutdown] waits for the driver stop (5 s) and the shared helper
/// services (about 0.5 s each, all at once).
const ENGINE_SHUTDOWN_BUDGET: Duration = Duration::from_secs(8);

impl CuaAppEngine {
    /// On disable, immediately stop the driver and helpers and clear all active state.
    pub(super) async fn stop_for_disabled(&self) {
        self.hard_stop_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.self_ui_leases.revoke_all();
        self.remote_proxy_guard.revoke_all();
        self.abort_active_recordings("computer_use_disabled").await;
        self.live_control_state.revoke_all();
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_for_new_driver();
        self.hide_all_cursors(CursorHideReason::Ended);
        self.live_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.invalidate_readiness();
        self.activity_handle().clear_all();
        if let Some(mut kill) = self
            .active_kill
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            kill.kill_now();
        }
        {
            let mut inner = self.inner.lock().await;
            let released = inner.leases.release_all();
            inner.foreground_window_leases.clear();
            inner.pending_approvals.clear();
            self.pending_approval_count
                .store(0, std::sync::atomic::Ordering::Release);
            let resume_threads: Vec<ThreadId> = inner
                .resume_cards
                .drain(..)
                .map(|(_, thread, _)| thread)
                .collect();
            self.clear_remote_bindings_locked(&mut inner);
            *self
                .embedded_callbacks
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            self.live_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.live_target_bounds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            let _ = self.set_cursor_badge_fields(1, false);
            let now = now_ms();
            {
                let mut pause = self.pause();
                for thread in &released {
                    pause.owner_ended(thread.as_str(), now);
                }
                for thread in &resume_threads {
                    pause.owner_ended(thread.as_str(), now);
                }
            }
            if let Some(driver) = inner.driver.as_ref()
                && driver.transport() == DriverTransport::EmbeddedDaemon
            {
                let mut emitter = self.cursor_emitter.lock().await;
                let _ = forget_all_host_cursors(driver, &mut emitter).await;
            }
            let confirmed = Self::stop_driver_and_monitor(
                &self.active_kill,
                &self.capture_cancel_dirty,
                &self.unconfirmed_stop_fenced,
                self.stop_shutdown_timeout(),
                &mut inner,
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(&mut inner);
            }
        }
        // The helper that moved a window for the stage puts it back before it goes.
        let _ = tokio::time::timeout(Duration::from_secs(2), self.stage_restore()).await;
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            crate::cua::helper::HelperServiceManager::global().shutdown_all(),
        )
        .await;
        self.activity_handle().clear_all();
        self.live_frames_signal.bump();
    }

    pub(super) fn stop_shutdown_timeout(&self) -> Duration {
        #[cfg(test)]
        if let Some(d) = *self
            .shutdown_timeout_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return d;
        }
        Duration::from_secs(5)
    }

    /// Install the fence and save the kill handle before awaiting shutdown. Even cancellation
    /// must block clearing `capture_cancel_dirty` or respawning until exit is proven. Return
    /// true only for confirmed exit with no live unconfirmed stops and no prior fence.
    pub(super) async fn shutdown_driver_cancel_safe(
        active_kill: &std::sync::Mutex<Option<DriverKillHandle>>,
        unconfirmed_stop_fenced: &std::sync::atomic::AtomicBool,
        inner: &mut Inner,
        old: CuaDriver,
        timeout: Duration,
    ) -> bool {
        let _ = active_kill.lock().unwrap_or_else(|e| e.into_inner()).take();
        let was_fenced = inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops();
        inner.unconfirmed_stops.push(old.kill_handle());
        inner.unconfirmed_stop_fence = true;
        unconfirmed_stop_fenced.store(true, std::sync::atomic::Ordering::SeqCst);
        old.send_overlay(json!({"op": "hide"}));
        let exited = matches!(
            tokio::time::timeout(timeout, old.shutdown()).await,
            Ok(true)
        );
        let any_alive = inner.retain_alive_unconfirmed_stops();
        if exited && !was_fenced && !any_alive {
            inner.unconfirmed_stop_fence = false;
            unconfirmed_stop_fenced.store(false, std::sync::atomic::Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    /// Require confirmed driver exit with no live or fenced prior stops.
    pub(super) async fn stop_driver_and_monitor(
        active_kill: &std::sync::Mutex<Option<DriverKillHandle>>,
        capture_cancel_dirty: &std::sync::atomic::AtomicBool,
        unconfirmed_stop_fenced: &std::sync::atomic::AtomicBool,
        timeout: Duration,
        inner: &mut Inner,
    ) -> bool {
        inner.monitor = None;
        inner.cursor_synced = None;
        inner.secret_fill_host_key = None;
        inner.snapshot_deltas.clear();
        inner.ephemeral_frames.purge_all();
        for bound in inner.bound.values_mut() {
            retire_driver_reads(bound);
        }
        let confirmed = if let Some(old) = inner.driver.take() {
            Self::shutdown_driver_cancel_safe(
                active_kill,
                unconfirmed_stop_fenced,
                inner,
                old,
                timeout,
            )
            .await
        } else {
            let _ = active_kill.lock().unwrap_or_else(|e| e.into_inner()).take();
            !inner.unconfirmed_stop_fence && !inner.retain_alive_unconfirmed_stops()
        };
        if confirmed {
            capture_cancel_dirty.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        confirmed
    }

    /// Stop all host sessions and leases without waiting for `inner` to kill the driver. Notify
    /// control observers and require manual resume.
    pub async fn emergency_stop_all(&self, reason: &str) -> EmergencyStopReport {
        self.remote_proxy_guard.revoke_all();
        let handle = self.stop_handle();
        let (now, normalized, newly_stopped, inflight_threads) =
            handle.trigger_emergency_stop_now(reason);
        self.abort_active_recordings(&normalized).await;
        let halted_threads = {
            let mut inner = self.inner.lock().await;
            inner.snapshot_deltas.clear();
            inner.ephemeral_frames.purge_all();
            self.clear_remote_bindings_locked(&mut inner);
            handle
                .finish_cleanup_locked(&mut inner, inflight_threads)
                .await
        };
        let _ = self.set_cursor_badge_fields(1, false);
        if newly_stopped {
            handle
                .record_emergency_stop_for(&halted_threads, &normalized)
                .await;
        }
        self.live_frames_signal.bump();
        EmergencyStopReport {
            stopped_at: now,
            reason: normalized,
            halted_threads,
        }
    }

    /// Convenience wrapper for the physical `Esc` emergency stop trigger.
    pub async fn emergency_stop_esc(&self) -> EmergencyStopReport {
        self.emergency_stop_all(EMERGENCY_STOP_ESC_REASON).await
    }

    /// Explicitly resumes computer use after an emergency stop. Returns true when an active
    /// emergency stop was cleared.
    pub fn resume_from_emergency_stop(&self) -> bool {
        let resumed = self.pause().resume_from_emergency_stop(now_ms());
        if resumed {
            self.invalidate_readiness();
            self.stop_handle()
                .publish_state(goat2_contracts::ComputerUseControlState::default());
            self.live_frames_signal.bump();
        }
        resumed
    }

    pub fn is_emergency_stopped(&self) -> bool {
        self.pause().is_emergency_stopped()
    }

    pub fn emergency_stop_state(&self) -> Option<EmergencyStopState> {
        self.pause().emergency_stop_state().cloned()
    }

    /// Evict a lost driver and invalidate leases, reads and readiness for the next call.
    pub async fn record_driver_drop(&self) {
        let mut inner = self.inner.lock().await;
        self.handle_driver_drop_locked(&mut inner).await;
    }

    pub(super) async fn handle_driver_drop_locked(&self, inner: &mut Inner) {
        self.live_control_state.revoke_all();
        self.self_ui_leases.revoke_all();
        self.invalidate_readiness();
        self.record_zero_rt_crash(inner);
        inner.timeout_suspect = false;
        inner.consecutive_desktop_busy = 0;
        inner.session_recycle_pending = false;
        inner.silent_freeze.forget_all();
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_for_new_driver();
        self.hide_all_cursors(CursorHideReason::Ended);
        let released = inner.leases.release_all();
        inner.foreground_window_leases.clear();
        let now = now_ms();
        {
            let mut pause = self.pause();
            for thread in &released {
                pause.owner_ended(thread.as_str(), now);
            }
        }
        let confirmed = Self::stop_driver_and_monitor(
            &self.active_kill,
            &self.capture_cancel_dirty,
            &self.unconfirmed_stop_fenced,
            self.stop_shutdown_timeout(),
            inner,
        )
        .await;
        self.activity_handle().clear_all();
        if !confirmed {
            inner.unconfirmed_stop_fence = true;
            self.unconfirmed_stop_fenced
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_active_for_suppression();
            hide_active_overlay_with_reason(&self.active_kill, "stop_unconfirmed");
            self.hide_all_cursors(CursorHideReason::Ended);
            self.live_frames_signal.bump();
        }
        *self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let _ = self.set_cursor_badge_fields(
            1,
            self.pause().is_paused() || !inner.pending_approvals.is_empty(),
        );
    }

    /// Release leases, retire reads and clear readiness. Fence mutations until recovery confirms
    /// a clean driver.
    pub async fn record_unconfirmed_stop(&self) {
        let mut inner = self.inner.lock().await;
        self.mark_unconfirmed_stop_locked(&mut inner);
    }

    pub(super) fn mark_unconfirmed_stop_locked(&self, inner: &mut Inner) {
        self.stop_handle().mark_unconfirmed_stop_locked(inner);
    }

    /// Clears the unconfirmed-stop follow-up fence after recovery verification confirms no
    /// previously unconfirmed driver process is still alive.
    pub async fn confirm_driver_recovery(&self) {
        let mut inner = self.inner.lock().await;
        if inner.retain_alive_unconfirmed_stops() {
            for handle in &mut inner.unconfirmed_stops {
                handle.kill_now();
            }
            return;
        }
        self.clear_stop_fence_locked(&mut inner);
        if inner.driver.is_none() {
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Clears the stop fence only if no newer readiness commit or invalidation occurred and
    /// `sampled_at` is still within `READY_FOR` when checked atomically under
    /// `inner -> ready -> ready_invalidation`. Returns `true` only when the fence was cleared.
    pub(super) async fn confirm_driver_recovery_if_commit(
        &self,
        expected_commit_seq: u64,
        sampled_at: std::time::Instant,
    ) -> bool {
        let mut inner = self.inner.lock().await;
        if inner.retain_alive_unconfirmed_stops() {
            for handle in &mut inner.unconfirmed_stops {
                handle.kill_now();
            }
            *self.ready.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return false;
        }
        {
            let mut cached = self.ready.lock().unwrap_or_else(|e| e.into_inner());
            let mut inv = self
                .ready_invalidation
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if inv.commit_seq != expected_commit_seq || sampled_at.elapsed() >= READY_FOR {
                return false;
            }
            inner.unconfirmed_stop_fence = false;
            self.unconfirmed_stop_fenced
                .store(false, std::sync::atomic::Ordering::SeqCst);
            *cached = None;
            inv.epoch = inv.epoch.saturating_add(1);
            inv.commit_seq = inv.commit_seq.saturating_add(1);
            inv.at = Some(std::time::Instant::now());
        }
        self.sync_overlay_settings();
        self.live_frames_signal.bump();
        if inner.driver.is_none() {
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        true
    }

    pub(super) fn clear_stop_fence_locked(&self, inner: &mut Inner) {
        inner.unconfirmed_stop_fence = false;
        self.unconfirmed_stop_fenced
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.invalidate_readiness();
        self.sync_overlay_settings();
        self.live_frames_signal.bump();
    }

    pub fn is_stop_fenced(&self) -> bool {
        self.unconfirmed_stop_fenced
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn emergency_stopped_error() -> AppError {
        not_sent(
            "computer_use_emergency_stopped",
            "Stopped computer use.",
            "Resume computer use explicitly before making a new request.",
        )
    }

    pub(super) fn helper_unreachable_error() -> AppError {
        not_sent(
            "computer_use_helper_unreachable",
            "Helper did not answer.",
            "Helper did not answer. Quit and reopen GOAT 2, then check again.",
        )
    }

    pub(super) fn driver_stop_unconfirmed_error() -> AppError {
        not_sent(
            "driver_stop_unconfirmed",
            "The previous computer use driver stop was not confirmed; follow-up actions are fenced until recovery.",
            "Observe the desktop or check readiness to confirm recovery before acting again.",
        )
    }

    pub(super) fn driver_unavailable_error() -> AppError {
        AppError::new(
            "driver_unavailable",
            "The computer use driver stopped before the action could be sent.",
            Effect::NotSent,
        )
    }

    pub(super) fn screen_paused_error() -> AppError {
        not_sent(
            "screen_paused",
            "Paused, you used the screen.",
            "Wait until the person resumes computer use, then observe and call again.",
        )
    }

    /// UIPI pre-refusal: the target runs above computer use's integrity level (Windows).
    pub(super) fn uipi_refused_error(refusal: &crate::cua::uipi::UipiRefusal) -> AppError {
        not_sent(
            "elevated_window_restricted",
            "The target window runs with higher privileges than computer use (UIPI); Windows would drop the input without an error, so nothing was sent.",
            "Ask the person to run the app unelevated or to do this step directly.",
        )
        .with_refused("appNotAllowed")
        .with_raw_code(SafeRefusalCode::parse_or_unknown("target_elevated"))
        .with_detail(SafeRefusalCode::parse_or_unknown(refusal.reason))
        .with_recovery_action("ask_user")
    }

    pub(super) fn screen_locked_error() -> AppError {
        not_sent(
            "screen_locked",
            "The screen is locked.",
            "Ask the person to unlock the screen, then observe and call again.",
        )
    }

    /// Override the fallback enabled state (used by unit tests without a SettingsStore).
    pub fn set_enabled(&self, enabled: bool) {
        if !enabled {
            self.hard_stop_epoch
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        self.enabled_default
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
        self.publish_activity();
        self.live_frames_signal.bump();
    }

    /// Whether computer use is currently enabled on this host (default true).
    pub fn is_enabled(&self) -> bool {
        if let Some(rx) = self
            .settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return rx.borrow().computer_use_enabled;
        }
        self.enabled_default
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn disabled_error() -> AppError {
        not_sent(
            "computer_use_disabled",
            "Computer use is turned off in Settings > Computer use; no app was touched.",
            super::COMPUTER_USE_DISABLED_NEXT_STEP,
        )
    }

    /// Read the live pixel capture setting on each capture. Defaults to enabled.
    pub fn screen_capture_enabled(&self) -> bool {
        self.settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_none_or(|rx| rx.borrow().enable_computer_screen_capture)
    }

    pub(super) fn screen_capture_disabled_error() -> AppError {
        not_sent(
            "screen_capture_disabled",
            "Screen capture is turned off in Settings > Computer use, so no screenshot was taken.",
            "Use observe() or the accessibility tree instead; only the person can turn screen capture back on.",
        )
    }

    /// Attach the desktop's permission guide (once).
    pub fn set_guide(&self, guide: Arc<dyn PermissionGuide>) {
        let _ = self.guide.set(guide);
    }

    /// Exclude only `current_thread` from the drain check. None checks all calls.
    pub(super) fn has_other_thread_in_flight(&self, current_thread: Option<&ThreadId>) -> bool {
        let threads = self
            .in_flight_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match current_thread {
            Some(tid) => threads
                .iter()
                .any(|(other, count)| other != tid && *count > 0),
            None => {
                !threads.is_empty()
                    || self
                        .in_flight_calls
                        .load(std::sync::atomic::Ordering::Acquire)
                        > 0
            }
        }
    }
}

/// Synchronous readiness side effects applied atomically inside the `ready` ->
/// `ready_invalidation` critical section before releasing the lock.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ProbeSideEffects {
    pub(super) has_helper: bool,
    pub(super) probed_a_launch: bool,
    pub(super) preflight_blocked: bool,
    pub(super) input_monitoring: Option<bool>,
    pub(super) grants_missing: Option<bool>,
}

/// Maps a completed probe state to its `grants_missing` update (`None` preserves existing state).
pub(super) fn grants_missing_for_readiness(
    state: &goat2_contracts::ComputerUseReadiness,
    has_helper: bool,
) -> Option<bool> {
    use goat2_contracts::ComputerUseReadiness as R;
    match state {
        R::Ready => Some(false),
        R::PermissionMissing if has_helper => Some(true),
        _ => None,
    }
}

/// Returns `Some(true)` when a fenced `Ready` result can confirm stop-fence recovery
/// (`ComputerUseReadiness::Ready`), `Some(false)` when a fenced helper `PermissionMissing`
/// mapped to `Ready` must fail closed without returning `Ready`, and `None` otherwise.
pub(super) fn should_confirm_recovery_for_ready(
    committed: &AppReadiness,
    state: &goat2_contracts::ComputerUseReadiness,
    fenced: bool,
) -> Option<bool> {
    if *committed != AppReadiness::Ready || !fenced {
        return None;
    }
    Some(*state == goat2_contracts::ComputerUseReadiness::Ready)
}

/// Orders the independent driver probe (`sampled_at`) and platform preflight (`preflight_seq`)
/// observations against the stored watermarks:
/// - `Ready` requires BOTH observations to be at least as fresh (`sampled_at >= latest_driver_at`
///   and `preflight_seq > latest_preflight_seq`).
/// - A blocking platform preflight (`preflight_blocked`) wins whenever its `preflight_seq` is
///   strictly newer, even if its driver probe started earlier than `latest_driver_at`.
/// - A driver-side `NotReady` wins when its `sampled_at` is newer (or equal with newer preflight).
pub(super) fn is_sample_superseded(
    inv: &ReadinessInvalidation,
    sampled_at: std::time::Instant,
    preflight_seq: u64,
    ready: &AppReadiness,
    preflight_blocked: bool,
) -> bool {
    let driver_older = inv.latest_driver_at.is_some_and(|d| sampled_at < d);
    let driver_newer = inv.latest_driver_at.is_none_or(|d| sampled_at > d);
    let preflight_older_or_eq = inv.latest_preflight_seq.is_some_and(|p| preflight_seq <= p);
    let preflight_newer = inv.latest_preflight_seq.is_none_or(|p| preflight_seq > p);
    match ready {
        AppReadiness::Ready => driver_older || preflight_older_or_eq,
        AppReadiness::NotReady { .. } if preflight_blocked => !preflight_newer,
        AppReadiness::NotReady { .. } => !driver_newer && (driver_older || !preflight_newer),
    }
}

pub(super) fn record_sample_watermarks(
    inv: &mut ReadinessInvalidation,
    sampled_at: std::time::Instant,
    preflight_seq: u64,
) {
    inv.latest_driver_at = Some(
        inv.latest_driver_at
            .map_or(sampled_at, |d| d.max(sampled_at)),
    );
    inv.latest_preflight_seq = Some(
        inv.latest_preflight_seq
            .map_or(preflight_seq, |p| p.max(preflight_seq)),
    );
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ProbeSampleCommit {
    /// Sample won ordering and invalidation checks; synchronous side effects were already applied
    /// atomically under the readiness lock.
    Accepted {
        ready: AppReadiness,
        commit_seq: u64,
        publish_activity: bool,
        fenced: bool,
    },
    /// Sample started before an explicit invalidation or an invalidation happened while it ran.
    PreInvalidation,
    /// `Ready` sample already exceeded `READY_FOR` before commit; must not authorize or mutate state.
    Expired,
    /// A newer completed probe already updated readiness; carries the newer cached state if any.
    Superseded(Option<AppReadiness>),
}

impl CuaAppEngine {
    pub(super) fn cached_readiness(&self) -> Option<AppReadiness> {
        let cached = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        let ready = cached
            .as_ref()
            .filter(|(at, _)| at.elapsed() < READY_FOR)
            .map(|(_, r)| r.clone())?;
        if ready == AppReadiness::Ready && self.is_stop_fenced() {
            return None;
        }
        Some(ready)
    }

    pub(super) fn readiness_epoch(&self) -> u64 {
        self.ready_invalidation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .epoch
    }

    /// Records a newer blocking platform preflight observed while the driver check was still
    /// pending so older healthy preflights cannot commit `Ready` or clear a stop fence, and
    /// subsequent pending `Peek`s cannot return previously verified `Ready`.
    pub(super) fn record_blocking_pending_preflight(
        &self,
        preflight_seq: u64,
        blocking_code: Option<&'static str>,
    ) {
        #[cfg(target_os = "linux")]
        let mut session = self.linux_session.lock().unwrap_or_else(|e| e.into_inner());
        let mut cached = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        let mut inv = self
            .ready_invalidation
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if inv
            .latest_preflight_seq
            .is_some_and(|prev| preflight_seq <= prev)
        {
            return;
        }
        inv.latest_preflight_seq = Some(preflight_seq);
        inv.commit_seq = inv.commit_seq.saturating_add(1);
        *cached = None;
        #[cfg(target_os = "linux")]
        if let Some(code) = blocking_code
            && crate::cua::permissions::is_linux_blocking_code(code)
        {
            *session = super::linux_session::LinuxSession::Blocked(code);
            inv.epoch = inv.epoch.saturating_add(1);
            inv.at = Some(std::time::Instant::now());
            self.restart_driver
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = blocking_code;
    }

    /// Applies synchronous grant and escape-tap updates while holding `ready` ->
    /// `ready_invalidation` so concurrent readers never observe cached `Ready` before
    /// `grants_missing` is updated and older samples cannot overwrite newer grant state.
    /// Returns true if the caller should call `publish_activity()` after dropping the locks.
    pub(super) fn apply_probe_side_effects_locked(
        &self,
        fx: ProbeSideEffects,
        cached: &mut Option<(std::time::Instant, AppReadiness)>,
        inv: &mut ReadinessInvalidation,
    ) -> bool {
        use std::sync::atomic::Ordering;
        if let Some(missing) = fx.grants_missing {
            self.grants_missing.store(missing, Ordering::SeqCst);
        }
        let mut publish = false;
        let arm_restart = |cached: &mut Option<(std::time::Instant, AppReadiness)>,
                           inv: &mut ReadinessInvalidation| {
            self.restart_driver.store(true, Ordering::SeqCst);
            *cached = None;
            inv.epoch = inv.epoch.saturating_add(1);
            inv.commit_seq = inv.commit_seq.saturating_add(1);
            inv.at = Some(std::time::Instant::now());
        };
        if fx.has_helper {
            if let Some(granted) = fx.input_monitoring {
                self.helper_escape_tap.set_helper_mode(true);
                let prev = self
                    .helper_escape_tap
                    .permission
                    .swap(granted, Ordering::SeqCst);
                if !granted {
                    let _epoch = self.helper_escape_tap.epoch();
                    self.escape_tap_available.store(false, Ordering::SeqCst);
                    publish = true;
                } else if !prev && !self.escape_tap_available.load(Ordering::SeqCst) {
                    arm_restart(cached, inv);
                }
            }
        } else if fx.probed_a_launch || !self.helper_escape_tap.helper_mode() {
            self.helper_escape_tap.set_helper_mode(false);
            let available = Self::host_escape_tap_available();
            let prev = self.escape_tap_available.swap(available, Ordering::SeqCst);
            if !prev && available {
                arm_restart(cached, inv);
            }
            publish = true;
        }
        publish
    }
}

#[cfg(test)]
#[tokio::test]
async fn confirm_driver_recovery_rejects_expired_or_interleaved_inner_commits() {
    use super::app_engine::availability_snapshot_tests::NoopDesk;
    use ProbeSampleCommit as C;
    use ProbeSideEffects as Fx;
    use std::time::Instant;
    let nr = AppReadiness::NotReady {
        code: "computer_use_permission_missing",
        next_step: "x",
    };
    let ok = AppReadiness::Ready;
    let e = Arc::new(CuaAppEngine::new(None, None, Arc::new(NoopDesk)));
    e.record_unconfirmed_stop().await;
    let (ep, t1) = (e.readiness_epoch(), Instant::now());
    let put = |t, seq, r| e.commit_probe_sample(t, seq, ep, r, true, Fx::default());
    let C::Accepted { commit_seq: s1, .. } = put(t1, 1, ok.clone()) else {
        panic!()
    };
    assert!(e.ready.lock().unwrap().is_none() && e.cached_readiness().is_none());
    assert_eq!(put(t1, 0, ok.clone()), C::Superseded(None));
    let exp = Instant::now()
        .checked_sub(READY_FOR + Duration::from_secs(1))
        .unwrap();
    assert!(!e.confirm_driver_recovery_if_commit(s1, exp).await && e.is_stop_fenced());
    let hold = e.inner.lock().await;
    let rec = e.confirm_driver_recovery_if_commit(s1, t1);
    tokio::pin!(rec);
    tokio::select! { biased; _ = &mut rec => panic!(), _ = std::future::ready(()) => {} }
    let _ = put(Instant::now(), 2, nr.clone());
    drop(hold);
    assert!(!rec.await && e.is_stop_fenced());
    assert_eq!(e.cached_readiness(), Some(nr.clone()));
    let t2 = Instant::now();
    let C::Accepted { commit_seq: s2, .. } = put(t2, 3, ok.clone()) else {
        panic!()
    };
    assert!(e.confirm_driver_recovery_if_commit(s2, t2).await && !e.is_stop_fenced());
    // Fenced helper PermissionMissing maps to Ready but must fail closed without recovery or Ready.
    use goat2_contracts::ComputerUseReadiness as R;
    assert_eq!(
        should_confirm_recovery_for_ready(&ok, &R::PermissionMissing, true),
        Some(false)
    );
    assert_eq!(
        should_confirm_recovery_for_ready(&ok, &R::Ready, true),
        Some(true)
    );
    assert_eq!(
        should_confirm_recovery_for_ready(&ok, &R::PermissionMissing, false),
        None
    );
    // Concurrent fence installation while a reader/committer is blocked on `ready` never returns or caches Ready.
    let reader = {
        let mut g = e.ready.lock().unwrap();
        *g = Some((Instant::now(), ok.clone()));
        let hit = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (e_r, h_r) = (Arc::clone(&e), Arc::clone(&hit));
        let reader = std::thread::spawn(move || {
            h_r.store(true, std::sync::atomic::Ordering::SeqCst);
            e_r.cached_readiness()
        });
        while !hit.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
        e.unconfirmed_stop_fenced
            .store(true, std::sync::atomic::Ordering::SeqCst);
        reader
    };
    assert!(reader.join().unwrap().is_none());
    // Pending blocking preflight (seq=20) clears verified Ready, blocks older healthy Full (seq=10),
    // and invalidates pending stop-fence recovery, while stale pending blocker (seq=15) never clobbers newer Ready (seq=30).
    let ep_p = CuaAppEngine::new(None, None, Arc::new(NoopDesk));
    ep_p.record_unconfirmed_stop().await;
    let (e_p, p_t1) = (ep_p.readiness_epoch(), Instant::now());
    let C::Accepted {
        commit_seq: ps1, ..
    } = ep_p.commit_probe_sample(p_t1, 5, e_p, ok.clone(), true, Fx::default())
    else {
        panic!()
    };
    *ep_p.ready.lock().unwrap() = Some((p_t1, ok.clone()));
    ep_p.record_blocking_pending_preflight(20, Some("windows_secure_desktop"));
    assert!(ep_p.cached_readiness().is_none() && !ep_p.has_verified_ready(e_p));
    assert_eq!(
        ep_p.commit_probe_sample(Instant::now(), 10, e_p, ok.clone(), true, Fx::default()),
        C::Superseded(None)
    );
    assert!(!ep_p.confirm_driver_recovery_if_commit(ps1, p_t1).await && ep_p.is_stop_fenced());
    let p_t2 = Instant::now();
    let C::Accepted {
        commit_seq: ps2, ..
    } = ep_p.commit_probe_sample(p_t2, 30, e_p, ok.clone(), true, Fx::default())
    else {
        panic!()
    };
    assert!(ep_p.confirm_driver_recovery_if_commit(ps2, p_t2).await && !ep_p.is_stop_fenced());
    let p_t3 = Instant::now();
    let e_p2 = ep_p.readiness_epoch();
    assert!(matches!(
        ep_p.commit_probe_sample(p_t3, 35, e_p2, ok.clone(), true, Fx::default()),
        C::Accepted { .. }
    ));
    ep_p.record_blocking_pending_preflight(15, Some("windows_secure_desktop"));
    assert_eq!(ep_p.cached_readiness(), Some(ok));
}
