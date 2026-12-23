//! C3 fast-path batching same-target PressKey groups into a single run_steps driver RPC.

use super::*;

impl CuaAppEngine {
    /// C3 fast-path: batches a preflighted same-target `Promise.all` group of `PressKey` calls
    /// into a single `run_steps` driver RPC (reusing one macOS key-window lease across steps),
    /// returning one outcome per call in exact order, or `None` to fall back to sequential `call`.
    pub(super) async fn call_press_key_batch_inner(
        &self,
        calls: &[(AppCallCtx, Value)],
    ) -> Option<Vec<Result<AppReply, AppError>>> {
        const MAX_RUN_STEPS: usize = 64;
        if calls.len() < 2 || calls.len() > MAX_RUN_STEPS {
            return None;
        }
        let first_ctx = &calls[0].0;
        let first_binding = first_ctx.binding.filter(|b| b.pid > 0 && b.window_id > 0)?;
        let first_key = Self::bound_key(first_ctx)?;
        if !calls.iter().all(|(ctx, args)| {
            ctx.thread == first_ctx.thread
                && ctx.run_id == first_ctx.run_id
                && ctx.cell_id == first_ctx.cell_id
                && ctx.binding == Some(first_binding)
                && Self::bound_key(ctx).as_ref() == Some(&first_key)
                && args.as_object().is_some_and(|map| {
                    map.get("verify") != Some(&Value::Bool(true))
                        && map.get("settle") != Some(&Value::Bool(true))
                        && !map
                            .get("waitForSettle")
                            .is_some_and(|v| *v != Value::Bool(false) && !v.is_null())
                        && !requests_foreground_delivery(map)
                        && !map.contains_key("elementRef")
                        && !map.contains_key("selector")
                        && !map.contains_key("x")
                        && !map.contains_key("y")
                        && !map.contains_key("point")
                        && !map.contains_key("holdMs")
                        && !map.contains_key("hold_ms")
                        && !map.contains_key("duration_ms")
                        && !map
                            .get("key")
                            .and_then(Value::as_str)
                            .is_some_and(is_run_steps_rewritten_press_key)
                })
        }) {
            return None;
        }
        let run = (first_ctx.thread.clone(), first_ctx.run_id.clone());
        let pre_pid = u32::try_from(first_binding.pid).ok();
        if !self.is_enabled()
            || self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_session_locked()
            || self.is_stop_fenced()
            || self.is_plan_mode(&first_ctx.thread).await
            || self.live_control_state.is_thread_pid_or_app_controlled(
                &first_ctx.thread,
                pre_pid,
                None,
            )
            || self
                .declined
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
            || self
                .grants_missing
                .load(std::sync::atomic::Ordering::SeqCst)
            || self
                .prompted
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
            || self
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return None;
        }
        let earliest_deadline = calls
            .iter()
            .map(|(ctx, _)| ctx.deadline)
            .min()
            .unwrap_or(first_ctx.deadline);
        let Ok(mut inner_guard) =
            tokio::time::timeout_at(earliest_deadline, self.inner.lock()).await
        else {
            return None;
        };
        let inner = &mut *inner_guard;

        // Post-lock re-checks matching `call_inner`: fall back to sequential `call` whenever any
        // safety gate, revocation, or restart condition needs full sequential handling.
        if self.desk.plan_mode(&first_ctx.thread).await
            || !self.is_enabled()
            || self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_session_locked()
            || self.is_stop_fenced()
            || inner.unconfirmed_stop_fence
            || self
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
            || self
                .grants_missing
                .load(std::sync::atomic::Ordering::SeqCst)
            || self
                .declined
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
            || self
                .prompted
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
        {
            return None;
        }
        #[cfg(target_os = "linux")]
        if self.linux_display_refusal().is_some() {
            return None;
        }
        self.drain_revocations(inner);

