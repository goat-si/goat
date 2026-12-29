//! Driver launch resolution, settings, secure input, the overlay show commands and the cursor badge.

use super::*;
use std::sync::PoisonError;

/// What a capture saw of the hard-stop signals before its driver call (`capture_stop_mark`).
pub(super) struct CaptureStopMark {
    emergency_stops: u64,
    hard_stop_epoch: u64,
    /// The settings watch, marked seen at the mark: `has_changed` reports any later change.
    settings: Option<tokio::sync::watch::Receiver<goat2_contracts::HostSettings>>,
}

impl CuaAppEngine {
    /// Resolves the current launch target: for a real host (`data_dir.is_some()`), re-runs
    /// signature/driver/protocol verification on every use so user-writable helper bundles can
    /// never be swapped or go stale after host boot.
    pub(super) async fn resolve_launch(&self, busy: bool) -> Option<DriverLaunch> {
        self.resolve_launch_with_diagnostic(busy).await.0
    }

    /// Resolves the current launch target and any diagnostic reason explaining why resolution
    /// failed.
    pub(super) async fn resolve_launch_with_diagnostic(
        &self,
        busy: bool,
    ) -> (Option<DriverLaunch>, Option<String>) {
        if let Some(data_dir) = &self.data_dir {
            DriverLaunch::resolve_for_host(data_dir, data_dir.join("cua"), busy).await
        } else {
            (self.boot_launch(), None)
        }
    }

    /// Why this engine's host has no driver (#4147): the typed cause for a real host (it has a
    /// data dir), [crate::cua::driver_setup::DriverMissingCause::Unknown] for a test engine.
    pub(crate) fn driver_missing_cause(&self) -> crate::cua::driver_setup::DriverMissingCause {
        crate::cua::driver_setup::DriverMissingCause::for_this_host(self.data_dir.is_some())
    }

    /// Formats the `computer_use_driver_missing` error for the host at `host_exe` with its typed
    /// cause (#4147): a macOS host outside the GOAT 2 app, a packaged Windows build with an
    /// incomplete bundle, a Linux or unpackaged host that can run the verified installer, ... Each
    /// cause has its own message and a next step that works for that install; nothing is sent.
    pub(crate) fn missing_driver_error(
        host_exe: Option<&std::path::Path>,
        diagnostic_reason: Option<&str>,
        has_data_dir: bool,
    ) -> AppError {
        use crate::cua::driver_setup::{DRIVER_MISSING_CODE, DriverMissingCause};
        let cause = if has_data_dir {
            DriverMissingCause::classify(host_exe, crate::cua::provision::TargetPlatform::current())
        } else {
            DriverMissingCause::Unknown
        };
        if let Some(reason) = diagnostic_reason.map(str::trim).filter(|s| !s.is_empty()) {
            tracing::warn!(
                target: "goat2_host::cua::engine",
                cause = cause.as_str(),
                diagnostic_reason = reason,
                "computer use driver resolution failed"
            );
        }
        not_sent(DRIVER_MISSING_CODE, cause.message(), cause.next_step())
    }

    /// Resolves the probe launch target dynamically for real hosts.
    pub(super) async fn resolve_probe(&self) -> (Option<DriverLaunch>, Option<String>) {
        if let Some(data_dir) = &self.data_dir {
            crate::cua::status::resolve_launch_for(data_dir, crate::cua::driver::is_helper_busy())
                .await
        } else {
            (self.boot_probe(), None)
        }
    }

