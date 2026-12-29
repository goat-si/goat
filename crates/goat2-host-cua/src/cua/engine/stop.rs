//! Disable, shutdown, emergency stop, driver drop, the stop fence and the typed refusals they answer.

use super::*;
use std::sync::PoisonError;

impl CuaAppEngine {
    /// Host shutdown, each step bounded: the live frames hub this engine built stops its capture
    /// process, the active driver and human-input monitor stop as when Computer Use is disabled
    /// (nothing is persisted), then every shared helper service of this process and the drivers
    /// it started end (#4771: they outlived an app replacement before).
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
    /// Stops any active driver, leases, approvals, overlays, live targets, and helper services
    /// immediately when Computer Use is disabled (`G2-DSK-5` 3a).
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

    /// Cancel-safe driver shutdown: durably installs `unconfirmed_stop_fence` and records
    /// `old.kill_handle()` in `inner.unconfirmed_stops` BEFORE awaiting `old.shutdown()`.
    /// If the awaiting future is cancelled/dropped mid-shutdown, the fence and handle remain
    /// durably armed so no subsequent call can clear `capture_cancel_dirty` or spawn a new
    /// driver without positive termination proof.
    ///
    /// Returns `true` ONLY when `old.shutdown()` positively confirmed exit (`Ok(true)`), no
    /// unconfirmed driver processes remain alive, and no earlier fence was already active.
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

    /// Returns true if shutdown positively confirmed exit AND no prior unconfirmed stop remains
    /// fenced or alive; returns false when shutdown timed out, cancellation failed, the child
    /// remained alive, or an earlier unconfirmed stop is still fenced.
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

    /// Immediately halts ALL active computer-use sessions and leases across every thread on this
    /// host (triggered by physical Esc or Stop all), immediately kills/aborts any active driver
    /// without waiting for `inner`, enters an explicit emergency-stopped state requiring human
    /// resume (never auto-resuming), and notifies live control-state observers.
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
            *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = None;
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

    /// Records a driver readiness drop / unexpected transport loss: evicts the dead driver,
    /// releases all active leases so nothing remains permanently stuck, retires driver reads,
    /// and invalidates the readiness cache so the next call recovers cleanly.
    pub async fn record_driver_drop(&self) {
        let mut inner = self.inner.lock().await;
        self.handle_driver_drop_locked(&mut inner).await;
    }

    pub(super) async fn handle_driver_drop_locked(&self, inner: &mut Inner) {
        self.live_control_state.revoke_all();
        self.self_ui_leases.revoke_all();
        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = None;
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

    /// Marks an unconfirmed driver stop: releases active leases, retires driver reads, clears
    /// the readiness cache, and fences follow-up mutating actions until recovery confirms a clean
    /// driver state.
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

    pub(super) fn clear_stop_fence_locked(&self, inner: &mut Inner) {
        inner.unconfirmed_stop_fence = false;
        self.unconfirmed_stop_fenced
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = None;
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

    /// Whether computer use may capture screen pixels (`HostSettings.enable_computer_screen_capture`,
    /// default true; Part 90 G-01). Read live, so a change applies to the next capture.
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

    /// True when any thread other than `current_thread` (or any thread at all when
    /// `current_thread` is `None`) currently has an in-flight computer-use call (`DF-704` Step 2
    /// drain guard).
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
