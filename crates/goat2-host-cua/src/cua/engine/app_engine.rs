//! AppEngine port implementation for CuaAppEngine (readiness, audited call dispatch, diagnostics).

use super::*;
use std::sync::PoisonError;

/// Readiness while the permission check has not answered (only with
/// [ProbeWait::Peek](crate::cua::status::ProbeWait::Peek)).
const PERMISSION_PENDING_CODE: &str = "computer_use_permission_pending";
const PERMISSION_PENDING_NEXT_STEP: &str = "Computer use permissions are still being checked. A screen.app() call waits for the check; observe again if it refuses.";

#[async_trait]
impl AppEngine for CuaAppEngine {
    async fn is_plan_mode(&self, thread: &ThreadId) -> bool {
        self.desk.plan_mode(thread).await
    }

    async fn readiness(&self, _thread: &ThreadId) -> AppReadiness {
        // An app call waits for the whole permission check.
        self.readiness_waiting(crate::cua::status::ProbeWait::Full)
            .await
    }

    async fn note_cell_shown(&self, thread: &ThreadId, value: &Value) {
        let mut inner = self.inner.lock().await;
        for (key, bound) in inner.bound.iter_mut() {
            if key.0 == *thread
                && let Some(tree) = bound.shown_tree.as_mut()
            {
                tree.note_shown(value);
            }
        }
    }

