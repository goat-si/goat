//! Cell windows, call_inner and the audit target.

use super::*;

impl CuaAppEngine {
    /// Remove the cell's [CellWindowTracker] after a deadline-bound final listing unless
    /// `skip_end_read` suppresses that read.
    pub async fn finish_cell_windows(
        &self,
        thread: &ThreadId,
        cell_id: &str,
        skip_end_read: bool,
        cell_deadline_ms: Option<i64>,
    ) -> Result<CellWindowsOutcome, AppError> {
        let mut inner = self.inner.lock().await;
        let tracker = inner
            .cell_trackers
            .remove(&(thread.clone(), cell_id.to_owned()));
        let Some(tracker) = tracker else {
            return Ok(CellWindowsOutcome::default());
        };
        if skip_end_read {
            return Ok(tracker.finish(None));
        }
        #[cfg(target_os = "linux")]
        if self.linux_display_refusal().is_some()
            || self
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(tracker.finish(None));
        }
        let Some(driver) = inner.driver.as_ref().filter(|d| !d.is_connection_lost()) else {
            return Ok(tracker.finish(None));
        };
        let via = DriverEvidenceVia {
            engine: self,
            driver,
        };
        finish_cell_tracker(&via, Some(&tracker), false, cell_deadline_ms)
            .await
            .map_err(|e| app_error(&e))
    }

    pub(super) async fn call_inner(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError> {
        let batch_info = args.get("batch").and_then(|b| {
            let size = b.get("size")?.as_u64()?;
            let index = b.get("index").and_then(Value::as_u64).unwrap_or(0);
            Some((index, size))
        });
        let grouped = batch_info.is_some_and(|(_, size)| size > 1);
        let batch_step = batch_info
            .filter(|_| crate::screen::app_port::is_step_batch(&args))
            .map(|(index, _)| index);
        // A grouped input's cell marker (batch: {index, size}) is for the cell's group admission
        // only; v1 strips it before any desktop call (DesktopInputPlan.ts:56 desktopCallArgs) and
        // the pinned driver refuses unknown arguments.
        let args = match args {
            Value::Object(mut map) => {
                map.remove("batch");
                Value::Object(map)
            }
            other => other,
        };
        if self.desk.plan_mode(&ctx.thread).await {
            return Err(not_sent(
                "plan_mode_read_only",
                "Computer use is refused while this thread is in Plan mode (read-only).",
                "Switch out of Plan mode before using desktop apps.",
            ));
        }
        if !self.is_enabled() {
            self.stop_for_disabled().await;
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.is_session_locked() {
            return Err(Self::screen_locked_error());
        }
        // Privacy Rule 3: block agent operations targeting this thread, PID, or app while a
        // paired person holds live-view control.
        let pre_target_pid = ctx
            .binding
            .and_then(|b| u32::try_from(b.pid).ok())
            .or_else(|| {
                args.get("pid")
                    .and_then(Value::as_u64)
                    .and_then(|p| u32::try_from(p).ok())
            });
        let pre_target_app = args
            .get("bundle_id")
            .or_else(|| args.get("bundleId"))
            .or_else(|| args.get("app_id"))
            .or_else(|| args.get("appId"))
            .or_else(|| args.get("app"))
            .and_then(Value::as_str);
        if method != AppMethod::EndForeground && goat2_contracts::is_remote_app_thread(&ctx.thread)
        {
            if let Some(tool) = args
                .get("tool")
                .or_else(|| args.get("tool_name"))
                .or_else(|| args.get("method"))
                .and_then(Value::as_str)
                && remote_proxy_guard::is_remote_blocked_tool(tool)
            {
                return Err(not_sent(
                    "remote_admin_tool_blocked",
                    "This admin or privileged tool cannot be invoked remotely.",
                    "Perform administrative steps locally on the host.",
                ));
            }
            if let Some(app) = pre_target_app
                && !crate::cua::approvals::is_excluded(app)
                && remote_proxy_guard::is_remote_blocked_app(app)
            {
                return Err(not_sent(
                    "remote_admin_tool_blocked",
                    "This admin or system app cannot be controlled remotely.",
                    "Use a non-admin application or perform this step locally on the host.",
                ));
            }
        }
        if method != AppMethod::EndForeground
            && self.live_control_state.is_thread_pid_or_app_controlled(
                &ctx.thread,
                pre_target_pid,
                pre_target_app,
            )
        {
            return Err(not_sent(
                "user_in_control",
                "The person is currently controlling this app from live view.",
                "Wait until the person gives back control, then observe and continue.",
            ));
        }
        let run = (ctx.thread.clone(), ctx.run_id.clone());
        if self
            .declined
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&run)
        {
            return Err(permission_declined());
        }
        if self
            .grants_missing
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            self.wait_for_grants(&ctx).await?;
        } else if self
            .prompted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&run)
            && self
                .desk
                .permissions_declined(&ctx.thread, &ctx.run_id)
                .await
        {
            // This run saw the request and the person declined it after the grants arrived.
            self.declined
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(run);
            return Err(permission_declined());
        }
        // One app call at a time on this host: the driver serves one input at a time, and the
        // gates read and update shared state.
        let Ok(mut inner_guard) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await
        else {
            return Err(not_sent(
                "timeout",
                "Another app call held computer use until this call's time ran out.",
                "Observe the window, then call again.",
            ));
        };
        let inner = &mut *inner_guard;
        self.retire_moved_windows(inner);
        inner.last_driver_resolve_ms = None;
        inner.batch_step = batch_step;
        // Re-check after waiting for grants / acquiring inner lock so toggling Computer Use off
        // or pressing Esc mid-flight still fails closed immediately.
        if self.desk.plan_mode(&ctx.thread).await {
            return Err(not_sent(
                "plan_mode_read_only",
                "Computer use is refused while this thread is in Plan mode (read-only).",
                "Switch out of Plan mode before using desktop apps.",
            ));
        }
        if !self.is_enabled() {
            drop(inner_guard);
            self.stop_for_disabled().await;
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.is_session_locked() {
            return Err(Self::screen_locked_error());
        }
        self.drain_revocations(inner);
        // Re-check after acquiring `inner` so an agent call targeting this thread OR the same app
        // process (via `inner.bound`, `ctx.binding`, `args.pid`, or `bundle_id`/`app_id`/`app`) is
        // refused `user_in_control` while a paired person holds desktop live control.
        if method != AppMethod::EndForeground {
            let bound_pid = Self::bound_key(&ctx)
                .and_then(|k| inner.bound.get(&k))
                .and_then(|b| u32::try_from(b.pid).ok())
                .or(pre_target_pid);
            if self.live_control_state.is_thread_pid_or_app_controlled(
                &ctx.thread,
                bound_pid,
                pre_target_app,
            ) {
                return Err(not_sent(
                    "user_in_control",
                    "The person is currently controlling this app from live view.",
                    "Wait until the person gives back control, then observe and continue.",
                ));
            }
        }
        // A pause refuses every method at once, reads included, before any driver traffic
        // (owner 2026-12-03: a paused list_windows waited 15 s for its deadline).
        if method != AppMethod::EndForeground {
            self.hold_while_paused(inner, &ctx).await?;
            #[cfg(target_os = "linux")]
            if let Some(error) = self.linux_display_refusal() {
                return Err(error);
            }
        }
        if self
            .restart_driver
            .swap(false, std::sync::atomic::Ordering::SeqCst)
            && let Some(old) = inner.driver.take()
        {
            inner.secret_fill_host_key = None;
            inner.cursor_synced = None;
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset_for_new_driver();
            let timeout = ctx
                .deadline
                .saturating_duration_since(tokio::time::Instant::now());
            // Started before the grants: macOS caches them per process.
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
            inner.reconfigure_restart_pending = true;
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        if inner.unconfirmed_stop_fence {
            return Err(Self::driver_stop_unconfirmed_error());
        }
        let args = match self.resolve_anchored_target(inner, &ctx, &args)? {
            Some(anchored) => anchored,
            None => args,
        };
        if grouped {
            let group_tool = match method {
                AppMethod::InvokeMenu => Some("invoke_menu"),
                AppMethod::SelectText => Some("select_text"),
                AppMethod::SelectOption => Some("select_option"),
                AppMethod::Hover => Some("move_cursor"),
                other => input_tool(other),
            };
            let preflighted = inner.preflighted_browser_groups.remove(&(
                ctx.thread.clone(),
                ctx.cell_id.clone(),
                ctx.call_id,
            ));
            if !preflighted
                && let Some(tool_name) = group_tool
                && let Ok(_) = Self::bound_window(inner, &ctx)
                && let Some(key) = Self::bound_key(&ctx)
                && let Some(bound) = inner.bound.get(&key)
            {
                let empty = Map::new();
                let args_map = args.as_object().unwrap_or(&empty);
                let obs = inner.observations.get(&ctx.thread);
                let resolve = |el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                    let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                    let element = crate::cua::desktop::observations::ElementRef {
                        id: text("id"),
                        target_id: text("targetId"),
                        observation_id: text("observationId"),
                        surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                    };
                    if element.target_id != b.target_id || element.surface_generation != b.epoch {
                        return None;
                    }
                    obs?.index.resolve_element(&element).map(str::to_owned)
                };
                if let Some(error) = crate::cua::desktop::browser_surface::group_refusal_for(
                    bound, tool_name, args_map, &resolve,
                ) {
                    return Err(error);
                }
            }
        }
        let _in_flight = InFlightGuard::enter(
            &self.in_flight_calls,
            &self.in_flight_threads,
            ctx.thread.clone(),
            self.activity_handle(),
        );
        let cursor_target = if matches!(
            method,
            AppMethod::ListApps
                | AppMethod::ListWindows
                | AppMethod::ListMenuBarExtras
                | AppMethod::BindApp
                | AppMethod::LaunchApp
                | AppMethod::Hover
                | AppMethod::Screenshot
        ) {
            None
        } else {
            let bound = Self::bound_key(&ctx).and_then(|key| inner.bound.get(&key));
            Self::app_cursor_target(&ctx, bound)
        };
        if method == AppMethod::EndForeground {
            inner.leases.release_thread(&ctx.thread);
            inner
                .foreground_window_leases
                .retain(|(t, _, _)| t != &ctx.thread);
            // A run that has the foreground from full access alone gives up no approval: it may still
            // get one, for a saved secret.
            if self.desk.foreground_allowed(&ctx.thread, &ctx.run_id).await
                || !self
                    .desk
                    .full_access_foreground_run(&ctx.thread, &ctx.run_id)
                    .await
            {
                if inner.foreground_ended.len() >= 4096 {
                    inner.foreground_ended.clear();
                }
                inner
                    .foreground_ended
                    .insert((ctx.thread.clone(), ctx.run_id.clone()));
            }
            if let Some(target) = cursor_target.as_ref() {
                self.hide_cursor_target(target, CursorHideReason::Ended);
            }
            {
                let mut bridge = self
                    .overlay_bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(cmd) = bridge.unbind_thread(&ctx.thread) {
                    self.send_active_overlay(cmd);
                }
            }
            if let Some(driver) = inner.driver.as_ref() {
                self.flush_daemon_cursor_forgets(driver).await;
            }
            self.activity_handle().clear_thread(&ctx.thread);
            self.live_control_state.revoke_thread(&ctx.thread);
            return Ok(AppReply {
                value: json!({"ended": true}),
                effect: Effect::NotSent,
                image: None,
            });
        }
        let already_paused_or_stopped =
            self.is_emergency_stopped() || self.pause().is_paused() || self.is_stop_fenced();
        let _cursor_guard = if already_paused_or_stopped {
            None
        } else {
            if cursor_target.is_some() {
                if let Some(bound) = Self::bound_key(&ctx).and_then(|key| inner.bound.get(&key)) {
                    if bound.window_id > 0 {
                        let app = bound.bundle_id.as_deref().unwrap_or(bound.app_id.as_str());
                        self.bind_overlay_target(
                            &ctx,
                            bound.window_id,
                            bound.pid,
                            app,
                            Some(bound),
                        );
                    }
                } else if let Some(binding) = ctx.binding
                    && binding.window_id > 0
                    && let Ok(pid) = u64::try_from(binding.pid)
                    && let Some((app_id, bundle_id)) =
                        inner
                            .bindings
                            .get(&(ctx.thread.clone(), pid, binding.window_id))
                {
                    let app = bundle_id.as_deref().unwrap_or(app_id.as_str());
                    self.bind_overlay_target(&ctx, binding.window_id, pid, app, None);
                }
            }
            match (self.cursor_phases(), cursor_target.as_ref()) {
                (Some(phases), Some(target)) => {
                    self.remember_cursor_target(target);
                    Some(phases.track(
                        target,
                        CallKey::Text(format!("{}\u{0}{}", ctx.cell_id, ctx.call_id)),
                    ))
                }
                _ => None,
            }
        };
        if ctx.binding.is_some_and(|b| b.is_windowless())
            && !matches!(
                method,
                AppMethod::InvokeMenu
                    | AppMethod::EndForeground
                    | AppMethod::BindApp
                    | AppMethod::LaunchApp
                    | AppMethod::ListApps
                    | AppMethod::ListWindows
                    | AppMethod::ListMenuBarExtras
            )
        {
            return Err(not_sent(
                "target_missing",
                "This app handle has no open window (windowId 0).",
                "Call app.menu(['File', 'New']) to open a window, then call screen.app(...) again to bind it.",
            ));
        }
        let verify_state_has_condition = method == AppMethod::VerifyState
            && args.as_object().is_some_and(|map| {
                [
                    "role", "name", "value", "enabled", "selected", "window", "gone",
                ]
                .iter()
                .any(|k| map.contains_key(*k))
            });
        if method == AppMethod::WaitFor || verify_state_has_condition {
            let (target_pid, target_window_id, initial_generation) =
                self.prepare_wait_for(inner, &ctx).await?;
            // Release `self.inner` BEFORE entering `run_desktop_wait` so sleep intervals between
            // poll ticks never block concurrent operations, turn-end cleanup, or emergency stops.
            drop(inner_guard);
            return self
                .run_wait_for_unlocked(
                    &ctx,
                    &args,
                    target_pid,
                    target_window_id,
                    initial_generation,
                )
                .await;
        }
        match method {
            AppMethod::ListApps | AppMethod::ListWindows => {
                on_heap(|| self.list(inner, &ctx, method, &args)).await
            }
            AppMethod::BindApp => on_heap(|| self.bind(inner, &ctx, &args)).await,
            AppMethod::GetWindowState
            | AppMethod::GetAccessibilityTree
            | AppMethod::VerifyState => {
                let window_id = ctx.binding.map(|binding| binding.window_id);
                let person_inputs = self.window_yield.person_inputs();
                let mut reply = on_heap(|| self.observe(inner, &ctx, &args, false)).await?;
                if Self::result_names_sheet(&reply.value) {
                    self.invalidate_foreground_lease(inner, &ctx);
                }
                // A person who used the window meanwhile may have changed it without a notification.
                if answered_from_notifications(&reply.value)
                    && (self.refuse_window_yield(window_id).is_err()
                        || self.window_yield.person_inputs() != person_inputs)
                {
                    reply = on_heap(|| self.observe(inner, &ctx, &args, false)).await?;
                }
                // Only a read of the window counts as having looked at it.
                if !answered_from_notifications(&reply.value) {
                    self.mark_window_observed(window_id);
                    let read = if crate::screen::app_port::fresh_window_read(method, &args) {
                        foreign_input::SeenRead::Tree
                    } else {
                        foreign_input::SeenRead::PartOfTree
                    };
                    inner.note_seen(&ctx, read);
                }
                Ok(reply)
            }
            AppMethod::Screenshot => {
                let used_by_person = self
                    .refuse_window_yield(ctx.binding.map(|binding| binding.window_id))
                    .is_err();
                let reply = on_heap(|| self.observe(inner, &ctx, &args, true)).await?;
                if Self::result_names_sheet(&reply.value) {
                    self.invalidate_foreground_lease(inner, &ctx);
                }
                // A picture lets input go on after a person used the window, but places nothing anew.
                if used_by_person
                    && let Some(bound) =
                        Self::bound_key(&ctx).and_then(|key| inner.bound.get_mut(&key))
                {
                    bound.frames_outdated = true;
                }
                self.mark_window_observed(ctx.binding.map(|binding| binding.window_id));
                if args.get("cached_zoom") != Some(&Value::Bool(true)) {
                    let ephemeral =
                        crate::cua::desktop::ephemeral_screenshot::requests_ephemeral_screenshot(
                            args.as_object().unwrap_or(&Map::new()),
                        );
                    let region = Self::bound_key(&ctx)
                        .filter(|_| !ephemeral)
                        .and_then(|key| inner.bound.get(&key)?.latest_screenshot.as_ref())
                        .map(|shot| shot.region_id.clone());
                    inner.note_seen(&ctx, foreign_input::SeenRead::Picture(region));
                }
                Ok(reply)
            }
            AppMethod::EndForeground | AppMethod::WaitFor => unreachable!("handled above"),
            AppMethod::ListMenuBarExtras => {
                on_heap(|| self.list_menu_bar_extras(inner, &ctx, &args)).await
            }
            AppMethod::Hover => {
                if !hover::hover_route_exists(std::env::consts::OS) {
                    Self::bound_window(inner, &ctx)?;
                    return Ok(hover::hover_unavailable_on_this_os());
                }
                on_heap(|| self.input_guarded(inner, &ctx, "move_cursor", &args, batch_info))
                    .await
                    .map(hover::hover_reply)
            }
            AppMethod::InvokeMenu => on_heap(|| self.invoke_menu(inner, &ctx, &args)).await,
            AppMethod::LaunchApp => on_heap(|| self.launch(inner, &ctx, &args)).await,
            AppMethod::SelectText => on_heap(|| self.select_text(inner, &ctx, &args)).await,
            AppMethod::SelectOption => on_heap(|| self.select_option(inner, &ctx, &args)).await,
            AppMethod::FindText => {
                let reply = on_heap(|| self.find_text(inner, &ctx, &args)).await?;
                let points = foreign_input::found_points(&reply.value);
                if !points.is_empty() {
                    inner.note_seen(&ctx, foreign_input::SeenRead::Found(points));
                }
                Ok(reply)
            }
            AppMethod::FillSecret => on_heap(|| self.fill_secret(inner, &ctx, &args)).await,
            AppMethod::FillLogin => on_heap(|| self.fill_login(inner, &ctx, &args)).await,
            other => match input_tool(other) {
                Some(tool) => {
                    on_heap(|| self.input_guarded(inner, &ctx, tool, &args, batch_info)).await
                }
                None => Err(not_sent(
                    "unsupported",
                    "This app method is not available in this build yet.",
                    "Use observe and the basic inputs instead.",
                )),
            },
        }
    }

    /// Resolves host-trusted `(bundle_or_app_id, window_id)` for audit attribution without
    /// reading untrusted caller arguments (`args`) or copying arbitrary free-form text.
    pub(super) fn resolve_audit_target(
        &self,
        ctx: &AppCallCtx,
        reply: Option<&AppReply>,
    ) -> (Option<String>, Option<u64>) {
        let mut bundle: Option<String> = None;
        let mut window: Option<u64> = ctx.binding.map(|b| b.window_id).filter(|w| *w > 0);
        let reply_binding = reply.and_then(|r| r.value.get("binding"));
        let reply_window = reply_binding
            .and_then(|b| b.get("windowId").or_else(|| b.get("window_id")))
            .and_then(Value::as_u64)
            .filter(|w| *w > 0);
        let reply_pid = reply_binding
            .and_then(|b| b.get("pid"))
            .and_then(Value::as_u64)
            .filter(|p| *p > 0);
        let effective_pid_window: Option<(u64, u64)> = ctx
            .binding
            .and_then(|b| u64::try_from(b.pid).ok().map(|p| (p, b.window_id)))
            .or_else(|| reply_pid.zip(reply_window));

        if let Ok(inner) = self.inner.try_lock() {
            if let Some(key) = Self::bound_key(ctx)
                && let Some(bound) = inner.bound.get(&key)
            {
                bundle = bound
                    .bundle_id
                    .clone()
                    .or_else(|| Some(bound.app_id.clone()));
                window = window.or(Some(bound.window_id));
            }
            if bundle.is_none()
                && let Some((pid, wid)) = effective_pid_window
                && let Some((app_id, bundle_id)) =
                    inner.bindings.get(&(ctx.thread.clone(), pid, wid))
            {
                bundle = bundle_id.clone().or_else(|| Some(app_id.clone()));
            }
        }
        if bundle.is_none()
            && let Some((pid, wid)) = effective_pid_window
            && let Ok(pid32) = u32::try_from(pid)
        {
            let map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entries) = map.get(&ctx.thread)
                && let Some(info) = entries
                    .iter()
                    .find(|e| e.pid == pid32 && e.window_id == wid)
            {
                bundle = info.bundle_id.clone().or_else(|| Some(info.app_id.clone()));
            }
        }
        if window.is_none() {
            window = reply_window;
        }
        if bundle.is_none() {
            bundle = reply_binding
                .and_then(|b| {
                    b.get("bundleId")
                        .or_else(|| b.get("bundle_id"))
                        .or_else(|| b.get("appId"))
                        .or_else(|| b.get("app_id"))
                        .and_then(Value::as_str)
                })
                .map(str::to_owned);
        }
        (bundle, window)
    }
}
