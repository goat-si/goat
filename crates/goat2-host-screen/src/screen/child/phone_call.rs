//! Phone automation calls through the attached phone engine.
use super::*;
use crate::screen;

fn safe_phone_platform_label(platform: Option<&str>) -> Option<&'static str> {
    match platform?.trim().to_ascii_lowercase().as_str() {
        "ios" | "iphone" | "ipad" | "ipados" | "ios_simulator" => Some("iPhone"),
        "android" | "android_emulator" => Some("Android"),
        _ => None,
    }
}

fn safe_phone_device_label(value: &Value) -> Option<String> {
    let device = value.get("device");
    let raw_name = device
        .and_then(|d| d.get("name"))
        .and_then(Value::as_str)
        .and_then(|s| goat2_contracts::validate_safe_cell_title_str(Some(s)))
        .filter(|s| !s.contains(['/', '\\']))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if raw_name.is_some() {
        return raw_name;
    }
    let platform = device
        .and_then(|d| d.get("platform"))
        .and_then(Value::as_str)
        .or_else(|| value.get("platform").and_then(Value::as_str));
    safe_phone_platform_label(platform).map(str::to_owned)
}

/// Builds a strictly PII-free summary of a `phone_batch` that ended in `Effect::Unknown`
/// (`taint_abort`): only step index, closed method name, verdict, effect, and bounded
/// [`screen::phone_port::SafeRefusalCode`] tokens are preserved.
fn sanitize_phone_batch_taint_summary(value: &Value) -> Option<Value> {
    use screen::phone_port::SafeRefusalCode;

    let steps = value.get("steps")?.as_array()?;
    let sanitized_steps: Vec<Value> = steps
        .iter()
        .take(goat2_contracts::remote_phone::REMOTE_PHONE_BATCH_MAX_STEPS)
        .map(|step| {
            let step_index = step.get("stepIndex").and_then(Value::as_u64).unwrap_or(0);
            let method = step
                .get("method")
                .and_then(Value::as_str)
                .filter(|m| {
                    goat2_contracts::remote_phone::RemotePhoneMethod::from_batch_step_wire(m)
                        .is_some()
                })
                .unwrap_or("unknown");
            let verdict = match step.get("verdict").and_then(Value::as_str) {
                Some("confirmed") => "confirmed",
                Some("delivered") => "delivered",
                Some("refused") => "refused",
                _ => "unverifiable",
            };
            let effect = match step.get("effect").and_then(Value::as_str) {
                Some("not_sent") => "not_sent",
                Some("started") => "started",
                _ => "unknown",
            };
            let code = step
                .get("code")
                .and_then(Value::as_str)
                .map(|c| SafeRefusalCode::parse_or_unknown(c).as_str().to_owned());
            let mut obj = serde_json::Map::new();
            obj.insert("stepIndex".into(), json!(step_index));
            obj.insert("method".into(), json!(method));
            obj.insert("verdict".into(), json!(verdict));
            obj.insert("effect".into(), json!(effect));
            if let Some(code) = code {
                obj.insert("code".into(), json!(code));
            }
            Value::Object(obj)
        })
        .collect();
    Some(json!({
        "halted": true,
        "haltedAtStep": value.get("haltedAtStep").and_then(Value::as_u64),
        "completedSteps": value.get("completedSteps").and_then(Value::as_u64).unwrap_or(0),
        "totalSteps": value.get("totalSteps").and_then(Value::as_u64).unwrap_or(0),
        "steps": sanitized_steps,
    }))
}

