//! get_window_state / get_accessibility_tree / screenshot (desktop observe).

use super::*;

/// A capture refused after the driver answered leaves no basis behind: cached_zoom needs
/// `latest_screenshot`, so the refused frame (and the driver's backing copy of it) can never be
/// cropped later. A fresh screenshot sets a new basis.
fn retire_refused_capture(inner: &mut Inner, key: &(ThreadId, String)) {
    if let Some(bound) = inner.bound.get_mut(key) {
        let (pid, wid) = (bound.pid, bound.window_id);
        if let Some(shot) = bound.latest_screenshot.take() {
            bound.screenshots.remove(&shot.region_id);
        }
        bound.snapshot_id = None;
        inner.snapshot_deltas.purge_window(key.0.as_str(), pid, wid);
        inner.ephemeral_frames.purge_window(&key.0, wid);
        inner.forget_window_screenshots(&key.0, pid, wid);
    }
}

/// The refusal a privacy verdict calls for, with the overlay suppression reason it carries.
/// Screenshots and accessibility tree reads share it, so both refuse with the same codes.
pub(super) fn privacy_refusal(verdict: CapturePrivacyVerdict) -> Option<(&'static str, AppError)> {
    match verdict {
        CapturePrivacyVerdict::Allowed => None,
        CapturePrivacyVerdict::Refused {
            code: "appNotApproved",
            ..
        } => Some((
            "app_excluded",
            not_sent(
                "app_excluded",
                "This window is excluded from screen capture by privacy mask policy.",
                "Capture only approved, non-excluded application windows.",
            ),
        )),
        CapturePrivacyVerdict::Refused { .. } => Some(("secure_input", secure_refusal())),
    }
}

impl CuaAppEngine {
    /// What a privacy refusal of the bound window does, before or after a driver read: every read
    /// the window keeps is forgotten (nothing may be paged, searched or acted on later), a window
    /// refused for what it is (private or excluded, apart from secure input) leaves live view so
    /// no stale title can admit its frames, and the overlay is hidden.
    fn refuse_bound_window(
        &self,
        thread: &ThreadId,
        bound: &mut BoundWindow,
        observations: &mut crate::cua::desktop::observations::ScreenObservations,
        mask_policy: &DisplayMaskPolicy,
        window_title: Option<&str>,
        reason: &'static str,
    ) {
        forget_reads(bound, observations);
        bound.forget_last_screenshot();
        let window_refused = evaluate_capture_privacy(
            mask_policy,
            bound.pid,
            bound.bundle_id.as_deref(),
            window_title,
            false,
        ) != CapturePrivacyVerdict::Allowed;
        if window_refused && let Ok(pid32) = u32::try_from(bound.pid) {
            self.remove_live_target(thread, pid32, bound.window_id);
        }
        self.suppress_overlay_for_privacy(reason);
    }

    pub(super) async fn observe(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
        capture: bool,
    ) -> Result<AppReply, AppError> {
        self.observe_as(inner, ctx, args, capture, final_frame::Admission::Ask)
            .await
    }