    /// Attach the host's live settings watch so toggling `computerUseEnabled` or cursor settings
    /// takes effect immediately, shutting down any running driver when disabled and pushing updated
    /// cursor settings to an active driver.
    pub fn attach_settings(
        self: &Arc<Self>,
        rx: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    ) {
        {
            let initial = rx.borrow().clone();
            self.set_strict_input_guards(initial.cua_strict_input_guards);
            self.cursor_config
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .apply_host_settings(&initial);
        }
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = Some(rx.clone());
        let weak = Arc::downgrade(self);
        let mut watch_rx = rx;
        tokio::spawn(async move {
            let mut was_enabled = watch_rx.borrow().computer_use_enabled;
            if !was_enabled && let Some(engine) = weak.upgrade() {
                engine.stop_for_disabled().await;
            }
            while watch_rx.changed().await.is_ok() {
                let next = watch_rx.borrow_and_update().clone();
                let now_enabled = next.computer_use_enabled;
                let Some(engine) = weak.upgrade() else {
                    break;
                };
                engine.set_strict_input_guards(next.cua_strict_input_guards);
                let cursor_changed = {
                    let mut cfg = engine
                        .cursor_config
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    let before = cfg.clone();
                    cfg.apply_host_settings(&next);
                    *cfg != before
                };
                if was_enabled && !now_enabled {
                    engine.stop_for_disabled().await;
                } else if !was_enabled && now_enabled {
                    *engine.ready.lock().unwrap_or_else(PoisonError::into_inner) = None;
                }
                if was_enabled != now_enabled {
                    engine.publish_activity();
                    engine.live_frames_signal.bump();
                }
                if now_enabled && cursor_changed {
                    engine.sync_overlay_settings();
                    let _ = engine.sync_cursor_if_running().await;
                }
                was_enabled = now_enabled;
            }
        });
    }

