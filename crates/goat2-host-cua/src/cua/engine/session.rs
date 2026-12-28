//! Session revival after a driver drop, driver_for_thread and lease revocations.

use super::*;

impl CuaAppEngine {
    /// `DF-704` Step 1: attempts to revive a dead session label on an existing live driver
    /// transport by re-issuing `start_session` followed by cursor settings sync.
    pub(super) async fn revive_session_on_driver(
        &self,
        driver: &CuaDriver,
        session: &str,
        deadline: tokio::time::Instant,
    ) -> bool {
        let revive_deadline = (tokio::time::Instant::now() + Duration::from_secs(3)).min(deadline);
        if tokio::time::Instant::now() >= revive_deadline || driver.is_connection_lost() {
            return false;
        }
        let desired_cursor = self.cursor_config();
        let start_out =
            start_driver_cursor_session_for(driver, &desired_cursor, session, revive_deadline)
                .await;
        if !start_out.ok || start_out.transport_lost || driver.is_connection_lost() {
            return false;
        }
        let sync_out = sync_driver_cursor_for(
            driver,
            &driver_cursor_config(driver, &desired_cursor),
            session,
            revive_deadline,
        )
        .await;
        if sync_out.transport_lost || sync_out.session_dead || driver.is_connection_lost() {
            return false;
        }
        self.sync_overlay_settings();
        tracing::info!(
            target: "goat2_host::cua::engine",
            session = %session,
            "revived dead CUA driver session in-place via start_session (DF-704)"
        );
        true
    }

