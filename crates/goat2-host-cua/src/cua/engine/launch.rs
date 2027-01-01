//! launch_app, invoke_menu, the screen recording guide, the helper and waiting for grants.

use super::*;
use std::sync::PoisonError;

impl CuaAppEngine {
    /// Launches an approved app through the pause and lease gates; with `bind: true` the window
    /// it opened is bound and the dispatcher mints the targetRef from the binding answered here.
    pub(super) async fn launch(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let text = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let bundle_id = text("bundle_id").or_else(|| text("bundleId"));
        let Some(bundle_id) = bundle_id else {
            return Err(not_sent(
                "invalid_argument",
                "launch_app needs the app's bundle_id here.",
                "Pass bundle_id (from screen.discover() or the app's bundle), then call again.",
            ));
        };
        if let Some(error) = crate::cua::desktop::webapp_shim::refusal(Some(&bundle_id)) {
            return Err(app_error(&error));
        }
        let bundle_id = match crate::cua::windows_hosted::packaged_app_id(&bundle_id) {
            Some(package) if cfg!(windows) => {
                self.installed_package_app(inner, ctx, package).await?
            }
            _ => bundle_id,
        };
        self.approved(inner, ctx, &bundle_id).await?;
        self.driver_for_thread(inner, Some(&bundle_id), Some(&ctx.thread), ctx.deadline)
            .await?;
        let need = need_for("launch_app", args, Some(&bundle_id));
        let now = now_ms();
        self.gate(inner, ctx, &need, now).await?;
        self.activity_handle().touch_session(&ctx.thread);
        inner.leases.record_use(&ctx.thread, &need, now);
        self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.pause().is_paused() {
            return Err(Self::screen_paused_error());
        }
        self.refuse_launch_during_yield()?;
        for bound in inner.bound.values_mut() {
            bound.browser_surface.clear();
        }
        let session = host_cursor_session_for_generation(inner.generation);
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        let via = LaunchVia {
            engine: self,
            driver,
            generation: inner.generation,
            session,
            deadline: ctx.deadline,
            timed_out: std::sync::atomic::AtomicBool::new(false),
            session_revived: std::sync::atomic::AtomicBool::new(false),
            session_dead_unrevived: std::sync::atomic::AtomicBool::new(false),
        };
        let mut bound_window = None;
        let platform = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        };
        let launch_res = crate::cua::desktop::launch::make_launch(
            &via,
            platform,
            &launch_args(&bundle_id, args),
            deadline_ms(ctx.deadline),
            |binding| {
                let value = json!({"pid": binding.pid, "windowId": binding.window_id});
                bound_window = Some(binding);
                value
            },
        )
        .await;
        let launch_timed_out = via.timed_out.load(std::sync::atomic::Ordering::Acquire);
        let launch_revived = via
            .session_revived
            .load(std::sync::atomic::Ordering::Acquire);
        let launch_dead_unrevived = via
            .session_dead_unrevived
            .load(std::sync::atomic::Ordering::Acquire);
        if launch_timed_out {
            inner.timeout_suspect = true;
        }
        if launch_revived {
            inner.session_recycle_pending = false;
            inner.cursor_synced = None;
        }
        let launched = match launch_res {
            Ok(launched) => launched,
            Err(e) => {
                if inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                } else if launch_dead_unrevived {
                    let _ = self
                        .apply_unrevived_session_dead_locked(inner, Some(&ctx.thread))
                        .await;
                }
                return Err(app_error(&e));
            }
        };
        let mut bound_pid = None;
        if let Some(mut binding) = bound_window {
            // The approval covers this bundle only: a window of another app is never bound,
            // and the launch already happened, so the outcome is unknown.
            if binding
                .bundle_id
                .as_deref()
                .is_some_and(|b| !b.eq_ignore_ascii_case(&bundle_id))
            {
                return Err(AppError::new(
                    "app_mismatch",
                    "The launch opened a different app than the approved one.",
                    Effect::Unknown,
                )
                .with_next_step(
                    "Observe the screen; bind_app the approved app's window, or ask the person.",
                ));
            }
            // A packaged app's window can belong to the frame host, and the driver authorizes any Windows
            // window by its process, so the window is identified as bind_app identifies it.
            let mut frame_window = None;
            if cfg!(windows) && crate::cua::windows_hosted::packaged_app_id(&bundle_id).is_some() {
                use crate::cua::windows_identity::{
                    WindowsRowIdentity, live_window_owner, resolve_windows_row_identity_live,
                };
                if let Some(owner) = live_window_owner(binding.window_id) {
                    binding.pid = u64::from(owner);
                }
                let identify =
                    || resolve_windows_row_identity_live(None, binding.pid, binding.window_id, &[]);
                let mut identity = identify();
                // The app's own window enters the frame shortly after the frame appears.
                let named_by =
                    (tokio::time::Instant::now() + Duration::from_secs(2)).min(ctx.deadline);
                while matches!(identity, WindowsRowIdentity::HostedWindow { app: None, .. })
                    && tokio::time::Instant::now() < named_by
                {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    identity = identify();
                }
                match identity {
                    WindowsRowIdentity::HostedWindow { app, window }
                        if app
                            .as_deref()
                            .is_none_or(|app| app.eq_ignore_ascii_case(&bundle_id)) =>
                    {
                        binding.app_id = app.clone().unwrap_or_else(|| window.clone());
                        binding.bundle_id = app;
                        frame_window = Some(window);
                    }
                    WindowsRowIdentity::Stable(id)
                        if crate::cua::windows_hosted::window_shows_packaged_app(
                            &bundle_id,
                            binding.window_id,
                        ) =>
                    {
                        binding.app_id = id.clone();
                        binding.bundle_id = Some(id);
                    }
                    _ => {
                        return Err(AppError::new(
                            "app_mismatch",
                            "The app launched, but its window could not be identified as the approved app's.",
                            Effect::Unknown,
                        )
                        .with_next_step("Call screen.discover() and bind the window by its windowId."));
                    }
                }
            }
            if let Some(window) = &frame_window {
                self.admit_frame_window(inner, ctx, window, &binding.app_id)
                    .await?;
            }
            bound_pid = Some(binding.pid);
            let overlay_pid = binding.pid;
            let overlay_window_id = binding.window_id;
            let overlay_app = binding
                .bundle_id
                .clone()
                .unwrap_or_else(|| binding.app_id.clone());
            let live_app_id = binding.app_id.clone();
            let live_bundle_id = binding.bundle_id.clone();
            let live_app_name = binding.name.clone();
            let live_window_title = binding.window_title.clone();
            inner.bindings.insert(
                (ctx.thread.clone(), binding.pid, binding.window_id),
                (binding.app_id, binding.bundle_id),
            );
            inner.implicit_window_bindings.insert((
                ctx.thread.clone(),
                binding.pid,
                binding.window_id,
            ));
            if overlay_window_id > 0
                && let Ok(pid32) = u32::try_from(overlay_pid)
            {
                let launched_title = live_window_title.or_else(|| {
                    launched
                        .value
                        .as_ref()
                        .and_then(|v| {
                            v.get("window")
                                .and_then(|w| w.get("title"))
                                .or_else(|| v.get("title"))
                                .and_then(Value::as_str)
                        })
                        .map(str::to_owned)
                });
                let launched_app_name = live_app_name.or_else(|| {
                    launched
                        .value
                        .as_ref()
                        .and_then(|v| {
                            v.get("name")
                                .or_else(|| v.get("appName"))
                                .or_else(|| v.get("app_name"))
                                .or_else(|| v.get("window").and_then(|w| w.get("appName")))
                                .and_then(Value::as_str)
                        })
                        .map(str::to_owned)
                });
                self.record_live_target(crate::cua::live_frames::LiveTargetInfo {
                    thread_id: ctx.thread.clone(),
                    pid: pid32,
                    window_id: overlay_window_id,
                    app_id: live_app_id,
                    bundle_id: live_bundle_id,
                    app_name: launched_app_name,
                    window_title: launched_title,
                    updated_at_ms: now_ms(),
                });
            }
            self.activity_handle().touch_session(&ctx.thread);
            if overlay_window_id > 0 {
                self.bind_overlay_target(ctx, overlay_window_id, overlay_pid, &overlay_app, None);
                if let Some(driver) = inner.driver.as_ref() {
                    let label = self.overlay_cursor_label(&ctx.thread, &overlay_app);
                    self.show_overlay_for_with_point(
                        driver,
                        Some(&ctx.thread),
                        Some(ctx.run_id.as_str()),
                        overlay_window_id,
                        overlay_pid,
                        &overlay_app,
                        "thinking",
                        Some("launch_app"),
                        None,
                        Some(&label),
                    );
                }
            }
        }
        let effect = match launched.category {
            DispatchCategory::Refused => Effect::NotSent,
            DispatchCategory::Unverifiable => Effect::Unknown,
            _ => Effect::Started,
        };
        let mut value = match launched.value {
            Some(Value::Object(map)) => map,
            other => Map::from_iter([("result".to_owned(), other.unwrap_or(Value::Null))]),
        };
        if let Some(mut binding) = value.remove("targetRef") {
            if let Some(pid) = bound_pid {
                binding["pid"] = json!(pid);
            }
            value.insert("binding".into(), binding);
        }
        Ok(AppReply {
            value: Value::Object(value),
            effect,
            image: None,
        })
    }

    /// The one installed app a packaged id names. Windows opens File Explorer for a package id without its
    /// app, so the app is looked up first.
    async fn installed_package_app(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        package: &str,
    ) -> Result<String, AppError> {
        if package.contains('!') {
            return Ok(package.to_owned());
        }
        if crate::cua::approvals::is_excluded(package) {
            return Err(not_sent(
                "app_excluded",
                "GOAT never controls this app.",
                "Do this step another way, or ask the person to do it.",
            ));
        }
        let listed = self
            .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
            .await?
            .call_envelope("list_apps", json!({}), ctx.deadline)
            .await;
        if self.dispatch_embedded_daemon_signals(inner, &listed.envelope) {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(error) = driver_error(&listed.envelope, Some("list_apps"), None) {
            return Err(app_error(&error));
        }
        let apps = driver_value(&listed.envelope)
            .and_then(|value| value.get("apps"))
            .and_then(Value::as_array);
        let apps = crate::cua::windows_hosted::apps_of_package(apps.into_iter().flatten(), package);
        match apps.as_slice() {
            [app] => Ok(app.clone()),
            [] => Err(not_sent(
                "target_missing",
                "No installed app has this package id.",
                "Call screen.discover() and pass the app's id with its \"!App\" part.",
            )),
            _ => Err(not_sent(
                "target_ambiguous",
                "This package has more than one app.",
                "Call screen.discover() and pass the full id of one app, with its \"!App\" part.",
            )),
        }
    }

    /// Validates the menu path and invokes it on the bound window through the input gates.
    pub(super) async fn invoke_menu(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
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
        self.approved(inner, ctx, &app).await?;
        self.activity_handle().touch_session(&ctx.thread);
        // Switch live preview before dispatch, even if the call later fails.
        if target_window_id > 0
            && let Ok(pid32) = u32::try_from(target_pid)
        {
            self.promote_live_target(&ctx.thread, pid32, target_window_id);
        }
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let empty = Map::new();
        let tracker_key = (ctx.thread.clone(), ctx.cell_id.clone());
        let (path, bound_pid, bound_window_id) = {
            if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
                inner.cell_trackers.clear();
            }
            let strict_guards = self.strict_input_guards();
            let Inner {
                bound: bound_map,
                cell_trackers,
                foreign,
                ..
            } = inner;
            let bound = bound_map
                .get_mut(&key)
                .ok_or_else(super::errors_redaction::not_bound)?;
            bound.apply_input_guard_policy(Some(strict_guards));
            foreign.check(
                &ctx.thread,
                bound,
                "invoke_menu",
                args.as_object().unwrap_or(&empty),
            )?;
            let tracker = cell_trackers.entry(tracker_key).or_default();
            tracker.clipboard.observe(self.pasteboard.change_count());
            let path =
                validate_menu_input(args.as_object().unwrap_or(&empty), bound, Some(tracker))
                    .map_err(|e| app_error(&e))?;
            (path, bound.pid, bound.window_id)
        };
        let menu_args = args.as_object().unwrap_or(&empty);
        let copies_clipboard =
            crate::cua::desktop::guards::is_copy_action("invoke_menu", menu_args, None);
        let pastes = strict_guards_active(inner, &key)
            && crate::cua::desktop::guards::is_paste_action("invoke_menu", menu_args, None, None);
        inner.clipboard_copy_before = None;
        inner.clipboard_intent = if pastes {
            // Admitted above only on the cell's own copy; the dispatch checks it once more.
            let owned = inner
                .cell_trackers
                .get(&(ctx.thread.clone(), ctx.cell_id.clone()))
                .and_then(|t| t.clipboard.owned());
            let Some(owned) = owned else {
                return Err(app_error(
                    &crate::cua::desktop::guards::clipboard_paste_refusal(),
                ));
            };
            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Paste { owned })
        } else if copies_clipboard {
            inner
                .cell_tracker_mut(&ctx.thread, &ctx.cell_id)
                .clipboard
                .revoke();
            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Copy)
        } else {
            None
        };
        // Windowless macOS `invoke_menu` omits a zero `window_id` (goat-cu #356).
        let forwarded = if bound_window_id > 0 {
            json!({"pid": bound_pid, "window_id": bound_window_id, "path": path})
        } else {
            json!({"pid": bound_pid, "path": path})
        };
        let reply = match self
            .send_input(inner, ctx, &key, "invoke_menu", forwarded, &app, None)
            .await?
        {
            InputDispatch::Envelope(envelope) => envelope,
            InputDispatch::PassThroughRefusal(refused) => {
                if Self::refusal_clears_foreground(&refused.value) {
                    self.invalidate_foreground_lease(inner, ctx);
                }
                return Ok(refused);
            }
            InputDispatch::Ambiguous { envelope, error } => {
                if Self::result_names_sheet(&envelope) || Self::refusal_clears_foreground(&envelope)
                {
                    self.invalidate_foreground_lease(inner, ctx);
                }
                return Err(app_error(&error));
            }
        };
        if Self::result_names_sheet(&reply) {
            self.invalidate_foreground_lease(inner, ctx);
        }
        if copies_clipboard {
            let before = inner.clipboard_copy_before.take().flatten();
            let sent = driver_error(&reply, Some("invoke_menu"), None).is_none();
            let after = if sent {
                crate::cua::desktop::clipboard_owner::settle_copy(&*self.pasteboard, before).await
            } else {
                None
            };
            inner
                .cell_tracker_mut(&ctx.thread, &ctx.cell_id)
                .clipboard
                .finish_copy(before, after);
        }
        let mut out = input_reply("invoke_menu", &reply, None);
        if let Some(settle) = SettleRequest::from_args("invoke_menu", menu_args) {
            self.settle_after_input(inner, ctx, &key, settle, &mut out)
                .await?;
        }
        Ok(out)
    }

    /// Name the helper's display name and authoritative bundle path on denial. Set
    /// `details.showPermissionGuide` once per session until grant or reset.
    pub fn screen_recording_not_ready_error(
        &self,
        session_id: &str,
        display_name: &str,
        bundle_path: Option<&std::path::Path>,
    ) -> crate::api::SurfaceError {
        self.screen_recording_guide_gate
            .to_surface_error(session_id, display_name, bundle_path)
    }

    /// Clears per-session Screen Recording guide state when permission is granted or a session resets.
    pub fn reset_screen_recording_guide_session(&self, session_id: &str) {
        self.screen_recording_guide_gate.reset_session(session_id);
    }

    /// Resolves and verifies the helper computer use runs through right now.
    pub(super) async fn helper(&self) -> Option<crate::cua::driver::HelperApp> {
        self.resolve_launch(crate::cua::driver::is_helper_busy())
            .await
            .and_then(|l| l.helper)
    }

    /// Record the hello's permission without restarting a freshly started helper. Only its
    /// overlay channel can confirm a live tap. Without a helper, restore host rules.
    pub(super) fn apply_started_helper_escape_tap(
        &self,
        hello: Option<&crate::cua::driver::HelperHello>,
    ) {
        let Some(hello) = hello else {
            self.helper_escape_tap.set_helper_mode(false);
            return;
        };
        self.helper_escape_tap.set_helper_mode(true);
        if let Some(granted) = hello.input_monitoring {
            self.helper_escape_tap.record_permission(granted);
        }
    }

    /// Ask the person and prompt macOS via the helper once per run. Wait for grants until the
    /// deadline, then restart on grant.
    pub(super) async fn wait_for_grants(&self, ctx: &AppCallCtx) -> Result<(), AppError> {
        use std::sync::atomic::Ordering;
        if !self.is_enabled() {
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        let Some(helper) = self.helper().await else {
            return Ok(());
        };
        let pending = || {
            not_sent(
                "computer_use_permission_pending",
                "Computer use is waiting for the person to allow it in System Settings.",
                "GOAT asked the person to allow computer use; end your turn and call again after they do.",
            )
        };
        let declined = || {
            self.declined
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((ctx.thread.clone(), ctx.run_id.clone()));
            permission_declined()
        };
        let bundle_display_name = crate::cua::permissions::read_bundle_display_name(&helper.app)
            .unwrap_or_else(|| helper.display_name().to_owned());
        let sr_session = ctx.thread.as_str();
        let granted = || async {
            let _ = self.screen_recording_guide_gate.evaluate(
                sr_session,
                true,
                &bundle_display_name,
                Some(&helper.app),
            );
            self.grants_missing.store(false, Ordering::SeqCst);
            self.restart_driver.store(true, Ordering::SeqCst);
            *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = None;
            self.desk.close_permissions(&ctx.thread, &ctx.run_id).await;
        };
        let reserve = Duration::from_millis(1500);
        let until = ctx.deadline.checked_sub(reserve).unwrap_or(ctx.deadline);
        let read = |prompt: bool| {
            let at = (tokio::time::Instant::now() + Duration::from_secs(8)).min(until);
            crate::cua::helper::probe_grants(&helper, prompt, at)
        };
        let first = match read(false).await {
            Ok(g) => {
                if let Some(avail) = g.input_monitoring {
                    self.note_helper_input_monitoring(avail);
                }
                g
            }
            Err(err) => {
                // Helper did not answer: NEVER falsely tell the user to re-grant already-granted
                // Accessibility or Screen Recording permissions.
                tracing::warn!(
                    target: "goat2_host::cua::engine",
                    "helper grants probe failed: {err}"
                );
                self.grants_missing.store(false, Ordering::SeqCst);
                *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = None;
                return Err(Self::helper_unreachable_error());
            }
        };
        if first.complete() {
            granted().await;
            return Ok(());
        }
        if first.screen_recording {
            let _ = self.screen_recording_guide_gate.evaluate(
                sr_session,
                true,
                &bundle_display_name,
                Some(&helper.app),
            );
        }
        if self
            .desk
            .permissions_declined(&ctx.thread, &ctx.run_id)
            .await
        {
            return Err(declined());
        }
        let missing: Vec<&'static str> = [
            (!first.accessibility).then_some("accessibility"),
            (!first.screen_recording).then_some("screen_recording"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let _ = self
            .desk
            .ask_permissions(&ctx.thread, &ctx.run_id, helper.display_name(), &missing)
            .await;
        let mut sr_guide_allowed: Option<bool> = None;
        let mut eval_sr_guide = || -> bool {
            *sr_guide_allowed.get_or_insert_with(|| {
                let surface_err = self.screen_recording_not_ready_error(
                    sr_session,
                    &bundle_display_name,
                    Some(&helper.app),
                );
                let show = surface_err
                    .details
                    .as_ref()
                    .and_then(|d| d.get("showPermissionGuide"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                tracing::info!(
                    target: "goat2_host::cua::engine",
                    session = sr_session,
                    display_name = %bundle_display_name,
                    bundle_path = %helper.app.display(),
                    show_permission_guide = show,
                    "screen recording permission missing"
                );
                show
            })
        };
        let first_prompt = self
            .prompted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((ctx.thread.clone(), ctx.run_id.clone()));
        let only_screen_recording_missing = first.accessibility && !first.screen_recording;
        let mut last = Some(first);
        let should_raise_os_prompt = first_prompt
            && if only_screen_recording_missing {
                eval_sr_guide()
            } else {
                true
            };
        if should_raise_os_prompt && let Ok(g) = read(true).await {
            if let Some(avail) = g.input_monitoring {
                self.note_helper_input_monitoring(avail);
            }
            if g.screen_recording {
                let _ = self.screen_recording_guide_gate.evaluate(
                    sr_session,
                    true,
                    &bundle_display_name,
                    Some(&helper.app),
                );
            }
            let complete = g.complete();
            last = Some(g);
            if complete {
                granted().await;
                return Ok(());
            }
        }
        // Show Accessibility before Screen Recording, closing even on cancellation. Never repeat
        // a refused guide during this wait or Screen Recording within the session.
        let mut shown = self.guide.get().map(|guide| ShownGuide {
            guide: guide.clone(),
            id: None,
        });
        let mut showing: Option<&'static str> = None;
        let mut refused: HashSet<&'static str> = HashSet::new();
        let outcome = loop {
            if !self.is_enabled() {
                break Err(Self::disabled_error());
            }
            if self.is_emergency_stopped() {
                break Err(Self::emergency_stopped_error());
            }
            let want = match last.as_ref() {
                Some(g) if g.accessibility => "screen_recording",
                _ => "accessibility",
            };
            if let Some(guide) = shown.as_mut()
                && showing != Some(want)
                && !refused.contains(want)
            {
                let allow_show = if want == "screen_recording" {
                    eval_sr_guide()
                } else {
                    true
                };
                if !allow_show {
                    refused.insert(want);
                    if showing.take().is_some() {
                        guide.replace(None);
                    }
                } else {
                    let id = tokio::time::timeout_at(
                        until,
                        guide.guide.show(
                            &ctx.thread,
                            want,
                            &helper.app,
                            helper.display_name(),
                            until,
                        ),
                    )
                    .await
                    .ok()
                    .flatten();
                    if id.is_none() {
                        refused.insert(want);
                        if showing.take().is_some() {
                            guide.replace(None);
                        }
                    } else {
                        showing = Some(want);
                        guide.replace(id);
                    }
                }
            }
            if tokio::time::Instant::now() + Duration::from_secs(2) >= until {
                break Err(pending());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            if !self.is_enabled() {
                break Err(Self::disabled_error());
            }
            if self.is_emergency_stopped() {
                break Err(Self::emergency_stopped_error());
            }
            if self
                .desk
                .permissions_declined(&ctx.thread, &ctx.run_id)
                .await
            {
                break Err(declined());
            }
            if let Ok(g) = read(false).await {
                if let Some(avail) = g.input_monitoring {
                    self.note_helper_input_monitoring(avail);
                }
                let complete = g.complete();
                last = Some(g);
                if complete {
                    granted().await;
                    break Ok(());
                }
            }
        };
        if let Some(guide) = shown.as_mut() {
            guide.replace(None);
        }
        outcome
    }
}

/// True only while the bound window opted in to strict input guards (else paste needs no owner).
fn strict_guards_active(inner: &Inner, key: &(ThreadId, String)) -> bool {
    let bound = inner.bound.get(key);
    bound.is_some_and(|b| b.strict_input_guards == Some(true))
}