impl CellState<'_> {
    /// A phone method: engine availability, halt gate, readiness, call and reply bookkeeping.
    pub(super) async fn on_phone_call(
        &mut self,
        env: &CellEnv<'_>,
        frame: Value,
        method: screen::phone_port::PhoneMethod,
        call_started: std::time::Instant,
    ) -> Result<Flow, ChildError> {
        let CellEnv {
            thread,
            run_id,
            turn_id,
            cell_id,
            secret_requests,
            bindings,
            landed,
            images,
            actions,
            phone_engine,
            cursor_phases,
            app_limits,
            deadline,
            ..
        } = *env;
        let CellState {
            input,
            output,
            read_buf,
            write_inflight,
            write_queue,
            read_set,
            call_budget,
            cell_halted_by,
            halt_lift,
            next_step_index,
            notifications_truncated,
            phone_readiness,
            ..
        } = self;
        let input = &mut **input;
        let output = &mut **output;
        let Some(phone_engine) = phone_engine.as_ref() else {
            let error = json!({
                "code": "phone_unavailable",
                "message": "Phone automation engine is not configured on this host.",
                "nextStep": "Attach a phone automation engine on this host.",
                "effectStarted": false,
                "nothingSent": true,
                "safety": {"possibleCommit": false}
            });
            let resp = json!({"error": error});
            send_frame(
                input,
                &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":error}),
            )
            .await?;
            record_screen_call(actions, &frame, &resp, call_started);
            return Ok(Flow::Continue);
        };
        actions.lock().unwrap().note_phone(method);
        if method.is_effecting()
            && !matches!(
                method,
                screen::phone_port::PhoneMethod::PhoneEmergencyStop
                    | screen::phone_port::PhoneMethod::PhoneReleaseHid
            )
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
        use screen::phone_port::{
            Effect as PhoneEffect, PhoneBinding, PhoneCallCtx, PhoneMethod, PhoneReadiness,
        };
        let thread_id = goat2_contracts::ThreadId::new(thread);
        let ready = match &phone_readiness {
            Some(value) => value.clone(),
            None => {
                let value = phone_engine.readiness(&thread_id).await;
                *phone_readiness = Some(value.clone());
                value
            }
        };
        let response = match ready {
            PhoneReadiness::NotReady { code, next_step } => {
                json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false,"nothingSent":true,"safety":{"possibleCommit":false}}})
            }
            PhoneReadiness::Ready => {
                let mut args = frame["args"]
                    .as_array()
                    .and_then(|a| a.first())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let target = frame.get("targetRef");
                let argument_target = args.get("targetRef");
                let binding =
                    bindings
                        .lock()
                        .unwrap()
                        .resolve_phone(turn_id, target, argument_target);
                let targetless = matches!(
                    method,
                    PhoneMethod::PhoneBind | PhoneMethod::PhoneEmergencyStop
                );
                if ((target.is_some() || argument_target.is_some()) && binding.is_none())
                    || (target.is_none() && !targetless)
                {
                    let resp = json!({"error":{"code":"stale_reference","message":"The phone target is no longer valid.","effectStarted":false,"nothingSent":true,"safety":{"possibleCommit":false}}});
                    record_screen_call(actions, &frame, &resp, call_started);
                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":resp["error"]})).await?;
                    return Ok(Flow::Continue);
                }
                if let Some(args) = args.as_object_mut() {
                    args.remove("targetRef");
                    args.remove("debug");
                }
                if method == PhoneMethod::PhoneBatch
                    && let Some(steps) = args.get("steps").and_then(Value::as_array)
                {
                    if steps
                        .iter()
                        .any(|s| s.get("method").and_then(Value::as_str) == Some("open_app"))
                    {
                        actions.lock().unwrap().note_phone_launch();
                    }
                    if !steps.is_empty()
                        && steps.len()
                            <= goat2_contracts::remote_phone::REMOTE_PHONE_BATCH_MAX_STEPS
                    {
                        // `cell_loop` already admitted 1 slot for this call; charge the remaining N-1 steps.
                        let extra =
                            u32::try_from(steps.len().saturating_sub(1)).unwrap_or(u32::MAX);
                        if !call_budget.admit_n(extra) {
                            let resp = json!({
                                "error": {
                                    "code": "call_limit",
                                    "message": "The phone batch exceeds this cell's remaining call budget; nothing was sent.",
                                    "nextStep": "Split the steps across a new screen cell.",
                                    "effectStarted": false,
                                    "nothingSent": true,
                                    "safety": {"possibleCommit": false}
                                }
                            });
                            record_screen_call(actions, &frame, &resp, call_started);
                            send_frame(
                                input,
                                &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":resp["error"]}),
                            )
                            .await?;
                            return Ok(Flow::Continue);
                        }
                    }
                }
                let accepted = binding.as_ref().and(target.cloned());
                let call_id = frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
                // Phone calls run one at a time (the engine call below is awaited inline), so
                // the engine gets what is left of the cell's image budget and can shrink a
                // screenshot to fit it. The running-total check after the call stays the hard cap.
                let image_bytes_left = {
                    let held = images.lock().unwrap();
                    let used: usize = held.iter().map(|i| i.bytes.len()).sum();
                    u32::try_from((app_limits.image_bytes as usize).saturating_sub(used))
                        .unwrap_or(app_limits.image_bytes)
                };
                let phone_device_id = binding.as_ref().map(|b| b.device_id.clone());
                let phone_is_remote = binding.as_ref().is_some_and(|b| b.host.is_some());
                let phone_cursor_target = phone_device_id.as_deref().map(|dev_id| {
                    screen::phone_cursor::phone_cursor_ref(&thread_id, run_id, turn_id, dev_id)
                });
                let _phone_cursor_guard = if let Some(phases) = cursor_phases.as_ref() {
                    if screen::phone_cursor::is_privacy_or_control_excluded(method) {
                        match method {
                            PhoneMethod::PhoneFillSecret
                            | PhoneMethod::PhoneFillLogin
                            | PhoneMethod::PhoneWaitAuth => {
                                if let Some(dev_id) = phone_device_id.as_deref() {
                                    bindings
                                        .lock()
                                        .unwrap_or_else(|p| p.into_inner())
                                        .phone_cursor_cache
                                        .purge_device(dev_id);
                                }
                                if let Some(target_ref) = phone_cursor_target.as_ref() {
                                    phases.paused(
                                        target_ref,
                                        crate::cursor::CursorHideReason::Private,
                                    );
                                }
                            }
                            PhoneMethod::PhoneReleaseControl | PhoneMethod::PhoneReleaseHid => {
                                if let Some(target_ref) = phone_cursor_target.as_ref() {
                                    phases.paused(
                                        target_ref,
                                        crate::cursor::CursorHideReason::Takeover,
                                    );
                                }
                            }
                            PhoneMethod::PhoneEmergencyStop => {
                                let stop_all = args.get("all").and_then(Value::as_bool)
                                    == Some(true)
                                    || phone_cursor_target.is_none();
                                if stop_all {
                                    let phone_targets: Vec<crate::cursor::ScreenTargetRef> = {
                                        let mut table =
                                            bindings.lock().unwrap_or_else(|p| p.into_inner());
                                        table.phone_cursor_cache.clear();
                                        table
                                            .cursor_targets
                                            .iter()
                                            .filter(|t| {
                                                t.kind == crate::cursor::ScreenTargetKind::Phone
                                            })
                                            .cloned()
                                            .collect()
                                    };
                                    for target_ref in &phone_targets {
                                        phases.paused(
                                            target_ref,
                                            crate::cursor::CursorHideReason::Takeover,
                                        );
                                    }
                                } else {
                                    if let Some(dev_id) = phone_device_id.as_deref() {
                                        bindings
                                            .lock()
                                            .unwrap_or_else(|p| p.into_inner())
                                            .phone_cursor_cache
                                            .purge_device(dev_id);
                                    }
                                    if let Some(target_ref) = phone_cursor_target.as_ref() {
                                        phases.paused(
                                            target_ref,
                                            crate::cursor::CursorHideReason::Takeover,
                                        );
                                    }
                                }
                            }
                            _ => {}
                        }
                        None
                    } else if let (Some(action), Some(target_ref), Some(dev_id)) = (
                        screen::phone_cursor::phone_call_action(method),
                        phone_cursor_target.as_ref(),
                        phone_device_id.as_deref(),
                    ) {
                        bindings
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .record_cursor_target(target_ref.clone());
                        let call_key =
                            crate::cursor::CallKey::Text(format!("{cell_id}\0{call_id}"));
                        let guard = phases.track_with_action(target_ref, call_key, Some(action));
                        {
                            let table = bindings.lock().unwrap_or_else(|p| p.into_inner());
                            screen::phone_cursor::emit_phone_action_cursor(
                                phases,
                                &table.phone_cursor_cache,
                                target_ref,
                                dev_id,
                                method,
                                &args,
                            );
                        }
                        Some(guard)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let cursor_batch_hook = if method == PhoneMethod::PhoneBatch && !phone_is_remote {
                    if let (Some(phases), Some(target_ref), Some(dev_id)) = (
                        cursor_phases.as_ref(),
                        phone_cursor_target.as_ref(),
                        phone_device_id.as_deref(),
                    ) {
                        Some(screen::phone_cursor::make_batch_cursor_hook(
                            phases.clone(),
                            std::sync::Arc::clone(bindings),
                            target_ref.clone(),
                            dev_id.to_owned(),
                            cell_id.to_owned(),
                            call_id,
                        ))
                    } else {
                        None
                    }
                } else {
                    None
                };
                let ctx = PhoneCallCtx {
                    thread: thread_id,
                    run_id: goat2_contracts::RunId::new(run_id),
                    turn_id: turn_id.into(),
                    cell_id: cell_id.into(),
                    call_id,
                    binding,
                    target_ref: accepted.clone(),
                    limits: screen::app_port::AppLimits {
                        image_bytes: image_bytes_left,
                        ..app_limits
                    },
                    deadline,
                    secret_requests: secret_requests.clone(),
                    cursor_batch_hook,
                };
                if method.is_effecting() {
                    landed.lock().unwrap().insert(call_id);
                }
                let result = phone_engine.call(ctx, method, args).await;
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
                        if reply.effect == PhoneEffect::Unknown {
                            if let Some(dev_id) = phone_device_id.as_deref() {
                                bindings
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .phone_cursor_cache
                                    .purge_device(dev_id);
                            }
                            if let (Some(phases), Some(target_ref)) =
                                (cursor_phases.as_ref(), phone_cursor_target.as_ref())
                            {
                                phases
                                    .paused(target_ref, crate::cursor::CursorHideReason::Takeover);
                            }
                            let mut err_obj = json!({
                                "code": "unknown_outcome",
                                "message": "Phone action outcome is unverifiable; physical input may have committed.",
                                "nextStep": "Observe the phone in a new cell and clear taint before retrying.",
                                "effectStarted": true,
                                "nothingSent": false,
                                "safety": {"possibleCommit": true}
                            });
                            if method == PhoneMethod::PhoneBatch
                                && let Some(summary) =
                                    sanitize_phone_batch_taint_summary(&reply.value)
                                && let Some(obj) = err_obj.as_object_mut()
                            {
                                obj.insert("batchSummary".into(), summary);
                            }
                            record_screen_call(
                                actions,
                                &frame,
                                &json!({"error": err_obj}),
                                call_started,
                            );
                            read_set.abort_all();
                            write_queue.clear();
                            if let Some(w) = write_inflight.take() {
                                w.handle.abort();
                            }
                            let _ = send_frame(input, &json!({"t":"abort","cellId":cell_id,"callId":call_id,"reason":"taint_abort","error":err_obj})).await;
                            let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                loop {
                                    let f = read_frame_cancel_safe(output, read_buf).await?;
                                    if f["cellId"] == cell_id && f["t"] == "result" {
                                        return Ok::<Value, ChildError>(f);
                                    }
                                }
                            })
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or_else(|| json!({"t":"result","cellId":cell_id,"status":"aborted","abortReason":"taint_abort","abortCallId":call_id,"poisoned":true,"error":err_obj,"console":[]}));
                            if *notifications_truncated {
                                abort_frame["notificationsTruncated"] = json!(true);
                            }
                            return Ok(Flow::Finish(ChildRunOutput {
                                frame: abort_frame,
                                needs_human: None,
                                unknown_outcome: Some((
                                    *next_step_index,
                                    method.wire_name().to_owned(),
                                )),
                                poisoned: true,
                            }));
                        }
                        let mut noted_phone_target: Option<(Option<String>, Option<String>)> = None;
                        if method == PhoneMethod::PhoneBind {
                            let parsed = serde_json::from_value::<PhoneBinding>(
                                reply.value.get("binding").unwrap_or(&reply.value).clone(),
                            );
                            match parsed {
                                Ok(phone_binding) => {
                                    let id = crate::util::new_id("phone");
                                    let reference = json!({"kind":"phone","environmentId":thread,"runId":run_id,"turnId":turn_id,"id":id,"generation":1});
                                    let device_label = safe_phone_device_label(&reply.value);
                                    let bound_device_id = phone_binding.device_id.clone();
                                    let mut table =
                                        bindings.lock().unwrap_or_else(|p| p.into_inner());
                                    table.mint_phone(
                                        id,
                                        reference.clone(),
                                        phone_binding,
                                        device_label.clone(),
                                    );
                                    table
                                        .phone_cursor_cache
                                        .record_bind(&bound_device_id, &reply.value);
                                    drop(table);
                                    noted_phone_target = Some((device_label, None));
                                    if let Some(object) = reply.value.as_object_mut() {
                                        object.insert("targetRef".into(), reference);
                                    }
                                }
                                Err(_) => {
                                    let resp = json!({"error":{"code":"invalid_binding","message":"The phone engine returned an invalid binding.","effectStarted":reply.effect.may_have_landed(),"nothingSent":!reply.effect.may_have_landed(),"safety":{"possibleCommit":reply.effect.may_have_landed()}}});
                                    record_screen_call(actions, &frame, &resp, call_started);
                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":resp["error"]})).await?;
                                    return Ok(Flow::Continue);
                                }
                            }
                        } else {
                            let mut cursor_pause: Option<crate::cursor::CursorHideReason> = None;
                            {
                                let mut table = bindings.lock().unwrap_or_else(|p| p.into_inner());
                                table.learn_phone(accepted.as_ref(), &reply.value);
                                if method == PhoneMethod::PhoneObserve
                                    && let Some(dev_id) = phone_device_id.as_deref()
                                {
                                    match table.phone_cursor_cache.ingest_observe(
                                        dev_id,
                                        &reply.value,
                                        reply.image.as_ref(),
                                    ) {
                                        screen::phone_cursor::ObservePrivacyOutcome::Clean => {}
                                        screen::phone_cursor::ObservePrivacyOutcome::Unclean => {
                                            cursor_pause =
                                                Some(crate::cursor::CursorHideReason::Private);
                                        }
                                        screen::phone_cursor::ObservePrivacyOutcome::Hide(
                                            reason,
                                        ) => {
                                            cursor_pause = Some(reason);
                                        }
                                    }
                                }
                                if method == PhoneMethod::PhoneBatch
                                    && reply.value.get("halted").and_then(Value::as_bool)
                                        == Some(true)
                                {
                                    let last_step = reply
                                        .value
                                        .get("steps")
                                        .and_then(Value::as_array)
                                        .and_then(|steps| steps.last());
                                    let candidate_codes = [
                                        reply
                                            .value
                                            .get("refusal")
                                            .and_then(|r| r.get("code"))
                                            .and_then(Value::as_str),
                                        reply.value.get("haltReason").and_then(Value::as_str),
                                        last_step
                                            .and_then(|s| s.get("code"))
                                            .and_then(Value::as_str),
                                        last_step
                                            .and_then(|s| s.get("detail"))
                                            .and_then(Value::as_str),
                                    ];
                                    if let Some((reason, purge)) = candidate_codes
                                        .into_iter()
                                        .flatten()
                                        .find_map(screen::phone_cursor::hide_reason_for_error_code)
                                    {
                                        if purge && let Some(dev_id) = phone_device_id.as_deref() {
                                            table.phone_cursor_cache.purge_device(dev_id);
                                        }
                                        cursor_pause = Some(reason);
                                    }
                                }
                                let cached_label = table
                                    .phone_display_label(accepted.as_ref())
                                    .or_else(|| safe_phone_device_label(&reply.value));
                                let observed_bundle = match method {
                                    PhoneMethod::PhoneOpenApp => reply
                                        .value
                                        .get("bundleId")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                    PhoneMethod::PhoneObserve => reply
                                        .value
                                        .get("foregroundBundle")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                    _ => None,
                                };
                                if cached_label.is_some() || observed_bundle.is_some() {
                                    noted_phone_target = Some((cached_label, observed_bundle));
                                }
                                if method == PhoneMethod::PhoneClaimControl {
                                    if let Some(epoch) =
                                        reply.value.get("controlEpoch").and_then(Value::as_u64)
                                    {
                                        table.update_phone_epoch(accepted.as_ref(), Some(epoch));
                                    }
                                } else if method == PhoneMethod::PhoneReleaseControl {
                                    if let Some(dev_id) =
                                        reply.value.get("deviceId").and_then(Value::as_str)
                                    {
                                        table.clear_phone_epochs_for_device(dev_id);
                                    } else {
                                        table.update_phone_epoch(accepted.as_ref(), None);
                                    }
                                } else if method == PhoneMethod::PhoneEmergencyStop {
                                    let is_device_scoped =
                                        reply.value.get("scope").and_then(Value::as_str)
                                            == Some("device");
                                    if is_device_scoped
                                        && let Some(dev_id) =
                                            reply.value.get("deviceId").and_then(Value::as_str)
                                    {
                                        table.clear_phone_epochs_for_device(dev_id);
                                    } else {
                                        table.clear_all_phone_epochs();
                                    }
                                }
                            }
                            if let (Some(reason), Some(phases), Some(target_ref)) = (
                                cursor_pause,
                                cursor_phases.as_ref(),
                                phone_cursor_target.as_ref(),
                            ) {
                                phases.paused(target_ref, reason);
                            }
                        }
                        if method == PhoneMethod::PhoneBatch
                            && reply.value.get("halted").and_then(Value::as_bool) == Some(true)
                            && reply.effect.may_have_landed()
                        {
                            *cell_halted_by = Some(call_id);
                            *halt_lift = None;
                        }
                        let wire_resp = json!({"result": {"v": reply.value}});
                        let size =
                            serde_json::to_vec(&wire_resp).map_or(usize::MAX, |bytes| bytes.len());
                        if size > app_limits.return_bytes as usize {
                            let landed_flag = reply.effect.may_have_landed();
                            json!({"error":{"code":"reply_too_large","message":"The phone engine reply exceeded the cell's return limit.","effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                        } else if let Some(image) = reply.image.take() {
                            let landed_flag = reply.effect.may_have_landed();
                            let mut held = images.lock().unwrap();
                            let total: usize = held.iter().map(|i| i.bytes.len()).sum();
                            let named = reply.value.get("imageRef").and_then(Value::as_str)
                                == Some(image.image_ref.as_str());
                            let repeated = held.iter().any(|i| i.image_ref == image.image_ref);
                            if !image.well_formed() || !named || repeated {
                                json!({"error":{"code":"invalid_image","message":"The phone engine returned an image that does not match its reply.","effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                            } else if total.saturating_add(image.bytes.len())
                                > app_limits.image_bytes as usize
                            {
                                let remaining =
                                    (app_limits.image_bytes as usize).saturating_sub(total);
                                json!({"error":{"code":"image_too_large","message":"The phone screenshot exceeded the cell's image limit.","nextStep":screen::phone_port::PHONE_IMAGE_BUDGET_NEXT_STEP,"limit":{"imageBytes":app_limits.image_bytes,"imageBytesRemaining":remaining},"effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                            } else {
                                held.push(image);
                                if let Some((ref dev_label, ref bundle_id)) = noted_phone_target {
                                    actions.lock().unwrap().note_phone_target(
                                        dev_label.as_deref(),
                                        bundle_id.as_deref(),
                                    );
                                }
                                wire_resp
                            }
                        } else {
                            if let Some((ref dev_label, ref bundle_id)) = noted_phone_target {
                                actions
                                    .lock()
                                    .unwrap()
                                    .note_phone_target(dev_label.as_deref(), bundle_id.as_deref());
                            }
                            wire_resp
                        }
                    }
                    Err(error) => {
                        let mut err_resp = serialize_phone_error(&error);
                        if error.code() == "image_too_large" {
                            err_resp["error"]["limit"] = json!({
                                "imageBytes": app_limits.image_bytes,
                                "imageBytesRemaining": image_bytes_left,
                            });
                        }
                        if error.effect() == PhoneEffect::Unknown {
                            if let Some(dev_id) = phone_device_id.as_deref() {
                                bindings
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .phone_cursor_cache
                                    .purge_device(dev_id);
                            }
                            if let (Some(phases), Some(target_ref)) =
                                (cursor_phases.as_ref(), phone_cursor_target.as_ref())
                            {
                                phases
                                    .paused(target_ref, crate::cursor::CursorHideReason::Takeover);
                            }
                            record_screen_call(actions, &frame, &err_resp, call_started);
                            read_set.abort_all();
                            write_queue.clear();
                            if let Some(w) = write_inflight.take() {
                                w.handle.abort();
                            }
                            let _ = send_frame(input, &json!({"t":"abort","cellId":cell_id,"callId":call_id,"reason":"taint_abort","error":err_resp["error"]})).await;
                            let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                loop {
                                    let f = read_frame_cancel_safe(output, read_buf).await?;
                                    if f["cellId"] == cell_id && f["t"] == "result" {
                                        return Ok::<Value, ChildError>(f);
                                    }
                                }
                            })
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or_else(|| json!({"t":"result","cellId":cell_id,"status":"aborted","abortReason":"taint_abort","abortCallId":call_id,"poisoned":true,"error":err_resp["error"],"console":[]}));
                            if *notifications_truncated {
                                abort_frame["notificationsTruncated"] = json!(true);
                            }
                            return Ok(Flow::Finish(ChildRunOutput {
                                frame: abort_frame,
                                needs_human: None,
                                unknown_outcome: Some((
                                    *next_step_index,
                                    method.wire_name().to_owned(),
                                )),
                                poisoned: true,
                            }));
                        }
                        if let Some((reason, purge)) =
                            screen::phone_cursor::hide_reason_for_error_code(error.code())
                                .or_else(|| {
                                    error.raw_code().and_then(|c| {
                                        screen::phone_cursor::hide_reason_for_error_code(c.as_str())
                                    })
                                })
                                .or_else(|| {
                                    error.detail().and_then(|c| {
                                        screen::phone_cursor::hide_reason_for_error_code(c.as_str())
                                    })
                                })
                        {
                            if purge && let Some(dev_id) = phone_device_id.as_deref() {
                                bindings
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .phone_cursor_cache
                                    .purge_device(dev_id);
                            }
                            if let (Some(phases), Some(target_ref)) =
                                (cursor_phases.as_ref(), phone_cursor_target.as_ref())
                            {
                                phases.paused(target_ref, reason);
                            }
                        }
                        if method.is_effecting() && error.effect().may_have_landed() {
                            *cell_halted_by = Some(call_id);
                            *halt_lift = None;
                        }
                        err_resp
                    }
                }
            }
        };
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
