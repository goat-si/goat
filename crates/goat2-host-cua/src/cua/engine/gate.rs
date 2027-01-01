//! Screen pause, the per-call gate, the input monitor and sending input to the driver.

use super::*;

impl CuaAppEngine {
    /// The host-wide screen pause (poison-tolerant: a panicked holder leaves a usable state).
    pub(super) fn pause(&self) -> std::sync::MutexGuard<'_, ScreenPause> {
        self.pause.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// While paused, refuse even reads with `screen_paused` before dispatch (v1
    /// ComputerUseLeaseProxy.ts `waiting_for_human`). Ask once per run. A person's Resume
    /// releases every thread and allows this call to proceed.
    pub(super) async fn hold_while_paused(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
    ) -> Result<(), AppError> {
        let Some(at) = self.pause().paused_at() else {
            return Ok(());
        };
        inner.resume_cards.retain(|(card_at, _, _)| *card_at == at);
        let mut cards = inner.resume_cards.clone();
        if !cards
            .iter()
            .any(|(_, t, r)| t == &ctx.thread && r == &ctx.run_id)
        {
            cards.push((at, ctx.thread.clone(), ctx.run_id.clone()));
        }
        for (_, thread, run) in &cards {
            if self.desk.resumed(thread, run, at).await {
                self.pause().resume(now_ms());
                inner.resume_cards.clear();
                self.live_frames_signal.bump();
                self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                return Ok(());
            }
        }
        if self
            .desk
            .ask_resume(&ctx.thread, &ctx.run_id, at)
            .await
            .is_ok()
            && !inner
                .resume_cards
                .iter()
                .any(|(_, t, r)| t == &ctx.thread && r == &ctx.run_id)
        {
            inner
                .resume_cards
                .push((at, ctx.thread.clone(), ctx.run_id.clone()));
        }
        self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        self.pause_all_cursors(CursorHideReason::HumanInput);
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        bridge.clear_active_for_suppression();
        if let Some(driver) = inner.driver.as_ref() {
            driver.send_overlay(json!({"op": "hide", "reason": "human_input"}));
        }
        drop(bridge);
        Err(Self::screen_paused_error())
    }

