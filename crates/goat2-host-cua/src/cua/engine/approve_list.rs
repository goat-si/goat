//! The approval gate, bound windows and list_apps / list_windows.

use super::*;

impl CuaAppEngine {
    /// The approval gate for one app (per-session and thread-scoped admission).
    pub(super) async fn approved(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        app: &str,
    ) -> Result<(), AppError> {
        self.drain_revocations(inner);
        if self.desk.plan_mode(&ctx.thread).await {
            return Err(not_sent(
                "plan_mode_read_only",
                "Computer use is refused while this thread is in Plan mode (read-only).",
                "Switch out of Plan mode before using desktop apps.",
            ));
        }
        if crate::cua::approvals::is_excluded(app) {
            return Err(not_sent(
                "app_excluded",
                "GOAT never controls this app.",
                "Do this step another way, or ask the person to do it.",
            ));
        }
        // Pen 2 callers already passed the owner's `remoteLiveAccess.desktop` check and their
        // local Plan gate. Their identity bypasses this host's conversation approvals and
        // FullAccess rules. Exclusions still apply.
        if goat2_contracts::is_remote_app_thread(&ctx.thread) {
            if super::remote_proxy_guard::is_remote_blocked_app(app) {
                return Err(not_sent(
                    "remote_admin_tool_blocked",
                    "This admin or system app cannot be controlled remotely.",
                    "Use a non-admin application or perform this step locally on the host.",
                ));
            }
            if !self.remote_proxy_guard.is_approved(&ctx.thread, app) {
                return Err(not_sent(
                    "remote_approval_required",
                    "Remote desktop control requires explicit host approval for this app.",
                    "Approve remote access for this app on the host, then retry.",
                ));
            }
            return Ok(());
        }
        let pending_key = (ctx.thread.clone(), app_key(app));
        let run_key = (ctx.thread.clone(), ctx.run_id.clone());
        let person = match inner.person_runs.get(&run_key) {
            Some(person) => *person,
            None => {
                let person = self.desk.person_started(&ctx.thread, &ctx.run_id).await;
                if inner.person_runs.len() >= 4096 {
                    inner.person_runs.clear();
                }
                inner.person_runs.insert(run_key, person);
                person
            }
        };
        // FullAccess admits non-Plan runs with FullAccess ancestry regardless of initiator.
        // Same-thread app or window mentions also cover scheduled and follow-up runs. Preserve
        // run denials, exclusions, revocations, password guards and emergency stops.
        let full_access_run = self
            .desk
            .full_access_app_run(&ctx.thread, &ctx.run_id, app)
            .await;
        self.live_person_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(ctx.thread.clone(), person || full_access_run);
        let full_access_admitted = full_access_run
            || (self.desk.full_access(&ctx.thread).await
                && self.desk.thread_mentioned_app(&ctx.thread, app).await);
        if full_access_admitted {
            if matches!(
                inner
                    .approvals
                    .verdict_in_run(&ctx.thread, &ctx.run_id, app, person),
                AppVerdict::Denied
            ) {
                self.record_live_denied(&ctx.thread, app);
                if inner.pending_approvals.remove(&pending_key) {
                    self.pending_approval_count.store(
                        inner.pending_approvals.len(),
                        std::sync::atomic::Ordering::Release,
                    );
                    self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                }
                return Err(not_sent(
                    "app_denied",
                    "The person denied this app for this run.",
                    "Do not use this app in this run; tell the person what you needed it for.",
                ));
            }
            if matches!(
                self.desk.answer(&ctx.thread, &ctx.run_id, app).await,
                Some(AppAnswer::Deny)
            ) {
                let _ = inner
                    .approvals
                    .answer(&ctx.thread, &ctx.run_id, app, AppAnswer::Deny);
                self.record_live_denied(&ctx.thread, app);
                if inner.pending_approvals.remove(&pending_key) {
                    self.pending_approval_count.store(
                        inner.pending_approvals.len(),
                        std::sync::atomic::Ordering::Release,
                    );
                    self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                }
                return Err(not_sent(
                    "app_denied",
                    "The person denied this app for this run.",
                    "Do not use this app in this run; tell the person what you needed it for.",
                ));
            }
            // Keep FullAccess auto-admission out of `live_approved` (explicit grants only) so
            // narrowing runtime_mode during the run immediately stops capture without an explicit grant.
            self.live_frames_signal.bump();
            if inner.pending_approvals.remove(&pending_key) {
                self.pending_approval_count.store(
                    inner.pending_approvals.len(),
                    std::sync::atomic::Ordering::Release,
                );
                self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
            }
            return Ok(());
        }
        match inner
            .approvals
            .verdict_in_run(&ctx.thread, &ctx.run_id, app, person)
        {
            AppVerdict::Allowed => {
                self.record_live_approved(&ctx.thread, app);
                if inner.pending_approvals.remove(&pending_key) {
                    self.pending_approval_count.store(
                        inner.pending_approvals.len(),
                        std::sync::atomic::Ordering::Release,
                    );
                    self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                }
                return Ok(());
            }
            AppVerdict::Denied => {
                self.record_live_denied(&ctx.thread, app);
                if inner.pending_approvals.remove(&pending_key) {
                    self.pending_approval_count.store(
                        inner.pending_approvals.len(),
                        std::sync::atomic::Ordering::Release,
                    );
                    self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                }
                return Err(not_sent(
                    "app_denied",
                    "The person denied this app for this run.",
                    "Do not use this app in this run; tell the person what you needed it for.",
                ));
            }
            AppVerdict::Excluded => {
                return Err(not_sent(
                    "app_excluded",
                    "GOAT never controls this app.",
                    "Do this step another way, or ask the person to do it.",
                ));
            }
            AppVerdict::Ask => {}
        }
        // Always consult any explicit same-run answer on the desk before FullAccess or Always
        // allow so an explicit same-run Deny is never bypassed.
        if let Some(answer) = self.desk.answer(&ctx.thread, &ctx.run_id, app).await
            && inner
                .approvals
                .answer(&ctx.thread, &ctx.run_id, app, answer)
                .is_ok()
        {
            return Box::pin(self.approved(inner, ctx, app)).await;
        }
        // FullAccess and same-thread mentions skip prompts but cannot override run denials.
        if self
            .desk
            .full_access_app_run(&ctx.thread, &ctx.run_id, app)
            .await
            || (self.desk.full_access(&ctx.thread).await
                && self.desk.thread_mentioned_app(&ctx.thread, app).await)
        {
            // Keep FullAccess auto-admission out of `live_approved` (explicit grants only).
            self.live_frames_signal.bump();
            if inner.pending_approvals.remove(&pending_key) {
                self.pending_approval_count.store(
                    inner.pending_approvals.len(),
                    std::sync::atomic::Ordering::Release,
                );
                self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
            }
            return Ok(());
        }
        // An earlier run's Always allow (persisted in the thread's log, unless revoked since)
        // holds for this run too when a person started it, unless this run denied it.
        if person
            && self.desk.always_allowed(&ctx.thread, app).await
            && inner
                .approvals
                .answer(&ctx.thread, &ctx.run_id, app, AppAnswer::AlwaysAllow)
                .is_ok()
        {
            return Box::pin(self.approved(inner, ctx, app)).await;
        }
        if !self.desk.run_active(&ctx.thread).await {
            return Err(not_sent(
                "run_ended",
                "This run has already ended; no new app approval request was opened.",
                "Start a new run before requesting app access.",
            ));
        }
        if self.desk.ask(&ctx.thread, &ctx.run_id, app).await.is_err() {
            return Err(not_sent(
                "app_needs_approval",
                "This app needs the person's approval, and no interactive approval prompt could be opened.",
                "No approval prompt was surfaced. Call computer_use.request({ apps: [...] }) or ask the person in the conversation to allow the app, then retry.",
            ));
        }
        if inner.pending_approvals.insert(pending_key) {
            self.pending_approval_count.store(
                inner.pending_approvals.len(),
                std::sync::atomic::Ordering::Release,
            );
            self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        }
        self.pause_thread_cursors(&ctx.thread, CursorHideReason::Idle);
        Err(not_sent(
            "app_needs_approval",
            "The person has not allowed this app yet; an interactive approval prompt has been opened in this conversation.",
            "An interactive approval prompt was surfaced (Allow once, Always allow, or Deny). Wait for the person's answer, then retry; or call computer_use.request({ apps: [...] }) if you need explicit multi-app admission.",
        ))
    }

