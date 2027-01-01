//! The desktop input methods.

use super::input_reply::verified_type_text_refusal_reply;
use super::*;
use crate::cua::desktop::shot_delivery::capture_args;

impl CuaAppEngine {
    pub(super) fn invalidate_foreground_lease(&self, inner: &mut Inner, ctx: &AppCallCtx) {
        inner
            .foreground_window_leases
            .retain(|(thread, run, _)| thread != &ctx.thread || run != &ctx.run_id);
        if inner
            .foreground_mark
            .clear_if(|mark| mark.thread == ctx.thread && mark.run == ctx.run_id)
        {
            self.publish_activity();
        }
    }

    pub(super) fn refusal_clears_foreground(value: &Value) -> bool {
        let nested = value
            .get("refusal")
            .and_then(Value::as_object)
            .and_then(|refusal| refusal.get("refusalCode").or_else(|| refusal.get("code")))
            .and_then(Value::as_str);
        matches!(
            nested
                .or_else(|| value.get("refusalCode").and_then(Value::as_str))
                .or_else(|| driver_refusal_code(value)),
            Some("window_not_key" | "panel_key_not_bound")
        )
    }

    pub(super) fn result_names_sheet(value: &Value) -> bool {
        let payload = crate::cua::desktop::driver_replies::driver_value(value)
            .or_else(|| {
                value
                    .get("structuredContent")
                    .filter(|structured| structured.is_object())
            })
            .or(Some(value));
        let Some(payload) = payload else {
            return false;
        };
        payload
            .get("active_sheet")
            .is_some_and(|sheet| !sheet.is_null())
            || payload
                .get("opened_surfaces")
                .and_then(Value::as_array)
                .is_some_and(|surfaces| {
                    surfaces
                        .iter()
                        .any(|surface| surface.get("kind").and_then(Value::as_str) == Some("sheet"))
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
        // Switch live preview before dispatch, even if the call later fails.
        if target_window_id > 0
            && let Ok(pid32) = u32::try_from(target_pid)
        {
            self.promote_live_target(&ctx.thread, pid32, target_window_id);
        }
        on_heap(|| self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline))
            .await?;
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        // Pixels of the picture the agent was given become capture pixels before anything reads them.
        let empty = Map::new();
        let given = args.as_object().unwrap_or(&empty);
        let mapped = match inner.bound.get(&key) {
            Some(bound) if [0, inner.generation].contains(&bound.connection_generation) => {
                Some(capture_args(bound, given).map_err(|e| app_error(&e))?)
            }
            _ => None,
        };
        let args_map = mapped.as_ref().unwrap_or(given);
        let verify = args_map.get("verify") == Some(&Value::Bool(true));
        let wants_foreground = tool == "bring_to_front" || requests_foreground_delivery(args_map);
        let mut resend_allowed = true;
        let mut active_foreground_lease = target_window_id > 0
            && inner.foreground_window_leases.contains(&(
                ctx.thread.clone(),
                ctx.run_id.clone(),
                target_window_id,
            ));
        let mut foreground_granted = if wants_foreground || active_foreground_lease {
            let run_key = (ctx.thread.clone(), ctx.run_id.clone());
            // `end_foreground` retires explicit approval for this run. FullAccess releases focus
            // and the lease but can reenter via `bring_to_front` regardless of initiator.
            // Decline, pause, stop and Plan mode still apply.
            let explicit_foreground = !inner.foreground_ended.contains(&run_key)
                && self.desk.foreground_allowed(&ctx.thread, &ctx.run_id).await;
            if explicit_foreground {
                true
            } else if self.desk.foreground_denied(&ctx.thread, &ctx.run_id).await {
                false
            } else if self.desk.full_access_run(&ctx.thread, &ctx.run_id).await {
                true
            } else {
                let unattended = self
                    .desk
                    .full_access_foreground_run(&ctx.thread, &ctx.run_id)
                    .await;
                if unattended {
                    inner.raised_unattended.insert(target_pid);
                }
                unattended
            }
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
        let set_value_has_it = tool == "set_value"
            && foreground_granted
            && match inner.driver.as_ref() {
                Some(driver) => driver.set_value_takes_delivery_mode().await,
                None => false,
            };
        let settle = SettleRequest::from_args(tool, args_map);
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
                foreign,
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
            foreign.check(&ctx.thread, bound, tool, args_map)?;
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
            let path_return = if grouped || requests_foreground_delivery(args_map) {
                None
            } else {
                let target = args_map
                    .get("elementRef")
                    .and_then(Value::as_object)
                    .and_then(|element| resolve(element, bound));
                crate::cua::desktop::panels::go_to_folder_return(
                    tool,
                    &normalized_args,
                    bound,
                    target.as_deref(),
                    *generation,
                    (self.person_idle)(),
                )
            };
            if path_return.is_some() {
                // This Return went past the chat guard for one proven field, so it is sent once, in
                // the background, and never again to an element found by a later read.
                foreground_granted = false;
                active_foreground_lease = false;
                resend_allowed = false;
            }
            let prepared = crate::cua::desktop::input_plan::prepare_with_path_return(
                tool,
                &normalized_args,
                bound,
                &resolve,
                Some(tracker),
                driver_versions_for_input(&driver_version),
                path_return.as_deref(),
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
                set_value_has_it,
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
                .or_else(|| inner.bound.get(&key).and_then(|b| b.bound_windows.clone()))
                .map(|list| own_windows(list, bound_pid, bound_window_id))
                // Empty when the cell's listing was made for another window of the frame host.
                .filter(|list| {
                    !list.is_empty() || !crate::cua::windows_hosted::is_frame_host(bound_pid)
                });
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
                        .map(|list| own_windows(list, bound_pid, bound_window_id))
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
        let mut written_value = match tool {
            "type_text" | "type_text_chars" => forwarded.get("text"),
            "set_value" => forwarded.get("value"),
            _ => None,
        }
        .and_then(Value::as_str)
        .map(str::to_owned);
        let mut raise_guard = None;
        if tool == "bring_to_front" {
            // Clear any prior foreground lease for this run BEFORE dispatching so early returns
            // (`Err` / unknown outcome or `PassThroughRefusal`) never leave a stale window leased.
            inner
                .foreground_window_leases
                .retain(|(t, r, _)| !(t == &ctx.thread && r == &ctx.run_id));
            raise_guard = (!inner.quiet_raise).then(|| {
                foreground_mark::RaiseGuard::new(
                    inner.foreground_mark.clone(),
                    &ctx.thread,
                    &ctx.run_id,
                )
            });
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
        let before_window_ids: Option<Vec<u64>> = before_windows
            .as_deref()
            .or_else(|| {
                inner
                    .cell_trackers
                    .get(&tracker_key)
                    .and_then(|t| t.latest(bound_pid).or_else(|| t.hints(bound_pid)))
            })
            .or_else(|| {
                inner
                    .bound
                    .get(&key)
                    .and_then(|b| b.bound_windows.as_deref())
            })
            .or_else(|| {
                inner
                    .bound_windows_cache
                    .get(&(ctx.thread.clone(), bound_pid))
                    .map(|(_, w)| w.as_slice())
            })
            .map(|wins| wins.iter().map(|w| w.window_id).collect());
        let (mut pre_write_ax, stale_fingerprint) =
            inner.bound.get(&key).map_or((None, None), |b| {
                let tok = prepared.element_token.as_deref();
                (
                    Self::capture_pre_write_ax_snapshot(b, tool, tok, written_value.as_deref()),
                    Self::capture_element_fingerprint(
                        b,
                        tok,
                        super::stale_relocation::anchor_of(args_map),
                    ),
                )
            });
        let mut ambiguous_error: Option<Box<crate::cua::screen_error::ScreenRunError>> = None;
        let mut activation_warning = None;
        let (dispatch, recovered_evidence_tag, recovered_token) = on_heap(|| {
            self.send_input_with_stale_recovery_locked(
                inner,
                ctx,
                &key,
                bound_pid,
                bound_window_id,
                tool,
                forwarded,
                &app,
                window_point,
                stale_fingerprint.as_ref().filter(|_| resend_allowed),
                &normalized_args,
                args_map,
                &forwarding_opts,
                foreground_granted,
                active_foreground_lease,
                set_value_has_it,
                &driver_version,
            )
        })
        .await?;
        if let (Some(pre), Some(new_tok)) = (pre_write_ax.as_mut(), recovered_token) {
            pre.element_token = new_tok;
        }
        let mut reply = match dispatch {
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
                if crate::cua::driver_outcome::activation_accepted_unverified(
                    tool,
                    driver_value(&envelope),
                ) {
                    // Nothing was typed or clicked, so the cell can go on and read the window.
                    activation_warning = Some(super::input_reply::unverified_activation_warning(
                        driver_value(&envelope),
                        bound_window_id,
                    ));
                } else if expected_intent.is_none()
                    && !hit_close_button(tool, driver_value(&envelope))
                {
                    return Err(app_error(&error));
                } else {
                    ambiguous_error = Some(error);
                }
                envelope
            }
        };
        if tool == "bring_to_front" {
            crate::cua::driver_outcome::sanitize_bring_to_front_envelope(
                &mut reply,
                bound_pid,
                bound_window_id,
            );
        }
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
        if Self::result_names_sheet(&reply) {
            self.invalidate_foreground_lease(inner, ctx);
        }
        let focused = replied.is_some_and(focus_landed);
        if clear_clicked
            && focused
            && let Some(bound) = inner.bound.get_mut(&key)
        {
            bound.last_clicked_table_cell = None;
        }
        let mut result = driver_result(tool, &reply);
        result.warnings.extend(activation_warning);
        if let Some(tag) = recovered_evidence_tag {
            result.evidence.push(tag.to_owned());
        }
        if tool == "bring_to_front"
            && bound_window_id > 0
            && driver_error(&reply, Some("bring_to_front"), None).is_none()
            && result.category == DispatchCategory::Confirmed
            && replied.and_then(|v| v.get("activated")) == Some(&Value::Bool(true))
        {
            let sheet_focus =
                crate::cua::driver_outcome::active_sheet_targets_window(replied, bound_window_id);
            let has_active_sheet = replied.is_some_and(|value| {
                value
                    .get("active_sheet")
                    .is_some_and(|sheet| !sheet.is_null())
            });
            if !has_active_sheet || sheet_focus == Some(true) {
                if inner.foreground_window_leases.len() >= 4096 {
                    inner.foreground_window_leases.clear();
                }
                inner.foreground_window_leases.insert((
                    ctx.thread.clone(),
                    ctx.run_id.clone(),
                    bound_window_id,
                ));
            } else {
                self.invalidate_foreground_lease(inner, ctx);
            }
            if sheet_focus == Some(true) || !has_active_sheet {
                if let (Some(guard), Ok(pid)) = (raise_guard.take(), u32::try_from(bound_pid)) {
                    guard.confirm(ForegroundWindow {
                        pid,
                        window_id: bound_window_id,
                    });
                    self.publish_activity();
                }
            } else {
                drop(raise_guard.take());
            }
        }
        drop(raise_guard);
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
                    .map(|list| own_windows(list, bound_pid, bound_window_id))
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
        // A failed background focus can look like a partial write. Report a Tier 2 refusal and
        // suggest `setValue` only with explicit `keys_sent: false` and an unchanged readback.
        // Any change or failed read remains uncertain.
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
        // Reuse the refusal readback for `SuspectedNoop` to avoid a second full window read.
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
            // A committed edit may have cleared its field.
            && (ambiguous_error.is_none()
                || !crate::cua::desktop::expected_change::driver_committed_the_edit(&reply))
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
                    ambiguous_error.is_some(),
                )
                .await?
            {
                reliability::ReadbackCheckOutcome::Continue(updated) => {
                    if updated.category == DispatchCategory::Confirmed {
                        ambiguous_error = None;
                    }
                    result = updated;
                }
                reliability::ReadbackCheckOutcome::Hidden(unproven) => {
                    result = unproven;
                    // An empty text is found in no row.
                    written_value = Some(String::new());
                }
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
        let driver_unverifiable_dismissal = !grouped
            && expected == Some(crate::cua::desktop::expected_change::ExpectedChange::Dismissal)
            && result.category == DispatchCategory::Unverifiable
            && driver_value(&reply)
                .and_then(|v| v.get("effect"))
                .and_then(Value::as_str)
                == Some("unverifiable");
        if (ambiguous_error.is_some()
            || result.category == DispatchCategory::Partial
            || driver_unverifiable_dismissal)
            && !keys_not_sent
            && let Some(change) = expected
        {
            let proof = self
                .prove_expected_change(
                    inner,
                    ctx,
                    change,
                    &reply,
                    (bound_pid, bound_window_id),
                    before_window_ids.as_deref(),
                )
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
        if let Some(settle) = settle {
            self.settle_after_input(inner, ctx, &key, settle, &mut out)
                .await?;
        }
        Ok(out)
    }
}
