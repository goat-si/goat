//! AppEngine port implementation for CuaAppEngine (readiness, audited call dispatch, diagnostics).
// discipline-allow: test-bloat-ratio End-to-end availability_snapshot test covers production changes across app_engine.rs, status/bounded.rs, status.rs, engine/mod.rs, and linux_session.rs.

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
        // Omit target IDs from attempts and `Ok(Effect::Unknown)`. Include bundle and window on
        // all other terminal records, even refusals and errors.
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

use super::stop::{
    ProbeSampleCommit, ProbeSideEffects, grants_missing_for_readiness,
    should_confirm_recovery_for_ready,
};

impl CuaAppEngine {
    /// Validates `(sampled_at, preflight_seq)` against explicit invalidations and newer applied
    /// observations under `ready` -> `ready_invalidation`, applying synchronous side effects
    /// atomically before releasing the lock.
    #[cfg(any(test, not(target_os = "linux")))]
    pub(super) fn commit_probe_sample(
        &self,
        sampled_at: std::time::Instant,
        preflight_seq: u64,
        start_epoch: u64,
        ready: AppReadiness,
        reuse_cache: bool,
        fx: ProbeSideEffects,
    ) -> ProbeSampleCommit {
        let mut cached = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        let mut inv = self
            .ready_invalidation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if inv.epoch != start_epoch || inv.at.is_some_and(|inv_at| sampled_at < inv_at) {
            return ProbeSampleCommit::PreInvalidation;
        }
        if super::stop::is_sample_superseded(
            &inv,
            sampled_at,
            preflight_seq,
            &ready,
            fx.preflight_blocked,
        ) {
            return ProbeSampleCommit::Superseded(
                cached
                    .as_ref()
                    .filter(|(at, r)| {
                        at.elapsed() < READY_FOR
                            && (*r != AppReadiness::Ready || !self.is_stop_fenced())
                    })
                    .map(|(_, r)| r.clone()),
            );
        }
        if ready == AppReadiness::Ready && sampled_at.elapsed() >= READY_FOR {
            return ProbeSampleCommit::Expired;
        }
        super::stop::record_sample_watermarks(&mut inv, sampled_at, preflight_seq);
        inv.commit_seq = inv.commit_seq.saturating_add(1);
        let commit_seq = inv.commit_seq;
        let cache_ready = !(ready == AppReadiness::Ready && self.is_stop_fenced());
        *cached = (reuse_cache && cache_ready && sampled_at.elapsed() < READY_FOR)
            .then(|| (sampled_at, ready.clone()));
        let publish_activity = self.apply_probe_side_effects_locked(fx, &mut cached, &mut inv);
        let fenced = ready == AppReadiness::Ready && self.is_stop_fenced();
        if fenced {
            *cached = None;
        }
        ProbeSampleCommit::Accepted {
            ready,
            commit_seq,
            publish_activity,
            fenced,
        }
    }

    /// True when a previously verified `AppReadiness::Ready` is still held and no invalidation
    /// occurred since `start_epoch`. Never preserves `NotReady` (which could inject stale
    /// errors into Settings after a fresh grant check, #5726).
    pub(super) fn has_verified_ready(&self, start_epoch: u64) -> bool {
        let cached = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        let inv = self
            .ready_invalidation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        inv.epoch == start_epoch
            && matches!(&*cached, Some((_, AppReadiness::Ready)))
            && !self.is_stop_fenced()
    }

