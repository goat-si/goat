//! The live frames and desktop live control providers over the engine.

use super::*;

#[async_trait]
impl crate::cua::live_frames::LiveControlProvider for EngineLiveControlProvider {
    async fn snapshot(
        &self,
        watch: &crate::cua::live_frames::PreviewFrameWatch,
    ) -> crate::cua::live_frames::LiveControlSnapshot {
        let engine = &self.0;
        let plan_mode = engine.desk.plan_mode(&watch.thread_id).await;
        let run_active = engine.desk.run_active(&watch.thread_id).await
            && engine.activity_handle().is_thread_active(&watch.thread_id);
        let full_access_run = match engine.desk.active_run_full_access(&watch.thread_id).await {
            Some(allowed) => allowed,
            None => {
                engine.desk.full_access(&watch.thread_id).await
                    && engine
                        .live_person_runs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&watch.thread_id)
                        .copied()
                        .unwrap_or(false)
            }
        };
        let target = engine.resolve_live_target(watch);
        let candidate_key = target
            .as_ref()
            .map(|t| app_key(t.bundle_id.as_deref().unwrap_or(&t.app_id)));
        let target_denied = candidate_key.as_deref().is_some_and(|key| {
            engine
                .live_denied
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&watch.thread_id)
                .is_some_and(|set| set.contains(key))
        });
        let target_revoked = candidate_key
            .as_deref()
            .is_some_and(|key| engine.desk.is_revoked_pending(&watch.thread_id, key));
        let approved_apps = if target_denied || target_revoked {
            Some(Vec::new())
        } else if full_access_run {
            // Privacy Rule 2: never pass an unrestricted `None` wildcard to the helper; scope
            // live frame capture strictly to the exact bound admitted target app key.
            Some(candidate_key.into_iter().collect())
        } else {
            let per_thread: Vec<String> = engine
                .live_approved
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&watch.thread_id)
                .into_iter()
                .flatten()
                .filter(|app| !engine.desk.is_revoked_pending(&watch.thread_id, app))
                .cloned()
                .collect();
            Some(per_thread)
        };
        let paused = engine.pause().is_paused();
        let emergency_stopped = engine.is_emergency_stopped();
        let session_locked = engine.is_session_locked();
        crate::cua::live_frames::LiveControlSnapshot {
            enabled: engine.is_enabled() && !plan_mode,
            frames_supported: crate::cua::status::serves(),
            emergency_stopped,
            session_locked,
            paused,
            secure_input_active: engine.is_secure_input_active(),
            private_mode_enabled: is_private_mode_enabled_from_env(),
            approved_apps,
            target,
            run_active,
        }
    }

    fn state_signal(&self) -> Arc<crate::cua::live_frames::LiveStateSignal> {
        self.0.live_frames_signal.clone()
    }

    fn target_viewport_size(
        &self,
        watch: &crate::cua::live_frames::PreviewFrameWatch,
    ) -> Option<(u32, u32)> {
        let target = self.0.resolve_live_target(watch)?;
        let bounds = self
            .0
            .live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(watch.thread_id.clone(), target.pid, target.window_id))
            .copied()?;
        if !bounds.w.is_finite() || !bounds.h.is_finite() || bounds.w <= 0.0 || bounds.h <= 0.0 {
            return None;
        }
        Some((
            bounds.w.round().clamp(1.0, 16_384.0) as u32,
            bounds.h.round().clamp(1.0, 16_384.0) as u32,
        ))
    }

    fn target_cursor(
        &self,
        watch: &crate::cua::live_frames::PreviewFrameWatch,
    ) -> Option<crate::cua::live_frames::LiveFrameCursorCandidate> {
        if self.0.current_overlay_suppression().is_some() {
            return None;
        }
        let target = self.0.resolve_live_target(watch)?;
        self.0
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live_cursor_for(&watch.thread_id, target.window_id)
    }
}