    async fn call(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError> {
        if let Some(refusal) = goat2_host_screen::screen::remote_app::fence_refusal(&ctx.thread) {
            return Err(refusal);
        }
        let _idle_call = self.idle_reclaim.enter().await;
        self.ensure_idle_reclaim_task();
        let (pre_bundle, pre_window) = self.resolve_audit_target(&ctx, None);
        let attempt = crate::cua::audit_log::Record::new(&ctx, method, None, false, None);
        let desk = self.desk.clone();
        let attempt_res = tokio::task::spawn_blocking(move || desk.audit(&attempt))
            .await
            .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
        self.publish_activity();
        if let Err(err) = attempt_res {
            tracing::error!(
                target: "goat2_host::cua",
                audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                io_kind = ?err.kind(),
                "computer audit attempt write failed"
            );
            if method.is_effecting() && method != AppMethod::EndForeground {
                return Err(not_sent(
                    "computer_audit_unavailable",
                    "Computer use audit is unavailable.",
                    "Check the host data directory and try again.",
                ));
            }
        }
        // Measure action duration starting after the pre-audit write completes, and separate any
        // cold driver resolve/startup latency recorded inside `driver()`.
        let action_started = std::time::Instant::now();
        let result = match self.call_inner(ctx.clone(), method, args.clone()).await {
            Ok(reply) => Ok(reply),
            Err(error) => Err(self
                .explain_self_ui_refusal(&ctx, method, &args, error)
                .await),
        };
        let resolve_ms = self
            .inner
            .try_lock()
            .ok()
            .and_then(|mut inner| inner.last_driver_resolve_ms.take());
        let effect = match &result {
            Ok(reply) => reply.effect,
            Err(error) => error.effect(),
        };
        let is_ok_unknown = matches!(&result, Ok(reply) if reply.effect == Effect::Unknown);
        let action_elapsed_ms = action_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let duration_ms = match resolve_ms {
            Some(r) => action_elapsed_ms.saturating_sub(r),
            None => action_elapsed_ms,
        };
        let mut terminal = crate::cua::audit_log::Record::new(
            &ctx,
            method,
            Some(effect),
            result.is_ok(),
            Some(duration_ms),
        );
        if let Some(r) = resolve_ms {
            terminal.set_resolve_ms(Some(r));
        }
        // Attempts and `Ok(Effect::Unknown)` stay privacy-clean without target identifiers;
        // every other terminal record (including ALL refusals and errors) carries resolved target
        // `bundle` and `window` (`DF-805`).
        if !is_ok_unknown {
            let (post_bundle, post_window) = self.resolve_audit_target(&ctx, result.as_ref().ok());
            terminal.set_window(post_window.or(pre_window));
            terminal.set_bundle(post_bundle.or(pre_bundle).as_deref());
        }
        match &result {
            Ok(reply) => {
                let category = reply.value.get("category").and_then(Value::as_str);
                let refusal_obj = reply.value.get("refusal").and_then(Value::as_object);
                if category == Some("refused")
                    && refusal_obj
                        .and_then(|r| r.get("recoverable"))
                        .and_then(Value::as_bool)
                        == Some(true)
                {
                    let code = refusal_obj
                        .and_then(|r| r.get("code"))
                        .and_then(Value::as_str)
                        .unwrap_or("driver_refused");
                    let raw_code = refusal_obj
                        .and_then(|r| r.get("refusalCode"))
                        .and_then(Value::as_str);
                    terminal.mark_refused_recoverable(code, raw_code);
                } else {
                    if category == Some("confirmed") && reply.effect == Effect::Started {
                        terminal.mark_completed();
                    }
                    terminal.classify(None);
                }
            }
            Err(error) => {
                terminal.classify(Some(error));
            }
        }
        let desk = self.desk.clone();
        let terminal_res = tokio::task::spawn_blocking(move || desk.audit(&terminal))
            .await
            .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
        self.publish_activity();
        if let Err(err) = terminal_res {
            tracing::error!(
                target: "goat2_host::cua",
                audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                io_kind = ?err.kind(),
                "computer audit outcome write failed"
            );
            if method.is_effecting()
                && (effect.may_have_landed()
                    || (method == AppMethod::EndForeground && result.is_ok()))
            {
                return Err(AppError::new(
                    "computer_audit_outcome_unknown",
                    "The action may have completed but its audit record failed.",
                    Effect::Unknown,
                ));
            }
        }
        result
    }

    async fn preflight_batch(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<(u64, AppError)>> {
        let fenced = goat2_host_screen::screen::remote_app::fence_refusals(calls);
        if fenced.is_some() {
            return fenced;
        }
        self.preflight_desktop_batch_calls(calls).await
    }

    async fn call_action_batch(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<Result<AppReply, AppError>>> {
        // One call each gives the reason.
        if goat2_host_screen::screen::remote_app::fence_refusals(calls).is_some() {
            return None;
        }
        let _idle_call = self.idle_reclaim.enter().await;
        self.ensure_idle_reclaim_task();
        self.call_action_batch_inner(calls).await
    }

    async fn settle_action_batch(&self, ctx: &AppCallCtx) -> Option<Value> {
        let _idle_call = self.idle_reclaim.enter().await;
        self.settle_batch_window(ctx).await
    }

    async fn emergency_stop_all(&self, reason: &str) -> Vec<ThreadId> {
        CuaAppEngine::emergency_stop_all(self, reason)
            .await
            .halted_threads
    }

    async fn resume_emergency_stop(&self) -> bool {
        self.resume_from_emergency_stop()
    }
    async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        CuaAppEngine::set_agent_cursor_enabled(self, enabled).await
    }

    fn host_cursor_allowed(&self) -> bool {
        self.cursor_config().show_agent_cursor
    }

    fn effective_cursor_enabled(&self) -> bool {
        self.cursor_config().effective_enabled()
    }

    fn control_state(&self) -> goat2_contracts::ComputerUseControlState {
        CuaAppEngine::control_state(self)
    }

    fn set_control_state_observer(&self, observer: ControlStateObserver) {
        CuaAppEngine::set_control_state_observer(self, observer);
    }

    fn set_cursor_phases(&self, phases: ScreenCursorPhases) {
        CuaAppEngine::set_cursor_phases(self, phases);
    }

    fn attach_cursor_hub(
        self: Arc<Self>,
        hub: &Arc<crate::cursor::CursorHub>,
        phases: ScreenCursorPhases,
    ) {
        CuaAppEngine::attach_cursor_hub(&self, hub, phases);
    }

    fn finish_cursor_run(&self, run_id: &str) {
        CuaAppEngine::finish_cursor_run(self, run_id);
    }

    fn clear_thread_cursors(&self, thread_id: &str) {
        let tid = ThreadId(thread_id.to_owned());
        self.hide_thread_cursors(&tid, CursorHideReason::Ended);
        let (cmd, forgets) = {
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let cmd = bridge.unbind_thread(&tid);
            let forgets = bridge.drain_pending_cursor_forgets();
            (cmd, forgets)
        };
        if let Some(cmd) = cmd {
            self.send_active_overlay(cmd);
        }
        self.spawn_daemon_cursor_forgets(forgets);
        self.activity_handle().clear_thread(&tid);
        self.clear_live_targets(&tid);
    }

    async fn on_session_lock(&self, locked: bool, reasons: &[String]) {
        CuaAppEngine::on_session_lock(self, locked, reasons).await;
    }

    async fn on_turn_ended(&self, session_key: &str, turn_rank: u64, reason: TurnEndReason) {
        CuaAppEngine::on_turn_ended(self, session_key, turn_rank, reason).await;
    }

    fn invalidate_readiness(&self) {
        CuaAppEngine::invalidate_readiness(self);
    }

    fn cua_activity_state(&self) -> CuaActivityState {
        CuaAppEngine::cua_activity_state(self)
    }

    fn watch_cua_activity(&self) -> Option<tokio::sync::watch::Receiver<CuaActivityState>> {
        Some(CuaAppEngine::watch_cua_activity(self))
    }

    fn update_escape_tap_available(&self, available: bool) {
        CuaAppEngine::update_escape_tap_available(self, available);
    }

    async fn availability_diagnostic(&self, thread: &ThreadId) -> AppAvailabilityDiagnostic {
        if let Some(gated) = self.availability_gate() {
            return gated;
        }
        AppAvailabilityDiagnostic::from_readiness(&self.readiness(thread).await)
    }

    async fn availability_snapshot(&self, _thread: &ThreadId) -> AppAvailabilityDiagnostic {
        if let Some(gated) = self.availability_gate() {
            return gated;
        }
        AppAvailabilityDiagnostic::from_readiness(
            &self
                .readiness_waiting(crate::cua::status::ProbeWait::Peek)
                .await,
        )
    }

    async fn begin_cell_clipboard_copy(&self, thread: &ThreadId, cell_id: &str) -> Option<i64> {
        let mut inner = self.inner.lock().await;
        inner.cell_tracker_mut(thread, cell_id).clipboard.revoke();
        self.pasteboard.change_count()
    }

    async fn finish_cell_clipboard_copy(
        &self,
        thread: &ThreadId,
        cell_id: &str,
        before: Option<i64>,
        succeeded: bool,
    ) {
        let after = if succeeded {
            crate::cua::desktop::clipboard_owner::settle_copy(&*self.pasteboard, before).await
        } else {
            None
        };
        let mut inner = self.inner.lock().await;
        inner
            .cell_tracker_mut(thread, cell_id)
            .clipboard
            .finish_copy(before, after);
    }

    async fn cell_owns_clipboard(&self, thread: &ThreadId, cell_id: &str) -> bool {
        let now = self.pasteboard.change_count();
        let mut inner = self.inner.lock().await;
        let key = (thread.clone(), cell_id.to_owned());
        if let Some(tracker) = inner.cell_trackers.get_mut(&key) {
            tracker.clipboard.observe(now);
            tracker.clipboard.grants_paste()
        } else {
            false
        }
    }
}

impl CuaAppEngine {
    fn cached_readiness(&self) -> Option<AppReadiness> {
        self.ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|(at, _)| at.elapsed() < READY_FOR)
            .map(|(_, ready)| ready.clone())
    }

    /// [AppEngine::readiness], waiting on the permission check as `wait` says. With
    /// [ProbeWait::Peek](crate::cua::status::ProbeWait::Peek) a check that has not answered reads
    /// as [PERMISSION_PENDING_CODE] and changes no engine state. Only a
    /// [ProbeWait::Full](crate::cua::status::ProbeWait::Full) answer is cached for app calls.
    pub(super) async fn readiness_waiting(
        &self,
        wait: crate::cua::status::ProbeWait,
    ) -> AppReadiness {
        if !self.is_enabled() {
            return AppReadiness::NotReady {
                code: "computer_use_disabled",
                next_step: super::COMPUTER_USE_DISABLED_TEXT,
            };
        }
        if self.is_emergency_stopped() {
            return AppReadiness::NotReady {
                code: "computer_use_emergency_stopped",
                next_step: "Stopped computer use. Resume computer use explicitly before making a new request.",
            };
        }
        if self.is_session_locked() {
            return AppReadiness::NotReady {
                code: "screen_locked",
                next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
            };
        }
        if !crate::cua::status::serves() {
            if let Some(ready) = self.cached_readiness() {
                return ready;
            }
            let (probe, _diagnostic) = self.resolve_probe().await;
            let configured = probe.or_else(|| self.boot_launch());
            let exe = configured.as_ref().map(|c| c.executable.clone());
            let preflight = if exe.as_deref().is_some_and(is_valid_driver_executable) {
                let exe_for_probe = exe.clone();
                match tokio::task::spawn_blocking(move || {
                    crate::cua::permissions::probe_platform_preflight(
                        exe_for_probe.as_deref(),
                        None,
                    )
                })
                .await
                {
                    Ok(diag) => diag,
                    Err(_) => {
                        let mut failed =
                            crate::cua::permissions::PlatformPreflightDiagnostics::default();
                        failed
                            .blocking_issues
                            .push("Platform preflight probe task failed.".to_owned());
                        failed
                    }
                }
            } else {
                crate::cua::permissions::PlatformPreflightDiagnostics::default()
            };
            let ready = evaluate_non_macos_readiness(
                exe.as_deref(),
                &preflight,
                self.driver_missing_cause(),
            );
            if ready == AppReadiness::Ready {
                let escape_avail = self
                    .escape_tap_available
                    .load(std::sync::atomic::Ordering::Acquire)
                    || Self::host_escape_tap_available();
                self.update_escape_tap_available(escape_avail);
                self.grants_missing
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                if self.is_stop_fenced() {
                    self.confirm_driver_recovery().await;
                }
            }
            *self.ready.lock().unwrap_or_else(PoisonError::into_inner) =
                Some((std::time::Instant::now(), ready.clone()));
            return ready;
        }
        if let Some(ready) = self.cached_readiness() {
            #[cfg(target_os = "linux")]
            {
                // Cells may reuse Ready, but only while the admitted display stays live.
                if self.linux_display_refusal().is_none() {
                    return ready;
                }
            }
            #[cfg(not(target_os = "linux"))]
            return ready;
        }
        // Always re-probe TCC grants once `READY_FOR` expires (never bypass indefinitely while a
        // driver is running) so mid-session TCC revocation is caught promptly.
        // A build without a computer-use driver says so first: no session can fix that, so a
        // headless session must not be blamed for it. Resolving the launch may provision the
        // driver (an opt-in download, a --version check) but starts no session probe; that waits
        // for the gate below.
        let (probe, diagnostic) = self.resolve_probe().await;
        if probe.is_none() && self.boot_launch().is_none() {
            // #4147: say why for this platform and install kind, with a next step that works.
            let cause = self.driver_missing_cause();
            if let Some(reason) = diagnostic
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                tracing::warn!(
                    target: "goat2_host::cua::engine",
                    cause = cause.as_str(),
                    diagnostic_reason = reason,
                    "computer use driver resolution failed"
                );
            }
            return AppReadiness::NotReady {
                code: crate::cua::driver_setup::DRIVER_MISSING_CODE,
                next_step: cause.next_step(),
            };
        }
        // Linux: a session that cannot run computer use (no display as in SSH or a headless
        // service, no session bus, no usable XDG_RUNTIME_DIR) is refused here, before a probe
        // driver starts and waits on a display or a portal prompt nobody can answer.
        #[cfg(target_os = "linux")]
        let display = match self.linux_display_probe().await {
            Ok(display) => display,
            Err(refusal) => return refusal,
        };
        let has_helper = probe.as_ref().and_then(|l| l.helper.as_ref()).is_some();
        let probed_a_launch = probe.is_some();
        let check = crate::cua::status::read_waiting(probe, self.is_enabled(), diagnostic, wait);
        #[cfg(target_os = "linux")]
        let probed = display.clone().scope(Box::pin(check)).await;
        #[cfg(not(target_os = "linux"))]
        let probed = check.await;
        if probed.check_pending {
            // Nothing was read: no grant, no Input Monitoring answer and no cache entry. The
            // check goes on in its slot: the next status answer takes its result, an app call
            // joins it or checks again.
            return AppReadiness::NotReady {
                code: PERMISSION_PENDING_CODE,
                next_step: PERMISSION_PENDING_NEXT_STEP,
            };
        }
        if has_helper {
            // The helper's permission only: whether its Esc tap runs is for the running helper's
            // overlay channel to say (NEW-P1-ESC). A newly granted permission arms the restart
            // that makes the next helper start its tap.
            if let Some(granted) = probed.input_monitoring {
                self.note_helper_input_monitoring(granted);
            }
        } else if probed_a_launch || !self.helper_escape_tap.helper_mode() {
            // No helper on this host: Input Monitoring permission alone is never a live panic-chord tap.
            self.helper_escape_tap.set_helper_mode(false);
            self.update_escape_tap_available(Self::host_escape_tap_available());
        }
        // Else a helper engine without a probe launch: probing nothing says nothing of its helper.
        let preflight_block = probed.preflight_block;
        let answer = probed.permissions;
        use goat2_contracts::ComputerUseReadiness as R;
        if answer.state == R::Ready {
            self.grants_missing
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if self.is_stop_fenced() {
                self.confirm_driver_recovery().await;
            }
        }
        let ready = match answer.state {
            R::Ready => AppReadiness::Ready,
            // Through the helper a call asks the person and waits for the grants (returning needs_human).
            R::PermissionMissing if has_helper => {
                self.grants_missing
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                AppReadiness::Ready
            }
            R::PermissionMissing => AppReadiness::NotReady {
                code: "computer_use_permission_missing",
                next_step: "Open System Settings > Privacy & Security, turn on Accessibility and Screen Recording for GOAT 2, quit and reopen it, then make a new request.",
            },
            R::HelperUnreachable => {
                self.grants_missing
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                AppReadiness::NotReady {
                    code: "computer_use_helper_unreachable",
                    next_step: "Helper did not answer. Quit and reopen GOAT 2, then check again.",
                }
            }
            // A macOS host outside the GOAT 2 app (a server install, a launchd service) can never
            // prove its grants: say so instead of sending the person to a terminal-free relaunch.
            R::IdentityUnverified
                if self.driver_missing_cause()
                    == crate::cua::driver_setup::DriverMissingCause::MacOutsideApp =>
            {
                AppReadiness::NotReady {
                    code: "computer_use_identity_unverified",
                    next_step: crate::cua::driver_setup::DriverMissingCause::MacOutsideApp
                        .next_step(),
                }
            }
            R::IdentityUnverified => AppReadiness::NotReady {
                code: "computer_use_identity_unverified",
                next_step: "Use computer use from the GOAT 2 app itself (not from a terminal), then make a new request.",
            },
            // Keep the first platform blocker and its recovery step from the live probe.
            R::DriverUnavailable if preflight_block.is_some() => {
                platform_preflight_not_ready(preflight_block).unwrap_or(AppReadiness::NotReady {
                    code: "computer_use_unavailable",
                    next_step: "Quit and reopen GOAT 2, then make a new request.",
                })
            }
            _ => AppReadiness::NotReady {
                code: "computer_use_unavailable",
                next_step: "Quit and reopen GOAT 2, then make a new request.",
            },
        };
        // Only an answer read for this call is reused by app calls: a peek may have taken a
        // result recorded after its caller left, older than the reuse window (PR-074 review).
        if wait == crate::cua::status::ProbeWait::Full {
            #[cfg(target_os = "linux")]
            return self.record_linux_display(display, ready);
            #[cfg(not(target_os = "linux"))]
            {
                // A failed Windows launch can recover immediately after a restart. Let the
                // next request rejoin the probe slot instead of replaying ten seconds of failure.
                let reuse = !(cfg!(windows) && answer.state == R::DriverUnavailable);
                *self.ready.lock().unwrap_or_else(PoisonError::into_inner) =
                    reuse.then(|| (std::time::Instant::now(), ready.clone()));
            }
        }
        ready
    }
}