    /// `DF-704` Step 2: after in-place revival fails, recycles the cached driver ONLY when no
    /// other thread has an in-flight call (drain guard); otherwise defers recycle until drained.
    pub(super) async fn apply_unrevived_session_dead_locked(
        &self,
        inner: &mut Inner,
        current_thread: Option<&ThreadId>,
    ) -> SessionRecoveryOutcome {
        inner.cursor_synced = None;
        if inner
            .driver
            .as_ref()
            .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
            return SessionRecoveryOutcome::RecycledDriver;
        }
        if !self.has_other_thread_in_flight(current_thread) {
            tracing::warn!(
                target: "goat2_host::cua::engine",
                generation = inner.generation,
                "DF-704: start_session revival failed and no other thread is in flight; recycling cached driver"
            );
            self.handle_driver_drop_locked(inner).await;
            SessionRecoveryOutcome::RecycledDriver
        } else {
            tracing::warn!(
                target: "goat2_host::cua::engine",
                generation = inner.generation,
                "DF-704: start_session revival failed while another thread is in flight; deferring driver recycle until drained"
            );
            inner.session_recycle_pending = true;
            SessionRecoveryOutcome::DeferredRecycleInFlight
        }
    }

    /// `DF-704` Steps 1–4 unified dead-session recovery:
    /// - Step 3: returns `NotSessionDead` immediately for any non-dead code (strictly excluding
    ///   protocol errors `session_required` / `transport_lease_required` and `session_revoked`).
    /// - Step 1: re-issues `start_session` on the existing transport with `goat-host-<generation>`.
    /// - Step 2: only recycles the cached driver if revival fails AND no other thread is in flight.
    pub(super) async fn recover_dead_session_locked(
        &self,
        inner: &mut Inner,
        envelope: &Value,
        current_thread: Option<&ThreadId>,
        deadline: tokio::time::Instant,
    ) -> SessionRecoveryOutcome {
        if !is_session_dead_envelope(envelope) {
            return SessionRecoveryOutcome::NotSessionDead;
        }
        if is_driver_connection_lost(envelope)
            || inner.driver.is_none()
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
            return SessionRecoveryOutcome::RecycledDriver;
        }
        inner.cursor_synced = None;
        let session = host_cursor_session_for_generation(inner.generation);
        let desired_cursor = self.cursor_config();
        let revived = {
            let Some(driver) = inner.driver.as_ref() else {
                self.handle_driver_drop_locked(inner).await;
                return SessionRecoveryOutcome::RecycledDriver;
            };
            self.revive_session_on_driver(driver, &session, deadline)
                .await
        };
        if revived {
            inner.session_recycle_pending = false;
            inner.cursor_synced = Some((inner.generation, desired_cursor));
            return SessionRecoveryOutcome::RevivedOnExistingTransport;
        }
        self.apply_unrevived_session_dead_locked(inner, current_thread)
            .await
    }

    /// The running driver, restarted when the apps it must admit changed or when `timeout_suspect`
    /// / deferred `DF-704` dead-session recycle is armed. Passes `current_thread` so recycle
    /// honors the per-thread drain guard.
    pub(super) async fn driver_for_thread<'a>(
        &self,
        inner: &'a mut Inner,
        admit_app: Option<&str>,
        current_thread: Option<&ThreadId>,
        deadline: tokio::time::Instant,
    ) -> Result<&'a CuaDriver, AppError> {
        if inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops() {
            return Err(Self::driver_stop_unconfirmed_error());
        }
        if let Some(until) = inner.crash_loop_cooldown_until {
            if tokio::time::Instant::now() < until {
                return Err(Self::crash_loop_error());
            }
            inner.crash_loop_cooldown_until = None;
            inner.zero_rt_consecutive_crashes = 0;
        }
        let mut wanted = inner.admitted.clone();
        if let Some(app) = admit_app {
            wanted.insert(app.to_owned());
        }
        let desired_cursor = self.cursor_config();
        let capture_dirty = self
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire);
        let recycling_suspect = inner.timeout_suspect
            || (inner.session_recycle_pending && !self.has_other_thread_in_flight(current_thread));
        if wanted != inner.admitted
            && !capture_dirty
            && !recycling_suspect
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
            && driver.supports_manifest_hot_reload()
        {
            let apps: Vec<AdmittedApp> = wanted.iter().cloned().map(admitted_app_from_id).collect();
            let mcp_flags = self.mcp_flags();
            let manifest = driver.capability_manifest(&apps, mcp_flags.read_only).await;
            match driver.reload_capability_manifest(&manifest) {
                Ok(reloaded) => {
                    tracing::info!(
                        target: "goat2_host::cua::engine",
                        generation = inner.generation,
                        reloaded,
                        admitted_apps = wanted.len(),
                        "hot-reloaded capability manifest in place without driver restart"
                    );
                    inner.admitted = wanted.clone();
                    inner.last_apps_list = None;
                }
                Err(err) => {
                    tracing::warn!(
                        target: "goat2_host::cua::engine",
                        generation = inner.generation,
                        "capability manifest hot-reload failed ({err}); falling back to reconfigure restart"
                    );
                }
            }
        }
        if inner
            .driver
            .as_ref()
            .is_some_and(|driver| !driver.is_connection_lost())
            && !capture_dirty
            && !recycling_suspect
            && wanted == inner.admitted
        {
            let sync_key = (inner.generation, desired_cursor.clone());
            if inner.cursor_synced.as_ref() != Some(&sync_key) {
                let Some(d) = inner.driver.as_ref() else {
                    return Err(Self::driver_unavailable_error());
                };
                let session = host_cursor_session_for_generation(inner.generation);
                let sync_deadline =
                    (tokio::time::Instant::now() + Duration::from_secs(3)).min(deadline);
                let out = sync_driver_cursor_for(
                    d,
                    &driver_cursor_config(d, &desired_cursor),
                    &session,
                    sync_deadline,
                )
                .await;
                if out.transport_lost
                    || inner
                        .driver
                        .as_ref()
                        .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                    if inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops() {
                        return Err(Self::driver_stop_unconfirmed_error());
                    }
                    if let Some(until) = inner.crash_loop_cooldown_until
                        && tokio::time::Instant::now() < until
                    {
                        return Err(Self::crash_loop_error());
                    }
                } else if out.session_dead {
                    let dead_env = json!({
                        "result": {
                            "isError": true,
                            "structuredContent": {"code": "session_ended"}
                        }
                    });
                    match self
                        .recover_dead_session_locked(inner, &dead_env, current_thread, deadline)
                        .await
                    {
                        SessionRecoveryOutcome::RevivedOnExistingTransport
                        | SessionRecoveryOutcome::DeferredRecycleInFlight => {
                            if inner.driver.is_some() {
                                return inner
                                    .driver
                                    .as_ref()
                                    .ok_or_else(Self::driver_unavailable_error);
                            }
                        }
                        SessionRecoveryOutcome::RecycledDriver
                        | SessionRecoveryOutcome::NotSessionDead => {
                            if inner.unconfirmed_stop_fence
                                || inner.retain_alive_unconfirmed_stops()
                            {
                                return Err(Self::driver_stop_unconfirmed_error());
                            }
                            if let Some(until) = inner.crash_loop_cooldown_until
                                && tokio::time::Instant::now() < until
                            {
                                return Err(Self::crash_loop_error());
                            }
                        }
                    }
                } else {
                    self.sync_overlay_settings();
                    if out.settled_for_cache() {
                        inner.cursor_synced = Some(sync_key);
                    }
                    return inner
                        .driver
                        .as_ref()
                        .ok_or_else(Self::driver_unavailable_error);
                }
            } else {
                return inner
                    .driver
                    .as_ref()
                    .ok_or_else(Self::driver_unavailable_error);
            }
        }
        let late = || {
            let phase = self.startup_phase.get();
            tracing::warn!(
                target: "goat2_host::cua::engine",
                startup_phase = phase.as_str(),
                "computer use driver startup timed out"
            );
            Self::startup_timeout_error(phase)
        };
        let was_timeout_suspect = inner.timeout_suspect;
        // Classify the restart and decide admission before the running driver is touched, so a
        // refused attempt never kills a healthy driver.
        let restart = match inner.driver.as_ref() {
            Some(old)
                if old.is_connection_lost()
                    || capture_dirty
                    || inner.timeout_suspect
                    || inner.session_recycle_pending =>
            {
                DriverRestartReason::Recover
            }
            // Healthy and still connected: only a wider manifest brings a running driver here.
            Some(_) => DriverRestartReason::Reconfigure,
            None if inner.reconfigure_restart_pending
                && !inner.timeout_suspect
                && !inner.session_recycle_pending =>
            {
                DriverRestartReason::Reconfigure
            }
            None => DriverRestartReason::Start,
        };
        inner.reconfigure_restart_pending = false;
        let cap_admits = !restart.charges_respawn_cap() || self.respawn_cap_admits(inner);
        tracing::info!(
            target: "goat2_host::cua::engine",
            generation = inner.generation,
            restart = ?restart,
            cap_admits,
            "starting computer use driver"
        );
        if let Some(old) = inner.driver.take() {
            inner.secret_fill_host_key = None;
            // Only a faulty driver can be refused by the cap (a healthy one is reconfigured,
            // which is never charged); it is still shut down so it cannot linger.
            if old.transport() == DriverTransport::EmbeddedDaemon {
                let mut emitter = self.cursor_emitter.lock().await;
                let _ = forget_all_host_cursors(&old, &mut emitter).await;
            }
            if was_timeout_suspect {
                self.record_zero_rt_crash(inner);
            }
            inner.cursor_synced = None;
            inner.timeout_suspect = false;
            inner.consecutive_desktop_busy = 0;
            inner.session_recycle_pending = false;
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset_for_new_driver();
            let timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                old,
                timeout,
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
                return Err(Self::driver_stop_unconfirmed_error());
            }
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if let Some(until) = inner.crash_loop_cooldown_until
                && tokio::time::Instant::now() < until
            {
                return Err(Self::crash_loop_error());
            }
        } else if inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops() {
            return Err(Self::driver_stop_unconfirmed_error());
        } else {
            inner.timeout_suspect = false;
            inner.consecutive_desktop_busy = 0;
            inner.session_recycle_pending = false;
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        if inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops() {
            return Err(Self::driver_stop_unconfirmed_error());
        }
        if !cap_admits {
            return Err(Self::crash_loop_error());
        }
        if restart.charges_respawn_cap() {
            inner
                .respawn_timestamps
                .push_back(tokio::time::Instant::now());
        }
        let cold_resolve_started = std::time::Instant::now();
        // Re-resolve and cryptographically verify the helper immediately before spawning it.
        self.startup_phase.set(DriverStartupPhase::Resolve);
        let (launch, diagnostic_reason) = tokio::time::timeout_at(
            deadline,
            self.resolve_launch_with_diagnostic(crate::cua::driver::is_helper_busy()),
        )
        .await
        .map_err(|_| late())?;
        let Some(launch) = launch else {
            return Err(Self::missing_driver_error(
                std::env::current_exe().ok().as_deref(),
                diagnostic_reason.as_deref(),
                self.data_dir.is_some(),
            ));
        };
        let transport = self.effective_transport(&launch);
        let apps: Vec<AdmittedApp> = wanted.iter().cloned().map(admitted_app_from_id).collect();
        let mcp_flags = self.mcp_flags();
        let manifest = launch.capability_manifest(&apps, mcp_flags.read_only);
        let mask_policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env());
        let mut mask_env = mask_policy.to_driver_env();
        let secret_fill_host_key = {
            use sha2::Digest as _;
            let mut hasher = sha2::Sha256::new();
            hasher.update(uuid::Uuid::new_v4().as_bytes());
            hasher.update(uuid::Uuid::new_v4().as_bytes());
            let digest = hasher.finalize();
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            goat2_host_screen::secrets::ZeroizingString::new(hex)
        };
        mask_env.push((
            crate::cua::private_mode::DRIVER_SECRET_FILL_HOST_KEY_ENV.to_owned(),
            secret_fill_host_key.as_str().to_owned(),
        ));
        let callbacks = self.build_driver_callbacks();
        let embedded_callbacks_for_driver =
            (transport == DriverTransport::EmbeddedDaemon).then(|| self.build_driver_callbacks());
        self.startup_phase.set(DriverStartupPhase::Spawn);
        let start = CuaDriver::start_with_transport_phase_and_flags(
            &launch,
            transport,
            &manifest,
            callbacks,
            &mask_env,
            Some(&self.startup_phase),
            mcp_flags,
        );
        #[cfg(target_os = "linux")]
        let start = Box::pin(self.start_on_linux_desktop(Box::pin(start)));
        let started = self
            .start_within_deadline(deadline, start)
            .await
            .map_err(|_| {
                self.record_zero_rt_crash(inner);
                late()
            })?;
        let driver = started.map_err(|e| {
            let phase = self.startup_phase.get();
            tracing::warn!(
                target: "goat2_host::cua::engine",
                startup_phase = phase.as_str(),
                "driver start: {e}"
            );
            self.record_zero_rt_crash(inner);
            if let Some(until) = inner.crash_loop_cooldown_until
                && tokio::time::Instant::now() < until
            {
                return Self::crash_loop_error();
            }
            if launch.helper.is_some() {
                Self::helper_unreachable_error()
            } else {
                not_sent(
                    "computer_use_unavailable",
                    "The computer use driver did not start.",
                    "Quit and reopen GOAT 2, then make a new request.",
                )
            }
        })?;
        // Register the lock-free kill handle immediately so Esc / Stop all can kill the child
        // even during initial cursor sync.
        *self.active_kill.lock().unwrap_or_else(|e| e.into_inner()) = Some(driver.kill_handle());
        self.apply_started_helper_escape_tap(driver.helper());
        *self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = embedded_callbacks_for_driver;

        // GOAT's own tools join the manifest once the driver has listed them.
        if !driver
            .tool_set()
            .extra_tools(mcp_flags.read_only)
            .is_empty()
            && driver.supports_manifest_hot_reload()
        {
            let listed = driver.capability_manifest(&apps, mcp_flags.read_only).await;
            if let Err(error) = driver.reload_capability_manifest(&listed) {
                tracing::warn!(target: "goat2_host::cua::engine", "adding the driver's own tools to its manifest: {error}");
            }
        }

        inner.generation += 1;
        inner.timeout_suspect = false;
        inner.consecutive_desktop_busy = 0;
        inner.session_recycle_pending = false;
        inner.answered_calls_in_generation = 0;
        let session = host_cursor_session_for_generation(inner.generation);
        self.cursor_emitter.lock().await.on_reconnect();
        self.startup_phase.set(DriverStartupPhase::SessionInit);
        // Initialize the host cursor session (`start_session`) before any cursor is drawn, then
        // apply typed cursor settings. Record `(generation, desired_cursor)` once the sync
        // completes on a live transport so older drivers lacking an optional cursor tool do not
        // repeat setup calls on every subsequent app call.
        let sync_deadline = (tokio::time::Instant::now() + Duration::from_secs(3)).min(deadline);
        let start_out =
            start_driver_cursor_session_for(&driver, &desired_cursor, &session, sync_deadline)
                .await;
        if start_out.transport_lost {
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                driver,
                self.stop_shutdown_timeout(),
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
            }
            self.record_zero_rt_crash(inner);
            if let Some(until) = inner.crash_loop_cooldown_until
                && tokio::time::Instant::now() < until
            {
                return Err(Self::crash_loop_error());
            }
            return Err(not_sent(
                "computer_use_unavailable",
                "The computer use driver closed during session startup.",
                "Observe the desktop and try again.",
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                driver,
                self.stop_shutdown_timeout(),
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
            }
            self.record_zero_rt_crash(inner);
            return Err(late());
        }
        let sync_out = sync_driver_cursor_for(
            &driver,
            &driver_cursor_config(&driver, &desired_cursor),
            &session,
            sync_deadline,
        )
        .await;
        if sync_out.transport_lost {
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                driver,
                self.stop_shutdown_timeout(),
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
            }
            self.record_zero_rt_crash(inner);
            if let Some(until) = inner.crash_loop_cooldown_until
                && tokio::time::Instant::now() < until
            {
                return Err(Self::crash_loop_error());
            }
            return Err(not_sent(
                "computer_use_unavailable",
                "The computer use driver closed during cursor setup.",
                "Observe the desktop and try again.",
            ));
        }
        if sync_out.settled_for_cache() {
            inner.cursor_synced = Some((inner.generation, desired_cursor.clone()));
        }
        if !desired_cursor.effective_enabled() && !desired_cursor.cursor_window_border {
            driver.send_overlay(json!({"op": "hide", "reason": "idle", "overlayOnly": true}));
        }
        inner.admitted = wanted;
        inner.last_apps_list = None;
        self.live_frames_signal.bump();
        for bound in inner.bound.values_mut() {
            retire_driver_reads(bound);
        }
        for observations in inner.observations.values_mut() {
            *observations = ScreenObservations::default();
        }
        inner.last_driver_resolve_ms = Some(
            cold_resolve_started
                .elapsed()
                .as_millis()
                .min(u64::MAX as u128) as u64,
        );
        inner.secret_fill_host_key = Some(secret_fill_host_key);
        Ok(inner.driver.insert(driver))
    }

    /// Bounded respawn cap: true while fewer than the cap's charged starts happened within its
    /// window. A refusal opens the crash-loop cooldown.
    fn respawn_cap_admits(&self, inner: &mut Inner) -> bool {
        let (max_respawns, respawn_window) = self.respawn_cap();
        let now = tokio::time::Instant::now();
        while inner
            .respawn_timestamps
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= respawn_window)
        {
            inner.respawn_timestamps.pop_front();
        }
        if inner.respawn_timestamps.len() >= max_respawns {
            inner.crash_loop_cooldown_until = Some(now + self.crash_loop_cooldown());
            return false;
        }
        true
    }

    /// Applies any revocations recorded on the desk since the last call: drops both in-memory
    /// approvals (keeping any Deny for the current run) and active leases for the revoked app.
    pub(super) fn drain_revocations(&self, inner: &mut Inner) {
        if self.desk.take_revoke_all() {
            inner.approvals.drop_cached_allows();
            inner.leases.release_all();
            inner.foreground_window_leases.clear();
            let all_keys: Vec<(ThreadId, String)> = inner.bound.keys().cloned().collect();
            for (thread, target_id) in all_keys {
                inner.drop_bound_target(&thread, &target_id, "permission_denied");
            }
            self.live_approved
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.live_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.live_target_bounds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.live_control_state.revoke_all();
            self.self_ui_leases.revoke_all();
            self.live_frames_signal.bump();
        }
        for (thread, revoked) in self.desk.take_revocations() {
            inner.approvals.revoke(&thread, &revoked);
            inner.leases.release_app(&thread, &revoked);
            inner
                .foreground_window_leases
                .retain(|(t, _, _)| t != &thread);
            self.live_control_state.revoke_app(Some(&thread), &revoked);
            let revoked_key = app_key(&revoked);
            inner.drop_revoked_app_targets(&thread, &revoked_key, "permission_denied");
            if let Some(apps) = self
                .live_approved
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&thread)
            {
                apps.remove(&revoked_key);
            }
            if let Some(entries) = self
                .live_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&thread)
            {
                entries.retain(|entry| {
                    app_key(entry.bundle_id.as_deref().unwrap_or(&entry.app_id)) != revoked_key
                });
            }
            self.live_frames_signal.bump();
        }
    }
}