#[async_trait]
impl crate::cua::live_control::DesktopLiveControlProvider for EngineDesktopLiveControlProvider {
    async fn resolve_admitted_target(
        &self,
        thread_id: &ThreadId,
    ) -> Result<
        crate::cua::live_control::AdmittedDesktopTarget,
        goat2_host_screen::screen::live_control::LiveViewControlError,
    > {
        use goat2_host_screen::screen::live_control::LiveViewControlError;
        let engine = &self.0;
        if !engine.is_enabled() {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use is turned off on this machine.",
            ));
        }
        if engine.desk.plan_mode(thread_id).await {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "Interactive desktop control is disabled in Plan mode.",
            ));
        }
        if engine.is_emergency_stopped() {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use is emergency-stopped.",
            ));
        }
        if engine.is_session_locked() {
            return Err(LiveViewControlError::new(
                "paused",
                "The computer screen is locked.",
            ));
        }
        if engine.pause().is_paused() {
            return Err(LiveViewControlError::new(
                "paused",
                "Computer use is paused while the screen is in use on the desktop.",
            ));
        }
        let secure_input = engine.is_secure_input_active();
        if secure_input {
            return Err(LiveViewControlError::new(
                "private",
                "Sensitive content is hidden in live view.",
            ));
        }
        if !cfg!(test) && !crate::cua::status::serves() && !engine.has_configured_driver() {
            return Err(LiveViewControlError::new(
                "not_supported",
                "No desktop computer-use driver is configured on this machine.",
            ));
        }
        let run_active = engine.desk.run_active(thread_id).await
            && engine.activity_handle().is_thread_active(thread_id);
        if !run_active {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use session is no longer active on this thread.",
            ));
        }
        let watch = crate::cua::live_frames::PreviewFrameWatch {
            thread_id: thread_id.clone(),
            bundle_id: None,
            target: None,
            ask: crate::cua::live_frames::ViewerAsk::clamped(None, None),
        };
        let Some(target) = engine.resolve_live_target(&watch) else {
            return Err(LiveViewControlError::new(
                "no_tab",
                "No admitted desktop app window is bound to this thread.",
            ));
        };
        if target.pid == 0 || target.pid == std::process::id() {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "This app cannot be controlled in live view.",
            ));
        }
        if crate::cua::approvals::is_excluded(&target.app_id)
            || target
                .bundle_id
                .as_deref()
                .is_some_and(crate::cua::approvals::is_excluded)
        {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "GOAT never controls this app.",
            ));
        }
        let effective_bundle = target.bundle_id.as_deref().or(Some(target.app_id.as_str()));
        let mask = crate::cua::private_mode::DisplayMaskPolicy::default_security(
            is_private_mode_enabled_from_env(),
        )
        .with_allowed_pids([target.pid]);
        match crate::cua::private_mode::evaluate_capture_privacy(
            &mask,
            u64::from(target.pid),
            effective_bundle,
            target.window_title.as_deref(),
            secure_input,
        ) {
            crate::cua::private_mode::CapturePrivacyVerdict::Allowed => {}
            crate::cua::private_mode::CapturePrivacyVerdict::Refused {
                code: "privateMode",
                ..
            } => {
                return Err(LiveViewControlError::new(
                    "private",
                    "Sensitive content is hidden in live view.",
                ));
            }
            crate::cua::private_mode::CapturePrivacyVerdict::Refused { .. } => {
                return Err(LiveViewControlError::new(
                    "not_allowed",
                    "This app is excluded from live view.",
                ));
            }
        }
        let driver_app_id = target
            .bundle_id
            .clone()
            .unwrap_or_else(|| target.app_id.clone());
        let candidate_key = app_key(&driver_app_id);
        let target_denied = engine
            .live_denied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|set| set.contains(&candidate_key));
        let target_revoked = engine.desk.is_revoked_pending(thread_id, &candidate_key);
        if target_denied || target_revoked {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "Permission for this app was revoked or denied.",
            ));
        }
        let full_access_run = match engine.desk.active_run_full_access(thread_id).await {
            Some(allowed) => allowed,
            None => {
                engine.desk.full_access(thread_id).await
                    && engine
                        .live_person_runs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(thread_id)
                        .copied()
                        .unwrap_or(false)
            }
        };
        let explicitly_approved = engine
            .live_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|apps| apps.contains(&candidate_key));
        if !(explicitly_approved || full_access_run) {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "This app is not approved for live view control on this thread.",
            ));
        }

        let bounds = {
            let inner = engine.inner.lock().await;
            inner
                .bound
                .iter()
                .find(|((tid, _), b)| {
                    tid == thread_id
                        && b.pid == u64::from(target.pid)
                        && b.window_id == target.window_id
                })
                .and_then(|(_, b)| {
                    b.window_bounds
                        .or(b.frames_basis)
                        .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
                })
        };
        if let Some(rect) = bounds {
            engine
                .live_target_bounds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((thread_id.clone(), target.pid, target.window_id), rect);
        } else if let Some(cached) = engine
            .live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(thread_id.clone(), target.pid, target.window_id))
            .copied()
        {
            return Ok(crate::cua::live_control::AdmittedDesktopTarget {
                pid: target.pid,
                window_id: target.window_id,
                app_key: candidate_key,
                driver_app_id,
                window_bounds: Some(cached),
            });
        }

        Ok(crate::cua::live_control::AdmittedDesktopTarget {
            pid: target.pid,
            window_id: target.window_id,
            app_key: candidate_key,
            driver_app_id,
            window_bounds: bounds,
        })
    }

    fn verify_sync_gates(
        &self,
        thread_id: &ThreadId,
        target: &crate::cua::live_control::AdmittedDesktopTarget,
    ) -> Result<(), goat2_host_screen::screen::live_control::LiveViewControlError> {
        use goat2_host_screen::screen::live_control::LiveViewControlError;
        let engine = &self.0;
        if !engine.is_enabled() || engine.is_emergency_stopped() {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use is stopped.",
            ));
        }
        if engine.is_session_locked() || engine.pause().is_paused() {
            return Err(LiveViewControlError::new(
                "paused",
                "Computer use is paused.",
            ));
        }
        let secure_input = engine.is_secure_input_active();
        if secure_input {
            return Err(LiveViewControlError::new(
                "private",
                "Sensitive content is hidden in live view.",
            ));
        }
        if !engine.activity_handle().is_thread_active(thread_id) {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use session is no longer active on this thread.",
            ));
        }
        let target_denied = engine
            .live_denied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|set| set.contains(&target.app_key));
        let target_revoked = engine.desk.is_revoked_pending(thread_id, &target.app_key);
        if target_denied || target_revoked {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "Permission for this app was revoked or denied.",
            ));
        }
        let live_info = engine
            .live_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.pid == target.pid && entry.window_id == target.window_id)
                    .cloned()
            });
        let Some(live_info) = live_info else {
            return Err(LiveViewControlError::new(
                "no_tab",
                "The admitted desktop window is no longer bound to this thread.",
            ));
        };
        let effective_bundle = live_info
            .bundle_id
            .as_deref()
            .or(Some(live_info.app_id.as_str()));
        let mask = crate::cua::private_mode::DisplayMaskPolicy::default_security(
            is_private_mode_enabled_from_env(),
        )
        .with_allowed_pids([live_info.pid]);
        match crate::cua::private_mode::evaluate_capture_privacy(
            &mask,
            u64::from(live_info.pid),
            effective_bundle,
            live_info.window_title.as_deref(),
            secure_input,
        ) {
            crate::cua::private_mode::CapturePrivacyVerdict::Allowed => Ok(()),
            crate::cua::private_mode::CapturePrivacyVerdict::Refused {
                code: "privateMode",
                ..
            } => Err(LiveViewControlError::new(
                "private",
                "Sensitive content is hidden in live view.",
            )),
            crate::cua::private_mode::CapturePrivacyVerdict::Refused { .. } => Err(
                LiveViewControlError::new("not_allowed", "This app is excluded from live view."),
            ),
        }
    }

    async fn ensure_input_monitor_armed(&self) {
        let engine = &self.0;
        let deadline_ms = now_ms().saturating_add(APP_LEASE_IDLE_MS);
        engine
            .active_until
            .fetch_max(deadline_ms, std::sync::atomic::Ordering::Release);
        let mut inner = engine.inner.lock().await;
        engine.ensure_input_monitor_locked(&mut inner, true);
    }

    async fn dispatch_live_input(
        &self,
        thread_id: &ThreadId,
        target: &crate::cua::live_control::AdmittedDesktopTarget,
        conn_id: u64,
        tool: &'static str,
        args: Value,
    ) -> Result<(), goat2_host_screen::screen::live_control::LiveViewControlError> {
        use goat2_host_screen::screen::live_control::LiveViewControlError;
        let engine = &self.0;
        let check_gates = |inner: &mut Inner| -> Result<(), LiveViewControlError> {
            engine.drain_revocations(inner);
            if let Err(err) = self.verify_sync_gates(thread_id, target) {
                let host_wide_stop_or_pause = !engine.is_enabled()
                    || engine.is_emergency_stopped()
                    || engine.is_session_locked()
                    || engine.pause().is_paused();
                if host_wide_stop_or_pause {
                    engine.live_control_state.revoke_all();
                } else {
                    engine.live_control_state.revoke_thread(thread_id);
                }
                return Err(err);
            }
            if !engine.live_control_state.holds_lease(
                conn_id,
                thread_id,
                target.pid,
                target.window_id,
            ) {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            }
            Ok(())
        };

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let Ok(mut inner) = tokio::time::timeout_at(deadline, engine.inner.lock()).await else {
            return Err(LiveViewControlError::new(
                "input_timeout",
                "Desktop app input timed out.",
            ));
        };
        check_gates(&mut inner)?;
        // Pass original-case `driver_app_id` so mixed-case macOS bundle IDs (`com.apple.TextEdit`)
        // match `inner.admitted` without triggering a spurious driver restart or wiping elements.
        if let Err(err) = engine
            .driver_for_thread(
                &mut inner,
                Some(&target.driver_app_id),
                Some(thread_id),
                deadline,
            )
            .await
        {
            return Err(LiveViewControlError::new(
                "not_available",
                err.message().to_owned(),
            ));
        }
        // Re-verify ALL gates after awaiting `engine.driver(...)` (TOCTOU fence).
        check_gates(&mut inner)?;
        let explicitly_approved = engine
            .live_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|apps| apps.contains(&target.app_key));
        if !explicitly_approved {
            let active_allowed = match engine.desk.active_run_full_access(thread_id).await {
                Some(allowed) => allowed,
                None => {
                    engine.desk.full_access(thread_id).await
                        && engine
                            .live_person_runs
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(thread_id)
                            .copied()
                            .unwrap_or(false)
                }
            };
            if !active_allowed {
                engine.live_control_state.revoke_thread(thread_id);
                return Err(LiveViewControlError::new(
                    "not_allowed",
                    "This app is not approved for live view control on this thread.",
                ));
            }
        }
        // UIPI pre-refusal (Windows): the person's live input to a higher-integrity window would be
        // dropped by Windows without an error.
        if let Some(refusal) = crate::cua::uipi::preflight(target.window_id, u64::from(target.pid))
        {
            return Err(LiveViewControlError::new("not_allowed", refusal.message()));
        }
        engine.ensure_input_monitor_locked(&mut inner, true);
        let now = now_ms();
        let lease_until = now.saturating_add(APP_LEASE_IDLE_MS);
        engine
            .active_until
            .fetch_max(lease_until, std::sync::atomic::Ordering::Release);
        engine.activity_handle().touch_lease(thread_id, lease_until);
        let kinds = crate::cua::input_log::input_kinds(tool, &args);
        let call_key = format!("live_view:{}:{}:{now}", conn_id, thread_id.as_str());
        engine
            .pause()
            .agent_input_started(thread_id.as_str(), &call_key, now, &kinds);
        engine
            .window_yield
            .note_open(&call_key, Some(target.window_id));
        let span = CallSpan {
            pause: engine.pause.clone(),
            owner: thread_id.as_str().to_owned(),
            call: call_key,
            window_yield: engine.window_yield.clone(),
        };
        let session = host_cursor_session_for_generation(inner.generation);
        let Some(driver) = inner.driver.as_ref() else {
            drop(span);
            return Err(LiveViewControlError::new(
                "not_available",
                "Computer use driver is unavailable.",
            ));
        };
        let forwarded = with_cursor_session_for(args, &session);
        let mut reply = driver
            .call_envelope(tool, forwarded.clone(), deadline)
            .await;
        drop(span);
        let mut person_stopped = engine.dispatch_embedded_daemon_signals(&inner, &reply.envelope);
        CuaAppEngine::record_driver_call_outcome_for_tool(&mut inner, Some(tool), &reply.envelope);

        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            engine.handle_driver_drop_locked(&mut inner).await;
            if person_stopped || engine.is_emergency_stopped() {
                return Err(LiveViewControlError::new(
                    "stopped",
                    "Computer use is stopped.",
                ));
            }
            return Err(LiveViewControlError::new(
                "not_available",
                "Computer use driver disconnected.",
            ));
        } else if !person_stopped
            && engine
                .recover_dead_session_locked(&mut inner, &reply.envelope, Some(thread_id), deadline)
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && !driver_outcome_safety(Some(tool), &reply.envelope, Some(&forwarded)).possible_commit
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver.call_envelope(tool, forwarded, deadline).await;
            person_stopped = engine.dispatch_embedded_daemon_signals(&inner, &reply.envelope);
            CuaAppEngine::record_driver_call_outcome_for_tool(
                &mut inner,
                Some(tool),
                &reply.envelope,
            );
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                engine.handle_driver_drop_locked(&mut inner).await;
                return Err(LiveViewControlError::new(
                    "not_available",
                    "Computer use driver disconnected.",
                ));
            }
        }
        if person_stopped || engine.is_emergency_stopped() {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use is stopped.",
            ));
        }
        if is_driver_call_timed_out(&reply.envelope)
            || reply.envelope.get("error").is_some()
            || reply.envelope.get("result").is_none()
        {
            return Err(LiveViewControlError::new(
                "input_timeout",
                "Desktop app input timed out.",
            ));
        }
        let is_err = reply
            .envelope
            .get("result")
            .and_then(|r| r.get("isError"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_err {
            // Never echo raw `structuredContent.message` back to clients (may contain key names or
            // user input); map structured driver refusal codes to static host messages.
            let code = reply
                .envelope
                .get("result")
                .and_then(|r| r.get("structuredContent"))
                .and_then(|s| s.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("");
            return match code {
                "secure_input_active" | "private_mode" => {
                    engine.live_control_state.revoke_thread(thread_id);
                    Err(LiveViewControlError::new(
                        "private",
                        "Sensitive content is hidden in live view.",
                    ))
                }
                "aborted_by_user" | "emergency_stopped" => {
                    engine.live_control_state.revoke_all();
                    Err(LiveViewControlError::new(
                        "stopped",
                        "Computer use was stopped.",
                    ))
                }
                "screen_locked" => {
                    engine.live_control_state.revoke_all();
                    Err(LiveViewControlError::new(
                        "paused",
                        "The computer screen is locked.",
                    ))
                }
                "window_geometry_changed" | "window_gone" | "stale_reference" => Err(
                    LiveViewControlError::new("stale_reference", "Desktop window moved or closed."),
                ),
                _ => Err(LiveViewControlError::new(
                    "input_failed",
                    "Desktop app rejected the input.",
                )),
            };
        }
        Ok(())
    }

    async fn probe_editable(
        &self,
        thread_id: &ThreadId,
        target: &crate::cua::live_control::AdmittedDesktopTarget,
        x: f64,
        y: f64,
    ) -> bool {
        let inner = self.0.inner.lock().await;
        let Some((_, bound)) = inner.bound.iter().find(|((tid, _), b)| {
            tid == thread_id && b.pid == u64::from(target.pid) && b.window_id == target.window_id
        }) else {
            return false;
        };
        let (Some(frames), Some(elements)) =
            (bound.frames.as_ref(), bound.elements_by_token.as_ref())
        else {
            return false;
        };
        // Fail closed when window basis is unknown rather than comparing window-local points
        // against screen-absolute AX frames.
        let Some(basis) = bound
            .frames_basis
            .or(bound.window_bounds)
            .or(target.window_bounds)
        else {
            return false;
        };
        let (abs_x, abs_y) = (basis.x + x, basis.y + y);
        let mut found_editable = false;
        for (token, placed) in frames.iter() {
            let rect = placed.frame;
            if abs_x >= rect.x
                && abs_x <= rect.x + rect.w
                && abs_y >= rect.y
                && abs_y <= rect.y + rect.h
                && let Some(elem) = elements.get(token)
            {
                // Fail closed if ANY containing element at this point is a secure text field,
                // even when nested inside a broader editable container.
                if elem.role.eq_ignore_ascii_case("AXSecureTextField")
                    || elem.subrole.eq_ignore_ascii_case("AXSecureTextField")
                {
                    return false;
                }
                if elem.editable {
                    found_editable = true;
                }
            }
        }
        found_editable
    }
}