    /// A pending [Peek](crate::cua::status::ProbeWait::Peek) preserves verified
    /// [AppReadiness::Ready] while a background refresh runs (#8256), returning
    /// [PERMISSION_PENDING_CODE] only when no verified readiness exists (cold start or after
    /// invalidation). Completed probes refresh `self.ready` with their conservative probe start
    /// instant (`sampled_at`) so `Full` still enforces `READY_FOR` and pre-invalidation or
    /// out-of-order probes can never resurrect cleared state or overwrite newer results.
    pub(super) async fn readiness_waiting(
        &self,
        wait: crate::cua::status::ProbeWait,
    ) -> AppReadiness {
        for attempt in 0..2 {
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
            // Recheck TCC after `READY_FOR` even with a running driver to catch revocation. Resolve
            // or provision the driver before blaming a headless session, but defer session probes
            // until after the gate.
            let start_epoch = self.readiness_epoch();
            let (probe, diagnostic) = self.resolve_probe().await;
            if probe.is_none() && self.boot_launch().is_none() {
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
            // Check Linux display, session bus and runtime directory before a probe can hang on an
            // unattended portal prompt.
            #[cfg(target_os = "linux")]
            let display = match self.linux_display_probe().await {
                Ok(display) => display,
                Err(refusal) => return refusal,
            };
            let has_helper = probe.as_ref().and_then(|l| l.helper.as_ref()).is_some();
            let probed_a_launch = probe.is_some();
            let check =
                crate::cua::status::read_waiting(probe, self.is_enabled(), diagnostic, wait);
            #[cfg(target_os = "linux")]
            let probed = display.clone().scope(Box::pin(check)).await;
            #[cfg(not(target_os = "linux"))]
            let probed = check.await;
            if probed.check_pending {
                // Record any newer blocking platform preflight even while the driver probe is
                // pending so older healthy preflights cannot commit Ready or clear a stop fence.
                if probed.preflight_block.is_some() || probed.secure_desktop {
                    self.record_blocking_pending_preflight(
                        probed.preflight_seq,
                        probed.preflight_block,
                    );
                } else if wait == crate::cua::status::ProbeWait::Peek
                    && self.has_verified_ready(start_epoch)
                {
                    #[cfg(target_os = "linux")]
                    if self.linux_display_matches_admitted(&display) {
                        return AppReadiness::Ready;
                    }
                    #[cfg(not(target_os = "linux"))]
                    return AppReadiness::Ready;
                }
                return AppReadiness::NotReady {
                    code: PERMISSION_PENDING_CODE,
                    next_step: PERMISSION_PENDING_NEXT_STEP,
                };
            }
            let sampled_at = probed.sampled_at.unwrap_or_else(std::time::Instant::now);
            let preflight_seq = probed.preflight_seq;
            let preflight_block = probed.preflight_block;
            let answer = probed.permissions;
            use goat2_contracts::ComputerUseReadiness as R;
            let ready = match answer.state {
                R::Ready => AppReadiness::Ready,
                // Through the helper a call asks the person and waits for the grants (returning needs_human).
                R::PermissionMissing if has_helper => AppReadiness::Ready,
                R::PermissionMissing => AppReadiness::NotReady {
                    code: "computer_use_permission_missing",
                    next_step: "Open System Settings > Privacy & Security, turn on Accessibility and Screen Recording for GOAT 2, quit and reopen it, then make a new request.",
                },
                R::HelperUnreachable => AppReadiness::NotReady {
                    code: "computer_use_helper_unreachable",
                    next_step: "Helper did not answer. Quit and reopen GOAT 2, then check again.",
                },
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
                R::DriverUnavailable if preflight_block.is_some() => platform_preflight_not_ready(
                    preflight_block,
                )
                .unwrap_or(AppReadiness::NotReady {
                    code: "computer_use_unavailable",
                    next_step: "Quit and reopen GOAT 2, then make a new request.",
                }),
                _ => AppReadiness::NotReady {
                    code: "computer_use_unavailable",
                    next_step: "Quit and reopen GOAT 2, then make a new request.",
                },
            };
            let fx = ProbeSideEffects {
                has_helper,
                probed_a_launch,
                preflight_blocked: preflight_block.is_some() && ready != AppReadiness::Ready,
                input_monitoring: probed.input_monitoring,
                grants_missing: grants_missing_for_readiness(&answer.state, has_helper),
            };
            // Commit ordering, invalidation checks, cache update, and synchronous grant/escape-tap
            // updates atomically under one critical section so no concurrent reader observes cached
            // Ready before grants_missing is updated and older observations cannot overwrite newer
            // state.
            #[cfg(target_os = "linux")]
            let commit = self.commit_linux_probe_sample(
                display,
                ready.clone(),
                sampled_at,
                preflight_seq,
                start_epoch,
                fx,
            );
            #[cfg(not(target_os = "linux"))]
            let commit = {
                // A failed Windows launch can recover immediately after a restart. Let the next
                // request rejoin the probe slot instead of replaying ten seconds of failure.
                let reuse = !(cfg!(windows) && answer.state == R::DriverUnavailable);
                self.commit_probe_sample(
                    sampled_at,
                    preflight_seq,
                    start_epoch,
                    ready.clone(),
                    reuse,
                    fx,
                )
            };
            match commit {
                ProbeSampleCommit::PreInvalidation | ProbeSampleCommit::Expired => {
                    if wait == crate::cua::status::ProbeWait::Full && attempt == 0 {
                        continue;
                    }
                    return AppReadiness::NotReady {
                        code: PERMISSION_PENDING_CODE,
                        next_step: PERMISSION_PENDING_NEXT_STEP,
                    };
                }
                ProbeSampleCommit::Superseded(newer) => {
                    if let Some(fresh) = newer {
                        return fresh;
                    }
                    if wait == crate::cua::status::ProbeWait::Full && attempt == 0 {
                        continue;
                    }
                    return AppReadiness::NotReady {
                        code: PERMISSION_PENDING_CODE,
                        next_step: PERMISSION_PENDING_NEXT_STEP,
                    };
                }
                ProbeSampleCommit::Accepted {
                    ready: committed,
                    commit_seq,
                    publish_activity,
                    fenced,
                } => {
                    if publish_activity {
                        self.publish_activity();
                    }
                    let is_fenced = fenced || self.is_stop_fenced();
                    if let Some(can_confirm) =
                        should_confirm_recovery_for_ready(&committed, &answer.state, is_fenced)
                        && (!can_confirm
                            || !self
                                .confirm_driver_recovery_if_commit(commit_seq, sampled_at)
                                .await)
                    {
                        if wait == crate::cua::status::ProbeWait::Full
                            && can_confirm
                            && attempt == 0
                        {
                            continue;
                        }
                        if self.is_stop_fenced() {
                            return AppReadiness::NotReady {
                                code: "driver_stop_unconfirmed",
                                next_step: "Observe the desktop or check readiness to confirm recovery before acting again.",
                            };
                        }
                        return AppReadiness::NotReady {
                            code: PERMISSION_PENDING_CODE,
                            next_step: PERMISSION_PENDING_NEXT_STEP,
                        };
                    }
                    return committed;
                }
            }
        }
        AppReadiness::NotReady {
            code: PERMISSION_PENDING_CODE,
            next_step: PERMISSION_PENDING_NEXT_STEP,
        }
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

#[cfg(test)]
pub(super) mod availability_snapshot_tests {
    use super::*;
    pub(crate) struct NoopDesk;
    #[async_trait]
    impl ApprovalDesk for NoopDesk {
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            None
        }
    }

    #[tokio::test]
    async fn readiness_commit_guards_invalidation_ordering_and_expiry() {
        use std::{sync::atomic::Ordering::SeqCst, time::Instant};
        let fx = |g| ProbeSideEffects {
            grants_missing: g,
            ..Default::default()
        };
        let nr = |code| AppReadiness::NotReady {
            code,
            next_step: "x",
        };
        let (ok, clear, missing) = (AppReadiness::Ready, fx(Some(false)), fx(Some(true)));
        let keep = fx(grants_missing_for_readiness(
            &goat2_contracts::ComputerUseReadiness::HelperUnreachable,
            true,
        ));
        let (e, t0) = (
            CuaAppEngine::new(None, None, Arc::new(NoopDesk)),
            Instant::now(),
        );
        e.grants_missing.store(true, SeqCst);
        e.invalidate_readiness();
        let ep = e.readiness_epoch();
        let c = |at, seq, r, pb, mut f: ProbeSideEffects| {
            f.preflight_blocked = pb;
            e.commit_probe_sample(at, seq, ep, r, true, f)
        };
        let (unreach, revoked) = (
            nr("computer_use_helper_unreachable"),
            nr("computer_use_permission_missing"),
        );
        assert_eq!(
            c(t0, 99, unreach.clone(), false, clear),
            ProbeSampleCommit::PreInvalidation
        );
        assert!(e.ready.lock().unwrap().is_none() && e.grants_missing.load(SeqCst));
        let t1 = Instant::now();
        assert!(matches!(
            c(t1, 10, unreach, false, keep),
            ProbeSampleCommit::Accepted { .. }
        ));
        assert!(e.grants_missing.load(SeqCst));
        while Instant::now() <= t1 {
            tokio::task::yield_now().await;
        }
        let t2 = Instant::now();
        assert!(
            matches!(c(t2, 20, revoked.clone(), false, missing), ProbeSampleCommit::Accepted { ready, .. } if ready == revoked)
        );
        for (at, seq) in [(t2, 10), (t1, 30)] {
            assert_eq!(
                c(at, seq, ok.clone(), false, clear),
                ProbeSampleCommit::Superseded(Some(revoked.clone()))
            );
        }
        assert!(e.grants_missing.load(SeqCst));
        let exp = Instant::now()
            .checked_sub(READY_FOR + Duration::from_secs(1))
            .unwrap();
        *e.ready.lock().unwrap() = Some((exp, ok.clone()));
        assert_eq!(
            c(t2, 15, ok.clone(), false, clear),
            ProbeSampleCommit::Superseded(None)
        );
        // Two-probe interleaving: newer blocking preflight (t1, seq=20) supersedes older-preflight Ready (t2, seq=10).
        let (epf, blocked) = (
            CuaAppEngine::new(None, None, Arc::new(NoopDesk)),
            nr("windows_secure_desktop"),
        );
        let epp = epf.readiness_epoch();
        let cp = |at, seq, r, pb| {
            let fx = ProbeSideEffects {
                preflight_blocked: pb,
                ..clear
            };
            epf.commit_probe_sample(at, seq, epp, r, true, fx)
        };
        assert!(matches!(
            cp(t2, 10, ok.clone(), false),
            ProbeSampleCommit::Accepted { ready, .. } if ready == ok
        ));
        assert!(matches!(
            cp(t1, 20, blocked.clone(), true),
            ProbeSampleCommit::Accepted { ready, .. } if ready == blocked
        ));
        assert_eq!(epf.cached_readiness(), Some(blocked.clone()));
        assert_eq!(
            cp(t2, 15, ok.clone(), false),
            ProbeSampleCommit::Superseded(Some(blocked.clone()))
        );
        assert_eq!(
            cp(t1, 30, revoked, false),
            ProbeSampleCommit::Superseded(Some(blocked))
        );
        let e2 = CuaAppEngine::new(None, None, Arc::new(NoopDesk));
        e2.grants_missing.store(true, SeqCst);
        assert_eq!(
            e2.commit_probe_sample(exp, 1, e2.readiness_epoch(), ok, true, clear),
            ProbeSampleCommit::Expired
        );
        assert!(e2.ready.lock().unwrap().is_none() && e2.grants_missing.load(SeqCst));
    }

    #[cfg(target_os = "linux")]
    async fn tick() {
        // discipline-allow: test-fixed-sleep bounded poll waiting on child probe marker file
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    #[cfg(target_os = "linux")]
    async fn wait_ready(e: &CuaAppEngine, t: &ThreadId, check_fresh: bool) {
        let dl = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < dl {
            let s = e.availability_snapshot(t).await;
            if s.available && (!check_fresh || e.cached_readiness().is_some()) {
                return;
            }
            assert!(!check_fresh || s.available, "{s:?}");
            tick().await;
        }
        panic!("probe did not settle");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn availability_snapshot_preserves_verified_ready_and_guards_invalidation() {
        use std::{
            fs,
            os::unix::{fs::PermissionsExt, net::UnixListener},
            sync::atomic::Ordering,
            time::Instant,
        };
        let dir = tempfile::Builder::new()
            .prefix("cua-av-")
            .tempdir_in("/tmp")
            .unwrap();
        let p = |n| dir.path().join(n);
        let (rt, dbus, started, gate, log) = (p("rt"), p("rt/bus"), p("s"), p("g"), p("c.jsonl"));
        fs::create_dir_all(&rt).unwrap();
        fs::set_permissions(&rt, fs::Permissions::from_mode(0o700)).unwrap();
        let _wl = UnixListener::bind(rt.join("wayland-0")).unwrap();
        let _db = UnixListener::bind(&dbus).unwrap();
        let ver = crate::cua::pin::DRIVER_VERSION;
        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, select, socket, sys, time
p = sys.argv[sys.argv.index("--socket") + 1]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.bind(p); s.listen(8); s.settimeout(0.05)
try:
    while True:
        try: c, _ = s.accept()
        except socket.timeout: continue
        with c:
            d = b""
            while b"\n" not in d:
                k = c.recv(65536)
                if not k: break
                d += k
            if not d: continue
            r = json.loads(d.decode()); m = r.get("method")
            if m == "metadata": res = {{"ok": True, "result": {{"driver_version": "{ver}", "embedded": True, "pid": os.getpid()}}}}
            elif m == "list": res = {{"ok": True, "result": {{"tools": []}}}}
            elif m == "call":
                open({log:?}, "a").write(r.get("name", "") + "\n")
                if not os.path.exists({gate:?}):
                    open({started:?}, "w").write("1"); dl = time.time() + 10.0
                    while not os.path.exists({gate:?}) and time.time() < dl: select.select([], [], [], 0.02)
                sc = {{"accessibility": True, "screen_recording": True, "source": {{"attribution": "host", "embedded": True, "pid": os.getpid(), "responsible_pid": os.getpid()}}}}
                res = {{"ok": True, "result": {{"content": [{{"type": "text", "text": "ok"}}], "structuredContent": sc, "isError": False}}}}
            elif m == "shutdown": c.sendall((json.dumps({{"ok": True, "result": {{"shutdown": True}}}}) + "\n").encode()); break
            else: res = {{"ok": False, "error": "unknown"}}
            c.sendall((json.dumps(res) + "\n").encode())
finally:
    s.close()
    try: os.unlink(p)
    except FileNotFoundError: pass
"#
        );
        let exe = dir.path().join("drv");
        crate::cua::test_script::write_fake_executable(&exe, &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), Arc::new(NoopDesk));
        let env = vec![
            ("XDG_SESSION_TYPE".into(), "wayland".into()),
            ("WAYLAND_DISPLAY".into(), "wayland-0".into()),
            ("XDG_RUNTIME_DIR".into(), rt.to_string_lossy().into_owned()),
            (
                "DBUS_SESSION_BUS_ADDRESS".into(),
                format!("unix:path={}", dbus.display()),
            ),
        ];
        let display = crate::cua::permissions::linux_display::local_display(&env).unwrap();
        let (t, ok) = (ThreadId::new("t"), AppReadiness::Ready);
        let exp = Instant::now()
            .checked_sub(READY_FOR + Duration::from_secs(1))
            .unwrap();
        Arc::new(crate::cua::driver::LinuxDesktop { display, env })
            .scope(async {
                let calls = || fs::read_to_string(&log).unwrap_or_default().matches("check_permissions").count();
                let wait_started = || async {
                    let dl = Instant::now() + Duration::from_secs(10);
                    while !started.exists() && Instant::now() < dl { tick().await; }
                    assert!(started.exists());
                };
                fs::write(&gate, "1").unwrap();
                assert_eq!(engine.readiness(&t).await, ok);
                fs::remove_file(&gate).unwrap();
                *engine.ready.lock().unwrap() = Some((exp, ok.clone()));
                assert!(engine.availability_snapshot(&t).await.available);
                wait_started().await;
                fs::write(&gate, "1").unwrap();
                wait_ready(&engine, &t, true).await;
                let calls_before = calls();
                fs::remove_file(&gate).unwrap();
                let _ = fs::remove_file(&started);
                *engine.ready.lock().unwrap() = Some((exp, ok.clone()));
                assert!(engine.availability_snapshot(&t).await.available);
                wait_started().await;
                engine.grants_missing.store(true, Ordering::SeqCst);
                engine.invalidate_readiness();
                assert_eq!(engine.availability_snapshot(&t).await.code, PERMISSION_PENDING_CODE);
                assert!(engine.grants_missing.load(Ordering::SeqCst));
                let full = engine.readiness(&t);
                tokio::pin!(full);
                for _ in 0..4 {
                    tokio::select! { biased; _ = &mut full => panic!(), _ = tokio::task::yield_now() => {} }
                }
                fs::write(&gate, "1").unwrap();
                assert_eq!(full.await, ok);
                assert!(calls() >= calls_before + 2 && !engine.grants_missing.load(Ordering::SeqCst));
                engine.invalidate_readiness();
                fs::remove_file(&gate).unwrap();
                let nr = AppReadiness::NotReady { code: "computer_use_permission_missing", next_step: "x" };
                *engine.ready.lock().unwrap() = Some((exp, nr));
                assert_eq!(engine.availability_snapshot(&t).await.code, PERMISSION_PENDING_CODE);
                fs::write(&gate, "1").unwrap();
                wait_ready(&engine, &t, false).await;
                // Fenced readiness never caches Ready while recovery waits on inner; Full retries, Soft fails closed.
                for wait in [crate::cua::status::ProbeWait::Full, crate::cua::status::ProbeWait::Soft] {
                    engine.record_unconfirmed_stop().await;
                    let (seq0, calls0) = (engine.ready_invalidation.lock().unwrap().commit_seq, calls());
                    let hold = engine.inner.lock().await;
                    let fut = engine.readiness_waiting(wait);
                    tokio::pin!(fut);
                    let dl = Instant::now() + Duration::from_secs(10);
                    while engine.ready_invalidation.lock().unwrap().commit_seq == seq0 && Instant::now() < dl {
                        tokio::select! { biased; _ = &mut fut => panic!(), _ = tick() => {} }
                    }
                    assert!(engine.cached_readiness().is_none() && engine.ready.lock().unwrap().is_none());
                    engine.invalidate_readiness();
                    drop(hold);
                    let res = fut.await;
                    if wait == crate::cua::status::ProbeWait::Full {
                        assert!(res == ok && !engine.is_stop_fenced() && calls() >= calls0 + 2);
                    } else {
                        assert!(matches!(res, AppReadiness::NotReady { code: "driver_stop_unconfirmed", .. }) && engine.is_stop_fenced());
                    }
                }
            })
            .await;
    }
}
