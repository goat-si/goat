//! bind_app.

use super::*;

impl CuaAppEngine {
    /// Resolves the window the cell named against the driver's own lists; the dispatcher mints
    /// the targetRef from the binding answered here.
    pub(super) async fn bind(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let string = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let mut bundle_id = string("bundle_id").or_else(|| string("bundleId"));
        let name = string("name");
        let raw_bundle_arg = args.get("bundle_id").or_else(|| args.get("bundleId"));
        let raw_window_arg = args.get("window_id").or_else(|| args.get("windowId"));
        let mut explicit_window_id = args
            .get("explicit_window_id")
            .or_else(|| args.get("explicitWindowId"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let requested_windowless = raw_window_arg.and_then(Value::as_u64) == Some(0);
        let mut requested = raw_window_arg.and_then(Value::as_u64).filter(|w| *w > 0);
        if let Some(raw_mention) = args.get("mentionId").or_else(|| args.get("mention_id")) {
            let Some(mention_id) = raw_mention.as_str().filter(|s| {
                !s.is_empty() && !s.trim().is_empty() && !s.chars().any(char::is_control)
            }) else {
                return Err(not_sent(
                    "invalid_argument",
                    "mentionId must be a non-empty string without control characters.",
                    "Pass a mentionId from the turn's @app or @window context.",
                ));
            };
            if let Some(win_hint) = ctx.binding_hints.window_by_mention_id(mention_id) {
                if let Some(raw_bundle) = raw_bundle_arg
                    && raw_bundle.as_str() != Some(win_hint.app_bundle_id.as_str())
                {
                    return Err(not_sent(
                        "invalid_argument",
                        "bundleId does not match the server-provided window mention.",
                        "Pass either mentionId or its matching bundleId.",
                    ));
                }
                let hint_window_id = win_hint
                    .window_id
                    .parse::<u64>()
                    .ok()
                    .filter(|w| *w > 0)
                    .ok_or_else(|| {
                        not_sent(
                            "invalid_argument",
                            "The server-provided window mention has an invalid windowId.",
                            "Pass windowId from screen.discover().",
                        )
                    })?;
                if let Some(raw_win) = raw_window_arg {
                    let matches_u64 = raw_win.as_u64() == Some(hint_window_id);
                    let matches_str = raw_win.as_str() == Some(win_hint.window_id.as_str());
                    if !matches_u64 && !matches_str {
                        return Err(not_sent(
                            "invalid_argument",
                            "windowId does not match the server-provided window mention.",
                            "Pass either mentionId or its matching windowId.",
                        ));
                    }
                }
                bundle_id = Some(win_hint.app_bundle_id.clone());
                requested = Some(hint_window_id);
                explicit_window_id = true;
            } else if let Some(app_hint) = ctx.binding_hints.app_by_mention_id(mention_id) {
                if let Some(raw_bundle) = raw_bundle_arg
                    && raw_bundle.as_str() != Some(app_hint.app_bundle_id.as_str())
                {
                    return Err(not_sent(
                        "invalid_argument",
                        "bundleId does not match the server-provided app mention.",
                        "Pass either mentionId or its matching bundleId.",
                    ));
                }
                bundle_id = Some(app_hint.app_bundle_id.clone());
            } else {
                return Err(not_sent(
                    "unsupported",
                    "The current turn has no matching server-provided app or window mention.",
                    "Pass a mentionId from the turn's @app/@window context or use screen.discover().",
                ));
            }
        }
        let requested = match requested {
            Some(wid) => wid,
            None if requested_windowless => {
                if !cfg!(target_os = "macos") {
                    return Err(not_sent(
                        "target_missing",
                        "This app is running with no open window; open a window first.",
                        "Open a window in the app, then call screen.app(...) again.",
                    ));
                }
                if bundle_id.is_none() && name.is_none() {
                    return Err(not_sent(
                        "invalid_argument",
                        "bind_app with windowId 0 needs bundleId or name.",
                        "Pass bundleId or name for a windowless macOS app.",
                    ));
                }
                0
            }
            None => {
                return Err(not_sent(
                    "invalid_argument",
                    "bind_app needs a windowId.",
                    "Pass windowId from screen.discover(), with or without a name.",
                ));
            }
        };
        let mut apps =
            on_heap(|| self.driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline))
                .await?
                .call_envelope("list_apps", json!({}), ctx.deadline)
                .await;
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &apps.envelope);
        Self::record_driver_call_outcome(inner, &apps.envelope);
        if is_driver_connection_lost(&apps.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(inner, &apps.envelope, Some(&ctx.thread), ctx.deadline)
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            apps = live_driver
                .call_envelope("list_apps", json!({}), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &apps.envelope);
            Self::record_driver_call_outcome(inner, &apps.envelope);
            if is_driver_connection_lost(&apps.envelope)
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
        if let Some(error) = driver_error(&apps.envelope, Some("list_apps"), None) {
            return Err(app_error(&error));
        }
        let listed = driver_value(&apps.envelope)
            .and_then(|v| v.get("apps"))
            .cloned();
        // Reject shared UWP hosts and invalid or excluded Windows paths before admission.
        if let Some(package) = bundle_id
            .as_deref()
            .and_then(crate::cua::windows_hosted::packaged_app_id)
        {
            bundle_id = Some(package.to_owned());
        }
        if let Some(raw_b) = bundle_id.as_deref() {
            if crate::cua::windows_identity::is_shared_uwp_host_executable(raw_b) {
                return Err(not_sent(
                    "invalid_argument",
                    "ApplicationFrameHost cannot be bound as an app identity; pass the UWP app's bundleId or windowId.",
                    "Pass the app's bundleId or windowId from screen.discover().",
                ));
            }
            if crate::cua::windows_identity::looks_like_windows_path(raw_b) {
                if crate::cua::approvals::is_excluded(raw_b) {
                    return Err(not_sent(
                        "app_excluded",
                        "GOAT never controls this app.",
                        "Do this step another way, or ask the person to do it.",
                    ));
                }
                let Some(norm) =
                    crate::cua::windows_identity::normalize_windows_executable_path(raw_b)
                else {
                    return Err(not_sent(
                        "invalid_argument",
                        "bundleId is not a valid Windows executable path.",
                        "Pass bundleId from screen.discover() or a valid absolute executable path.",
                    ));
                };
                if crate::cua::windows_identity::is_shared_uwp_host_executable(&norm) {
                    return Err(not_sent(
                        "invalid_argument",
                        "ApplicationFrameHost cannot be bound as an app identity; pass the UWP app's bundleId or windowId.",
                        "Pass the app's bundleId or windowId from screen.discover().",
                    ));
                }
                bundle_id = Some(norm);
            }
        }
        // On Windows, defer approval and manifest admission until live PID checks verify host
        // ownership, kernel image path and elevation. Otherwise GOAT's own electron.exe or an
        // elevated or mismatched app could be admitted.
        let app_bundle = if cfg!(windows) {
            None
        } else {
            bundle_id.clone().or_else(|| {
                let rows = listed.as_ref()?.as_array()?;
                let extract = |app: &Value| {
                    app.as_object()
                        .and_then(crate::cua::windows_identity::bundle_of_row)
                };
                let matches_name = |app: &&Value| {
                    name.is_some() && app.get("name").and_then(Value::as_str) == name.as_deref()
                };
                if requested == 0 {
                    let preferred = rows.iter().find(|app| {
                        matches_name(app)
                            && app
                                .get("pid")
                                .and_then(Value::as_u64)
                                .is_some_and(|p| p > 0)
                            && app.get("running") != Some(&Value::Bool(false))
                    });
                    return preferred
                        .or_else(|| rows.iter().find(matches_name))
                        .and_then(extract);
                }
                let matching: Vec<&Value> = rows.iter().filter(matches_name).collect();
                if matching.is_empty() {
                    return None;
                }
                let mut distinct: BTreeSet<String> = BTreeSet::new();
                let mut single: Option<String> = None;
                for row in matching {
                    let id = extract(row)?;
                    if crate::cua::approvals::is_excluded(&id) {
                        return None;
                    }
                    distinct.insert(app_key(&id));
                    single.get_or_insert(id);
                }
                (distinct.len() == 1).then_some(single).flatten()
            })
        };
        if let Some(error) = crate::cua::desktop::webapp_shim::refusal(app_bundle.as_deref()) {
            return Err(app_error(&error));
        }
        if let Some(app) = &app_bundle {
            self.approved(inner, ctx, app).await?;
        }
        let driver = on_heap(|| {
            self.driver_for_thread(
                inner,
                app_bundle.as_deref(),
                Some(&ctx.thread),
                ctx.deadline,
            )
        })
        .await?;
        let pids: BTreeSet<u64> = listed
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|app| match &bundle_id {
                // Scan fields only. Limit Win32 probes to the target PID to keep probe cost
                // constant.
                Some(b) => app.as_object().is_some_and(|rec| {
                    crate::cua::windows_identity::row_matches_app_id_fields(rec, b)
                }),
                None => {
                    name.is_some() && app.get("name").and_then(Value::as_str) == name.as_deref()
                }
            })
            .filter_map(|app| app.get("pid").and_then(Value::as_u64))
            .collect();
        // A packaged app's window may belong to the shared frame host, whose row names no app, so the
        // window itself is asked.
        let shows_wanted_package = cfg!(windows)
            && requested > 0
            && bundle_id.as_deref().is_some_and(|wanted| {
                crate::cua::windows_hosted::window_shows_packaged_app(wanted, requested)
            });
        let defer_windows_live_pid_lookup = cfg!(windows)
            && requested > 0
            && bundle_id
                .as_deref()
                .and_then(crate::cua::windows_identity::normalize_windows_executable_path)
                .is_some()
            && listed
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row.get("pid")
                            .and_then(Value::as_u64)
                            .is_some_and(|p| p > 0)
                            && row.get("running") != Some(&Value::Bool(false))
                            && row.as_object().is_some_and(|rec| {
                                crate::cua::windows_identity::bundle_of_row(rec).is_none()
                            })
                    })
                });
        if bundle_id.is_some()
            && listed.as_ref().is_some_and(Value::is_array)
            && pids.is_empty()
            && !defer_windows_live_pid_lookup
            && !shows_wanted_package
        {
            return Err(app_error(&fail("target_missing", "")));
        }
        if requested == 0 {
            let matching_rows: Vec<&Value> = listed
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|app| {
                    let live = app
                        .get("pid")
                        .and_then(Value::as_u64)
                        .is_some_and(|p| p > 0)
                        && app.get("running") != Some(&Value::Bool(false));
                    if !live {
                        return false;
                    }
                    match &bundle_id {
                        Some(b) => {
                            app.get("bundle_id").and_then(Value::as_str) == Some(b.as_str())
                                || app.get("executable").and_then(Value::as_str) == Some(b.as_str())
                        }
                        None => {
                            name.is_some()
                                && app.get("name").and_then(Value::as_str) == name.as_deref()
                        }
                    }
                })
                .collect();
            let live_pids: BTreeSet<u64> = matching_rows
                .iter()
                .filter_map(|app| app.get("pid").and_then(Value::as_u64))
                .collect();
            if live_pids.is_empty() {
                return Err(app_error(&fail("target_missing", "")));
            }
            if live_pids.len() > 1 {
                return Err(not_sent(
                    "target_ambiguous",
                    "Multiple processes match this app without a windowId.",
                    "Pass windowId from screen.discover().",
                ));
            }
            let Some(&pid) = live_pids.iter().next() else {
                return Err(app_error(&fail("target_missing", "")));
            };
            let app_row = matching_rows.first().copied();
            let row_bundle = app_row
                .and_then(|r| {
                    r.get("bundle_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            r.get("executable")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                        })
                })
                .map(str::to_owned)
                .or(bundle_id.clone());
            if let Some(error) = crate::cua::desktop::webapp_shim::refusal(row_bundle.as_deref()) {
                return Err(app_error(&error));
            }
            let app_id = row_bundle
                .clone()
                .or(name.clone())
                .unwrap_or_else(|| format!("pid {pid}"));
            if self.live_control_state.is_thread_pid_or_app_controlled(
                &ctx.thread,
                u32::try_from(pid).ok(),
                Some(&app_id),
            ) {
                return Err(not_sent(
                    "user_in_control",
                    "The person is currently controlling this app from live view.",
                    "Wait until the person gives back control, then observe and continue.",
                ));
            }
            if app_bundle.as_deref() != Some(app_id.as_str()) {
                self.approved(inner, ctx, &app_id).await?;
            }
            if row_bundle != app_bundle {
                let _ = on_heap(|| {
                    self.driver_for_thread(
                        inner,
                        row_bundle.as_deref(),
                        Some(&ctx.thread),
                        ctx.deadline,
                    )
                })
                .await?;
            }
            let app_name = app_row
                .and_then(|r| r.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .or_else(|| name.clone());
            inner.bindings.insert(
                (ctx.thread.clone(), pid, 0),
                (app_id.clone(), row_bundle.clone()),
            );
            if explicit_window_id {
                inner
                    .implicit_window_bindings
                    .remove(&(ctx.thread.clone(), pid, 0));
            } else {
                inner
                    .implicit_window_bindings
                    .insert((ctx.thread.clone(), pid, 0));
            }
            self.activity_handle().touch_session(&ctx.thread);
            let mut value = Map::new();
            value.insert("pid".into(), json!(pid));
            value.insert("windowId".into(), json!(0));
            value.insert("hasWindow".into(), json!(false));
            value.insert("binding".into(), json!({"pid": pid, "windowId": 0}));
            if let Some(bundle) = row_bundle {
                value.insert("bundle_id".into(), json!(bundle));
            }
            if let Some(app_name) = app_name {
                value.insert("name".into(), json!(app_name));
            }
            return Ok(AppReply {
                value: Value::Object(value),
                effect: Effect::NotSent,
                image: None,
            });
        }
        let only_pid = if listed.as_ref().is_some_and(Value::is_array) && pids.len() == 1 {
            pids.iter().next().copied()
        } else {
            None
        };
        // Scoped listings require `resources.apps` on every OS. Use the display listing while
        // app admission is deferred.
        let filter = if app_bundle.is_none() {
            None
        } else {
            match (only_pid, &bundle_id) {
                (Some(pid), _) => Some(json!({"pid": pid})),
                (None, Some(b)) if !listed.as_ref().is_some_and(Value::is_array) => {
                    Some(json!({"app": b}))
                }
                _ => None,
            }
        };
        let mut bundle_filtered =
            cfg!(target_os = "macos") && filter.as_ref().is_some_and(|f| f.get("app").is_some());
        let mut windows = driver
            .call_envelope(
                "list_windows",
                filter.clone().unwrap_or_else(|| json!({})),
                ctx.deadline,
            )
            .await;
        let mut person_stopped =
            self.dispatch_embedded_daemon_signals_for_driver(driver, &windows.envelope);
        let mut absence_unproven = false;
        let has_window = |reply: &EnvelopeReply| {
            driver_value(&reply.envelope)
                .and_then(|v| v.get("windows"))
                .and_then(Value::as_array)
                .is_some_and(|w| {
                    w.iter()
                        .any(|w| w.get("window_id") == Some(&json!(requested)))
                })
        };
        if !person_stopped
            && filter.is_some()
            && driver_value(&windows.envelope)
                .and_then(|v| v.get("windows"))
                .is_some_and(Value::is_array)
            && !has_window(&windows)
        {
            absence_unproven = !listing_proves_absent(driver_value(&windows.envelope), requested);
            windows = driver
                .call_envelope("list_windows", json!({}), ctx.deadline)
                .await;
            person_stopped =
                self.dispatch_embedded_daemon_signals_for_driver(driver, &windows.envelope);
            bundle_filtered = false;
        }
        if is_driver_connection_lost(&windows.envelope)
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
                    &windows.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            windows = live_driver
                .call_envelope(
                    "list_windows",
                    if bundle_filtered {
                        filter.clone().unwrap_or_else(|| json!({}))
                    } else {
                        json!({})
                    },
                    ctx.deadline,
                )
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &windows.envelope);
            if is_driver_connection_lost(&windows.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        Self::record_driver_call_outcome(inner, &windows.envelope);
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(error) = driver_error(&windows.envelope, Some("list_windows"), None) {
            return Err(app_error(&error));
        }
        let listed_windows = driver_value(&windows.envelope)
            .and_then(|v| v.get("windows"))
            .filter(|w| w.is_array());
        let Some(listed_windows) = listed_windows else {
            return Err(not_sent(
                "downstream_failure",
                "The window list came back incomplete, so nothing was bound.",
                "Try again.",
            ));
        };
        let matched = match_bind_window(
            listed.as_ref(),
            Some(listed_windows),
            bundle_id.as_deref().filter(|_| !shows_wanted_package),
            name.as_deref().filter(|_| !shows_wanted_package),
            requested,
            bundle_filtered,
        );
        let (pid, app_row, value) = match matched {
            Ok(found) => found,
            Err(error)
                if error.detail.as_deref() == Some("window_gone")
                    && (absence_unproven
                        || !listing_proves_absent(driver_value(&windows.envelope), requested)) =>
            {
                return Err(not_sent(
                    "downstream_failure",
                    "The driver's window list may be incomplete, so nothing was bound.",
                    "Try again.",
                ));
            }
            Err(error) => return Err(app_error(&error)),
        };
        let mut frame_window = None;
        let (row_bundle, app_id) = if cfg!(windows) {
            let extra_names: Vec<&str> = [value.get("app_name").and_then(Value::as_str)]
                .into_iter()
                .flatten()
                .collect();
            match crate::cua::windows_identity::resolve_windows_row_identity_live(
                app_row.as_ref().and_then(Value::as_object),
                pid,
                requested,
                &extra_names,
            ) {
                crate::cua::windows_identity::WindowsRowIdentity::Excluded => {
                    return Err(not_sent(
                        "app_excluded",
                        "GOAT never controls this app.",
                        "Do this step another way, or ask the person to do it.",
                    ));
                }
                crate::cua::windows_identity::WindowsRowIdentity::StaleWindowOwner => {
                    return Err(not_sent(
                        "stale_reference",
                        "The window's process changed after it was listed.",
                        "Call screen.discover() and bind the window again.",
                    ));
                }
                crate::cua::windows_identity::WindowsRowIdentity::Stable(id) => {
                    (Some(id.clone()), id)
                }
                crate::cua::windows_identity::WindowsRowIdentity::HostedWindow { app, window } => {
                    let app_id = app.clone().unwrap_or_else(|| window.clone());
                    frame_window = Some(window);
                    (app, app_id)
                }
                crate::cua::windows_identity::WindowsRowIdentity::Unresolved => {
                    if let Some(refusal) = crate::cua::uipi::preflight(requested, pid) {
                        return Err(Self::uipi_refused_error(&refusal));
                    }
                    if crate::cua::windows_hosted::resolve_hosted_window(pid, requested).is_some() {
                        return Err(not_sent(
                            "elevated_window_restricted",
                            "Windows does not let GOAT identify the app in this window.",
                            "Ask the person to do this step directly.",
                        ));
                    }
                    // Fail closed to ephemeral `pid <N>`: never trust caller `bundle_id` or bare
                    // `name` when the process identity could not be safely proven.
                    (None, format!("pid {pid}"))
                }
            }
        } else {
            let row_identity = app_row
                .as_ref()
                .and_then(Value::as_object)
                .and_then(crate::cua::windows_identity::bundle_of_row);
            // Linux rows lack program identity. Only the bound process's executable can
            // authorize the app, never a cell-supplied name or bundle ID.
            #[cfg(target_os = "linux")]
            let row_identity = match row_identity {
                Some(identity) => Some(identity),
                None => {
                    let names: Vec<&str> = [
                        app_row.as_ref().and_then(|r| r.get("name")),
                        value.get("app_name"),
                    ]
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                    Some(super::linux_identity::bound_executable(
                        pid,
                        value.get("process_instance").and_then(Value::as_str),
                        &names,
                    )?)
                }
            };
            let row_bundle = row_identity.or(bundle_id.clone());
            let app_id = row_bundle
                .clone()
                .or(name.clone())
                .unwrap_or_else(|| format!("pid {pid}"));
            (row_bundle, app_id)
        };
        if shows_wanted_package
            && !bundle_id.as_deref().is_some_and(|wanted| {
                crate::cua::windows_hosted::window_shows_packaged_app(wanted, requested)
            })
        {
            return Err(not_sent(
                "stale_reference",
                "The window changed to another app after it was listed.",
                "Call screen.discover() and bind the window again.",
            ));
        }
        if let Some(error) = crate::cua::desktop::webapp_shim::refusal(row_bundle.as_deref()) {
            return Err(app_error(&error));
        }
        if self.live_control_state.is_thread_pid_or_app_controlled(
            &ctx.thread,
            u32::try_from(pid).ok(),
            Some(&app_id),
        ) {
            return Err(not_sent(
                "user_in_control",
                "The person is currently controlling this app from live view.",
                "Wait until the person gives back control, then observe and continue.",
            ));
        }
        // Admit only the approved identity to the manifest.
        if app_bundle.as_deref().map(app_key).as_deref() != Some(app_key(&app_id).as_str()) {
            self.approved(inner, ctx, &app_id).await?;
        }
        if let Some(window) = &frame_window {
            self.admit_frame_window(inner, ctx, window, &app_id).await?;
        }
        let app_name = app_row
            .as_ref()
            .filter(|_| frame_window.is_none())
            .and_then(|r| r.get("name").and_then(Value::as_str))
            .map(str::to_owned)
            .or_else(|| name.clone().filter(|_| frame_window.is_none()));
        let window_title = value
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned);
        inner.bindings.insert(
            (ctx.thread.clone(), pid, requested),
            (app_id.clone(), row_bundle.clone()),
        );
        if explicit_window_id {
            inner
                .implicit_window_bindings
                .remove(&(ctx.thread.clone(), pid, requested));
        } else {
            inner
                .implicit_window_bindings
                .insert((ctx.thread.clone(), pid, requested));
        }
        if let Some(parsed_windows) = parse_window_list(driver_value(&windows.envelope), pid, None)
            .map(|list| own_windows(list, pid, requested))
        {
            inner.bound_windows_cache.insert(
                (ctx.thread.clone(), pid),
                (ctx.cell_id.clone(), parsed_windows.clone()),
            );
            let tracker = inner.cell_tracker_mut(&ctx.thread, &ctx.cell_id);
            tracker.record_hints(pid, Some(&parsed_windows));
            tracker.record_before(pid, Some(&parsed_windows));
            for b in inner
                .bound
                .iter_mut()
                .filter(|((t, _), b)| t == &ctx.thread && b.pid == pid)
                .map(|(_, b)| b)
            {
                b.bound_windows = Some(parsed_windows.clone());
                b.bound_in_cell_id = Some(ctx.cell_id.clone());
            }
        }
        if let Ok(pid32) = u32::try_from(pid) {
            self.record_live_target(crate::cua::live_frames::LiveTargetInfo {
                thread_id: ctx.thread.clone(),
                pid: pid32,
                window_id: requested,
                app_id: app_id.clone(),
                bundle_id: row_bundle,
                app_name,
                window_title,
                updated_at_ms: now_ms(),
            });
        }
        self.activity_handle().touch_session(&ctx.thread);
        self.bind_overlay_target(ctx, requested, pid, &app_id, None);
        if let Some(driver) = inner.driver.as_ref() {
            let label = self.overlay_cursor_label(&ctx.thread, &app_id);
            self.show_overlay_for_with_point(
                driver,
                Some(&ctx.thread),
                Some(ctx.run_id.as_str()),
                requested,
                pid,
                &app_id,
                "thinking",
                None,
                None,
                Some(&label),
            );
        }
        let mut value = match value {
            Value::Object(map) => map,
            other => Map::from_iter([("window".to_owned(), other)]),
        };
        // The row names the shared frame host. The title names the app.
        if frame_window.is_some() {
            value.remove("app_name");
            let title = value
                .get("title")
                .filter(|t| t.as_str().is_some_and(|t| !t.is_empty()));
            if let Some(title) = title.cloned() {
                value.insert("app_name".into(), title);
            }
        }
        value.insert("binding".into(), json!({"pid": pid, "windowId": requested}));
        Ok(AppReply {
            value: Value::Object(value),
            effect: Effect::NotSent,
            image: None,
        })
    }
}