    pub(super) async fn observe_as(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
        capture: bool,
        admission: final_frame::Admission,
    ) -> Result<AppReply, AppError> {
        // Text-only mode: refuse pixel captures and explicit OCR (via either snake_case or
        // camelCase alias, even if the other alias is null/false) before any window lookup,
        // driver launch, or overlay change.
        let screen_capture_enabled = self.screen_capture_enabled();
        let requested_ocr = args.as_object().is_some_and(|m| {
            matches!(m.get("include_ocr"), Some(Value::Bool(true)))
                || matches!(m.get("includeOcr"), Some(Value::Bool(true)))
        });
        if !screen_capture_enabled && (capture || requested_ocr) {
            return Err(Self::screen_capture_disabled_error());
        }
        if let Some(map) = args.as_object() {
            crate::cua::desktop::observe::delta::delta_only(capture, map)
                .map_err(|e| app_error(&e.error))?;
        }
        let (app, target_pid, target_window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound
                    .bundle_id
                    .clone()
                    .unwrap_or_else(|| bound.app_id.clone()),
                bound.pid,
                bound.window_id,
            )
        };
        if let Some(err) = self.check_host_pid_exclusion(target_pid) {
            return Err(err);
        }
        // The picture at a run's end uses the driver and admission its last input had. It is optional, so its
        // failure repairs, restarts and marks nothing: the next call finds the driver as it was.
        let optional = admission == final_frame::Admission::LastInput;
        if admission == final_frame::Admission::Ask {
            self.approved(inner, ctx, &app).await?;
            self.activity_handle().touch_session(&ctx.thread);
            // Promote the admitted target window before driver dispatch (matching `input`) so live
            // preview cards immediately follow window switches even while the driver call is pending
            // or if it later returns an error.
            if target_window_id > 0
                && let Ok(pid32) = u32::try_from(target_pid)
            {
                self.promote_live_target(&ctx.thread, pid32, target_window_id);
            }
            self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
                .await?;
        }
        let generation = inner.generation;
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        if capture && args_map.get("cached_zoom") == Some(&Value::Bool(true)) {
            return self.cached_zoom(inner, ctx, args_map, generation).await;
        }
        let shot = shot_ingest::window_shot(capture, args_map).map_err(|e| *e)?;
        let known_windows: Option<Vec<WindowEntry>> = inner
            .cell_trackers
            .get(&(ctx.thread.clone(), ctx.cell_id.clone()))
            .and_then(|t| t.hints(target_pid))
            .map(<[WindowEntry]>::to_vec)
            .or_else(|| {
                Self::bound_key(ctx)
                    .and_then(|k| inner.bound.get(&k))
                    .and_then(|b| b.bound_windows.clone())
            })
            .or_else(|| {
                inner
                    .bound_windows_cache
                    .get(&(ctx.thread.clone(), target_pid))
                    .map(|(_, w)| w.clone())
            });
        // What the host already knows the bound window is called (its listing, or the title a
        // previous read saw), so a tree read of a window known to be private is refused before
        // the driver is asked for it.
        let known_title = known_windows
            .as_deref()
            .and_then(|windows| windows.iter().find(|w| w.window_id == target_window_id))
            .map(|w| w.title.clone())
            .filter(|title| !title.is_empty())
            .or_else(|| {
                u32::try_from(target_pid)
                    .ok()
                    .and_then(|pid32| self.live_target_title(&ctx.thread, pid32, target_window_id))
            });
        let Inner {
            driver,
            bound,
            observations,
            epoch,
            snapshot_deltas,
            ephemeral_frames,
            ..
        } = inner;
        let Some(driver) = driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let bound = bound
            .get_mut(&key)
            .ok_or_else(super::errors_redaction::not_bound)?;
        let (overlay_pid, overlay_window_id) = (bound.pid, bound.window_id);
        let bound_bundle_id = bound.bundle_id.clone();
        if bound.connection_generation != generation {
            bound.connection_generation = generation;
        }
        let mask_policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env())
            .with_allowed_pids(u32::try_from(overlay_pid).ok());
        // Admission before the driver is asked: an excluded app or secure input refuses both a
        // screenshot and a tree read, and a tree read of a window known to be private refuses too.
        // The refusal also retires what earlier admitted reads of the window kept.
        let admission_title = if capture {
            None
        } else {
            known_title.as_deref()
        };
        let os_secure_now = self.is_secure_input_active();
        let pre_partial_secure_allowed = capture
            && os_secure_now
            && !mask_policy.should_mask_window(overlay_pid, bound_bundle_id.as_deref())
            && self
                .effective_secure_input_owner_pid()
                .is_some_and(|owner_pid| u64::from(owner_pid) == overlay_pid)
            && {
                let pre_basis = bound
                    .latest_screenshot
                    .as_ref()
                    .map(|s| s.basis)
                    .or(bound.window_bounds)
                    .or(bound.frames_basis);
                let (pre_rects, pre_focused, pre_basis_unknown) =
                    collect_bound_window_secure_state(Some(&*bound), pre_basis);
                pre_focused && !pre_rects.is_empty() && !pre_basis_unknown
            };
        if let Some((reason, error)) = privacy_refusal(evaluate_capture_privacy(
            &mask_policy,
            overlay_pid,
            bound_bundle_id.as_deref(),
            admission_title,
            os_secure_now && !pre_partial_secure_allowed,
        )) {
            self.refuse_bound_window(
                &ctx.thread,
                bound,
                observations.entry(ctx.thread.clone()).or_default(),
                &mask_policy,
                admission_title,
                reason,
            );
            snapshot_deltas.purge_window(ctx.thread.as_str(), overlay_pid, overlay_window_id);
            ephemeral_frames.purge_window(&ctx.thread, overlay_window_id);
            inner.forget_window_screenshots(&ctx.thread, overlay_pid, overlay_window_id);
            return Err(error);
        }
        // Spans the driver call of a screenshot and of a tree read alike: secure input that turns
        // on while the driver works refuses the result once it is back.
        let mut watch = Some(self.start_secure_watch());
        let call = ObserveCall {
            capture,
            call_id: ctx.call_id,
            cell_id: ctx.cell_id.clone(),
            deadline_ms: deadline_ms(ctx.deadline),
            tree_bytes: ctx.limits.tree_bytes as usize,
            return_bytes: ctx.limits.return_bytes as usize,
            // The pinned Linux driver rejects an explicit screenshot format.
            jpeg: !cfg!(target_os = "linux"),
            model_fit: false,
            notifications_ok: self.refuse_window_yield(Some(overlay_window_id)).is_ok(),
            person_inputs: self.window_yield.person_inputs(),
        };
        let empty = Map::new();
        let mut normalized_args: Option<Map<String, Value>> = None;
        let args = if !capture && !screen_capture_enabled {
            let mut m = args.as_object().cloned().unwrap_or_default();
            // Reject invalid non-bool/non-null types via `read_extras`, while normalizing
            // omitted / `null` / `false` aliases so OCR is never enabled in text-only mode and
            // `"include_ocr": false` is only emitted when the running driver advertises it.
            let bad_ocr_type = [m.get("include_ocr"), m.get("includeOcr")]
                .into_iter()
                .flatten()
                .any(|v| !v.is_null() && !v.is_boolean());
            if !bad_ocr_type {
                m.remove("include_ocr");
                m.remove("includeOcr");
                match driver
                    .tool_param_support("get_window_state", "include_ocr")
                    .await
                {
                    crate::cua::driver::ToolParamSupport::Supported => {
                        m.insert("include_ocr".into(), json!(false));
                    }
                    // Omitting `include_ocr` is safe only on Linux with the audited pinned
                    // `cua-driver` release (zero OCR in `platform-linux`) whose verified schema
                    // declares `include_screenshot` (always `false` on tree reads). macOS/Windows
                    // require `include_ocr` in the schema so `"include_ocr": false` is sent.
                    crate::cua::driver::ToolParamSupport::Unsupported
                        if crate::cua::driver::driver_version_confirms_no_implicit_ocr(
                            driver.version(),
                        ) && driver
                            .tool_param_support("get_window_state", "include_screenshot")
                            .await
                            == crate::cua::driver::ToolParamSupport::Supported => {}
                    crate::cua::driver::ToolParamSupport::Unsupported
                    | crate::cua::driver::ToolParamSupport::Unverifiable => {
                        let token = SafeRefusalCode::parse_or_unknown("driver_schema_unverifiable");
                        return Err(Self::screen_capture_disabled_error()
                            .with_raw_code(token.clone())
                            .with_detail(token));
                    }
                }
            }
            normalized_args.insert(m)
        } else {
            args.as_object().unwrap_or(&empty)
        };
        let mut deps = ObserveDeps {
            observations: observations.entry(ctx.thread.clone()).or_default(),
            known_windows: known_windows.as_deref(),
            epoch,
        };
        // Restored only after the capture settled and its picture passed privacy, redaction, and
        // safety-blocker checks.
        let mut capture_overlay: Option<CaptureOverlayGuard> = None;
        let mut deferred_driver_cursor_restore: Option<String> = None;
        let mut pre_capture_cursor_synced: Option<(u64, HostCursorConfig)> = None;
        let capture_safety_generation = self.pause().safety_generation();
        let capture_stop_mark = self.capture_stop_mark();
        let observe_result = if capture {
            let target_id =
                self.bind_overlay_target(ctx, overlay_window_id, overlay_pid, &app, Some(&*bound));
            // Confirm BOTH the native helper fd 3 overlay (v1 ComputerUseCaptureHide.ts:8-31;
            // ScreenCaptureKit ignores window sharing flags) and the driver cursor are hidden
            // BEFORE every screenshot. Enqueue the fd 3 capture hide while holding
            // `overlay_bridge` so no concurrent settings redraw or phase event can overtake it.
            let (mut capture_guard, hide_wait, hide_cmd) = CaptureOverlayGuard::enter_and_enqueue(
                self.overlay_bridge.clone(),
                self.active_kill.clone(),
                self.capture_cancel_dirty.clone(),
                driver,
            );
            let configured_hide_timeout = *self
                .overlay_hide_ack_timeout
                .read()
                .unwrap_or_else(|e| e.into_inner());
            let hide_timeout = configured_hide_timeout.min(
                ctx.deadline
                    .saturating_duration_since(tokio::time::Instant::now()),
            );
            let mut hide_outcome = hide_wait.wait(hide_timeout).await;
            if !matches!(
                hide_outcome,
                OverlayHideOutcome::NoChannel | OverlayHideOutcome::Confirmed
            ) {
                if !matches!(hide_outcome, OverlayHideOutcome::ChannelClosed) {
                    let retry_timeout = configured_hide_timeout.min(
                        ctx.deadline
                            .saturating_duration_since(tokio::time::Instant::now()),
                    );
                    if !retry_timeout.is_zero() {
                        hide_outcome = driver.send_overlay_and_wait(hide_cmd, retry_timeout).await;
                    }
                }
                if !matches!(
                    hide_outcome,
                    OverlayHideOutcome::NoChannel | OverlayHideOutcome::Confirmed
                ) {
                    capture_guard.abort_hide_unconfirmed();
                    tracing::warn!(
                        target: "goat2_host::cua::engine",
                        outcome = ?hide_outcome,
                        "refusing screenshot capture: native helper overlay hide was not confirmed"
                    );
                    if matches!(hide_outcome, OverlayHideOutcome::ChannelClosed)
                        || inner
                            .driver
                            .as_ref()
                            .is_some_and(CuaDriver::is_connection_lost)
                    {
                        self.handle_driver_drop_locked(inner).await;
                    }
                    return Err(crate::cua::cursor_sync::cursor_hide_unconfirmed_error());
                }
            }
            capture_guard.mark_hide_confirmed();
            // Paused only once the helper confirmed the hide, so a refused capture leaves the
            // agent cursor where it was.
            self.pause_cursor_target_by_key(&key, CursorHideReason::Capture);
            capture_guard.mark_capture_started();
            let mut evict_bound = false;
            let session = host_cursor_session_for_generation(generation);
            let hide_state = match confirm_cursor_hidden_for(driver, &session, ctx.deadline).await {
                Ok(state) => state,
                Err(hide_err) => {
                    inner.cursor_synced = None;
                    let _ = watch
                        .take()
                        .map(|w| w.finish(|| self.is_secure_input_active()));
                    if hide_err.transport_lost
                        || inner
                            .driver
                            .as_ref()
                            .is_some_and(CuaDriver::is_connection_lost)
                    {
                        capture_guard.suppress("capture_error");
                        self.handle_driver_drop_locked(inner).await;
                        if inner.unconfirmed_stop_fence {
                            self.capture_cancel_dirty
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                    } else if optional {
                        capture_guard.suppress("capture_error");
                    } else if hide_err.session_dead {
                        capture_guard.suppress("capture_error");
                        let dead_env = json!({
                            "result": {
                                "isError": true,
                                "structuredContent": {"code": "session_ended"}
                            }
                        });
                        let _ = self
                            .recover_dead_session_locked(
                                inner,
                                &dead_env,
                                Some(&ctx.thread),
                                ctx.deadline,
                            )
                            .await;
                    } else {
                        self.capture_cancel_dirty
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                        capture_guard.suppress("capture_error");
                    }
                    return Err(hide_err.error);
                }
            };
            // Invalidate `cursor_synced` the moment the driver cursor is confirmed hidden on the
            // driver-owned cursor path so any early return (error, privacy refusal, redaction
            // failure, safety blocker, or task cancellation) never leaves a stale cache entry
            // pretending the driver cursor is enabled. When the helper owns the overlay (fd 3),
            // the driver's native cursor is already synced disabled and `CaptureOverlayGuard`
            // owns the overlay lifecycle.
            if hide_state == CursorHideConfirmation::Hidden && !driver.helper_owns_overlay() {
                pre_capture_cursor_synced = inner.cursor_synced.take();
                deferred_driver_cursor_restore = Some(session.clone());
            }
            let mut via = ObserveVia::new(self, driver, session.clone());
            via.revives = !optional;
            let captured = run_observe(&via, &mut deps, bound, &call, args)
                .await
                .map_err(|error| {
                    if error.evict_target {
                        deps.observations.evict_target(&key.1);
                        evict_bound = true;
                    }
                    app_error(&error.error)
                });
            let (timed_out, settled, session_revived, session_dead_unrevived) = via.snapshot();
            ObserveVia::apply_stats(inner, timed_out && !optional, settled);
            if session_revived {
                inner.session_recycle_pending = false;
                inner.cursor_synced = None;
                pre_capture_cursor_synced = None;
            }
            match captured {
                Ok(value) => {
                    if inner
                        .driver
                        .as_ref()
                        .is_some_and(CuaDriver::is_connection_lost)
                    {
                        capture_guard.disarm_without_restore();
                        deferred_driver_cursor_restore = None;
                        self.handle_driver_drop_locked(inner).await;
                    } else {
                        // Restore waits for SecureWatch + evaluate_capture_privacy + redaction +
                        // safety-blocker checks below.
                        capture_overlay = Some(capture_guard);
                    }
                    Ok(value)
                }
                Err(error) => {
                    let _ = watch
                        .take()
                        .map(|w| w.finish(|| self.is_secure_input_active()));
                    if evict_bound {
                        if let Some(removed) =
                            inner.drop_bound_target(&ctx.thread, &key.1, "invalidated")
                            && let Ok(pid32) = u32::try_from(removed.pid)
                        {
                            self.remove_live_target(&ctx.thread, pid32, removed.window_id);
                        }
                        let mut bridge = self
                            .overlay_bridge
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let mut hide_cmd = bridge.unbind_target(&ctx.thread, &target_id);
                        let win_key = format!("window:{overlay_window_id}");
                        if win_key != target_id {
                            let next = bridge.unbind_target(&ctx.thread, &win_key);
                            hide_cmd = hide_cmd.or(next);
                        }
                        if key.1 != target_id && key.1 != win_key {
                            let next = bridge.unbind_target(&ctx.thread, &key.1);
                            hide_cmd = hide_cmd.or(next);
                        }
                        if let Some(cmd) = hide_cmd {
                            self.send_active_overlay(cmd);
                        }
                    }
                    if inner
                        .driver
                        .as_ref()
                        .is_some_and(CuaDriver::is_connection_lost)
                    {
                        capture_guard.suppress("capture_error");
                        self.handle_driver_drop_locked(inner).await;
                        if inner.unconfirmed_stop_fence {
                            self.capture_cancel_dirty
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                    } else if session_dead_unrevived && !optional {
                        capture_guard.suppress("capture_error");
                        let _ = self
                            .apply_unrevived_session_dead_locked(inner, Some(&ctx.thread))
                            .await;
                    } else {
                        // Capture errored before evaluate_capture_privacy returned Allowed;
                        // never resurrect the overlay or driver cursor, and mark the driver dirty
                        // when the capture outcome may still be unsettled so the next call
                        // recycles it.
                        if !evict_bound && !optional {
                            self.capture_cancel_dirty
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        capture_guard.suppress("capture_error");
                    }
                    return Err(error);
                }
            }
        } else {
            let target_id =
                self.bind_overlay_target(ctx, overlay_window_id, overlay_pid, &app, Some(&*bound));
            if !self
                .overlay_hub_wired
                .load(std::sync::atomic::Ordering::Acquire)
            {
                self.show_overlay_for_with_point(
                    driver,
                    Some(&ctx.thread),
                    Some(ctx.run_id.as_str()),
                    overlay_window_id,
                    overlay_pid,
                    &app,
                    "thinking",
                    None,
                    None,
                    None,
                );
            }
            let session = host_cursor_session_for_generation(generation);
            let via = ObserveVia::new(self, driver, session);
            let res = run_observe(&via, &mut deps, bound, &call, args).await;
            let (timed_out, settled, session_revived, session_dead_unrevived) = via.snapshot();
            ObserveVia::apply_stats(inner, timed_out, settled);
            if session_revived {
                inner.session_recycle_pending = false;
                inner.cursor_synced = None;
            }
            if session_dead_unrevived {
                let _ = self
                    .apply_unrevived_session_dead_locked(inner, Some(&ctx.thread))
                    .await;
            }
            if let Err(error) = &res
                && error.evict_target
            {
                if let Some(removed) = inner.drop_bound_target(&ctx.thread, &key.1, "invalidated")
                    && let Ok(pid32) = u32::try_from(removed.pid)
                {
                    self.remove_live_target(&ctx.thread, pid32, removed.window_id);
                }
                self.hide_cursor_target_by_key(&key, CursorHideReason::Ended);
                let mut bridge = self
                    .overlay_bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mut hide_cmd = bridge.unbind_target(&ctx.thread, &target_id);
                let win_key = format!("window:{overlay_window_id}");
                if win_key != target_id {
                    let next = bridge.unbind_target(&ctx.thread, &win_key);
                    hide_cmd = hide_cmd.or(next);
                }
                if key.1 != target_id && key.1 != win_key {
                    let next = bridge.unbind_target(&ctx.thread, &key.1);
                    hide_cmd = hide_cmd.or(next);
                }
                if let Some(cmd) = hide_cmd {
                    self.send_active_overlay(cmd);
                }
            }
            if let Some(live_driver) = inner.driver.as_ref() {
                self.flush_daemon_cursor_forgets(live_driver).await;
            }
            res
        };
        match observe_result {
            Ok(outcome) => {
                let mut value = outcome.value;
                let observed_title = outcome.window_title.clone().or_else(|| {
                    value
                        .get("window")
                        .and_then(|w| w.get("title"))
                        .or_else(|| value.get("title"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
                if !capture {
                    // The tree is back: judge it before any of it leaves or is kept. Refuse when
                    // secure input was on at any point of the read, or the window it came from is
                    // private/excluded by the title it was read under.
                    let saw_secure = watch
                        .take()
                        .is_none_or(|w| w.finish(|| self.is_secure_input_active()));
                    let tree_title = observed_title.as_deref().or(known_title.as_deref());
                    if let Some((reason, error)) = privacy_refusal(evaluate_capture_privacy(
                        &mask_policy,
                        overlay_pid,
                        bound_bundle_id.as_deref(),
                        tree_title,
                        saw_secure,
                    )) {
                        // Nothing the refused read produced stays, and its title is never
                        // recorded.
                        if let Some(b) = inner.bound.get_mut(&key) {
                            let (b_pid, b_wid) = (b.pid, b.window_id);
                            self.refuse_bound_window(
                                &ctx.thread,
                                b,
                                inner.observations.entry(ctx.thread.clone()).or_default(),
                                &mask_policy,
                                tree_title,
                                reason,
                            );
                            inner
                                .snapshot_deltas
                                .purge_window(ctx.thread.as_str(), b_pid, b_wid);
                            inner.ephemeral_frames.purge_window(&ctx.thread, b_wid);
                            inner.forget_window_screenshots(&ctx.thread, b_pid, b_wid);
                        } else {
                            self.suppress_overlay_for_privacy(reason);
                        }
                        return Err(error);
                    }
                    // Admitted: a window a refusal took out of live view comes back.
                    if let Some(b) = inner.bound.get(&key) {
                        self.restore_live_target_if_missing(
                            &ctx.thread,
                            b,
                            observed_title.as_deref(),
                        );
                    }
                }
                let active_window_id = inner
                    .bound
                    .get(&key)
                    .map_or(overlay_window_id, |b| b.window_id);
                if active_window_id != overlay_window_id
                    && let Some(b) = inner.bound.get(&key)
                {
                    let (app_id, bundle_id, is_explicit) =
                        (b.app_id.clone(), b.bundle_id.clone(), b.explicit_window_id);
                    inner.bindings.insert(
                        (ctx.thread.clone(), overlay_pid, active_window_id),
                        (app_id.clone(), bundle_id.clone()),
                    );
                    if !is_explicit {
                        inner.implicit_window_bindings.insert((
                            ctx.thread.clone(),
                            overlay_pid,
                            active_window_id,
                        ));
                    }
                    if active_window_id > 0
                        && let Ok(pid32) = u32::try_from(overlay_pid)
                    {
                        self.record_live_target(crate::cua::live_frames::LiveTargetInfo {
                            thread_id: ctx.thread.clone(),
                            pid: pid32,
                            window_id: active_window_id,
                            app_id,
                            bundle_id,
                            app_name: None,
                            window_title: observed_title.clone(),
                            updated_at_ms: now_ms(),
                        });
                        if overlay_window_id > 0 {
                            self.remove_live_target(&ctx.thread, pid32, overlay_window_id);
                        }
                    }
                }
                if let Ok(pid32) = u32::try_from(overlay_pid) {
                    if let Some(title) = observed_title.as_deref() {
                        self.update_live_target_title(&ctx.thread, pid32, active_window_id, title);
                    }
                    if let Some(rect) = inner.bound.get(&key).and_then(|b| {
                        b.window_bounds
                            .or(b.frames_basis)
                            .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
                    }) {
                        self.live_target_bounds
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert((ctx.thread.clone(), pid32, active_window_id), rect);
                    }
                }
                let shot_basis = inner.bound.get(&key).and_then(|b| {
                    b.latest_screenshot
                        .as_ref()
                        .map(|s| s.basis)
                        .or(b.window_bounds)
                        .or(b.frames_basis)
                });
                let mut focused_secure = false;
                let mut basis_unknown_with_secure = false;
                let mut redact_rects = if let Some(map) = value.as_object_mut() {
                    if capture {
                        let (reply_rects, reply_focused, reply_basis_unknown) =
                            extract_capture_reply_secure_state(map, shot_basis);
                        focused_secure |= reply_focused;
                        basis_unknown_with_secure |= reply_basis_unknown;
                        reply_rects
                    } else {
                        let _ = scrub_secure_elements_in_tree(map);
                        if has_focused_secure_element(map) {
                            focused_secure = true;
                        }
                        let mut rects = extract_secure_redact_rects(map);
                        for existing in extract_existing_redact_rects(map) {
                            push_unique_redact_rect(&mut rects, existing);
                        }
                        rects
                    }
                } else {
                    Vec::new()
                };
                if capture {
                    let (bound_rects, bound_focused, bound_basis_unknown) =
                        collect_bound_window_secure_state(inner.bound.get(&key), shot_basis);
                    focused_secure |= bound_focused;
                    basis_unknown_with_secure |= bound_basis_unknown;
                    for rect in bound_rects {
                        push_unique_redact_rect(&mut redact_rects, rect);
                    }
                }
                if !redact_rects.is_empty()
                    && let Some(map) = value.as_object_mut()
                {
                    map.insert("redactRects".into(), json!(redact_rects));
                }
                if !capture {
                    self.refresh_menubar_shortcuts_if_needed(inner, &key, overlay_pid)
                        .await;
                    Self::apply_snapshot_delta_after_observe(
                        inner,
                        &ctx.thread,
                        &key,
                        args_map,
                        &mut value,
                    );
                    self.apply_display_layout_guard(args_map, shot_basis, &mut value)?;
                    return Ok(AppReply {
                        value,
                        effect: Effect::NotSent,
                        image: None,
                    });
                }
                // Tier B partial masking (D054): when a focused AXSecureTextField lives in a
                // non-excluded bound app with valid `redact_rects` covering every secure field
                // (and `!basis_unknown_with_secure`), run partial `redact_image_bytes` instead of
                // refusing the entire screenshot — provided any OS/helper secure-input signal
                // belongs to this bound PID (never a foreign or unknown process).
                let watch_saw_secure = watch
                    .take()
                    .is_none_or(|w| w.finish(|| self.is_secure_input_active()));
                let window_masked =
                    mask_policy.should_mask_window(overlay_pid, bound_bundle_id.as_deref());
                let private_title = mask_policy.private_mode_enabled
                    && observed_title.as_deref().is_some_and(|title| {
                        crate::cua::private_mode::is_private_browsing_title(
                            title,
                            bound_bundle_id.as_deref(),
                        )
                    });
                let secure_owner_matches = !watch_saw_secure
                    || self
                        .effective_secure_input_owner_pid()
                        .is_some_and(|owner_pid| u64::from(owner_pid) == overlay_pid);
                let partial_secure_allowed = !window_masked
                    && !private_title
                    && focused_secure
                    && !redact_rects.is_empty()
                    && !basis_unknown_with_secure
                    && secure_owner_matches;
                let saw_secure = (focused_secure || watch_saw_secure) && !partial_secure_allowed;
                if let Some((reason, error)) = privacy_refusal(evaluate_capture_privacy(
                    &mask_policy,
                    overlay_pid,
                    bound_bundle_id.as_deref(),
                    observed_title.as_deref(),
                    saw_secure,
                )) {
                    if let Some(guard) = capture_overlay.take() {
                        guard.suppress(reason);
                    }
                    retire_refused_capture(inner, &key);
                    return Err(error);
                }
                // Admitted: a window a refused tree read took out of live view comes back.
                if let Some(b) = inner.bound.get(&key) {
                    self.restore_live_target_if_missing(&ctx.thread, b, observed_title.as_deref());
                }
                let image = if let Some((picture, metadata)) = outcome.image.as_ref() {
                    let mime_type = crate::screen::app_port::APP_IMAGE_MIME_TYPES
                        .into_iter()
                        .find(|m| *m == picture.mime_type);
                    let decoded = mime_type.and_then(|mime| {
                        use base64::Engine as _;
                        base64::engine::general_purpose::STANDARD
                            .decode(&picture.data_base64)
                            .ok()
                            .map(|bytes| (mime, bytes))
                    });
                    if redact_rects.is_empty() && !basis_unknown_with_secure {
                        decoded.and_then(|(mime_type, bytes)| {
                            let image_ref = value.get("imageRef")?.as_str()?.to_owned();
                            Some(AppImage {
                                image_ref,
                                mime_type,
                                bytes,
                            })
                        })
                    } else {
                        // Server-side pixel blackout for every secure/password region; fail closed
                        // (drop image with structured refusal) on any decode/bounds/encode failure.
                        if basis_unknown_with_secure {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            retire_refused_capture(inner, &key);
                            return Err(redaction_failed_refusal("window_basis_unknown"));
                        }
                        let Some((mime_type, raw_bytes)) = decoded else {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            retire_refused_capture(inner, &key);
                            return Err(redaction_failed_refusal("invalid_image_payload"));
                        };
                        let Some(coord_space) = screenshot_redact_coord_space(metadata, shot_basis)
                        else {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            retire_refused_capture(inner, &key);
                            return Err(redaction_failed_refusal("missing_window_bounds"));
                        };
                        if picture.width == 0 || picture.height == 0 {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            retire_refused_capture(inner, &key);
                            return Err(redaction_failed_refusal("invalid_image_dimensions"));
                        }
                        let redacted_bytes = match redact_image_bytes(
                            &raw_bytes,
                            mime_type,
                            &redact_rects,
                            coord_space,
                            Some((picture.width, picture.height)),
                            DEFAULT_REDACT_MARGIN_PX,
                        ) {
                            Ok(bytes) => bytes,
                            Err(err) => {
                                tracing::warn!(
                                    target: "goat2_host::cua::engine",
                                    reason = err.reason_code(),
                                    "dropping screenshot: server-side pixel redaction failed"
                                );
                                if let Some(guard) = capture_overlay.take() {
                                    guard.suppress("redaction_failed");
                                }
                                retire_refused_capture(inner, &key);
                                return Err(redaction_failed_refusal(err.reason_code()));
                            }
                        };
                        let Some(image_ref) = value
                            .get("imageRef")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                        else {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            retire_refused_capture(inner, &key);
                            return Err(redaction_failed_refusal("missing_image_ref"));
                        };
                        Some(AppImage {
                            image_ref,
                            mime_type,
                            bytes: redacted_bytes,
                        })
                    }
                } else {
                    None
                };
                // Last synchronous check before the frame leaves: a stop, lock or turn-off that
                // landed while the driver captured drops it (the gate only checked at entry).
                if let Some((reason, error)) = self.capture_stop_refusal(&capture_stop_mark) {
                    if let Some(guard) = capture_overlay.take() {
                        guard.suppress(reason);
                    }
                    retire_refused_capture(inner, &key);
                    return Err(error);
                }
                let restore_blocker = self.capture_restore_blocker(capture_safety_generation);
                if let Some(reason) = restore_blocker {
                    if let Some(guard) = capture_overlay.take() {
                        guard.suppress(reason);
                    }
                } else {
                    let mut driver_dropped_on_restore = false;
                    if let Some(restore_session) = deferred_driver_cursor_restore.take()
                        && let Some(live_driver) = inner.driver.as_ref()
                        && !live_driver.helper_owns_overlay()
                        && self.cursor_config().effective_enabled()
                    {
                        let restored =
                            restore_driver_cursor_for(live_driver, &restore_session).await;
                        if restored.transport_lost
                            || inner
                                .driver
                                .as_ref()
                                .is_some_and(CuaDriver::is_connection_lost)
                        {
                            driver_dropped_on_restore = true;
                            if let Some(guard) = capture_overlay.take() {
                                guard.disarm_without_restore();
                            }
                            self.handle_driver_drop_locked(inner).await;
                        } else if restored.session_dead {
                            let dead_env = json!({
                                "result": {
                                    "isError": true,
                                    "structuredContent": {"code": "session_ended"}
                                }
                            });
                            let _ = self
                                .recover_dead_session_locked(
                                    inner,
                                    &dead_env,
                                    Some(&ctx.thread),
                                    ctx.deadline,
                                )
                                .await;
                        } else if restored.restore_ok
                            && let Some(prev) = pre_capture_cursor_synced.take()
                            && prev.0 == inner.generation
                            && prev.1 == self.cursor_config()
                        {
                            inner.cursor_synced = Some(prev);
                        }
                    }
                    if !driver_dropped_on_restore && let Some(guard) = capture_overlay.take() {
                        if let Some(live_driver) = inner.driver.as_ref() {
                            let restored =
                                guard.finish_and_send(|| self.cursor_config(), live_driver);
                            if !restored
                                && !self
                                    .overlay_hub_wired
                                    .load(std::sync::atomic::Ordering::Acquire)
                            {
                                self.show_overlay_for_with_point(
                                    live_driver,
                                    Some(&ctx.thread),
                                    Some(ctx.run_id.as_str()),
                                    overlay_window_id,
                                    overlay_pid,
                                    &app,
                                    "thinking",
                                    None,
                                    None,
                                    None,
                                );
                            }
                        } else {
                            guard.disarm_without_restore();
                        }
                    }
                }
                let ephemeral =
                    crate::cua::desktop::ephemeral_screenshot::requests_ephemeral_screenshot(
                        args_map,
                    );
                let bound = inner.bound.get_mut(&key);
                let image = shot_ingest::deliver(bound, &mut value, image, &shot, ephemeral, ctx)
                    .map_err(|e| *e)?;
                if !ephemeral {
                    inner.keep_newest_screenshot(&key);
                    self.watch_screenshot_age(inner);
                }
                if image.is_none()
                    && let Some(map) = value.as_object_mut()
                {
                    map.remove("imageRef");
                }
                self.apply_display_layout_guard(args_map, shot_basis, &mut value)?;
                if ephemeral && let Some(ref img) = image {
                    Self::store_ephemeral_frame_locked(
                        inner,
                        &ctx.thread,
                        overlay_pid,
                        active_window_id,
                        img,
                    );
                }
                Ok(AppReply {
                    value,
                    effect: Effect::NotSent,
                    image,
                })
            }
            Err(error) => {
                if inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                }
                Err(app_error(&error.error))
            }
        }
    }
}