    /// Current host-owned cursor configuration (with host-pinned theme and motion).
    pub fn cursor_config(&self) -> HostCursorConfig {
        let mut cfg = self
            .cursor_config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(rx) = self
            .settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            cfg.apply_host_settings(&rx.borrow());
        }
        if let Some(phases) = self.cursor_phases() {
            cfg.agent_cursor_enabled = phases.native_overlay_enabled();
        }
        cfg
    }

    /// Updates the agent-requested cursor visibility within the host's `showAgentCursor` ceiling.
    /// Agents can never override the host-pinned cursor theme or motion policy.
    pub async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        let resolved = self
            .cursor_phases()
            .map_or(enabled, |phases| phases.native_overlay_enabled());
        {
            let mut cfg = self
                .cursor_config
                .write()
                .unwrap_or_else(|e| e.into_inner());
            cfg.agent_cursor_enabled = resolved;
        }
        self.sync_overlay_settings();
        let synced = self.sync_cursor_if_running().await;
        synced && self.cursor_config().effective_enabled()
    }

    /// Updates the cross-OS helper/driver-reported secure-input signal (essential on Windows/Linux
    /// where macOS `IsSecureEventInputEnabled()` is unavailable, and additive on macOS).
    pub fn set_helper_secure_input_active(&self, active: bool) {
        let prev = self
            .driver_secure_input_active
            .swap(active, std::sync::atomic::Ordering::SeqCst);
        if active && !prev {
            self.secure_input_rises
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        if prev != active {
            if active {
                self.suppress_overlay_for_privacy("secure_input");
            }
            self.live_frames_signal.bump();
        }
    }

    pub(super) fn is_secure_input_active(&self) -> bool {
        #[cfg(test)]
        if self
            .secure_input_override
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return true;
        }
        self.driver_secure_input_active
            .load(std::sync::atomic::Ordering::Acquire)
            || secure_input_active()
    }

    pub(super) fn effective_secure_input_owner_pid(&self) -> Option<u32> {
        #[cfg(test)]
        {
            let override_pid = self
                .secure_input_pid_override
                .load(std::sync::atomic::Ordering::Acquire);
            if override_pid != 0 {
                return Some(override_pid);
            }
            if self
                .secure_input_override
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return None;
            }
        }
        if self
            .driver_secure_input_active
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return None;
        }
        super::errors_redaction::secure_input_owner_pid()
    }

    /// The secure input check as a shareable probe for drop guards that outlive this borrow.
    pub(super) fn secure_input_probe(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let driver_flag = self.driver_secure_input_active.clone();
        #[cfg(test)]
        {
            let flag = self.secure_input_override.clone();
            Arc::new(move || {
                flag.load(std::sync::atomic::Ordering::Acquire)
                    || driver_flag.load(std::sync::atomic::Ordering::Acquire)
                    || secure_input_active()
            })
        }
        #[cfg(not(test))]
        {
            Arc::new(move || {
                driver_flag.load(std::sync::atomic::Ordering::Acquire) || secure_input_active()
            })
        }
    }

    pub(super) fn start_secure_watch(&self) -> SecureWatch {
        let driver_flag = self.driver_secure_input_active.clone();
        let rises = Some(self.secure_input_rises.clone());
        #[cfg(test)]
        {
            let flag = self.secure_input_override.clone();
            SecureWatch::start_latched(
                move || {
                    flag.load(std::sync::atomic::Ordering::Acquire)
                        || driver_flag.load(std::sync::atomic::Ordering::Acquire)
                        || secure_input_active()
                },
                rises,
            )
        }
        #[cfg(not(test))]
        {
            #[cfg(target_os = "macos")]
            {
                SecureWatch::start_latched(
                    move || {
                        driver_flag.load(std::sync::atomic::Ordering::Acquire)
                            || secure_input_active()
                    },
                    rises,
                )
            }
            #[cfg(not(target_os = "macos"))]
            {
                // On Linux and Windows `secure_input_active()` is always false and driver
                // secure-input transitions increment `secure_input_rises` atomically, so no
                // 200 Hz polling OS thread is needed.
                let initial = driver_flag.load(std::sync::atomic::Ordering::Acquire);
                SecureWatch::start_latched_passive(initial, rises)
            }
        }
    }

    /// Builds the native overlay `show` command JSON when either `showAgentCursor` (with agent
    /// toggle enabled) or `cursorWindowBorder` is on and no overlay suppression applies.
    #[allow(dead_code)]
    pub(super) fn build_overlay_show_command(
        &self,
        window_id: u64,
        pid: u64,
        app: &str,
        phase: &'static str,
        tool: Option<&str>,
    ) -> Option<Value> {
        self.build_overlay_show_command_with_point(window_id, pid, app, phase, tool, None, None)
    }

    // discipline-allow: suppression-reason moved unchanged from cua/engine.rs
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_overlay_show_command_with_point(
        &self,
        window_id: u64,
        pid: u64,
        app: &str,
        phase: &'static str,
        tool: Option<&str>,
        point: Option<AgentCursorPoint>,
        cursor_label: Option<&str>,
    ) -> Option<Value> {
        if self.current_overlay_suppression().is_some() {
            return None;
        }
        let cursor_cfg = self.cursor_config();
        let binding = OverlayTargetBinding {
            window_id,
            pid,
            app: app.to_owned(),
            cursor_label: cursor_label
                .map(str::to_owned)
                .unwrap_or_else(|| overlay_app_label(app)),
        };
        let phase_enum = match phase {
            "moving" => AgentCursorPhase::Moving,
            "acting" => AgentCursorPhase::Acting,
            "thinking" => AgentCursorPhase::Thinking,
            "resting" => AgentCursorPhase::Resting,
            "yielded" => AgentCursorPhase::Yielded,
            "hidden" => AgentCursorPhase::Hidden,
            _ => AgentCursorPhase::Resting,
        };
        build_show_command(
            &binding,
            None,
            &phase_enum,
            point,
            None,
            tool,
            &cursor_cfg,
            cursor_cfg.agent_cursor_enabled,
            false,
            false,
        )
    }

    /// Shows (or hides when both `showAgentCursor` and `cursorWindowBorder` are disabled) the
    /// native cursor + window border on the helper's fd 3 overlay channel for `window_id` / `pid`.
    #[allow(dead_code)]
    pub(super) fn show_overlay_for(
        &self,
        driver: &CuaDriver,
        window_id: u64,
        pid: u64,
        app: &str,
        phase: &'static str,
        tool: Option<&str>,
    ) {
        self.show_overlay_for_with_point(
            driver, None, None, window_id, pid, app, phase, tool, None, None,
        );
    }

    // discipline-allow: suppression-reason moved unchanged from cua/engine.rs
    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_overlay_for_with_point(
        &self,
        driver: &CuaDriver,
        thread_id: Option<&ThreadId>,
        run_id: Option<&str>,
        window_id: u64,
        pid: u64,
        app: &str,
        phase: &'static str,
        tool: Option<&str>,
        point: Option<AgentCursorPoint>,
        cursor_label: Option<&str>,
    ) {
        let binding = OverlayTargetBinding {
            window_id,
            pid,
            app: app.to_owned(),
            cursor_label: cursor_label
                .map(str::to_owned)
                .unwrap_or_else(|| overlay_app_label(app)),
        };
        let phase_enum = match phase {
            "moving" => AgentCursorPhase::Moving,
            "acting" => AgentCursorPhase::Acting,
            "thinking" => AgentCursorPhase::Thinking,
            "resting" => AgentCursorPhase::Resting,
            "yielded" => AgentCursorPhase::Yielded,
            "hidden" => AgentCursorPhase::Hidden,
            _ => AgentCursorPhase::Resting,
        };
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(sup) = self.current_overlay_suppression() {
            match sup {
                OverlaySuppression::EmergencyStopped => {
                    driver.send_overlay(json!({"op": "hide"}));
                }
                other => {
                    driver.send_overlay(json!({"op": "hide", "reason": other.hide_reason()}));
                }
            }
            return;
        }
        let cursor_cfg = self.cursor_config();
        let cmd = bridge.show_direct(
            thread_id,
            run_id,
            binding,
            phase_enum,
            point,
            tool,
            &cursor_cfg,
        );
        if let Some(cmd) = cmd {
            driver.send_overlay(cmd);
        } else if !bridge.is_capturing() && !bridge.has_scoped_active() {
            driver.send_overlay(json!({"op": "hide", "reason": "idle", "overlayOnly": true}));
        }
    }

    /// Clears the bridge's active overlay and hides the helper panel for a privacy refusal
    /// (excluded app, secure input) so no later redraw resurrects it from stale state.
    pub(super) fn suppress_overlay_for_privacy(&self, reason: &str) {
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        bridge.clear_active_for_suppression();
        hide_active_overlay_with_reason(&self.active_kill, reason);
    }

    /// Why a settled, privacy-allowed capture must still not restore the overlay: a live
    /// suppression, or a pause/stop that came and went while the capture ran.
    pub(super) fn capture_restore_blocker(&self, safety_generation: u64) -> Option<&'static str> {
        if let Some(sup) = self.current_overlay_suppression() {
            return Some(sup.hide_reason());
        }
        if self.pause().safety_generation() != safety_generation {
            return Some("human_input");
        }
        None
    }

    /// Taken before a capture's driver call; `capture_stop_refusal` compares against it.
    pub(super) fn capture_stop_mark(&self) -> CaptureStopMark {
        let settings = self
            .settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|rx| {
                let mut seen = rx.clone();
                seen.borrow_and_update();
                seen
            });
        CaptureStopMark {
            emergency_stops: self.pause().emergency_stop_count(),
            hard_stop_epoch: self
                .hard_stop_epoch
                .load(std::sync::atomic::Ordering::SeqCst),
            settings,
        }
    }

    /// A hard stop signalled after the capture began: the frame may show what the person did
    /// after it, so the capture is refused (overlay hide reason, error) instead of returned.
    /// A stop, lock or turn-off reversed before the frame came back counts too. The settings
    /// watch keeps only its newest value, so any settings change during the capture is treated
    /// as a possible turn-off. Ordinary person input is not a hard stop; the window-yield board
    /// handles it.
    pub(super) fn capture_stop_refusal(
        &self,
        mark: &CaptureStopMark,
    ) -> Option<(&'static str, AppError)> {
        let emergency = {
            let pause = self.pause();
            pause.is_emergency_stopped() || pause.emergency_stop_count() != mark.emergency_stops
        };
        let reversed = self
            .hard_stop_epoch
            .load(std::sync::atomic::Ordering::SeqCst)
            != mark.hard_stop_epoch
            || mark
                .settings
                .as_ref()
                .is_some_and(|rx| rx.has_changed().unwrap_or(true));
        if emergency {
            Some(("ended", Self::emergency_stopped_error()))
        } else if self.is_session_locked() {
            Some(("screen_locked", Self::screen_locked_error()))
        } else if !self.is_enabled() {
            Some(("ended", Self::disabled_error()))
        } else if self.is_stop_fenced() {
            Some(("ended", Self::driver_stop_unconfirmed_error()))
        } else if reversed {
            Some((
                "ended",
                not_sent(
                    "user_intervened",
                    "The screen was locked or computer use settings changed while the screenshot was taken; it was dropped.",
                    "Observe the window again.",
                ),
            ))
        } else {
            None
        }
    }

    /// Updates multi-bot and waiting-for-user badge inputs and syncs to an active driver.
    pub async fn update_cursor_badge(&self, active_bots: usize, waiting_for_user: bool) {
        let changed = self.set_cursor_badge_fields(active_bots, waiting_for_user);
        if changed {
            self.sync_overlay_settings();
            let _ = self.sync_cursor_if_running().await;
        }
    }

    pub(super) fn set_cursor_badge_fields(
        &self,
        active_bots: usize,
        waiting_for_user: bool,
    ) -> bool {
        let mut cfg = self
            .cursor_config
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let normalized_bots = active_bots.max(1);
        if cfg.active_bots == normalized_bots && cfg.waiting_for_user == waiting_for_user {
            return false;
        }
        cfg.active_bots = normalized_bots;
        cfg.waiting_for_user = waiting_for_user;
        true
    }

    /// Recomputes live badge inputs from active leases, pending approvals, and human-input pause,
    /// and pushes an update to the currently running driver if the effective config changed.
    pub(super) async fn refresh_cursor_badge_locked(
        &self,
        inner: &mut Inner,
        deadline: tokio::time::Instant,
    ) {
        let active_bots = inner.leases.active_thread_count(now_ms()).max(1);
        let waiting_for_user = self.pause().is_paused() || !inner.pending_approvals.is_empty();
        if !self.set_cursor_badge_fields(active_bots, waiting_for_user) {
            return;
        }
        let desired = self.cursor_config();
        let key = (inner.generation, desired.clone());
        if inner.cursor_synced.as_ref() == Some(&key) {
            return;
        }
        if inner.unconfirmed_stop_fence
            || self
                .capture_cancel_dirty
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        if let Some(driver) = inner.driver.as_ref() {
            let session = host_cursor_session_for_generation(inner.generation);
            let sync_deadline = deadline.min(tokio::time::Instant::now() + Duration::from_secs(3));
            let outcome = sync_driver_cursor_for(
                driver,
                &driver_cursor_config(driver, &desired),
                &session,
                sync_deadline,
            )
            .await;
            if outcome.transport_lost {
                self.handle_driver_drop_locked(inner).await;
            } else if outcome.session_dead {
                let dead_env = json!({
                    "result": {
                        "isError": true,
                        "structuredContent": {"code": "session_ended"}
                    }
                });
                let _ = self
                    .recover_dead_session_locked(inner, &dead_env, None, sync_deadline)
                    .await;
            } else {
                self.sync_overlay_settings();
                if outcome.settled_for_cache() {
                    inner.cursor_synced = Some(key);
                }
            }
        }
    }

    /// Pushes the latest host cursor settings to a currently running driver, if one is active.
    /// Reads `cursor_config()` under `self.inner` so concurrent callers cannot reorder stale state.
    /// Returns `true` when no driver is active or the latest config synced cleanly.
    pub(super) async fn sync_cursor_if_running(&self) -> bool {
        let Ok(mut inner) = tokio::time::timeout(Duration::from_secs(2), self.inner.lock()).await
        else {
            return false;
        };
        for _ in 0..2 {
            let desired = self.cursor_config();
            let key = (inner.generation, desired.clone());
            if inner.cursor_synced.as_ref() == Some(&key) {
                return true;
            }
            if inner.unconfirmed_stop_fence
                || self
                    .capture_cancel_dirty
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                return false;
            }
            let Some(driver) = inner.driver.as_ref() else {
                return true;
            };
            let session = host_cursor_session_for_generation(inner.generation);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            let outcome = sync_driver_cursor_for(
                driver,
                &driver_cursor_config(driver, &desired),
                &session,
                deadline,
            )
            .await;
            if outcome.transport_lost {
                self.handle_driver_drop_locked(&mut inner).await;
                return false;
            }
            if outcome.session_dead {
                let dead_env = json!({
                    "result": {
                        "isError": true,
                        "structuredContent": {"code": "session_ended"}
                    }
                });
                let recovered = self
                    .recover_dead_session_locked(&mut inner, &dead_env, None, deadline)
                    .await;
                if recovered == SessionRecoveryOutcome::RevivedOnExistingTransport {
                    continue;
                }
                return false;
            }
            if outcome.settled_for_cache() {
                inner.cursor_synced = Some(key);
            } else {
                return false;
            }
            if self.cursor_config() == desired {
                return true;
            }
        }
        inner
            .cursor_synced
            .as_ref()
            .is_some_and(|(_, cfg)| *cfg == self.cursor_config())
    }
}