impl CuaAppEngine {
    /// The answers that need no permission check: computer use off, an emergency stop, a locked
    /// screen, a person using the screen, an unconfirmed driver stop.
    fn availability_gate(&self) -> Option<AppAvailabilityDiagnostic> {
        if !self.is_enabled() {
            return Some(AppAvailabilityDiagnostic {
                available: false,
                reason: AppAvailabilityReason::DisabledInSettings,
                code: "computer_use_disabled".to_owned(),
                message: super::COMPUTER_USE_DISABLED_MESSAGE.to_owned(),
                next_step: Some(super::COMPUTER_USE_DISABLED_NEXT_STEP.to_owned()),
            });
        }
        if let Some(stopped) = self.emergency_stop_state() {
            return Some(AppAvailabilityDiagnostic {
                available: false,
                reason: AppAvailabilityReason::EmergencyStopped,
                code: "computer_use_emergency_stopped".to_owned(),
                message: stopped.reason,
                next_step: Some(
                    "Resume computer use explicitly before making a new request.".to_owned(),
                ),
            });
        }
        if self.is_session_locked() {
            return Some(AppAvailabilityDiagnostic::from_readiness(
                &AppReadiness::NotReady {
                    code: "screen_locked",
                    next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
                },
            ));
        }
        if self.pause().is_paused() {
            return Some(AppAvailabilityDiagnostic {
                available: false,
                reason: AppAvailabilityReason::PausedByHumanInput,
                code: "screen_paused".to_owned(),
                message: "Paused, you used the screen · Resume".to_owned(),
                next_step: Some(
                    "Resume computer use after finishing your screen interaction.".to_owned(),
                ),
            });
        }
        if self.is_stop_fenced() {
            return Some(AppAvailabilityDiagnostic {
                available: false,
                reason: AppAvailabilityReason::DriverStopUnconfirmed,
                code: "driver_stop_unconfirmed".to_owned(),
                message: "The previous computer use driver stop was not confirmed; follow-up actions are fenced until recovery.".to_owned(),
                next_step: Some(
                    "Observe the desktop or check readiness to confirm recovery before acting again.".to_owned(),
                ),
            });
        }
        None
    }
}
