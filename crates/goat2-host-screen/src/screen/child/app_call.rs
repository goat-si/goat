//! Single desktop app calls through the app engine.
use super::*;
use crate::screen;

impl CellState<'_> {
    /// A desktop app method; batch members go to [`Self::on_app_batch`].
    pub(super) async fn on_app_call(
        &mut self,
        env: &CellEnv<'_>,
        frame: Value,
        method: screen::app_port::AppMethod,
        engine: &Arc<dyn screen::app_port::AppEngine>,
        call_started: std::time::Instant,
    ) -> Result<Flow, ChildError> {
        let CellEnv {
            thread,
            run_id,
            turn_id,
            cell_id,
            bindings,
            landed,
            images,
            actions,
            binding_hints,
            secret_requests,
            app_limits,
            deadline,
            ..
        } = *env;
        let CellState {
            input,
            windows_opened,
            cell_halted_by,
            halt_lift,
            readiness,
            ..
        } = self;
        let input = &mut **input;
        // Collect grouped `Promise.all` desktop batch calls until the
        // whole group arrives so `engine.preflight_batch(...)` runs
        // atomically BEFORE any member reaches the driver (`DF-604`).
        let batch_meta = extract_batch_meta(&frame);
        if let Some(batch_meta) = batch_meta {
            return self
                .on_app_batch(env, frame, method, engine, call_started, batch_meta)
                .await;
        }

        actions.lock().unwrap().note_app(method);
        if method.is_effecting()
            && let Some(halted_id) = cell_halted_by
        {
            let response = not_run_response(*halted_id);
            let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
            reply
                .as_object_mut()
                .unwrap()
                .extend(response.as_object().unwrap().clone());
            send_frame(input, &reply).await?;
            record_screen_call(actions, &frame, &response, call_started);
            return Ok(Flow::Continue);
        }
        use screen::app_port::{AppCallCtx, AppReadiness};
        let thread_id = goat2_contracts::ThreadId::new(thread);
        let ready = match &readiness {
            Some(value) => value.clone(),
            None => {
                let value = engine.readiness(&thread_id).await;
                *readiness = Some(value.clone());
                value
            }
        };
        // The target whose successful fresh read this call is, when it is one.
        let mut fresh_read_of: Option<String> = None;
        let response = match ready {
            AppReadiness::NotReady { code, next_step } => {
                json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false}})
            }
            AppReadiness::Ready => {
                let mut args = frame["args"]
                    .as_array()
                    .and_then(|a| a.first())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let target = frame.get("targetRef");
                let argument_target = args.get("targetRef");
                let binding = bindings
                    .lock()
                    .unwrap()
                    .resolve(turn_id, target, argument_target);
                let targetless = matches!(
                    method,
                    screen::app_port::AppMethod::ListApps
                        | screen::app_port::AppMethod::ListWindows
                        | screen::app_port::AppMethod::ListMenuBarExtras
                        | screen::app_port::AppMethod::BindApp
                        | screen::app_port::AppMethod::LaunchApp
                );
                if ((target.is_some() || argument_target.is_some()) && binding.is_none())
                    || (target.is_none() && !targetless)
                {
                    record_screen_call(
                        actions,
                        &frame,
                        &json!({"error":{"code":"stale_reference","effectStarted":false}}),
                        call_started,
                    );
                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"stale_reference","message":"The app target is no longer valid.","effectStarted":false}})).await?;
                    return Ok(Flow::Continue);
                }
                if let Some(args) = args.as_object_mut() {
                    args.remove("targetRef");
                    args.remove("debug");
                }
                let shot_source = binding.as_ref().map(shot_dedupe::app_source);
                {
                    let held = images.lock().unwrap();
                    bindings.lock().unwrap().settle_skip_unchanged(
                        shot_source.as_deref(),
                        &mut args,
                        &held,
                    );
                }
                let needs_binding = matches!(method, screen::app_port::AppMethod::BindApp)
                    || (matches!(method, screen::app_port::AppMethod::LaunchApp)
                        && args["bind"] == true);
                // The ref the host accepted for this call, if any: the
                // engine's label and the only ref this reply may raise.
                let accepted = binding.and(target.cloned());
                if let Some(ref accepted_ref) = accepted
                    && let Some(target_id) = accepted_ref.get("id").and_then(Value::as_str)
                {
                    let target_gen = accepted_ref
                        .get("generation")
                        .and_then(Value::as_u64)
                        .unwrap_or(1)
                        .max(1);
                    let env_id = accepted_ref
                        .get("environmentId")
                        .and_then(Value::as_str)
                        .unwrap_or(thread)
                        .to_owned();
                    bindings
                        .lock()
                        .unwrap()
                        .record_cursor_target(crate::cursor::ScreenTargetRef {
                            thread_id: thread_id.clone(),
                            id: target_id.to_owned(),
                            kind: crate::cursor::ScreenTargetKind::App,
                            environment_id: env_id,
                            run_id: run_id.to_owned(),
                            turn_id: turn_id.to_owned(),
                            generation: target_gen,
                        });
                }
                let ctx = AppCallCtx {
                    thread: thread_id,
                    run_id: goat2_contracts::RunId::new(run_id),
                    turn_id: turn_id.into(),
                    cell_id: cell_id.into(),
                    call_id: frame["callId"].as_u64().ok_or(ChildError::Protocol)?,
                    binding,
                    deadline,
                    target_ref: accepted.clone(),
                    limits: app_limits,
                    binding_hints: binding_hints.clone(),
                    secret_requests: secret_requests.clone(),
                };
                let (req_app_name, req_bundle_id) = if matches!(
                    method,
                    screen::app_port::AppMethod::BindApp | screen::app_port::AppMethod::LaunchApp
                ) {
                    (
                        args.get("name")
                            .or_else(|| args.get("appName"))
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        args.get("bundle_id")
                            .or_else(|| args.get("bundleId"))
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    )
                } else {
                    (None, None)
                };
                let call_id = ctx.call_id;
                // Only a call that can change the app can have landed;
                // a read-only call (e.g. WaitFor) cancelled mid-await
                // must never report possibleCommit.
                if method.is_effecting() {
                    landed.lock().unwrap().insert(call_id);
                }
                let fresh_read = fresh_window_read(method, &args);
                let target_id = accepted
                    .as_ref()
                    .and_then(|r| r.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let result = engine.call(ctx, method, args).await;
                let effect = match &result {
                    Ok(reply) => reply.effect,
                    Err(error) => error.effect(),
                };
                if effect.may_have_landed() {
                    landed.lock().unwrap().insert(call_id);
                } else {
                    landed.lock().unwrap().remove(&call_id);
                }
                match result {
                    Ok(mut reply) => {
                        windows_opened.collect(&reply.value);
                        bindings
                            .lock()
                            .unwrap()
                            .learn(accepted.as_ref(), &reply.value);
                        // Only record app display labels on successful
                        // bind/launch replies (GOAT 1 parity: never
                        // read window or element names from other app
                        // replies, and never record failed binds).
                        if matches!(
                            method,
                            screen::app_port::AppMethod::BindApp
                                | screen::app_port::AppMethod::LaunchApp
                        ) {
                            let reply_app_name = reply
                                .value
                                .get("appName")
                                // A bind's reply is the driver's window
                                // row, which names its app app_name.
                                .or_else(|| reply.value.get("app_name"))
                                .or_else(|| reply.value.get("name"))
                                .or_else(|| reply.value.get("app").and_then(|a| a.get("name")))
                                .or_else(|| reply.value.get("app").and_then(|a| a.get("appName")))
                                .and_then(Value::as_str);
                            let reply_bundle_id = reply
                                .value
                                .get("bundleId")
                                .or_else(|| reply.value.get("bundle_id"))
                                .or_else(|| reply.value.get("app").and_then(|a| a.get("bundleId")))
                                .or_else(|| reply.value.get("app").and_then(|a| a.get("bundle_id")))
                                .and_then(Value::as_str);
                            let target_name = reply_app_name.or(req_app_name.as_deref());
                            let target_bundle = reply_bundle_id.or(req_bundle_id.as_deref());
                            if target_name.is_some() {
                                actions
                                    .lock()
                                    .unwrap()
                                    .note_app_target(target_name, target_bundle);
                            }
                        }
                        if needs_binding {
                            let parsed = serde_json::from_value::<screen::app_port::AppBinding>(
                                reply.value.get("binding").unwrap_or(&reply.value).clone(),
                            );
                            match parsed {
                                Ok(binding) => {
                                    let id = crate::util::new_id("target");
                                    let reference = json!({"kind":"app","environmentId":thread,"runId":run_id,"turnId":turn_id,"id":id,"generation":1});
                                    bindings
                                        .lock()
                                        .unwrap()
                                        .mint(id, reference.clone(), binding);
                                    if let Some(object) = reply.value.as_object_mut() {
                                        object.insert("targetRef".into(), reference);
                                    }
                                }
                                Err(_) => {
                                    record_screen_call(
                                        actions,
                                        &frame,
                                        &json!({"error":{"code":"invalid_binding","effectStarted":reply.effect.may_have_landed()}}),
                                        call_started,
                                    );
                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"invalid_binding","message":"The app engine returned an invalid binding.","effectStarted":reply.effect.may_have_landed()}})).await?;
                                    return Ok(Flow::Continue);
                                }
                            }
                        }
                        let formatted = format_app_reply_response(method, &mut reply);
                        if formatted.halts_cell {
                            *cell_halted_by = Some(call_id);
                            *halt_lift = target_id.clone().map(|target| (call_id, target));
                        } else if fresh_read
                            && !screen::app_basis::answered_from_notifications(&reply.value)
                        {
                            fresh_read_of = target_id.clone();
                        }
                        // Host backstop (owner ruling): a reply larger than
                        // the cell's return limit is refused with a typed
                        // error, never truncated; the effect still counts.
                        let size = serde_json::to_vec(&formatted.response)
                            .map_or(usize::MAX, |bytes| bytes.len());
                        if size > app_limits.return_bytes as usize {
                            let landed = reply.effect.may_have_landed();
                            json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                        } else if let Some(image) = reply.image.take() {
                            let mut formatted = formatted;
                            // A screenshot travels beside the value (v1
                            // reply.image). It must name itself as the
                            // value's imageRef, be png/jpeg, be new in this
                            // cell and fit the cell's image budget; a refusal
                            // keeps the call's effect.
                            let landed = reply.effect.may_have_landed();
                            let mut held = images.lock().unwrap();
                            let total: usize = held.iter().map(|i| i.bytes.len()).sum();
                            let named = reply.value.get("imageRef").and_then(Value::as_str)
                                == Some(image.image_ref.as_str());
                            let repeated = held.iter().any(|i| i.image_ref == image.image_ref);
                            if !image.well_formed() || !named || repeated {
                                json!({"error":{"code":"invalid_image","message":"The app engine returned an image that does not match its reply.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                            } else if total.saturating_add(image.bytes.len())
                                > app_limits.image_bytes as usize
                            {
                                json!({"error":{"code":"image_too_large","message":"The screenshot exceeded the cell's image limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                            } else {
                                let image_ref = image.image_ref.clone();
                                held.push(image);
                                let dedupe = shot_dedupe::wants_dedupe(frame.get("args"));
                                let mut table = bindings.lock().unwrap_or_else(|e| e.into_inner());
                                table.settle_shot(
                                    &mut formatted.response["result"]["v"],
                                    &mut held,
                                    dedupe,
                                );
                                table.note_last_shot(shot_source, &image_ref, &held);
                                formatted.response
                            }
                        } else {
                            formatted.response
                        }
                    }
                    Err(error) => {
                        if error.code() == PERMISSION_PENDING {
                            actions.lock().unwrap().permission_pending = true;
                        }
                        if method.is_effecting() && error.effect().may_have_landed() {
                            *cell_halted_by = Some(call_id);
                            *halt_lift = target_id.clone().map(|target| (call_id, target));
                        }
                        serialize_app_error(&error)
                    }
                }
            }
        };
        // A fresh read of the very window an unknown input went to, delivered to the cell whole,
        // shows what landed: the cell may act again on what it now sees. A read of another target,
        // a halt from a batch or a phone, or a read refused for its size or image lifts nothing.
        if let (Some(read_target), Some((halting_call, halted_target))) =
            (fresh_read_of.as_deref(), halt_lift.as_ref())
            && *cell_halted_by == Some(*halting_call)
            && read_target == halted_target
            && response.get("error").is_none()
            && response.get("result").is_some()
        {
            *cell_halted_by = None;
            *halt_lift = None;
        }
        let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
        reply
            .as_object_mut()
            .unwrap()
            .extend(response.as_object().unwrap().clone());
        send_frame(input, &reply).await?;
        record_screen_call(actions, &frame, &response, call_started);
        Ok(Flow::Continue)
    }
}

/// A desktop read that walks the window again: a full, depth-limited or diff read. A page of an
/// earlier read (`after`, `within`) shows nothing new, and a query read shows only its hits, so
/// neither lifts a cell's halt.
pub(super) fn fresh_window_read(method: screen::app_port::AppMethod, args: &Value) -> bool {
    matches!(
        method,
        screen::app_port::AppMethod::GetAccessibilityTree
            | screen::app_port::AppMethod::GetWindowState
    ) && ["after", "within", "withinBase", "query"]
        .iter()
        .all(|key| args.get(*key).is_none())
        && args.get("mode").and_then(Value::as_str) != Some("query")
}
