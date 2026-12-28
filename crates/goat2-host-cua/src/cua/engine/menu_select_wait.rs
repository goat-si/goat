//! list_menu_bar_extras, select_text and wait_for.

use super::*;

impl CuaAppEngine {
    /// Host-controlled read-only listing of macOS menu bar extras (`menu_bar_extras` with
    /// `operation: "system"` / `"list"` only; mutating keys/operations are refused before dispatch
    /// and excluded security/vault or GOAT items are filtered out).
    pub(super) async fn list_menu_bar_extras(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        for forbidden in ["operation", "item", "menu_item", "open_handle"] {
            if args_map.contains_key(forbidden) {
                return Err(not_sent(
                    "invalid_argument",
                    "list_menu_bar_extras is read-only and does not accept mutating menu bar arguments.",
                    "Pass only optional pid, owner_pid, or timeout_ms.",
                ));
            }
        }
        let requested_pid = match args_map.get("pid") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64().filter(|p| *p > 0) {
                Some(p) => Some(p),
                None => {
                    return Err(not_sent(
                        "invalid_argument",
                        "pid must be a positive integer.",
                        "Pass a valid process pid or omit pid to inspect SystemUIServer.",
                    ));
                }
            },
        };
        let owner_pid = match args_map.get("owner_pid") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64().filter(|p| *p > 0) {
                Some(p) => Some(p),
                None => {
                    return Err(not_sent(
                        "invalid_argument",
                        "owner_pid must be a positive integer.",
                        "Pass a valid owner_pid or omit it.",
                    ));
                }
            },
        };
        let timeout_ms = args_map
            .get("timeout_ms")
            .or_else(|| args_map.get("timeoutMs"))
            .and_then(Value::as_u64)
            .map(|ms| ms.clamp(100, 10_000));
        let mut apps_reply = {
            let driver = self
                .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
                .await?;
            driver
                .call_envelope("list_apps", json!({}), ctx.deadline)
                .await
        };
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &apps_reply.envelope);
        Self::record_driver_call_outcome(inner, &apps_reply.envelope);
        if is_driver_connection_lost(&apps_reply.envelope)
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
                    &apps_reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            apps_reply = live_driver
                .call_envelope("list_apps", json!({}), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &apps_reply.envelope);
            Self::record_driver_call_outcome(inner, &apps_reply.envelope);
            if is_driver_connection_lost(&apps_reply.envelope)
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
        if let Some(err) = driver_error(&apps_reply.envelope, Some("list_apps"), None) {
            return Err(app_error(&err));
        }
        let pid_apps: HashMap<u64, (Option<String>, Option<String>)> =
            driver_value(&apps_reply.envelope)
                .and_then(|v| v.get("apps").or_else(|| v.get("applications")))
                .and_then(Value::as_array)
                .map(|apps| {
                    apps.iter()
                        .filter_map(|app| {
                            let obj = app.as_object()?;
                            let pid = obj.get("pid").and_then(Value::as_u64)?;
                            let bundle_id = obj
                                .get("bundle_id")
                                .or_else(|| obj.get("bundleId"))
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            let name = obj
                                .get("name")
                                .or_else(|| obj.get("app"))
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            Some((pid, (bundle_id, name)))
                        })
                        .collect()
                })
                .unwrap_or_default();
        let is_excluded_pid = |pid: u64| -> bool {
            pid_apps.get(&pid).is_some_and(|(bundle_id, name)| {
                bundle_id
                    .as_deref()
                    .is_some_and(crate::cua::manifest::is_excluded_application)
                    || name
                        .as_deref()
                        .is_some_and(crate::cua::manifest::is_excluded_application)
            })
        };
        let target_pid = if let Some(pid) = requested_pid {
            if is_excluded_pid(pid) {
                return Err(not_sent(
                    "app_excluded",
                    "This application's menu bar extras are excluded by safety policy.",
                    "Inspect only SystemUIServer or approved, non-excluded applications.",
                ));
            }
            let is_system_ui = pid_apps.get(&pid).is_some_and(|(bundle_id, _)| {
                bundle_id
                    .as_deref()
                    .is_some_and(|b| b.eq_ignore_ascii_case("com.apple.systemuiserver"))
            });
            let is_admitted_pid = is_system_ui
                || inner
                    .bound
                    .values()
                    .any(|b| b.pid == pid && inner.admitted.contains(&b.app_id))
                || pid_apps.get(&pid).is_some_and(|(bundle_id, _)| {
                    bundle_id
                        .as_deref()
                        .is_some_and(|b| inner.admitted.contains(&app_key(b)))
                });
            if !is_admitted_pid {
                return Err(not_sent(
                    "app_not_approved",
                    "That pid is not SystemUIServer or an approved application.",
                    "Omit pid to inspect SystemUIServer, or approve the application first.",
                ));
            }
            pid
        } else {
            let sys_args = json!({"operation": "system"});
            let mut sys_reply = {
                let driver = self
                    .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
                    .await?;
                driver
                    .call_envelope("menu_bar_extras", sys_args.clone(), ctx.deadline)
                    .await
            };
            let mut person_stopped =
                self.dispatch_embedded_daemon_signals(inner, &sys_reply.envelope);
            Self::record_driver_call_outcome(inner, &sys_reply.envelope);
            if is_driver_connection_lost(&sys_reply.envelope)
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
                        &sys_reply.envelope,
                        Some(&ctx.thread),
                        ctx.deadline,
                    )
                    .await
                    == SessionRecoveryOutcome::RevivedOnExistingTransport
                && let Some(live_driver) = inner.driver.as_ref()
            {
                sys_reply = live_driver
                    .call_envelope("menu_bar_extras", sys_args.clone(), ctx.deadline)
                    .await;
                person_stopped = self.dispatch_embedded_daemon_signals(inner, &sys_reply.envelope);
                Self::record_driver_call_outcome(inner, &sys_reply.envelope);
                if is_driver_connection_lost(&sys_reply.envelope)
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
            if let Some(err) = driver_error(
                &sys_reply.envelope,
                Some("menu_bar_extras"),
                Some(&sys_args),
            ) {
                return Err(app_error(&err));
            }
            let Some(pid) = driver_value(&sys_reply.envelope)
                .and_then(|v| v.get("pid").or_else(|| v.get("system_ui_server_pid")))
                .and_then(Value::as_u64)
                .filter(|p| *p > 0)
            else {
                return Err(not_sent(
                    "unavailable",
                    "Could not resolve SystemUIServer pid for menu bar extras.",
                    "Pass an explicit pid or observe the app window instead.",
                ));
            };
            pid
        };
        let mut list_args = Map::new();
        list_args.insert("operation".into(), json!("list"));
        list_args.insert("pid".into(), json!(target_pid));
        if let Some(owner) = owner_pid {
            list_args.insert("owner_pid".into(), json!(owner));
        }
        if let Some(ms) = timeout_ms {
            list_args.insert("timeout_ms".into(), json!(ms));
        }
        let list_val = Value::Object(list_args);
        let mut reply = {
            let driver = self
                .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
                .await?;
            driver
                .call_envelope("menu_bar_extras", list_val.clone(), ctx.deadline)
                .await
        };
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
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
                .call_envelope("menu_bar_extras", list_val.clone(), ctx.deadline)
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
        if let Some(err) = driver_error(&reply.envelope, Some("menu_bar_extras"), Some(&list_val)) {
            return Err(app_error(&err));
        }
        let mut value = driver_value(&reply.envelope)
            .cloned()
            .unwrap_or_else(|| json!({"pid": target_pid, "items": []}));
        if let Some(items) = value.get_mut("items").and_then(Value::as_array_mut) {
            items.retain(|item| {
                let Some(obj) = item.as_object() else {
                    return true;
                };
                if ["owner_pid", "host_pid"]
                    .iter()
                    .filter_map(|k| obj.get(*k).and_then(Value::as_u64))
                    .any(&is_excluded_pid)
                {
                    return false;
                }
                ![
                    "bundle_id",
                    "owner_bundle_id",
                    "app",
                    "owner_app",
                    "identifier",
                    "title",
                ]
                .iter()
                .filter_map(|k| obj.get(*k).and_then(Value::as_str))
                .any(crate::cua::manifest::is_excluded_application)
            });
        }
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image: None,
        })
    }

    /// Builds selection arguments from the bound window's references, runs the approval, pause,
    /// and lease gates, and dispatches `select_text`; a driver without the tool is refused
    /// unsupported, nothing sent.
    pub(super) async fn select_text(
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
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        let observations = inner.observations.entry(ctx.thread.clone()).or_default();
        let resolve = |el: &Map<String, Value>, b: &BoundWindow| {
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
            observations
                .index
                .resolve_element(&element)
                .map(str::to_owned)
        };
        let bound = inner
            .bound
            .get(&key)
            .ok_or_else(super::errors_redaction::not_bound)?;
        inner
            .foreign
            .check(&ctx.thread, bound, "select_text", args_map)?;
        crate::cua::desktop::browser_surface::guard(bound, "select_text", args_map, &resolve)?;
        let forwarded =
            crate::cua::desktop::selection_extras::select_text_args(args_map, bound, resolve)
                .map_err(|e| app_error(&e))?;
        self.send_select_text(inner, ctx, &key, Value::Object(forwarded), &app)
            .await
    }

    /// Sends one prepared select_text and reads its answer.
    pub(super) async fn send_select_text(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        forwarded: Value,
        app: &str,
    ) -> Result<AppReply, AppError> {
        let envelope = self
            .send_input_raw(inner, ctx, key, "select_text", forwarded.clone(), app, None)
            .await?;
        if Self::result_names_sheet(&envelope) || Self::refusal_clears_foreground(&envelope) {
            self.invalidate_foreground_lease(inner, ctx);
        }
        if crate::cua::desktop::selection_extras::tool_unavailable(
            &envelope,
            "select_text",
            &forwarded,
        ) {
            return Err(not_sent(
                "unsupported",
                crate::cua::desktop::selection_extras::SELECT_TEXT_UNSUPPORTED,
                "Use setValue(target, value) to replace the field's whole value.",
            ));
        }
        if let Some(mut error) = crate::cua::desktop::selection_extras::driver_failure(
            &envelope,
            "select_text",
            &forwarded,
        ) {
            if can_pass_through_refusal("select_text", &envelope, &forwarded, &error) {
                return Ok(refused_app_reply(&envelope, &error));
            }
            if driver_outcome_safety(Some("select_text"), &envelope, Some(&forwarded))
                .possible_commit
            {
                error.effect_started = true;
            }
            return Err(app_error(&error));
        }
        Ok(input_reply("select_text", &envelope, None))
    }

    /// Prepares `app.waitFor` under `inner`, returning `(pid, window_id, initial_generation)` so
    /// the caller can release the `inner` mutex BEFORE entering the multi-tick polling loop.
    pub(super) async fn prepare_wait_for(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
    ) -> Result<(u64, u64, u64), AppError> {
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
        if target_window_id > 0
            && let Ok(pid32) = u32::try_from(target_pid)
        {
            self.promote_live_target(&ctx.thread, pid32, target_window_id);
        }
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        if inner.driver.is_none() {
            return Err(Self::driver_unavailable_error());
        }
        Ok((target_pid, target_window_id, inner.generation))
    }

    /// With screen capture off, a read that might look at the screen's pixels is not made.
    pub(super) fn unproven_text_only_read_error() -> AppError {
        let token = SafeRefusalCode::parse_or_unknown("driver_schema_unverifiable");
        Self::screen_capture_disabled_error()
            .with_raw_code(token.clone())
            .with_detail(token)
    }

    /// Runs `app.waitFor` WITHOUT holding `self.inner` across poll sleeps, checking
    /// `connection_generation` on every tick and preserving `WaitOutcome.category` and `evidence`.
    pub(super) async fn run_wait_for_unlocked(
        &self,
        ctx: &AppCallCtx,
        args: &Value,
        target_pid: u64,
        target_window_id: u64,
        initial_generation: u64,
    ) -> Result<AppReply, AppError> {
        let empty = Map::new();
        let outcome = crate::cua::desktop::wait::run_desktop_wait(
            &UnlockedWaitVia {
                engine: self,
                thread: &ctx.thread,
                target_pid: u32::try_from(target_pid).ok(),
                target_window_id,
                generation: std::sync::atomic::AtomicU64::new(initial_generation),
                deadline: ctx.deadline,
            },
            args.as_object().unwrap_or(&empty),
            target_pid,
            target_window_id,
            deadline_ms(ctx.deadline),
        )
        .await
        .map_err(|e| {
            if e.code == crate::cua::desktop::wait::SCREEN_CAPTURE_DISABLED {
                Self::unproven_text_only_read_error()
            } else {
                app_error(&e)
            }
        })?;
        let mut value = outcome.value;
        if let Some(map) = value.as_object_mut() {
            map.insert("category".into(), json!(outcome.category));
            map.insert("evidence".into(), json!(outcome.evidence));
        }
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image: None,
        })
    }
}