    /// Refuses a frame window that no longer shows the app it was bound as, and keeps reads inside it.
    #[allow(
        clippy::result_large_err,
        reason = "AppError is the crate-wide CUA error type"
    )]
    pub(super) fn check_frame_window(bound: &mut BoundWindow) -> Result<(), AppError> {
        if !cfg!(windows) {
            return Ok(());
        }
        let now = crate::cua::windows_hosted::resolve_hosted_window(bound.pid, bound.window_id);
        bound.pinned |= now.is_some();
        let app = bound.bundle_id.as_deref().unwrap_or(&bound.app_id);
        if crate::cua::windows_hosted::binding_holds(app, now.as_ref()) {
            return Ok(());
        }
        Err(not_sent(
            "stale_reference",
            "This window no longer shows the app it was bound as.",
            "Call screen.discover() and bind the window again.",
        ))
    }

    /// Whether the thread's binding of this window still shows its app. Another conversation may have
    /// bound the window again since, for the app that took it over.
    pub(super) fn window_still_bound(
        inner: &mut Inner,
        thread: &ThreadId,
        pid: Option<u32>,
        window_id: u64,
    ) -> bool {
        let mut bound = inner
            .bound
            .iter_mut()
            .filter(|((owner, _), bound)| {
                owner == thread
                    && bound.window_id == window_id
                    && u32::try_from(bound.pid).ok() == pid
            })
            .map(|(_, bound)| bound)
            .peekable();
        bound.peek().is_none() || bound.any(|bound| Self::check_frame_window(bound).is_ok())
    }

    /// Admits one window of the shared frame host to the driver's manifest, and drops the grants of frame
    /// windows that have closed: Windows reuses their handles.
    pub(super) async fn admit_frame_window(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        window: &str,
        app_id: &str,
    ) -> Result<(), AppError> {
        crate::cua::windows_hosted::remember_frame_window(window, app_id);
        if let Some((pid, window_id)) = crate::cua::manifest::parse_window_grant_key(window) {
            self.drop_live_targets_of_other_apps(pid, window_id, app_id);
        }
        if !inner.admitted.contains(window) {
            inner.admitted.retain(|key| {
                crate::cua::manifest::parse_window_grant_key(key).is_none_or(|(pid, window_id)| {
                    crate::cua::windows_identity::live_window_owner(window_id) == Some(pid)
                })
            });
        }
        on_heap(|| self.driver_for_thread(inner, Some(window), Some(&ctx.thread), ctx.deadline))
            .await?;
        Ok(())
    }

    pub(super) fn bound_key(ctx: &AppCallCtx) -> Option<(ThreadId, String)> {
        let id = ctx.target_ref.as_ref()?.get("id")?.as_str()?;
        Some((ctx.thread.clone(), id.to_owned()))
    }

    /// The bound window for this call, created from bind_app's answer on its first use.
    // discipline-allow: suppression-reason moved unchanged from cua/engine.rs
    #[allow(clippy::result_large_err)] // AppError is the crate-wide CUA error type.
    pub(super) fn bound_window<'a>(
        inner: &'a mut Inner,
        ctx: &AppCallCtx,
    ) -> Result<&'a mut BoundWindow, AppError> {
        let target_id = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("id"))
            .and_then(Value::as_str);
        let stale = |stale_map: &HashMap<ThreadId, StaleTargets>| {
            if let Some(st) = stale_map.get(&ctx.thread)
                && let Some(id) = target_id
                && st.stale_target_step_for(None, id, None).is_some()
            {
                return app_error(&st.stale_target_for(None, Some(id)));
            }
            not_sent(
                "stale_reference",
                "The target is not bound on this host.",
                "Bind the window again with screen.app(...).",
            )
        };
        let (binding, key) = match (ctx.binding, Self::bound_key(ctx)) {
            (Some(b), Some(k)) => (b, k),
            _ => return Err(stale(&inner.stale_targets)),
        };
        let pid = match u64::try_from(binding.pid) {
            Ok(pid) => pid,
            Err(_) => return Err(stale(&inner.stale_targets)),
        };
        if !inner.bound.contains_key(&key) {
            let Some((app_id, bundle_id)) = inner
                .bindings
                .get(&(ctx.thread.clone(), pid, binding.window_id))
                .cloned()
            else {
                return Err(stale(&inner.stale_targets));
            };
            let Some(target_ref) = ctx.target_ref.clone() else {
                return Err(stale(&inner.stale_targets));
            };
            let mut bound = BoundWindow::new(target_ref, pid, binding.window_id, app_id);
            bound.bundle_id = bundle_id;
            bound.explicit_window_id = !inner.implicit_window_bindings.contains(&(
                ctx.thread.clone(),
                pid,
                binding.window_id,
            ));
            bound.connection_generation = inner.generation;
            if let Some((cell_id, windows)) =
                inner.bound_windows_cache.get(&(ctx.thread.clone(), pid))
            {
                bound.bound_windows = Some(windows.clone());
                bound.bound_in_cell_id = Some(cell_id.clone());
            }
            inner.adopt_last_screenshot(&ctx.thread, &mut bound);
            inner.bound.insert(key.clone(), bound);
        }
        let incoming_gen = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("generation"))
            .and_then(Value::as_u64);
        let stale_err = if inner.bound.get(&key).is_some_and(|b| {
            b.pid != pid
                || b.window_id != binding.window_id
                || incoming_gen.is_some_and(|g| g < b.epoch)
        }) {
            Some(stale(&inner.stale_targets))
        } else {
            None
        };
        if let Some(err) = stale_err {
            return Err(err);
        }
        let Some(bound) = inner.bound.get_mut(&key) else {
            return Err(stale(&inner.stale_targets));
        };
        if let Some(error) = crate::cua::desktop::webapp_shim::refusal(bound.bundle_id.as_deref()) {
            return Err(app_error(&error));
        }
        Self::check_frame_window(bound)?;
        if let Some(target_ref) = &ctx.target_ref
            && incoming_gen.is_none_or(|g| g >= bound.epoch)
        {
            bound.target_ref = target_ref.clone();
        }
        Ok(bound)
    }

    pub(super) async fn list(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        method: AppMethod,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let (tool, key) = if method == AppMethod::ListApps {
            ("list_apps", ListKey::Apps)
        } else {
            ("list_windows", ListKey::Windows)
        };
        let requested_pid = args
            .get("pid")
            .and_then(Value::as_u64)
            .filter(|pid| tool == "list_windows" && *pid > 0);
        let no_admitted_apps = inner.admitted.is_empty();
        let driver = self
            .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
            .await?;
        let (mut reply, used_filter, host_filter_pid) = match requested_pid {
            // PID-scoped listings require `resources.apps`. Before manifest admission, use
            // `resources.desktop.display` and filter locally so discovery can precede approval.
            Some(pid) if no_admitted_apps => {
                let unfiltered = json!({});
                let reply = driver
                    .call_envelope(tool, unfiltered.clone(), ctx.deadline)
                    .await;
                (reply, unfiltered, Some(pid))
            }
            Some(pid) => {
                let scoped = json!({"pid": pid});
                let reply = driver
                    .call_envelope(tool, scoped.clone(), ctx.deadline)
                    .await;
                if self.dispatch_embedded_daemon_signals_for_driver(driver, &reply.envelope) {
                    return Err(Self::emergency_stopped_error());
                }
                let manifest_refused = is_list_windows_manifest_refusal(&reply.envelope);
                if manifest_refused && !is_driver_connection_lost(&reply.envelope) {
                    let unfiltered = json!({});
                    let fallback = driver
                        .call_envelope(tool, unfiltered.clone(), ctx.deadline)
                        .await;
                    (fallback, unfiltered, Some(pid))
                } else {
                    (reply, scoped, None)
                }
            }
            None => {
                let empty = json!({});
                let reply = driver
                    .call_envelope(tool, empty.clone(), ctx.deadline)
                    .await;
                (reply, empty, None)
            }
        };
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome_for_tool(inner, Some(tool), &reply.envelope);
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(
                    inner,
                    &reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver
                .call_envelope(tool, used_filter.clone(), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
            Self::record_driver_call_outcome(inner, &reply.envelope);
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(error) = driver_error(&reply.envelope, Some(tool), Some(&used_filter)) {
            return Err(app_error(&error));
        }
        let filtered_value = host_filter_pid.map(|pid| {
            filter_listed_windows_by_pid(driver_value(&reply.envelope), pid)
                .unwrap_or_else(|| json!({"windows": [], "count": 0}))
        });
        let value_ref = filtered_value
            .as_ref()
            .or_else(|| driver_value(&reply.envelope));
        if key == ListKey::Apps
            && let Some(apps) = value_ref
                .and_then(|v| v.get("apps"))
                .and_then(Value::as_array)
        {
            inner.last_apps_list =
                Some((inner.generation, std::time::Instant::now(), apps.clone()));
        }
        let holders = inner.leases.app_holders(&ctx.thread, now_ms());
        let affordable = ctx
            .deadline
            .saturating_duration_since(tokio::time::Instant::now())
            >= Duration::from_millis(1000);
        let app_rows: Option<Vec<Value>> = if needs_app_listing(key, &holders, affordable) {
            let cached = inner
                .last_apps_list
                .as_ref()
                .and_then(|(cached_gen, at, rows)| {
                    (*cached_gen == inner.generation && at.elapsed() < Duration::from_secs(2))
                        .then(|| rows.clone())
                });
            if let Some(rows) = cached {
                Some(rows)
            } else if let Some(live_driver) = inner.driver.as_ref()
                && !live_driver.is_connection_lost()
            {
                let apps_reply = live_driver
                    .call_envelope("list_apps", json!({}), ctx.deadline)
                    .await;
                let person_stopped =
                    self.dispatch_embedded_daemon_signals(inner, &apps_reply.envelope);
                Self::record_driver_call_outcome(inner, &apps_reply.envelope);
                if is_driver_connection_lost(&apps_reply.envelope)
                    || inner
                        .driver
                        .as_ref()
                        .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                    if person_stopped {
                        return Err(Self::emergency_stopped_error());
                    }
                    None
                } else if person_stopped {
                    return Err(Self::emergency_stopped_error());
                } else if driver_error(&apps_reply.envelope, Some("list_apps"), None).is_none()
                    && let Some(rows) = driver_value(&apps_reply.envelope)
                        .and_then(|v| v.get("apps"))
                        .and_then(Value::as_array)
                {
                    inner.last_apps_list =
                        Some((inner.generation, std::time::Instant::now(), rows.clone()));
                    Some(rows.clone())
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        let discovered = with_holders(
            value_ref,
            key,
            Some(&holders),
            app_rows.as_deref(),
            ctx.limits.return_bytes as usize,
        );
        Ok(AppReply {
            value: discovered.value.unwrap_or(Value::Null),
            effect: Effect::NotSent,
            image: None,
        })
    }
}
