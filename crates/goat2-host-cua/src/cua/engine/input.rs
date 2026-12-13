//! Cached zoom and the desktop input methods.

use super::input_reply::verified_type_text_refusal_reply;
use super::*;

impl CuaAppEngine {
    /// Opt-in `0.73.1-goat.2` cached zoom path (`zoom` with `cached_zoom: true`).
    ///
    /// Fails closed with `screenshot_required` (`Effect::NotSent`) if the bound window has no
    /// screenshot at the current `connection_generation` or if the driver reports cache eviction /
    /// resize, without ever substituting a stale frame.
    pub(super) async fn cached_zoom(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Map<String, Value>,
        generation: u64,
    ) -> Result<AppReply, AppError> {
        let key = Self::bound_key(ctx).ok_or_else(|| {
            not_sent(
                "stale_reference",
                "The target is not bound on this host.",
                "Bind the window again with screen.app(...).",
            )
        })?;
        let (pid, window_id, bundle_id, source_snapshot_id, shot_basis, fresh_frame) = {
            let Some(bound) = inner.bound.get(&key) else {
                return Err(not_sent(
                    "stale_reference",
                    "The target is not bound on this host.",
                    "Bind the window again with screen.app(...).",
                ));
            };
            let fresh =
                bound.connection_generation == generation && bound.latest_screenshot.is_some();
            let shot_basis = bound
                .latest_screenshot
                .as_ref()
                .map(|s| s.basis)
                .or(bound.window_bounds)
                .or(bound.frames_basis);
            (
                bound.pid,
                bound.window_id,
                bound.bundle_id.clone(),
                bound.snapshot_id.clone(),
                shot_basis,
                fresh,
            )
        };
        let mask_policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env())
            .with_allowed_pids(u32::try_from(pid).ok());
        let (bound_secure_rects, bound_focused_secure, bound_basis_unknown) =
            collect_bound_window_secure_state(inner.bound.get(&key), shot_basis);
        match evaluate_capture_privacy(
            &mask_policy,
            pid,
            bundle_id.as_deref(),
            None,
            bound_focused_secure || self.is_secure_input_active(),
        ) {
            CapturePrivacyVerdict::Allowed => {}
            CapturePrivacyVerdict::Refused {
                code: "appNotApproved",
                ..
            } => {
                self.suppress_overlay_for_privacy("app_excluded");
                return Err(not_sent(
                    "app_excluded",
                    "This window is excluded from screen capture by privacy mask policy.",
                    "Capture only approved, non-excluded application windows.",
                ));
            }
            CapturePrivacyVerdict::Refused { .. } => {
                self.suppress_overlay_for_privacy("secure_input");
                return Err(secure_refusal());
            }
        }
        if !bound_secure_rects.is_empty() || bound_basis_unknown {
            // Driver's cached backing frame is unredacted; refuse cached_zoom fail-closed rather
            // than returning an unredacted crop over a window containing secure fields.
            return Err(redaction_failed_refusal("cached_zoom_secure_window"));
        }
        if !fresh_frame {
            return Err(not_sent(
                "screenshot_required",
                "Screenshot required",
                "No cached backing frame matches this window; take a fresh screenshot before zooming or acting on pixels.",
            ));
        }
        let region_coords = if let Some(region) = args.get("region").and_then(Value::as_object) {
            let x = region.get("x").and_then(Value::as_f64);
            let y = region.get("y").and_then(Value::as_f64);
            let w = region
                .get("w")
                .or_else(|| region.get("width"))
                .and_then(Value::as_f64);
            let h = region
                .get("h")
                .or_else(|| region.get("height"))
                .and_then(Value::as_f64);
            match (x, y, w, h) {
                (Some(x), Some(y), Some(w), Some(h))
                    if x.is_finite()
                        && y.is_finite()
                        && w.is_finite()
                        && h.is_finite()
                        && w > 0.0
                        && h > 0.0 =>
                {
                    Some((x, y, x + w, y + h))
                }
                _ => None,
            }
        } else {
            let x1 = args.get("x1").and_then(Value::as_f64);
            let y1 = args.get("y1").and_then(Value::as_f64);
            let x2 = args.get("x2").and_then(Value::as_f64);
            let y2 = args.get("y2").and_then(Value::as_f64);
            match (x1, y1, x2, y2) {
                (Some(x1), Some(y1), Some(x2), Some(y2))
                    if x1.is_finite()
                        && y1.is_finite()
                        && x2.is_finite()
                        && y2.is_finite()
                        && x2 > x1
                        && y2 > y1 =>
                {
                    Some((x1, y1, x2, y2))
                }
                _ => None,
            }
        };
        let Some((x1, y1, x2, y2)) = region_coords else {
            return Err(not_sent(
                "invalid_argument",
                "cached_zoom requires finite x1/y1/x2/y2 (or region {x, y, w, h}).",
                "Pass a valid crop rectangle with cached_zoom: true.",
            ));
        };
        let mut zoom_args = json!({
            "pid": pid,
            "window_id": window_id,
            "x1": x1,
            "y1": y1,
            "x2": x2,
            "y2": y2,
            "cached_zoom": true,
        });
        if let (Some(map), Some(snap)) = (zoom_args.as_object_mut(), source_snapshot_id) {
            map.insert("source_snapshot_id".into(), json!(snap));
        }
        let session = host_cursor_session_for_generation(inner.generation);
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        let forwarded = with_cursor_session_for(zoom_args, &session);
        let mut reply = driver
            .call_envelope("zoom", forwarded.clone(), ctx.deadline)
            .await;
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
                .call_envelope("zoom", forwarded.clone(), ctx.deadline)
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
        if let Some(error) = driver_error(&reply.envelope, Some("zoom"), Some(&forwarded)) {
            return Err(app_error(&error));
        }
        let mut value = driver_value(&reply.envelope)
            .cloned()
            .unwrap_or_else(|| json!({}));
        let image = reply.images.first().and_then(|picture| {
            let mime_type = crate::screen::app_port::APP_IMAGE_MIME_TYPES
                .into_iter()
                .find(|m| *m == picture.mime_type)?;
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&picture.data_base64)
                .ok()?;
            let image_ref = format!("zoom-{}-{}", ctx.cell_id, ctx.call_id);
            if let Some(map) = value.as_object_mut() {
                map.insert("imageRef".into(), json!(image_ref));
                map.insert("cached_zoom".into(), json!(true));
            }
            Some(AppImage {
                image_ref,
                mime_type,
                bytes,
            })
        });
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image,
        })
    }

    pub(super) async fn input(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        tool: &'static str,
        args: &Value,
        batch_info: Option<(u64, u64)>,
    ) -> Result<AppReply, AppError> {
        let grouped = batch_info.is_some_and(|(_, size)| size > 1);
        let is_batch_end = batch_info.is_some_and(|(idx, size)| size > 1 && idx + 1 >= size);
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
        self.refuse_window_yield(Some(target_window_id))?;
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
        let verify = args_map.get("verify") == Some(&Value::Bool(true));
        let wants_foreground = tool == "bring_to_front" || requests_foreground_delivery(args_map);
        let active_foreground_lease = target_window_id > 0
            && inner.foreground_window_leases.contains(&(
                ctx.thread.clone(),
                ctx.run_id.clone(),
                target_window_id,
            ));
        let promote_modifier_click = active_foreground_lease && is_modifier_click(tool, args_map);
        let foreground_granted = if wants_foreground || promote_modifier_click {
            let run_key = (ctx.thread.clone(), ctx.run_id.clone());
            // Explicit (non-full-access) foreground approval is relinquished for the rest of the
            // run when `end_foreground` is called. In a person-started FullAccess turn,
            // `end_foreground` releases the active foreground lease/focus hold without stripping
            // the turn's ability to re-enter foreground on a later `bring_to_front`, while still
            // respecting explicit user decline (`foreground_denied`), pause, stop, and plan mode.
            let explicit_foreground = !inner.foreground_ended.contains(&run_key)
                && self.desk.foreground_allowed(&ctx.thread, &ctx.run_id).await;
            let full_access_foreground = self.desk.full_access(&ctx.thread).await
                && self.desk.full_access_run(&ctx.thread, &ctx.run_id).await
                && !self.desk.foreground_denied(&ctx.thread, &ctx.run_id).await;
            explicit_foreground || full_access_foreground
        } else {
            false
        };
        if wants_foreground && !foreground_granted {
            return Err(not_sent(
                "foreground_not_approved",
                "Foreground control is not approved for this run.",
                "Request foreground approval with computer_use.request({ foreground: true }) first.",
            ));
        }
        let settle_opts = WindowSettleOptions::from_args(args_map).or_else(|| {
            (tool == "bring_to_front"
                && args_map.get("settle") != Some(&Value::Bool(false))
                && args_map.get("fast") != Some(&Value::Bool(true)))
            .then_some(WindowSettleOptions {
                quiet_ms: crate::cua::desktop::settle::DEFAULT_SETTLE_QUIET_MS,
                timeout_ms: crate::cua::desktop::settle::DEFAULT_SETTLE_TIMEOUT_MS,
            })
        });
        let tracker_key = (ctx.thread.clone(), ctx.cell_id.clone());
        let driver_version = inner
            .driver
            .as_ref()
            .map_or(crate::cua::pin::DRIVER_VERSION, CuaDriver::version)
            .to_owned();
        let (normalized_args, forwarding_opts) =
            normalize_input_forwarding(tool, args_map).map_err(|e| app_error(&e))?;
        let (
            bound_pid,
            bound_window_id,
            full_rows_baseline,
            prepared,
            forwarded,
            window_point,
            clear_clicked,
        ) = {
            if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
                inner.cell_trackers.clear();
            }
            let strict_guards = self.strict_input_guards();
            let Inner {
                bound: bound_map,
                observations: obs_map,
                cell_trackers,
                generation,
                ..
            } = inner;
            let observations = obs_map.entry(ctx.thread.clone()).or_default();
            let tracker = cell_trackers.entry(tracker_key.clone()).or_default();
            // A fresh counter read decides whether this cell still owns the clipboard.
            tracker.clipboard.observe(self.pasteboard.change_count());
            // Resolves the driver token behind an element ref of the bound window's latest
            // observation; a ref of another target or surface generation resolves to nothing.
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
            let bound = bound_map
                .get_mut(&key)
                .ok_or_else(super::errors_redaction::not_bound)?;
            bound.apply_input_guard_policy(Some(strict_guards));
            let has_coordinate_args = [
                "x",
                "y",
                "point",
                "window_point",
                "from_x",
                "from_y",
                "to_x",
                "to_y",
                "fromEnd",
                "toEnd",
                "regionId",
                "window_basis",
            ]
            .iter()
            .any(|k| args_map.contains_key(*k));
            if has_coordinate_args
                && bound.connection_generation != 0
                && bound.connection_generation != *generation
            {
                return Err(not_sent(
                    "stale_reference",
                    "The target or element is from an older read.",
                    "Observe the window again and use the new references.",
                ));
            }
            crate::cua::desktop::browser_surface::guard(bound, tool, args_map, &resolve)?;
            let (bound_pid, bound_window_id) = (bound.pid, bound.window_id);
            let full_rows_baseline = bound
                .full_rows
                .as_ref()
                .filter(|rows| !rows.is_empty() && bound.connection_generation == *generation)
                .map(|rows| TreeBaseline {
                    rows: rows.clone(),
                    window_id: bound_window_id,
                    connection_generation: generation.to_string(),
                });
            let prepared = prepare_desktop_input(
                tool,
                &normalized_args,
                bound,
                &resolve,
                Some(tracker),
                driver_versions_for_input(&driver_version),
            )
            .map_err(|e| app_error(&e))?;
            let mut forwarded = if cfg!(target_os = "macos") {
                without_window_watch(tool, &prepared.forwarded, args_map)
            } else {
                prepared.forwarded.clone()
            };
            apply_input_forwarding(tool, &forwarding_opts, &mut forwarded);
            apply_foreground_delivery(
                tool,
                &mut forwarded,
                args_map,
                foreground_granted,
                active_foreground_lease,
            );
            let window_point = {
                let bound_ref: &BoundWindow = bound;
                let token_of = |el: &Map<String, Value>| resolve(el, bound_ref);
                let state = pointer_state_for(bound_ref, cfg!(target_os = "macos"), &token_of);
                let ptr = apply_desktop_pointer_args(tool, args_map, &mut forwarded, &state)
                    .map_err(|e| app_error(&e))?;
                ptr.window_point.or_else(|| {
                    if tool == "drag"
                        && forwarded.get("coordinate_space").and_then(Value::as_str)
                            == Some("window_points")
                    {
                        let tx = forwarded.get("to_x").and_then(Value::as_f64)?;
                        let ty = forwarded.get("to_y").and_then(Value::as_f64)?;
                        (tx.is_finite() && ty.is_finite()).then_some((tx, ty))
                    } else {
                        None
                    }
                })
            };
            if let Some(clicked) = prepared.admission.clicked_table_cell.clone() {
                bound.last_clicked_table_cell = Some(clicked);
            }
            let clear_clicked = prepared.admission.clear_clicked_table_cell;
            (
                bound_pid,
                bound_window_id,
                full_rows_baseline,
                prepared,
                forwarded,
                window_point,
                clear_clicked,
            )
        };
        let _ = &prepared;
        // For `verify: true` inputs, establish a pre-input window baseline on the cell tracker.
        let before_windows: Option<Vec<WindowEntry>> = if verify {
            let existing = inner
                .cell_trackers
                .get(&tracker_key)
                .and_then(|t| t.latest(bound_pid).or_else(|| t.hints(bound_pid)))
                .map(<[WindowEntry]>::to_vec)
                .or_else(|| inner.bound.get(&key).and_then(|b| b.bound_windows.clone()));
            let list = if let Some(known) = existing {
                Some(known)
            } else if let Some(driver) = inner.driver.as_ref()
                && !driver.is_connection_lost()
            {
                let before_reply = driver
                    .call_envelope("list_windows", json!({"pid": bound_pid}), ctx.deadline)
                    .await;
                let person_stopped =
                    self.dispatch_embedded_daemon_signals(inner, &before_reply.envelope);
                Self::record_driver_call_outcome(inner, &before_reply.envelope);
                if person_stopped {
                    return Err(Self::emergency_stopped_error());
                }
                if driver_error(&before_reply.envelope, Some("list_windows"), None).is_none() {
                    parse_window_list(driver_value(&before_reply.envelope), bound_pid, None)
                } else {
                    None
                }
            } else {
                None
            };
            let tracker = inner.cell_tracker_mut(&ctx.thread, &ctx.cell_id);
            tracker.record_before(bound_pid, list.as_deref());
            list
        } else {
            None
        };
        let copies_clipboard = prepared.admission.copies_clipboard;
        inner.clipboard_copy_before = None;
        inner.clipboard_intent = if prepared.admission.pastes_cell_clipboard {
            let owned = inner
                .cell_trackers
                .get(&tracker_key)
                .and_then(|t| t.clipboard.owned());
            let Some(owned) = owned else {
                return Err(app_error(
                    &crate::cua::desktop::guards::clipboard_paste_refusal(),
                ));
            };
            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Paste { owned })
        } else if copies_clipboard {
            // A new copy replaces whatever the cell owned; ownership returns only once it settles.
            inner
                .cell_tracker_mut(&ctx.thread, &ctx.cell_id)
                .clipboard
                .revoke();
            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Copy)
        } else {
            None
        };
        // The value a typed or set-value write sends, kept only to check a tree change against it
        // (confirm_by_tree); it is never logged or put into evidence.
        let written_value = match tool {
            "type_text" | "type_text_chars" => forwarded.get("text"),
            "set_value" => forwarded.get("value"),
            _ => None,
        }
        .and_then(Value::as_str)
        .map(str::to_owned);
        if tool == "bring_to_front" {
            // Clear any prior foreground lease for this run BEFORE dispatching so early returns
            // (`Err` / unknown outcome or `PassThroughRefusal`) never leave a stale window leased.
            inner
                .foreground_window_leases
                .retain(|(t, r, _)| !(t == &ctx.thread && r == &ctx.run_id));
        }
        // An input meant to close its window or reshape its control hides its own target from
        // the driver's check; its ambiguous answer may then be proven by the host's own read.
        let expected_intent = crate::cua::desktop::expected_change::expected_change_of(
            tool,
            &forwarded,
            prepared.acted_row.as_ref(),
            false,
            written_value.as_deref(),
        );
        let (mut pre_write_ax, stale_fingerprint) =
            inner.bound.get(&key).map_or((None, None), |b| {
                let tok = prepared.element_token.as_deref();
                (
                    Self::capture_pre_write_ax_snapshot(b, tool, tok, written_value.as_deref()),
                    Self::capture_element_fingerprint(b, tok),
                )
            });
        let mut ambiguous_error: Option<Box<crate::cua::screen_error::ScreenRunError>> = None;
        let (dispatch, recovered_evidence_tag, recovered_token) = self
            .send_input_with_stale_recovery_locked(
                inner,
                ctx,
                &key,
                bound_pid,
                bound_window_id,
                tool,
                forwarded,
                &app,
                window_point,
                stale_fingerprint.as_ref(),
                &normalized_args,
                args_map,
                &forwarding_opts,
                foreground_granted,
                active_foreground_lease,
                &driver_version,
            )
            .await?;
        if let (Some(pre), Some(new_tok)) = (pre_write_ax.as_mut(), recovered_token) {
            pre.element_token = new_tok;
        }
        let reply = match dispatch {
            InputDispatch::Envelope(envelope) => envelope,
            InputDispatch::PassThroughRefusal(refused) => return Ok(refused),
            InputDispatch::Ambiguous { envelope, error } => {
                if expected_intent.is_none() && !hit_close_button(tool, driver_value(&envelope)) {
                    return Err(app_error(&error));
                }
                ambiguous_error = Some(error);
                envelope
            }
        };
        if copies_clipboard {
            let before = inner.clipboard_copy_before.take().flatten();
            let sent = driver_error(&reply, Some(tool), None).is_none();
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
        let replied = driver_value(&reply);
        let focused = replied.is_some_and(focus_landed);
        if clear_clicked
            && focused
            && let Some(bound) = inner.bound.get_mut(&key)
        {
            bound.last_clicked_table_cell = None;
        }
        let mut result = driver_result(tool, &reply);
        if let Some(tag) = recovered_evidence_tag {
            result.evidence.push(tag.to_owned());
        }
        if tool == "bring_to_front"
            && bound_window_id > 0
            && driver_error(&reply, Some("bring_to_front"), None).is_none()
            && result.category == DispatchCategory::Confirmed
            && replied.and_then(|v| v.get("activated")) == Some(&Value::Bool(true))
        {
            if inner.foreground_window_leases.len() >= 4096 {
                inner.foreground_window_leases.clear();
            }
            inner.foreground_window_leases.insert((
                ctx.thread.clone(),
                ctx.run_id.clone(),
                bound_window_id,
            ));
        }
        let hit_close = hit_close_button(tool, result.value.as_ref());
        let mut verified_windows_report: Option<Value> = None;
        let mut verify_window_changed = false;
        if verify
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
        {
            let after_reply = driver
                .call_envelope("list_windows", json!({"pid": bound_pid}), ctx.deadline)
                .await;
            let person_stopped =
                self.dispatch_embedded_daemon_signals(inner, &after_reply.envelope);
            Self::record_driver_call_outcome(inner, &after_reply.envelope);
            if person_stopped {
                return Err(AppError::new(
                    "stopped_by_person",
                    "A person stopped computer use.",
                    Effect::Unknown,
                ));
            }
            let after_err = driver_error(&after_reply.envelope, Some("list_windows"), None);
            let after_windows = if after_err.is_none() {
                parse_window_list(driver_value(&after_reply.envelope), bound_pid, None)
            } else {
                None
            };
            let closure = if after_err.is_none() {
                i64::try_from(bound_pid).ok().map(|p| {
                    window_closure(driver_value(&after_reply.envelope), p, bound_window_id)
                })
            } else {
                None
            };
            inner
                .cell_tracker_mut(&ctx.thread, &ctx.cell_id)
                .record_after(
                    bound_pid,
                    before_windows.as_deref(),
                    after_windows.as_deref(),
                );
            if let Some(after) = after_windows.as_ref()
                && let Some(bound) = inner.bound.get_mut(&key)
            {
                bound.bound_windows = Some(after.clone());
            }
            let (win_report, win_evidence) = diff_input_windows(
                before_windows.as_deref(),
                after_windows.as_deref(),
                bound_window_id,
                closure.map(WindowClosure::as_str),
            );
            verify_window_changed =
                !win_evidence.is_empty() || closure == Some(WindowClosure::Closed);
            for ev in win_evidence {
                if !result.evidence.contains(&ev) {
                    result.evidence.push(ev);
                }
            }
            result.evidence.truncate(16);
            verified_windows_report = Some(win_report);
            if hit_close && closure != Some(WindowClosure::Closed) {
                result = without_unproven_close(tool, result);
            }
        } else if grouped || hit_close {
            result = without_unproven_close(tool, result);
        }
        // Issue #4436: when background `type_text` reports `keys_sent: false` with `not_editable`
        // or `window_not_key`/`focused_window_mismatch` as `Partial`/`SuspectedNoop` (e.g. an
        // Electron `AXWebArea` `AXTextArea` where AX focus did not take), verify via readback that
        // nothing changed and return a clean Tier 2 refusal (`effectStarted: false`,
        // `nothingSent: true`, `nextCall: "await app.setValue(ref, text)"`) instead of false
        // `unknown_outcome (mayHaveLanded: true)`. Any detected change or readback failure stays
        // fail-closed.
        let type_text_refusal_code = if tool == "type_text"
            && ambiguous_error.is_none()
            && !wants_foreground
            && matches!(
                result.category,
                DispatchCategory::Partial | DispatchCategory::SuspectedNoop
            )
            && replied.and_then(|v| v.get("keys_sent")) == Some(&Value::Bool(false))
        {
            driver_refusal_code(&reply).filter(|code| {
                matches!(
                    *code,
                    "not_editable" | "window_not_key" | "focused_window_mismatch"
                )
            })
        } else {
            None
        };
        // The post-action whole-tree read the refusal check below made, kept so the
        // `SuspectedNoop` tree confirmation reuses it: a second full read of the same window adds
        // one more `get_window_state` wait to every refused background `type_text`.
        let mut readback_envelope: Option<Value> = None;
        if let Some(raw_code) = type_text_refusal_code
            && !hit_close
            && !verify_window_changed
            && let Some(baseline) = full_rows_baseline.as_ref()
            && inner.generation.to_string() == baseline.connection_generation
            && deadline_ms(ctx.deadline) - now_ms() >= 1500
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
        {
            let read_args = crate::cua::desktop::bound::build_desktop_read_args(
                bound_pid,
                bound_window_id,
                false,
                false,
                false,
                crate::cua::desktop::observe_read::READ_BOUNDS[0],
                None,
                None,
            );
            let env = driver
                .call_envelope("get_window_state", read_args, ctx.deadline)
                .await;
            if driver_envelope_wedge_kind(&env.envelope) == DriverWedgeKind::Immediate {
                inner.timeout_suspect = true;
            }
            let person_stopped = self.dispatch_embedded_daemon_signals(inner, &env.envelope);
            Self::record_driver_call_outcome(inner, &env.envelope);
            if is_driver_connection_lost(&env.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
            if person_stopped {
                return Err(AppError::new(
                    "stopped_by_person",
                    "A person stopped computer use.",
                    Effect::Unknown,
                ));
            }
            let readback_error = driver_error(&env.envelope, Some("get_window_state"), None);
            if readback_error.is_none() {
                readback_envelope = Some(env.envelope.clone());
            }
            if let Some(err) = readback_error {
                if err.code == "stopped_by_person" {
                    return Err(AppError::new(
                        "stopped_by_person",
                        "A person stopped computer use.",
                        Effect::Unknown,
                    ));
                }
                if err.code == "screen_locked" {
                    return Err(AppError::new(
                        "screen_locked",
                        "The screen is locked.",
                        Effect::Unknown,
                    ));
                }
            } else if inner.generation.to_string() == baseline.connection_generation
                && let Some(state) = driver_value(&env.envelope).and_then(Value::as_object)
                && state.get("window_id").and_then(Value::as_u64) == Some(bound_window_id)
                && state.get("degraded") != Some(&Value::Bool(true))
                && state.get("truncated") != Some(&Value::Bool(true))
                && state.get("elements_complete") != Some(&Value::Bool(false))
            {
                let parsed = parse_desktop_tree_state(state, false, None, false);
                let unchanged = !parsed.rows.is_empty()
                    && crate::cua::desktop::tree_effect::tree_change(&baseline.rows, &parsed.rows)
                        .is_none();
                if unchanged {
                    return Ok(verified_type_text_refusal_reply(raw_code, result.evidence));
                }
            }
        }
        if let Some(pre) = pre_write_ax.as_ref()
            && ambiguous_error.is_none()
            && !hit_close
            && !verify_window_changed
        {
            match self
                .verify_set_value_readback_locked(
                    inner,
                    ctx,
                    bound_pid,
                    bound_window_id,
                    full_rows_baseline.as_ref(),
                    pre,
                    result,
                )
                .await?
            {
                reliability::ReadbackCheckOutcome::Continue(updated) => result = updated,
                reliability::ReadbackCheckOutcome::SilentDropRefusal(reply) => return Ok(reply),
            }
        }
        // Wire `confirm_by_tree` for `SuspectedNoop` writes when a whole-tree baseline exists.
        if result.category == DispatchCategory::SuspectedNoop
            && let Some(baseline) = full_rows_baseline.as_ref()
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
        {
            let gen_str = inner.generation.to_string();
            let dl_ms = deadline_ms(ctx.deadline);
            let read_args = crate::cua::desktop::bound::build_desktop_read_args(
                bound_pid,
                bound_window_id,
                false,
                false,
                false,
                crate::cua::desktop::observe_read::READ_BOUNDS[0],
                None,
                None,
            );
            let tree_wedge = std::sync::atomic::AtomicBool::new(false);
            let cached_readback = readback_envelope.take();
            let confirmed = confirm_by_tree(
                result,
                Some(baseline),
                || async {
                    let envelope = match cached_readback {
                        Some(envelope) => envelope,
                        None => {
                            let env = driver
                                .call_envelope("get_window_state", read_args, ctx.deadline)
                                .await;
                            if driver_envelope_wedge_kind(&env.envelope)
                                == DriverWedgeKind::Immediate
                            {
                                tree_wedge.store(true, std::sync::atomic::Ordering::Release);
                            }
                            if self
                                .dispatch_embedded_daemon_signals_for_driver(driver, &env.envelope)
                            {
                                return Err(fail("stopped_by_person", "Stopped computer use."));
                            }
                            env.envelope
                        }
                    };
                    if let Some(err) = driver_error(&envelope, Some("get_window_state"), None) {
                        return Err(err);
                    }
                    let Some(state) = driver_value(&envelope).and_then(Value::as_object) else {
                        return Ok(None);
                    };
                    let parsed = parse_desktop_tree_state(state, false, None, false);
                    Ok(Some(TreeBaseline {
                        rows: parsed.rows,
                        window_id: bound_window_id,
                        connection_generation: gen_str,
                    }))
                },
                dl_ms,
                now_ms(),
                hit_close,
                written_value.as_deref(),
            )
            .await;
            if tree_wedge.load(std::sync::atomic::Ordering::Acquire) {
                inner.timeout_suspect = true;
            }
            let confirmed = confirmed.map_err(|e| app_error(&e))?;
            result = confirmed;
        }
        let expected = expected_intent.or_else(|| {
            hit_close.then_some(crate::cua::desktop::expected_change::ExpectedChange::Dismissal)
        });
        // The driver's own word that no key went out rules any expected change out.
        let keys_not_sent =
            driver_value(&reply).and_then(|v| v.get("keys_sent")) == Some(&Value::Bool(false));
        if (ambiguous_error.is_some() || result.category == DispatchCategory::Partial)
            && !keys_not_sent
            && let Some(change) = expected
        {
            let proof = self
                .prove_expected_change(inner, ctx, change, &reply, bound_pid, bound_window_id)
                .await?;
            if let Some(proof) = proof {
                result = crate::cua::desktop::expected_change::confirmed_by_expected_change(
                    result, change, proof,
                );
                ambiguous_error = None;
            }
        }
        if let Some(error) = ambiguous_error {
            return Err(app_error(&error));
        }
        let mut out = input_reply_from_result(tool, &reply, result, window_point);
        if let (Some(map), Some(win_report)) = (out.value.as_object_mut(), verified_windows_report)
        {
            map.insert("windows".into(), win_report);
        }
        if (is_batch_end || verify)
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
            && inner.cell_trackers.contains_key(&tracker_key)
        {
            let via = DriverEvidenceVia {
                engine: self,
                driver,
            };
            let tracker_ref = inner.cell_trackers.get(&tracker_key);
            match finish_cell_tracker(&via, tracker_ref, verify, Some(deadline_ms(ctx.deadline)))
                .await
            {
                Ok(cell_outcome) => {
                    if let Some(map) = out.value.as_object_mut() {
                        if let Some(opened) = cell_outcome.windows_opened {
                            map.insert("windowsOpened".into(), Value::Array(opened));
                        }
                        if let Some(trunc) = cell_outcome.windows_opened_truncated {
                            map.insert("windowsOpenedTruncated".into(), json!(trunc));
                        }
                        if let Some(unver) = cell_outcome.windows_opened_unverified {
                            map.insert("windowsOpenedUnverified".into(), json!(unver));
                        }
                    }
                }
                Err(err) if err.code == "stopped_by_person" => {
                    return Err(AppError::new(
                        "stopped_by_person",
                        "A person stopped computer use.",
                        Effect::Unknown,
                    ));
                }
                Err(_) => {}
            }
            if is_batch_end {
                inner.cell_trackers.remove(&tracker_key);
            }
        }
        if let Some(opts) = settle_opts
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
        {
            let settle_json = match wait_for_window_settle(
                &SettleVia {
                    engine: self,
                    driver,
                },
                bound_pid,
                bound_window_id,
                opts,
                deadline_ms(ctx.deadline),
            )
            .await
            {
                Ok(settled) => settled.to_json(),
                Err(err) if err.code == "stopped_by_person" => {
                    return Err(AppError::new(
                        "stopped_by_person",
                        "A person stopped computer use.",
                        Effect::Unknown,
                    ));
                }
                Err(err) => json!({
                    "settled": false,
                    "outcome": "pending",
                    "reason": err.code,
                    "observed_quiet_ms": 0,
                    "samples": 0,
                }),
            };
            if let Some(map) = out.value.as_object_mut() {
                map.insert("settle".into(), settle_json);
            }
        }
        Ok(out)
    }
}