    /// Check pause before other threads' leases (`app_busy`). Admission opens the input
    /// monitoring window.
    pub(super) async fn gate(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        need: &AppNeed,
        now: i64,
    ) -> Result<(), AppError> {
        if !self.is_enabled() {
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if inner.unconfirmed_stop_fence && *need != AppNeed::None {
            self.pause_all_cursors(CursorHideReason::Ended);
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_active_for_suppression();
            hide_active_overlay_with_reason(&self.active_kill, "stop_unconfirmed");
            return Err(Self::driver_stop_unconfirmed_error());
        }
        let paused = Self::screen_paused_error;
        self.hold_while_paused(inner, ctx).await?;
        let mut verdict = {
            let pause = self.pause();
            admit(&pause, &inner.leases, &ctx.thread, need, now)
        };
        // A lease whose holder has no active run any more is released, its open spans end,
        // and the call is judged again.
        let mut released_stale_lease = false;
        while let Err(Refusal::Busy(busy)) = &verdict {
            if self.desk.run_active(&busy.holder).await {
                break;
            }
            let holder = busy.holder.clone();
            inner.leases.release_thread(&holder);
            inner
                .foreground_window_leases
                .retain(|(t, _, _)| t != &holder);
            released_stale_lease = true;
            self.pause().owner_ended(holder.as_str(), now_ms());
            self.hide_thread_cursors(&holder, CursorHideReason::Ended);
            self.activity_handle().clear_thread(&holder);
            verdict = {
                let pause = self.pause();
                admit(&pause, &inner.leases, &ctx.thread, need, now)
            };
        }
        if released_stale_lease {
            self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        }
        match verdict {
            Ok(()) => {}
            Err(Refusal::EmergencyStopped) => {
                self.pause_all_cursors(CursorHideReason::Ended);
                return Err(Self::emergency_stopped_error());
            }
            Err(Refusal::Paused) => {
                let paused_at = self.pause().paused_at();
                if let Some(at) = paused_at {
                    inner.resume_cards.retain(|(card_at, _, _)| *card_at == at);
                    if self
                        .desk
                        .ask_resume(&ctx.thread, &ctx.run_id, at)
                        .await
                        .is_ok()
                        && !inner
                            .resume_cards
                            .iter()
                            .any(|(_, t, r)| t == &ctx.thread && r == &ctx.run_id)
                    {
                        inner
                            .resume_cards
                            .push((at, ctx.thread.clone(), ctx.run_id.clone()));
                    }
                }
                self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                self.pause_all_cursors(CursorHideReason::HumanInput);
                {
                    let mut bridge = self
                        .overlay_bridge
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    bridge.clear_active_for_suppression();
                    if let Some(driver) = inner.driver.as_ref() {
                        driver.send_overlay(json!({"op": "hide", "reason": "human_input"}));
                    }
                }
                return Err(paused());
            }
            Err(Refusal::Busy(_)) => {
                return Err(if *need == AppNeed::Every {
                    not_sent(
                        "app_busy",
                        "Another conversation is using the screen.",
                        "Wait for it to finish, then call again.",
                    )
                } else {
                    not_sent(
                        "app_busy",
                        "Another conversation is using this app.",
                        "Wait for it to finish, or work in another app.",
                    )
                });
            }
            Err(Refusal::Invalid) => {
                return Err(not_sent(
                    "invalid_target",
                    "The input's target is not valid.",
                    "Observe the window again and use its current references.",
                ));
            }
        }
        self.activity_handle()
            .touch_lease(&ctx.thread, now.saturating_add(APP_LEASE_IDLE_MS));
        self.ensure_input_monitor_locked(inner, false);
        Ok(())
    }

    pub(super) fn ensure_input_monitor_locked(&self, inner: &mut Inner, for_live_control: bool) {
        // Skip host polling when the helper streams native `humanInput` over fd 3.
        if inner
            .driver
            .as_ref()
            .is_some_and(CuaDriver::helper_owns_overlay)
        {
            inner.monitor = None;
            return;
        }
        if (ORDINARY_INPUT_PAUSES || for_live_control)
            && inner.monitor.as_ref().is_none_or(|m| !m.is_alive())
        {
            let (pause, active) = (self.pause.clone(), self.active_until.clone());
            let window_yield = self.window_yield.clone();
            let cursor_phases = self.cursor_phases.clone();
            let active_cursor_targets = self.active_cursor_targets.clone();
            let active_kill = self.active_kill.clone();
            let overlay_bridge = self.overlay_bridge.clone();
            let live_control_state = self.live_control_state.clone();
            let keep_running_state = self.live_control_state.clone();
            // Brief startup grace ensures `take_control_as` (which arms the monitor right before
            // inserting the lease) can never race the first 25 ms poll tick before the lease lands.
            let started_at = std::time::Instant::now();
            inner.monitor = crate::cua::human_input::InputMonitor::start_while(
                move || {
                    ORDINARY_INPUT_PAUSES
                        || keep_running_state.has_any_lease()
                        || started_at.elapsed() < Duration::from_secs(2)
                },
                move |at, kinds| {
                    // Keep `ORDINARY_INPUT_PAUSES == false` semantics intact when no desktop live-view
                    // takeover lease is held, while ALWAYS enforcing local human priority during takeover.
                    if !ORDINARY_INPUT_PAUSES && !live_control_state.has_any_lease() {
                        return;
                    }
                    if record_monitored_human_input(
                        &pause,
                        &window_yield,
                        &cursor_phases,
                        &active_cursor_targets,
                        &active,
                        &live_control_state,
                        MonitoredHumanEvent {
                            now: now_ms(),
                            at,
                            kinds,
                        },
                    ) {
                        let mut bridge = overlay_bridge.lock().unwrap_or_else(|e| e.into_inner());
                        bridge.clear_active_for_suppression();
                        hide_active_overlay_with_reason(&active_kill, "human_input");
                    }
                },
            );
            if inner.monitor.is_none() {
                tracing::warn!(target: "goat2_host::cua", "human-input monitor did not start");
            }
        }
    }

    // discipline-allow: suppression-reason moved unchanged from cua/engine.rs
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_input_raw(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        tool: &'static str,
        forwarded: Value,
        app: &str,
        window_point: Option<(f64, f64)>,
    ) -> Result<Value, AppError> {
        // Taken first so a call that stops before the driver leaves nothing for the next one.
        let clipboard_intent = inner.clipboard_intent.take();
        // Every input of an agent passes here. The steps of a batch stay in the background.
        if cfg!(windows)
            && forwarded["delivery_mode"] == "foreground"
            && forwarded
                .as_object()
                .is_some_and(crate::cua::desktop::guards::names_cmd_key)
        {
            return Err(not_sent(
                "unsupported",
                "Windows itself takes the Windows key (cmd), so the app would not get this input; nothing was sent.",
                "Use ctrl for the app's shortcuts (ctrl+c, ctrl+a), or its buttons and menus. Open another app with screen.app().",
            ));
        }
        let need = need_for(tool, &forwarded, Some(app));
        let now = now_ms();
        self.gate(inner, ctx, &need, now).await?;
        let yield_window = inner.bound.get(key).map(|bound| bound.window_id);
        self.refuse_window_yield(yield_window)?;
        self.refuse_silent_freeze(inner, ctx, key, tool).await?;
        // UIPI pre-refusal (Windows): input to a higher-integrity window is dropped by Windows
        // without an error, so refuse it before the lease, cursor, overlay or driver see it.
        if let Some(bound) = inner.bound.get(key)
            && let Some(refusal) = crate::cua::uipi::preflight(bound.window_id, bound.pid)
        {
            return Err(Self::uipi_refused_error(&refusal));
        }
        // The driver call refuses a hung window as well, but only after the cursor and the lease went to it.
        // The bound window counts here, because not every input names one.
        if let Some(window_id) = yield_window
            && let Some(driver) = inner.driver.as_ref()
        {
            match driver.hung_unless_stopped(window_id, ctx.deadline).await {
                Some(true) => return Ok(window_liveness::refusal()),
                None if self.is_emergency_stopped() => return Err(Self::emergency_stopped_error()),
                None => return Err(Self::driver_unavailable_error()),
                Some(false) => {}
            }
        }
        // Host window-stack safety baseline gate (fail-closed, zero peer metadata leak).
        self.check_live_window_stack_locked(inner, key, tool, &forwarded, window_point)?;
        self.activity_handle().touch_session(&ctx.thread);
        inner.leases.record_use(&ctx.thread, &need, now);
        inner.note_admitted_input(ctx);
        self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.pause().is_paused() {
            self.pause_all_cursors(CursorHideReason::HumanInput);
            return Err(Self::screen_paused_error());
        }
        if inner.driver.is_none() {
            return Err(Self::driver_unavailable_error());
        }
        let _overlay_tool_guard = inner.bound.get(key).map(|b| {
            let target_id = self.bind_overlay_target(ctx, b.window_id, b.pid, app, Some(b));
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_target_tool(&ctx.thread, &target_id, Some(tool));
            OverlayToolGuard {
                bridge: self.overlay_bridge.clone(),
                thread: ctx.thread.clone(),
                target_id,
            }
        });
        // Resume deferred cursor tracking. Duplicate call keys yield inert guards.
        let _resumed_cursor_guard = match (
            self.cursor_phases(),
            Self::app_cursor_target(ctx, inner.bound.get(key)),
        ) {
            (Some(phases), Some(target)) => {
                self.remember_cursor_target(&target);
                Some(phases.track(
                    &target,
                    CallKey::Text(format!("{}\u{0}{}", ctx.cell_id, ctx.call_id)),
                ))
            }
            _ => None,
        };
        if let Some(map) = forwarded.as_object() {
            let bound_ref = inner.bound.get(key);
            self.emit_cua_pointer(ctx, tool, map, window_point, bound_ref);
        }
        let hub_wired = self
            .overlay_hub_wired
            .load(std::sync::atomic::Ordering::Acquire);
        let fallback_last_point = if !hub_wired {
            let prior_point = _overlay_tool_guard.as_ref().and_then(|g| {
                self.overlay_bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .active_point_for(&ctx.thread, &g.target_id)
            });
            forwarded.as_object().and_then(|map| {
                cua_action_points(tool, map, window_point, inner.bound.get(key), prior_point)
                    .into_iter()
                    .last()
                    .map(|(pt, _)| pt)
            })
        } else {
            None
        };
        let fallback_cursor_label = if !hub_wired {
            Some(self.overlay_cursor_label(&ctx.thread, app))
        } else {
            None
        };
        let owner = ctx.thread.as_str().to_owned();
        let call_key = format!("{}:{}", ctx.cell_id, ctx.call_id);
        let kinds = crate::cua::input_log::input_kinds(tool, &forwarded);
        self.pause()
            .agent_input_started(&owner, &call_key, now, &kinds);
        self.window_yield
            .note_open(&call_key, inner.bound.get(key).map(|bound| bound.window_id));
        // Ends the call's span however the call ends: answered, or its future dropped (Stop,
        // the cell's deadline), so an open span never covers a person's input afterwards.
        let span = CallSpan {
            pause: self.pause.clone(),
            owner,
            call: call_key,
            window_yield: self.window_yield.clone(),
        };
        if let Some(pid) = inner.bound.get(key).map(|b| b.pid) {
            inner
                .foreign
                .note_input(pid, foreign_input::InputSource::Thread(ctx.thread.clone()));
            for bound in inner.bound.values_mut().filter(|b| b.pid == pid) {
                bound.frames_outdated = true;
            }
        }
        let overlay_target = inner.bound.get_mut(key).and_then(|bound| {
            // Points stay stale from a restart; an input makes them stale otherwise.
            bound
                .points_stale
                .get_or_insert(crate::cua::desktop::target_points::PointsStale::Input);
            bound.needs_settle_before_capture = true;
            bound.input_driven_at = None;
            (bound.window_id > 0).then_some((bound.pid, bound.window_id))
        });
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        if let Some((pid, window_id)) = overlay_target
            && let Ok(pid32) = u32::try_from(pid)
        {
            self.promote_live_target(&ctx.thread, pid32, window_id);
        }
        let mut acting_guard = if !hub_wired && let Some((pid, window_id)) = overlay_target {
            let active_phase = if tool == "move_cursor" {
                "moving"
            } else {
                "acting"
            };
            self.show_overlay_for_with_point(
                driver,
                Some(&ctx.thread),
                Some(ctx.run_id.as_str()),
                window_id,
                pid,
                app,
                active_phase,
                Some(tool),
                fallback_last_point,
                fallback_cursor_label.as_deref(),
            );
            self.build_overlay_show_command_with_point(
                window_id,
                pid,
                app,
                "resting",
                None,
                fallback_last_point,
                fallback_cursor_label.as_deref(),
            )
            .map(|resting_command| OverlayActingGuard {
                armed: true,
                active_kill: self.active_kill.clone(),
                pause: self.pause.clone(),
                session_locked: self.session_locked.clone(),
                capture_cancel_dirty: self.capture_cancel_dirty.clone(),
                unconfirmed_stop_fenced: self.unconfirmed_stop_fenced.clone(),
                secure_input: self.secure_input_probe(),
                resting_command,
            })
        } else {
            None
        };
        let session = host_cursor_session_for_generation(inner.generation);
        let forwarded = with_cursor_session_for(forwarded, &session);
        if let Some(map) = forwarded.as_object() {
            self.emit_daemon_pointer_cursor(
                driver,
                ctx,
                tool,
                map,
                window_point,
                inner.bound.get(key),
                None,
            )
            .await;
        }
        let mut rpc_deadline =
            self.capped_input_rpc_deadline(tokio::time::Instant::now(), ctx.deadline, &forwarded);
        // Same-cell paste: the clipboard must still hold the cell's own copy at the last moment
        // before the paste is sent; a copy reads the counter it is measured against.
        #[allow(
            clippy::result_large_err,
            reason = "AppError is the crate-wide computer-use error type"
        )]
        let clipboard_ready = || match clipboard_intent {
            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Paste { owned }) => {
                if !crate::cua::desktop::clipboard_owner::paste_still_owned(
                    owned,
                    self.pasteboard.change_count(),
                ) {
                    return Err(app_error(
                        &crate::cua::desktop::guards::clipboard_paste_refusal(),
                    ));
                }
                Ok(None)
            }
            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Copy) => {
                Ok(Some(self.pasteboard.change_count()))
            }
            None => Ok(None),
        };
        let mut copy_before = clipboard_ready()?;
        // A batch audit, approval or pause can outlive the display checked at admission.
        #[cfg(target_os = "linux")]
        if let Some(error) = self.linux_input_refusal() {
            return Err(error);
        }
        let bound_now = inner.bound.get(key);
        // Recheck stop, pause, enablement, window use and clipboard ownership before the helper
        // presses a closed menu item and again before driver fallback.
        #[allow(
            clippy::result_large_err,
            reason = "AppError is the crate-wide computer-use error type"
        )]
        let still_ready = || {
            if !self.is_enabled() {
                return Err(Self::disabled_error());
            }
            self.refuse_window_yield(yield_window)?;
            if self.is_emergency_stopped() {
                return Err(Self::emergency_stopped_error());
            }
            if self.pause().is_paused() {
                return Err(Self::screen_paused_error());
            }
            // Fitting the arguments may have listed the windows again.
            if let Some(bound) = bound_now {
                Self::refuse_unread_browser(Some(driver), bound, tool)?;
            }
            clipboard_ready()
        };
        let sent = self
            .fit_driver_args(driver, bound_now, tool, &forwarded, ctx.deadline)
            .await?;
        if sent != forwarded {
            copy_before = still_ready()?;
        }
        let mut pressed = None;
        let mut menu_item_disabled = false;
        if tool == "invoke_menu" {
            let counter = std::sync::Mutex::new(copy_before);
            let may_send = || {
                let ready = still_ready();
                if let Ok(before) = &ready {
                    *counter.lock().unwrap_or_else(|e| e.into_inner()) = *before;
                }
                ready.is_ok()
            };
            let bundle_id = inner.bound.get(key).and_then(|b| b.bundle_id.as_deref());
            match self
                .press_closed_menu(driver, bundle_id, &forwarded, ctx.deadline, &may_send)
                .await
            {
                closed_menu::ClosedMenu::Answered(envelope) => {
                    copy_before = *counter.lock().unwrap_or_else(|e| e.into_inner());
                    pressed = Some(EnvelopeReply {
                        envelope,
                        images: Vec::new(),
                    });
                }
                closed_menu::ClosedMenu::Driver { disabled } => {
                    menu_item_disabled = disabled;
                    copy_before = still_ready()?;
                    rpc_deadline = self.capped_input_rpc_deadline(
                        tokio::time::Instant::now(),
                        ctx.deadline,
                        &forwarded,
                    );
                }
            }
        }
        let by_helper = pressed.is_some();
        let mut reply = match pressed {
            Some(reply) => reply,
            None => driver.call_envelope(tool, sent.clone(), rpc_deadline).await,
        };
        drop(span);
        if copy_before.is_some() {
            inner.clipboard_copy_before = copy_before;
        }
        let mut person_stopped = if by_helper {
            // A stop ends a driver call; the helper's press cannot be called back.
            self.is_emergency_stopped()
        } else {
            let stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
            Self::record_driver_call_outcome_for_tool(inner, Some(tool), &reply.envelope);
            stopped
        };
        let mut driver_dropped = false;
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            driver_dropped = true;
            if let Some(guard) = acting_guard.as_mut() {
                guard.disarm();
            }
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped && is_session_dead_envelope(&reply.envelope) {
            let outcome = self
                .recover_dead_session_locked(
                    inner,
                    &reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await;
            match outcome {
                SessionRecoveryOutcome::RevivedOnExistingTransport => {
                    // A batch names its failed step's code for the whole call, so a dead session in
                    // a later step looks like one that refused everything.
                    let retry =
                        !driver_outcome_safety(Some(tool), &reply.envelope, Some(&forwarded))
                            .possible_commit
                            && (tool != "run_steps" || batch_ran_nothing(&reply.envelope));
                    // The retry is a new dispatch: the clipboard may have changed during recovery.
                    if retry {
                        match clipboard_intent {
                            Some(
                                crate::cua::desktop::clipboard_owner::ClipboardIntent::Paste {
                                    owned,
                                },
                            ) if !crate::cua::desktop::clipboard_owner::paste_still_owned(
                                owned,
                                self.pasteboard.change_count(),
                            ) =>
                            {
                                return Err(app_error(
                                    &crate::cua::desktop::guards::clipboard_paste_refusal(),
                                ));
                            }
                            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Copy) => {
                                inner.clipboard_copy_before = Some(self.pasteboard.change_count());
                            }
                            _ => {}
                        }
                    }
                    if retry && let Some(live_driver) = inner.driver.as_ref() {
                        let retry_deadline = self.capped_input_rpc_deadline(
                            tokio::time::Instant::now(),
                            ctx.deadline,
                            &forwarded,
                        );
                        #[cfg(target_os = "linux")]
                        if let Some(error) = self.linux_input_refusal() {
                            return Err(error);
                        }
                        reply = live_driver.call_envelope(tool, sent, retry_deadline).await;
                        person_stopped =
                            self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
                        Self::record_driver_call_outcome_for_tool(
                            inner,
                            Some(tool),
                            &reply.envelope,
                        );
                        if is_driver_connection_lost(&reply.envelope)
                            || inner
                                .driver
                                .as_ref()
                                .is_some_and(CuaDriver::is_connection_lost)
                        {
                            driver_dropped = true;
                            if let Some(guard) = acting_guard.as_mut() {
                                guard.disarm();
                            }
                            self.handle_driver_drop_locked(inner).await;
                        }
                    }
                }
                SessionRecoveryOutcome::RecycledDriver => {
                    driver_dropped = true;
                    if let Some(guard) = acting_guard.as_mut() {
                        guard.disarm();
                    }
                }
                SessionRecoveryOutcome::DeferredRecycleInFlight
                | SessionRecoveryOutcome::NotSessionDead => {}
            }
        }
        if person_stopped && driver_error(&reply.envelope, Some(tool), Some(&forwarded)).is_none() {
            if let Some(guard) = acting_guard.as_mut() {
                guard.disarm();
            }
            drop(_resumed_cursor_guard);
            return Err(AppError::new(
                "stopped_by_person",
                "A person stopped computer use.",
                Effect::Unknown,
            ));
        }
        if !driver_dropped {
            if let Some(guard) = acting_guard.as_mut() {
                guard.disarm();
            }
            if let Some((pid, window_id)) = overlay_target
                && let Some(live_driver) = inner.driver.as_ref()
            {
                let suppression = self.current_overlay_suppression();
                if suppression.is_none() {
                    if let Some(map) = forwarded.as_object() {
                        self.emit_daemon_pointer_cursor(
                            live_driver,
                            ctx,
                            tool,
                            map,
                            window_point,
                            inner.bound.get(key),
                            Some(false),
                        )
                        .await;
                    }
                    if !hub_wired {
                        self.show_overlay_for_with_point(
                            live_driver,
                            Some(&ctx.thread),
                            Some(ctx.run_id.as_str()),
                            window_id,
                            pid,
                            app,
                            "resting",
                            None,
                            fallback_last_point,
                            fallback_cursor_label.as_deref(),
                        );
                    }
                } else {
                    self.flush_daemon_cursor_forgets(live_driver).await;
                    if self.is_session_locked() {
                        live_driver.send_overlay(json!({"op": "hide", "reason": "screen_locked"}));
                    } else if !self.is_emergency_stopped() && self.pause().is_paused() {
                        live_driver.send_overlay(json!({"op": "hide", "reason": "human_input"}));
                    } else if let Some(sup) = suppression
                        .filter(|sup| !matches!(sup, OverlaySuppression::EmergencyStopped))
                    {
                        live_driver
                            .send_overlay(json!({"op": "hide", "reason": sup.hide_reason()}));
                    } else {
                        live_driver.send_overlay(json!({"op": "hide"}));
                    }
                }
            }
        }
        if let Some(bound) = inner.bound.get_mut(key) {
            let now = now_ms();
            bound.input_driven_at = Some(now);
            bound.last_input_at = Some(now);
            bound.pending_paint_freeze_check = true;
        }
        drop(_resumed_cursor_guard);
        Ok(if menu_item_disabled {
            closed_menu::name_disabled_item(reply.envelope)
        } else {
            reply.envelope
        })
    }

    /// Dispatches one input through the gates. Tier 1 Hard-Block refusals (and any error where
    /// input may have started) return `Err(AppError)`; Tier 2 Pass-Through operational/unknown
    /// pre-dispatch refusals return non-fatal `Ok(InputDispatch::PassThroughRefusal(AppReply))`.
    // discipline-allow: suppression-reason moved unchanged from cua/engine.rs
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_input(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        tool: &'static str,
        forwarded: Value,
        app: &str,
        window_point: Option<(f64, f64)>,
    ) -> Result<InputDispatch, AppError> {
        let envelope = self
            .send_input_raw(inner, ctx, key, tool, forwarded.clone(), app, window_point)
            .await?;
        let delivery = forwarded.get("delivery_mode").and_then(Value::as_str);
        let refusal = driver_refusal_code(&envelope).map(SafeRefusalCode::parse_or_unknown);
        tracing::debug!(tool, delivery, ?refusal, "the driver answered an input");
        if let Some(mut error) = driver_error(&envelope, Some(tool), Some(&forwarded)) {
            // Never rebind a mutation. For hidden or missing windows, suggest same-PID
            // candidates. If the window is visible but not key, list others front first to
            // expose modal dialogs.
            let raw_code = driver_refusal_code(&envelope);
            let ghost_mutation_candidate =
                matches!(raw_code, Some("window_not_key" | "window_id_not_found"))
                    || error.detail.as_deref() == Some("window_gone");
            if ghost_mutation_candidate
                && let Some((bound_pid, bound_wid)) = inner
                    .bound
                    .get(key)
                    .filter(|b| !b.pinned)
                    .map(|b| (b.pid, b.window_id))
                && let Some(live_driver) = inner.driver.as_ref()
                && !live_driver.is_connection_lost()
                && !self.is_emergency_stopped()
                && !self.pause().is_paused()
            {
                let probe = live_driver
                    .call_envelope("list_windows", json!({"pid": bound_pid}), ctx.deadline)
                    .await;
                let stopped = self.dispatch_embedded_daemon_signals(inner, &probe.envelope);
                if !stopped
                    && driver_error(&probe.envelope, Some("list_windows"), None).is_none()
                    && let Some(listed) =
                        parse_window_list(driver_value(&probe.envelope), bound_pid, None)
                {
                    let current_on_screen = listed
                        .iter()
                        .find(|w| w.window_id == bound_wid)
                        .is_some_and(|w| w.is_on_screen);
                    let live_candidates = if !current_on_screen {
                        crate::cua::desktop::window_replace::live_replacement_candidates(
                            bound_pid, bound_wid, &listed,
                        )
                    } else if raw_code == Some("window_not_key") {
                        crate::cua::desktop::window_replace::on_screen_alternatives(
                            bound_pid, bound_wid, &listed,
                        )
                    } else {
                        Vec::new()
                    };
                    if !live_candidates.is_empty() {
                        error.candidate_windows =
                            crate::cua::desktop::gone_hint::candidate_windows_from(
                                &live_candidates,
                                bound_wid,
                            );
                    }
                }
            }
            if can_pass_through_refusal(tool, &envelope, &forwarded, &error) {
                return Ok(InputDispatch::PassThroughRefusal(refused_app_reply(
                    &envelope, &error,
                )));
            }
            if driver_outcome_safety(Some(tool), &envelope, Some(&forwarded)).possible_commit {
                error.effect_started = true;
            }
            if crate::cua::desktop::expected_change::driver_reported_ambiguous_effect(
                &envelope, &error,
            ) {
                if tool == "set_value" {
                    let said = loggable_error(&envelope, forwarded["value"].as_str());
                    tracing::debug!(target: "goat2_host::cua::engine", said, "set_value: the driver could not say whether it wrote");
                }
                return Ok(InputDispatch::Ambiguous {
                    envelope,
                    error: Box::new(error),
                });
            }
            return Err(app_error(&error));
        }
        Ok(InputDispatch::Envelope(envelope))
    }
}

/// The driver's error text, unless it quotes something or repeats the value.
fn loggable_error<'a>(envelope: &'a Value, value: Option<&str>) -> &'a str {
    let said = envelope["result"]["content"][0]["text"].as_str();
    said.filter(|said| !said.contains(['"', '`']) && !said.contains(" '"))
        .filter(|said| value.is_some_and(|value| value.is_empty() || !said.contains(value)))
        .unwrap_or("withheld")
}

/// Whether a run_steps answer says outright that no step ran.
fn batch_ran_nothing(envelope: &Value) -> bool {
    let batch = driver_value(envelope);
    let field = |key: &str| batch.and_then(|b| b.get(key));
    field("executed").and_then(Value::as_u64) == Some(0)
        && field("steps")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
}