        let (app_identity, target_pid, target_window_id) = {
            let Ok(bound) = Self::bound_window(inner, first_ctx) else {
                return None;
            };
            if bound.is_windowless() {
                return None;
            }
            let identity = bound
                .bundle_id
                .as_deref()
                .filter(|s| is_valid_batch_scope_identity(s))?
                .to_owned();
            (identity, bound.pid, bound.window_id)
        };
        if self.live_control_state.is_thread_pid_or_app_controlled(
            &first_ctx.thread,
            u32::try_from(target_pid).ok(),
            Some(&app_identity),
        ) {
            return None;
        }

        // Re-verify `browser_surface::group_refusal_for` for any step not already cleared by
        // `preflight_batch`, without removing preflight entries until we commit.
        {
            let bound = inner.bound.get(&first_key)?;
            let obs = inner.observations.get(&first_ctx.thread);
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
            for (ctx, raw_args) in calls {
                let preflighted = inner.preflighted_browser_groups.contains(&(
                    ctx.thread.clone(),
                    ctx.cell_id.clone(),
                    ctx.call_id,
                ));
                if !preflighted
                    && let Some(args_map) = raw_args.as_object()
                    && crate::cua::desktop::browser_surface::group_refusal_for(
                        bound,
                        "press_key",
                        args_map,
                        &resolve,
                    )
                    .is_some()
                {
                    return None;
                }
            }
        }

        // Pre-validate every step on a scratch `BoundWindow` with `tracker = None` so falling back
        // to sequential `call` never leaves speculative mutations on `bound` or `cell_trackers`.
        let strict_guards = self.strict_input_guards();
        let driver_ver_hint = inner
            .driver
            .as_ref()
            .map(|d| d.version().to_owned())
            .unwrap_or_else(|| crate::cua::pin::DRIVER_VERSION.to_owned());
        {
            let bound = inner.bound.get(&first_key)?;
            let mut scratch = bound.clone();
            scratch.apply_input_guard_policy(Some(strict_guards));
            let obs = inner.observations.get(&first_ctx.thread);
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
            for (_ctx, raw_args) in calls {
                let mut args_map = raw_args.as_object()?.clone();
                args_map.remove("batch");
                args_map.remove("targetRef");
                let (normalized, _forwarding_opts) =
                    normalize_input_forwarding("press_key", &args_map).ok()?;
                let prepared = prepare_desktop_input(
                    "press_key",
                    &normalized,
                    &mut scratch,
                    &resolve,
                    None,
                    driver_versions_for_input(&driver_ver_hint),
                )
                .ok()?;
                // A copy settles the cell's clipboard ownership one call at a time; run it alone. (A paste
                // is refused here: this scratch check has no cell clipboard, so it also falls back.)
                if prepared.admission.copies_clipboard {
                    return None;
                }
            }
        }

        if self
            .approved(inner, first_ctx, &app_identity)
            .await
            .is_err()
        {
            return None;
        }
        if self
            .driver_for_thread(
                inner,
                Some(&app_identity),
                Some(&first_ctx.thread),
                earliest_deadline,
            )
            .await
            .is_err()
        {
            return None;
        }
        // Keys to a fully covered window go one at a time: input_guarded watches each for a reaction.
        if let Some(window) = Self::freeze_key(inner, &first_key)
            && !matches!(
                self.fully_covered(inner, first_ctx, &window).await,
                Ok(None | Some(false))
            )
        {
            return None;
        }
        let driver_ver = inner
            .driver
            .as_ref()
            .map(|d| d.version().to_owned())
            .unwrap_or_else(|| crate::cua::pin::DRIVER_VERSION.to_owned());

