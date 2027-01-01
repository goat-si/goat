//! The live frames and desktop live control providers over the engine.

use super::*;
use crate::cua::live_control::TypingFocus;
use crate::cua::window_focus::{self, Way};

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
        let target = engine.resolve_live_target(watch);
        let candidate_key = target
            .as_ref()
            .map(|t| app_key(t.bundle_id.as_deref().unwrap_or(&t.app_id)));
        let live_app = candidate_key.as_deref().unwrap_or_default();
        let full_access_run = match engine
            .desk
            .active_run_full_access_app(&watch.thread_id, live_app)
            .await
        {
            Some(allowed) => allowed,
            None => {
                engine.desk.full_access(&watch.thread_id).await
                    && engine
                        .live_full_access_runs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&watch.thread_id)
                        .copied()
                        .unwrap_or(false)
            }
        };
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

    fn window_closed(&self, thread: &ThreadId, pid: u32, window_id: u64) {
        self.0.remove_live_target(thread, pid, window_id);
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
        if !target.owner_target_allowed() {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "This app cannot be controlled in live view.",
            ));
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
        let full_access_run = match engine
            .desk
            .active_run_full_access_app(thread_id, &candidate_key)
            .await
        {
            Some(allowed) => allowed,
            None => {
                engine.desk.full_access(thread_id).await
                    && engine
                        .live_full_access_runs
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

        let bound = {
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
        let bounds = {
            let mut live = engine
                .live_target_bounds
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let key = (thread_id.clone(), target.pid, target.window_id);
            let cached = live.get(&key).copied();
            // Off macOS each live picture brings the bounds it was taken at, so those come first.
            let bounds = if cfg!(target_os = "macos") {
                bound.or(cached)
            } else {
                cached.or(bound)
            };
            if let Some(rect) = bounds {
                live.insert(key, rect);
            }
            bounds
        };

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
        let live_key = app_key(live_info.bundle_id.as_deref().unwrap_or(&live_info.app_id));
        let shows_bound_app = !cfg!(windows)
            || crate::cua::windows_hosted::binding_holds(
                &target.driver_app_id,
                crate::cua::windows_hosted::resolve_hosted_window(
                    u64::from(target.pid),
                    target.window_id,
                )
                .as_ref(),
            );
        if !live_info.owner_target_allowed() || live_key != target.app_key || !shows_bound_app {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "The controlled window no longer belongs to the admitted app.",
            ));
        }
        Ok(())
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
        // Only an admitted live-control call may claim owner input. Older drivers
        // reject unknown fields, so require positive evidence for this exact tool.
        let mut args = args;
        if let Some(driver) = inner.driver.as_ref()
            && driver.tool_param_support(tool, "owner_input").await
                == crate::cua::driver::ToolParamSupport::Supported
        {
            args["owner_input"] = Value::Bool(true);
            args["_input_origin"] = Value::String("human".into());
        }
        // Recheck revocation and lease ownership after both driver awaits.
        check_gates(&mut inner)?;
        let explicitly_approved = engine
            .live_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|apps| apps.contains(&target.app_key));
        if !explicitly_approved {
            let active_allowed = match engine
                .desk
                .active_run_full_access_app(thread_id, &target.app_key)
                .await
            {
                Some(allowed) => allowed,
                None => {
                    engine.desk.full_access(thread_id).await
                        && engine
                            .live_full_access_runs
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
        check_gates(&mut inner)?;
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
        inner
            .foreign
            .note_input(u64::from(target.pid), foreign_input::InputSource::Person);
        for bound in inner
            .bound
            .values_mut()
            .filter(|b| b.pid == u64::from(target.pid))
        {
            bound.frames_outdated = true;
        }
        let mut forwarded = with_cursor_session_for(args, &session);
        let typing = matches!(tool, "press_key" | "type_text");
        let leases = &engine.live_control_state;
        let focus = leases.typing_focus(conn_id, thread_id, |_| {});
        // The background first, but for typing after a foreground turn. Only [second_try] lets the
        // input go out once more.
        let (mut tool, mut again) = (tool, typing && focus.front_turn.is_some());
        let (mut reply, mut person_stopped) = loop {
            // Off macOS the driver places a point in its last screenshot of the window and does not
            // notice a resize, so take that screenshot now and compare the size. A moved window is fine:
            // the driver reads its position when it sends the input.
            let mut unread = None;
            if let Some(size) = forwarded.get("coordinate_space").filter(|s| s.is_object())
                && let Some(driver) = inner.driver.as_ref()
            {
                let read = json!({
                    "pid": target.pid,
                    "window_id": target.window_id,
                    "include_accessibility_tree": false,
                    "include_screenshot": true,
                });
                let read = driver
                    .call_envelope(
                        "get_window_state",
                        with_cursor_session_for(read, &session),
                        deadline,
                    )
                    .await;
                let same_size = driver_value(&read.envelope)
                    .and_then(|state| state.get("window_bounds"))
                    .and_then(crate::cua::desktop::frames::bounds_of)
                    .is_some_and(|now| json!({"width": now.w, "height": now.h}) == *size);
                let refused = driver_error(&read.envelope, Some("get_window_state"), None)
                    .is_some()
                    || read.envelope.get("result").is_none();
                if engine.dispatch_embedded_daemon_signals(&inner, &read.envelope) {
                    return Err(LiveViewControlError::new(
                        "stopped",
                        "Computer use is stopped.",
                    ));
                }
                check_gates(&mut inner)?;
                if !same_size && !refused {
                    // The viewer keeps counting in the size it got with control, so end the control.
                    // Taking it again hands out the size of the picture shown by then.
                    engine.live_control_state.revoke_thread(thread_id);
                    return Err(LiveViewControlError::new(
                        "stale_reference",
                        "The window changed its size. Take control again.",
                    ));
                }
                unread = refused.then_some(read);
            }
            if again {
                // The driver call waits for a busy window. Wait here first, so the checks come after it.
                if let Some(driver) = inner.driver.as_ref()
                    && driver.hung_unless_stopped(target.window_id, deadline).await == Some(true)
                {
                    unread = Some(EnvelopeReply {
                        envelope: window_liveness::refusal(),
                        images: Vec::new(),
                    });
                }
            }
            // A modifier needs the foreground anyway.
            if typing
                && forwarded["delivery_mode"] == "background"
                && forwarded["modifiers"].is_null()
            {
                match window_focus::way_to_type(target.window_id, focus).await {
                    Way::Background { in_control } => {
                        leases.typing_focus(conn_id, thread_id, |f| f.seen |= in_control);
                    }
                    Way::Foreground => forwarded["delivery_mode"] = "foreground".into(),
                    Way::ClickFirst => {
                        return Err(LiveViewControlError::new(
                            "input_failed",
                            "Nothing was sent. Click into the text field first, then type.",
                        ));
                    }
                }
            }
            if typing || again {
                check_gates(&mut inner)?;
            }
            if forwarded["delivery_mode"] == "foreground"
                && !leases.may_take_front(conn_id, thread_id)
            {
                // The viewer does not show "overloaded". Typing must not get lost without a word.
                return Err(if typing {
                    LiveViewControlError::new(
                        "input_failed",
                        "Control was given back before this was typed, so it was not sent.",
                    )
                } else {
                    LiveViewControlError::new(
                        "overloaded",
                        "Control was given back before this input went out.",
                    )
                });
            }
            let Some(driver) = inner.driver.as_ref() else {
                return Err(LiveViewControlError::new(
                    "not_available",
                    "Computer use driver is unavailable.",
                ));
            };
            let reply = match unread {
                Some(refused) => refused,
                None => {
                    driver
                        .call_person_input(tool, forwarded.clone(), deadline)
                        .await
                }
            };
            let person_stopped = engine.dispatch_embedded_daemon_signals(&inner, &reply.envelope);
            CuaAppEngine::record_driver_call_outcome_for_tool(
                &mut inner,
                Some(tool),
                &reply.envelope,
            );
            let delivery = forwarded["delivery_mode"].as_str();
            let refusal =
                driver_refusal_code(&reply.envelope).map(SafeRefusalCode::parse_or_unknown);
            tracing::debug!(
                tool,
                delivery,
                ?refusal,
                "the driver answered a person's input"
            );
            let now = Some(tokio::time::Instant::now());
            if delivery == Some("foreground") {
                // The driver refuses with this code before it touches any window.
                if driver_refusal_code(&reply.envelope) != Some("foreground_user_active") {
                    leases.typing_focus(conn_id, thread_id, |f| f.front_turn = now);
                }
            } else if refusal.is_none() && matches!(tool, "click" | "drag") {
                let found = window_focus::keyboard_focus(target.window_id);
                leases.typing_focus(conn_id, thread_id, |f| {
                    *f = TypingFocus {
                        seen: found == Some(window_focus::Focus::Control),
                        clicked: now,
                        front_turn: f
                            .front_turn
                            .filter(|_| found == Some(window_focus::Focus::Nowhere)),
                    };
                });
            }
            let next = second_try(tool, &forwarded, &reply.envelope).filter(|(tool, _)| {
                // In front the driver refuses every key to a window that names no focus, after half a second.
                *tool != "press_key" || window_focus::keyboard_focus(target.window_id).is_some()
            });
            let Some((next_tool, next)) = next.filter(|_| !person_stopped) else {
                break (reply, person_stopped);
            };
            (tool, forwarded, again) = (next_tool, next, true);
        };
        drop(span);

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
            && live_input_safety_code(&reply.envelope, None).is_none()
            && engine
                .recover_dead_session_locked(&mut inner, &reply.envelope, Some(thread_id), deadline)
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && forwarded["delivery_mode"] != "foreground"
            && !driver_outcome_safety(Some(tool), &reply.envelope, Some(&forwarded)).possible_commit
        {
            check_gates(&mut inner)?;
            let Some(live_driver) = inner.driver.as_ref() else {
                return Err(LiveViewControlError::new(
                    "not_available",
                    "Computer use driver is unavailable.",
                ));
            };
            reply = live_driver
                .call_person_input(tool, forwarded, deadline)
                .await;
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
        // Examine both levels of a refusal before the generic timeout path. Diagnostics
        // can contain the person's input, so all messages below are static.
        let envelope = &reply.envelope;
        let error = driver_error(envelope, Some(tool), None);
        let safety = live_input_safety_code(envelope, error.as_ref().map(|e| e.code));
        if safety.is_none()
            && (is_driver_call_timed_out(envelope)
                || envelope.get("error").is_some()
                || envelope.get("result").is_none())
        {
            return Err(LiveViewControlError::new(
                "input_timeout",
                "Desktop app input timed out.",
            ));
        }
        if let Some(code) =
            safety.or_else(|| error.map(|err| driver_refusal_code(envelope).unwrap_or(err.code)))
        {
            return match code {
                // Keep the lease and agent exclusion. Never retry rejected input.
                "secure_input_active"
                | "private_mode"
                | "password_field_protected"
                | "computer_denylist_refused"
                | "hard_denied_app" => Err(LiveViewControlError::new(
                    "private",
                    "The driver refused input on this protected surface.",
                )),
                "aborted_by_user" | "input_cancelled" | "emergency_stopped"
                | "stopped_by_person" => {
                    engine.live_control_state.revoke_all();
                    engine.self_ui_leases.revoke_all();
                    Err(LiveViewControlError::new(
                        "stopped",
                        "Computer use was stopped.",
                    ))
                }
                "screen_locked" => {
                    engine.live_control_state.revoke_all();
                    engine.self_ui_leases.revoke_all();
                    Err(LiveViewControlError::new(
                        "paused",
                        "The computer screen is locked.",
                    ))
                }
                code if crate::cua::driver::is_input_permission_denied(code) => {
                    engine.live_control_state.revoke_thread(thread_id);
                    Err(LiveViewControlError::new(
                        "not_allowed",
                        "Permission to control this app was denied.",
                    ))
                }
                "foreground_user_active" => Err(LiveViewControlError::new(
                    "user_active",
                    "Someone is using that computer, so nothing was sent. Use the window there, or try again when nobody does.",
                )),
                "window_geometry_changed" | "window_gone" | "stale_reference" => Err(
                    LiveViewControlError::new("stale_reference", "Desktop window moved or closed."),
                ),
                _ if driver_outcome_safety(Some(tool), envelope, None).possible_commit => {
                    Err(LiveViewControlError::new(
                        "input_failed",
                        "It is not certain that this arrived. Look at the window before you do it again.",
                    ))
                }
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
        // This is only a keyboard hint for the person holding the lease. It returns no
        // field contents and leaves the agent's AX redaction and input guards untouched.
        frames.iter().any(|(token, placed)| {
            let rect = placed.frame;
            abs_x >= rect.x
                && abs_x <= rect.x + rect.w
                && abs_y >= rect.y
                && abs_y <= rect.y + rect.h
                && elements.get(token).is_some_and(|elem| elem.editable)
        })
    }
}

/// How an input of the person in control goes out once more, after the driver refused it in the
/// background and proved that nothing was sent. On Windows a wheel turn and a held modifier only
/// arrive in the foreground. Windows takes a chord with its own key itself, and other apps register
/// Ctrl+Alt chords for the whole system. A window that takes no keys may still take the character.
fn second_try(tool: &'static str, sent: &Value, reply: &Value) -> Option<(&'static str, Value)> {
    let unsent = cfg!(windows)
        && sent["delivery_mode"] == "background"
        && driver_refusal_code(reply) == Some("background_unavailable")
        && !driver_outcome_safety(Some(tool), reply, Some(sent)).possible_commit;
    if !unsent {
        return None;
    }
    let mut next = sent.clone();
    let names = sent["modifiers"].as_array();
    let held = |name: &str| names.is_some_and(|names| names.iter().any(|held| held == name));
    let (ctrl, alt) = (held("control"), held("option"));
    let chord = (ctrl || alt || held("shift")) && !(ctrl && alt) && !held("command");
    if tool == "scroll" || tool == "press_key" && chord {
        next["delivery_mode"] = "foreground".into();
        return Some((tool, next));
    }
    let text = match sent["key"].as_str().filter(|_| names.is_none())? {
        "space" => " ",
        key if key.chars().count() == 1 => key,
        _ => return None,
    };
    next["text"] = text.into();
    next["literal"] = true.into();
    next.as_object_mut()?.remove("key");
    Some(("type_text", next))
}

fn live_input_safety_code<'a>(envelope: &'a Value, classified: Option<&'a str>) -> Option<&'a str> {
    let rpc = &envelope["error"];
    let structured = &envelope["result"]["structuredContent"];
    crate::cua::driver::input_safety_code([
        classified,
        structured["code"].as_str(),
        structured["refusal"]["code"].as_str(),
        rpc["code"].as_str(),
        rpc["refusal"]["code"].as_str(),
        rpc["data"]["code"].as_str(),
        rpc["data"]["refusal"]["code"].as_str(),
    ])
}