        // B5/B3: Validate and materialize the exact `steps` payload on a scratch `BoundWindow`
        // BEFORE writing pre-attempt audit records, draining `preflighted_browser_groups`, or
        // mutating live `bound`/`cell_trackers`. Once pre-attempt audit records are written we
        // never return `None` to fall back sequentially.
        //
        // B3 (`cua-driver-rs-v0.73.1-goat.6` schema): strip typed `"target"` / `"scope"` from each
        // step and pass flat `"pid"` / `"window_id"` instead. `batch_tools.rs::needs_lookup` checks
        // only `args.get("pid").is_some()` and injects top-level `pid`/`window_id` whenever flat
        // `pid` is absent, which otherwise collides with `"target"` in
        // `action_target.rs::normalize_action_target` (`invalid_action_target` 100% of the time).
        let steps: Vec<Value> = {
            let bound = inner.bound.get(&first_key)?;
            let mut scratch = bound.clone();
            scratch.apply_input_guard_policy(Some(strict_guards));
            let obs = inner.observations.get(&first_ctx.thread);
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
            let mut built = Vec::with_capacity(calls.len());
            for (_ctx, raw_args) in calls {
                let mut args_map = raw_args.as_object()?.clone();
                args_map.remove("batch");
                args_map.remove("targetRef");
                let (normalized, forwarding_opts) =
                    normalize_input_forwarding("press_key", &args_map).ok()?;
                let prepared = prepare_desktop_input(
                    "press_key",
                    &normalized,
                    &mut scratch,
                    &resolve,
                    None,
                    driver_versions_for_input(&driver_ver),
                )
                .ok()?;
                let mut forwarded_step = prepared.forwarded;
                apply_input_forwarding("press_key", &forwarding_opts, &mut forwarded_step);
                forwarded_step.remove("target");
                forwarded_step.remove("scope");
                forwarded_step.insert("pid".into(), json!(target_pid));
                forwarded_step.insert("window_id".into(), json!(target_window_id));
                built.push(json!({
                    "tool": "press_key",
                    "args": Value::Object(forwarded_step),
                }));
            }
            built
        };

        // Fail-closed pre-attempt `desk.audit` for every step before mutating state or sending
        // `run_steps` (matching `AppEngine::call` for effecting methods).
        for (ctx, _) in calls {
            let attempt =
                crate::cua::audit_log::Record::new(ctx, AppMethod::PressKey, None, false, None);
            let desk = self.desk.clone();
            let attempt_res = tokio::task::spawn_blocking(move || desk.audit(&attempt))
                .await
                .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
            self.publish_activity();
            if let Err(err) = attempt_res {
                tracing::error!(
                    target: "goat2_host::cua",
                    audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                    io_kind = ?err.kind(),
                    "computer audit attempt write failed in press_key batch"
                );
                let mut out = Vec::with_capacity(calls.len());
                for _ in 0..calls.len() {
                    out.push(Err(not_sent(
                        "computer_audit_unavailable",
                        "Computer use audit is unavailable.",
                        "Check the host data directory and try again.",
                    )));
                }
                return Some(out);
            }
        }

        let action_started = std::time::Instant::now();
        let _in_flight = InFlightGuard::enter(
            &self.in_flight_calls,
            &self.in_flight_threads,
            first_ctx.thread.clone(),
            self.activity_handle(),
        );
        let cursor_target = {
            let bound = inner.bound.get(&first_key);
            Self::app_cursor_target(first_ctx, bound)
        };
        let _cursor_guard = if self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_stop_fenced()
        {
            None
        } else {
            if let Some(bound) = inner.bound.get(&first_key)
                && cursor_target.is_some()
                && bound.window_id > 0
            {
                self.bind_overlay_target(
                    first_ctx,
                    bound.window_id,
                    bound.pid,
                    &app_identity,
                    Some(bound),
                );
            }
            match (self.cursor_phases(), cursor_target.as_ref()) {
                (Some(phases), Some(target)) => {
                    self.remember_cursor_target(target);
                    Some(phases.track(
                        target,
                        CallKey::Text(format!("{}\u{0}{}", first_ctx.cell_id, first_ctx.call_id)),
                    ))
                }
                _ => None,
            }
        };
        self.activity_handle().touch_session(&first_ctx.thread);
        if let Ok(pid32) = u32::try_from(target_pid) {
            self.promote_live_target(&first_ctx.thread, pid32, target_window_id);
        }

        for (ctx, _) in calls {
            inner.preflighted_browser_groups.remove(&(
                ctx.thread.clone(),
                ctx.cell_id.clone(),
                ctx.call_id,
            ));
        }

        let tracker_key = (first_ctx.thread.clone(), first_ctx.cell_id.clone());
        if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
            inner.cell_trackers.clear();
        }
        {
            let Inner {
                bound: bound_map,
                observations,
                cell_trackers,
                ..
            } = inner;
            if let Some(bound) = bound_map.get_mut(&first_key) {
                bound.apply_input_guard_policy(Some(strict_guards));
                let tracker = cell_trackers.entry(tracker_key).or_default();
                let obs = observations.get(&first_ctx.thread);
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
                for (_ctx, raw_args) in calls {
                    if let Some(raw_map) = raw_args.as_object() {
                        let mut args_map = raw_map.clone();
                        args_map.remove("batch");
                        args_map.remove("targetRef");
                        if let Ok((normalized, _)) =
                            normalize_input_forwarding("press_key", &args_map)
                        {
                            let _ = prepare_desktop_input(
                                "press_key",
                                &normalized,
                                bound,
                                &resolve,
                                Some(tracker),
                                driver_versions_for_input(&driver_ver),
                            );
                        }
                    }
                }
            }
        }
        let run_steps_payload = json!({
            "pid": target_pid,
            "window_id": target_window_id,
            "app_scope": {
                "apps": [app_identity.clone()],
                "delivery": "background",
            },
            "verify": "checkpoint",
            "steps": steps,
        });
        let not_run_sibling = || {
            not_sent(
                "not_run",
                "An earlier step in this batch failed, so this step did not run.",
                "Observe in a new cell before acting again.",
            )
        };
        let unknown_sibling = || {
            AppError::new(
                "unknown_outcome",
                "The batched input may have partially or fully landed; observe before acting.",
                Effect::Unknown,
            )
        };

        let mut outcomes: Vec<Result<AppReply, AppError>> = match self
            .send_input_raw(
                inner,
                first_ctx,
                &first_key,
                "run_steps",
                run_steps_payload.clone(),
                &app_identity,
                None,
            )
            .await
        {
            Err(err) => {
                let step0_may_have_landed = err.effect().may_have_landed();
                let mut out = Vec::with_capacity(calls.len());
                out.push(Err(err));
                for _ in 1..calls.len() {
                    if step0_may_have_landed {
                        out.push(Err(unknown_sibling()));
                    } else {
                        out.push(Err(not_run_sibling()));
                    }
                }
                out
            }
            Ok(envelope) => {
                let structured = driver_value(&envelope);
                let step_reports = structured
                    .and_then(|v| v.get("steps"))
                    .and_then(Value::as_array);
                let failed_step = structured
                    .and_then(|v| v.get("failed_step"))
                    .and_then(Value::as_u64)
                    .map(|n| n as usize);
                let ok_step_reply = |idx: usize| -> AppReply {
                    let mut result_val = json!({
                        "stepIndex": idx,
                    });
                    if let Some(report) = step_reports.and_then(|arr| arr.get(idx))
                        && let Some(ms) = report
                            .get("ms")
                            .or_else(|| report.get("duration_ms"))
                            .and_then(Value::as_u64)
                    {
                        result_val["stepDurationMs"] = json!(ms);
                    }
                    AppReply {
                        value: json!({
                            "category": "confirmed",
                            "result": result_val,
                            "warnings": [],
                            "evidence": ["run_steps:batch_press_key"],
                        }),
                        effect: Effect::Started,
                        image: None,
                    }
                };
                if let Some(mut top_err) =
                    driver_error(&envelope, Some("run_steps"), Some(&run_steps_payload))
                {
                    if let Some(fail_idx) = failed_step.filter(|i| *i < calls.len()) {
                        let mut out = Vec::with_capacity(calls.len());
                        for i in 0..fail_idx {
                            out.push(Ok(ok_step_reply(i)));
                        }
                        let step_report = step_reports.and_then(|arr| arr.get(fail_idx));
                        let step_envelope = step_report
                            .map(|rep| {
                                let mut enriched = rep.clone();
                                if let (Some(step_obj), Some(parent_obj)) = (
                                    enriched.as_object_mut(),
                                    structured.and_then(Value::as_object),
                                ) {
                                    // B6 (fail-closed): `batch_tools.rs` step error reports often
                                    // omit `effect`/`status`. NEVER inherit `"refused"` when
                                    // either the step or parent carries a possible-commit signal,
                                    // when the step already has a non-refused effect, or when the
                                    // step code is not a known pre-dispatch refusal (so an
                                    // indeterminate/timed-out step can never downgrade to
                                    // `Ok(PassThroughRefusal)` / `Effect::NotSent`).
                                    let step_possible = obj_has_possible_commit_signal(step_obj);
                                    let parent_possible =
                                        obj_has_possible_commit_signal(parent_obj);
                                    let any_possible = step_possible || parent_possible;
                                    if any_possible && !step_obj.contains_key("safety") {
                                        if let Some(parent_safety) = parent_obj.get("safety")
                                            && parent_safety
                                                .get("possibleCommit")
                                                .and_then(Value::as_bool)
                                                == Some(true)
                                        {
                                            step_obj.insert("safety".into(), parent_safety.clone());
                                        } else {
                                            step_obj.insert(
                                                "safety".into(),
                                                json!({"possibleCommit": true}),
                                            );
                                        }
                                    }
                                    let step_has_non_refused_effect = step_obj
                                        .get("effect")
                                        .and_then(Value::as_str)
                                        .is_some_and(|e| e != "refused");
                                    let step_code_is_pre_dispatch = step_obj
                                        .get("code")
                                        .and_then(Value::as_str)
                                        .is_some_and(is_pre_dispatch_step_refusal_code);
                                    if !step_obj.contains_key("effect")
                                        && let Some(parent_effect) =
                                            parent_obj.get("effect").and_then(Value::as_str)
                                    {
                                        if parent_effect != "refused" {
                                            step_obj.insert("effect".into(), json!(parent_effect));
                                        } else if !any_possible && step_code_is_pre_dispatch {
                                            step_obj.insert("effect".into(), json!("refused"));
                                        }
                                    }
                                    if !step_obj.contains_key("status")
                                        && let Some(parent_status) =
                                            parent_obj.get("status").and_then(Value::as_str)
                                    {
                                        if parent_status != "refused" {
                                            step_obj.insert("status".into(), json!(parent_status));
                                        } else if !any_possible
                                            && !step_has_non_refused_effect
                                            && step_code_is_pre_dispatch
                                        {
                                            step_obj.insert("status".into(), json!("refused"));
                                        }
                                    }
                                }
                                json!({
                                    "status": "settled",
                                    "result": {
                                        "isError": true,
                                        "structuredContent": enriched,
                                    }
                                })
                            })
                            .unwrap_or_else(|| envelope.clone());
                        let mut step_err = driver_error(&step_envelope, Some("press_key"), None)
                            .unwrap_or(top_err);
                        if can_pass_through_refusal(
                            "press_key",
                            &step_envelope,
                            &json!({}),
                            &step_err,
                        ) {
                            out.push(Ok(refused_app_reply(&step_envelope, &step_err)));
                        } else {
                            if driver_outcome_safety(Some("press_key"), &step_envelope, None)
                                .possible_commit
                            {
                                step_err.effect_started = true;
                            }
                            out.push(Err(app_error(&step_err)));
                        }
                        for _ in (fail_idx + 1)..calls.len() {
                            out.push(Err(not_run_sibling()));
                        }
                        out
                    } else {
                        let mut out = Vec::with_capacity(calls.len());
                        let step0_may_have_landed = if can_pass_through_refusal(
                            "run_steps",
                            &envelope,
                            &run_steps_payload,
                            &top_err,
                        ) {
                            let refused = refused_app_reply(&envelope, &top_err);
                            let landed = refused.effect.may_have_landed();
                            out.push(Ok(refused));
                            landed
                        } else {
                            if driver_outcome_safety(
                                Some("run_steps"),
                                &envelope,
                                Some(&run_steps_payload),
                            )
                            .possible_commit
                            {
                                top_err.effect_started = true;
                            }
                            let step0_err = app_error(&top_err);
                            let landed = step0_err.effect().may_have_landed();
                            out.push(Err(step0_err));
                            landed
                        };
                        for _ in 1..calls.len() {
                            if step0_may_have_landed {
                                out.push(Err(unknown_sibling()));
                            } else {
                                out.push(Err(not_run_sibling()));
                            }
                        }
                        out
                    }
                } else {
                    let mut out = Vec::with_capacity(calls.len());
                    for i in 0..calls.len() {
                        out.push(Ok(ok_step_reply(i)));
                    }
                    out
                }
            }
        };

        let resolve_ms = inner.last_driver_resolve_ms.take();
        drop(_cursor_guard);
        drop(_in_flight);
        drop(inner_guard);

        let action_elapsed_ms = action_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let duration_ms = match resolve_ms {
            Some(r) => action_elapsed_ms.saturating_sub(r),
            None => action_elapsed_ms,
        };
        for ((ctx, _), result) in calls.iter().zip(outcomes.iter_mut()) {
            let effect = match &*result {
                Ok(reply) => reply.effect,
                Err(error) => error.effect(),
            };
            let is_ok_unknown = matches!(&*result, Ok(reply) if reply.effect == Effect::Unknown);
            let step_duration_ms = match &*result {
                Ok(reply) => reply
                    .value
                    .pointer("/result/stepDurationMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(duration_ms),
                Err(error) if error.code() == "not_run" => 0,
                Err(_) => duration_ms,
            };
            let mut terminal = crate::cua::audit_log::Record::new(
                ctx,
                AppMethod::PressKey,
                Some(effect),
                result.is_ok(),
                Some(step_duration_ms),
            );
            if let Some(r) = resolve_ms {
                terminal.set_resolve_ms(Some(r));
            }
            if !is_ok_unknown {
                terminal.set_window(Some(target_window_id));
                terminal.set_bundle(Some(&app_identity));
            }
            match &*result {
                Ok(reply) => {
                    let category = reply.value.get("category").and_then(Value::as_str);
                    let refusal_obj = reply.value.get("refusal").and_then(Value::as_object);
                    if category == Some("refused")
                        && refusal_obj
                            .and_then(|r| r.get("recoverable"))
                            .and_then(Value::as_bool)
                            == Some(true)
                    {
                        let code = refusal_obj
                            .and_then(|r| r.get("code"))
                            .and_then(Value::as_str)
                            .unwrap_or("driver_refused");
                        let raw_code = refusal_obj
                            .and_then(|r| r.get("refusalCode"))
                            .and_then(Value::as_str);
                        terminal.mark_refused_recoverable(code, raw_code);
                    } else {
                        if category == Some("confirmed") && reply.effect == Effect::Started {
                            terminal.mark_completed();
                        }
                        terminal.classify(None);
                    }
                }
                Err(error) => {
                    terminal.classify(Some(error));
                }
            }
            let desk = self.desk.clone();
            let terminal_res = tokio::task::spawn_blocking(move || desk.audit(&terminal))
                .await
                .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
            self.publish_activity();
            if let Err(err) = terminal_res {
                tracing::error!(
                    target: "goat2_host::cua",
                    audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                    io_kind = ?err.kind(),
                    "computer audit outcome write failed in press_key batch"
                );
                if effect.may_have_landed() {
                    *result = Err(AppError::new(
                        "computer_audit_outcome_unknown",
                        "The action may have completed but its audit record failed.",
                        Effect::Unknown,
                    ));
                }
            }
        }
        Some(outcomes)
    }
}
