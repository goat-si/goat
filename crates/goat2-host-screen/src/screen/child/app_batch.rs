//! Grouped `Promise.all` desktop app calls, preflighted atomically before any member runs.
use super::*;
use crate::screen;
use goat2_host_kit::locked::Locked as _;

impl CellState<'_> {
    /// One member of a desktop batch: buffer until the group is complete, then preflight and run it.
    pub(super) async fn on_app_batch(
        &mut self,
        env: &CellEnv<'_>,
        frame: Value,
        method: screen::app_port::AppMethod,
        engine: &Arc<dyn screen::app_port::AppEngine>,
        call_started: std::time::Instant,
        batch_meta: BatchMeta,
    ) -> Result<Flow, ChildError> {
        let CellEnv {
            thread,
            run_id,
            turn_id,
            cell_id,
            bindings,
            landed,
            actions,
            binding_hints,
            secret_requests,
            app_limits,
            deadline,
            ..
        } = *env;
        let CellState {
            input,
            pending_batch,
            pending_batch_size,
            windows_opened,
            cell_halted_by,
            halt_lift,
            readiness,
            ..
        } = self;
        let input = &mut **input;
        let BatchMeta { index, size, .. } = batch_meta;
        if index == 0 && !pending_batch.is_empty() {
            pending_batch.clear();
            *pending_batch_size = 0;
        }
        if pending_batch.is_empty() {
            *pending_batch_size = size;
        }
        pending_batch.push(PendingBatchCall {
            frame,
            method,
            started: call_started,
        });
        if pending_batch.len() < *pending_batch_size {
            return Ok(Flow::Continue);
        }
        // Only the last member carries it, and that is the frame just received.
        let wants_settle = batch_meta.settle;
        let batch_calls = std::mem::take(pending_batch);
        *pending_batch_size = 0;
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
        if let AppReadiness::NotReady { code, next_step } = ready {
            for item in batch_calls {
                actions.locked().note_app(item.method);
                let resp = json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false}});
                let mut reply =
                    json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                reply
                    .as_object_mut()
                    .unwrap()
                    .extend(resp.as_object().unwrap().clone());
                send_frame(input, &reply).await?;
                record_screen_call(actions, &item.frame, &resp, item.started);
            }
            return Ok(Flow::Continue);
        }
        if let Some(halted_id) = cell_halted_by {
            for item in batch_calls {
                actions.locked().note_app(item.method);
                let resp =
                    not_run_response(*halted_id, halts_for_good(*halted_id, halt_lift.as_ref()));
                let mut reply =
                    json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                reply
                    .as_object_mut()
                    .unwrap()
                    .extend(resp.as_object().unwrap().clone());
                send_frame(input, &reply).await?;
                record_screen_call(actions, &item.frame, &resp, item.started);
            }
            return Ok(Flow::Continue);
        }
        let takes_desktop = batch_calls
            .iter()
            .any(|item| screen::lanes::takes_desktop(item.method));
        if takes_desktop && !env.enter_lane(screen::lanes::Surface::Desktop).await {
            let resp = screen::lanes::busy_response(&screen::lanes::Surface::Desktop);
            for item in batch_calls {
                actions.locked().note_app(item.method);
                send_frame(
                    input,
                    &json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"], "error":resp["error"]}),
                )
                .await?;
                record_screen_call(actions, &item.frame, &resp, item.started);
            }
            return Ok(Flow::Continue);
        }
        struct ResolvedBatchItem {
            frame: Value,
            method: screen::app_port::AppMethod,
            started: std::time::Instant,
            ctx: AppCallCtx,
            args: Value,
            accepted: Option<Value>,
        }
        let mut resolved = Vec::with_capacity(batch_calls.len());
        let mut stale_error_at: Option<(usize, u64)> = None;
        for (idx, item) in batch_calls.iter().enumerate() {
            actions.locked().note_app(item.method);
            let mut args = item.frame["args"]
                .as_array()
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or_else(|| json!({}));
            let target = item.frame.get("targetRef");
            let argument_target = args.get("targetRef");
            let binding = bindings.locked().resolve(turn_id, target, argument_target);
            let call_id = item.frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
            if binding.is_none() {
                if stale_error_at.is_none() {
                    stale_error_at = Some((idx, call_id));
                }
                continue;
            }
            if let Some(map) = args.as_object_mut() {
                map.remove("targetRef");
                map.remove("debug");
            }
            let accepted = binding.and(target.cloned());
            let ctx = AppCallCtx {
                thread: thread_id.clone(),
                run_id: goat2_contracts::RunId::new(run_id),
                turn_id: turn_id.into(),
                cell_id: cell_id.into(),
                call_id,
                binding,
                deadline,
                target_ref: accepted.clone(),
                limits: app_limits,
                binding_hints: binding_hints.clone(),
                secret_requests: secret_requests.clone(),
            };
            resolved.push(ResolvedBatchItem {
                frame: item.frame.clone(),
                method: item.method,
                started: item.started,
                ctx,
                args,
                accepted,
            });
        }
        if let Some((bad_idx, bad_call_id)) = stale_error_at {
            for (idx, item) in batch_calls.into_iter().enumerate() {
                let resp = if idx == bad_idx {
                    json!({"error":{"code":"stale_reference","message":"The app target is no longer valid.","effectStarted":false}})
                } else {
                    not_run_response(bad_call_id, false)
                };
                let mut reply =
                    json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                reply
                    .as_object_mut()
                    .unwrap()
                    .extend(resp.as_object().unwrap().clone());
                send_frame(input, &reply).await?;
                record_screen_call(actions, &item.frame, &resp, item.started);
            }
            return Ok(Flow::Continue);
        }
        let preflight_inputs: Vec<(AppCallCtx, screen::app_port::AppMethod, Value)> = resolved
            .iter()
            .map(|item| (item.ctx.clone(), item.method, item.args.clone()))
            .collect();
        if let Some(refusals) = engine.preflight_batch(&preflight_inputs).await {
            for item in resolved {
                let resp = refusals
                    .iter()
                    .find(|(id, _)| *id == item.ctx.call_id)
                    .map(|(_, err)| serialize_app_error(err))
                    .unwrap_or_else(|| not_run_response(item.ctx.call_id, false));
                let mut reply =
                    json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                reply
                    .as_object_mut()
                    .unwrap()
                    .extend(resp.as_object().unwrap().clone());
                send_frame(input, &reply).await?;
                record_screen_call(actions, &item.frame, &resp, item.started);
            }
            return Ok(Flow::Continue);
        }
        let mut batch_halted_by: Option<u64> = *cell_halted_by;
        // Fast path: the engine runs a preflighted group on one window as a batch when it can.
        let one_window = batch_halted_by.is_none()
            && resolved.len() >= 2
            && resolved[0]
                .ctx
                .binding
                .is_some_and(|b| b.pid > 0 && b.window_id > 0)
            && resolved
                .iter()
                .all(|item| item.ctx.binding == resolved[0].ctx.binding);
        let batched_outcomes = if one_window {
            for item in &resolved {
                landed.locked().insert(item.ctx.call_id);
            }
            let batch_inputs: Vec<(AppCallCtx, screen::app_port::AppMethod, Value)> = resolved
                .iter()
                .map(|item| (item.ctx.clone(), item.method, item.args.clone()))
                .collect();
            let batch_started = std::time::Instant::now();
            match engine.call_action_batch(&batch_inputs).await {
                Some(outcomes) if outcomes.len() == resolved.len() => {
                    Some((outcomes, batch_started))
                }
                _ => {
                    // Engine fell back to sequential dispatch:
                    // unmark speculative landed flags before running
                    // steps individually.
                    let mut landed_guard = landed.locked();
                    for item in &resolved {
                        landed_guard.remove(&item.ctx.call_id);
                    }
                    None
                }
            }
        } else {
            None
        };
        if let Some((mut outcomes, batch_started)) = batched_outcomes {
            if wants_settle
                && outcomes.iter().all(group_goes_on)
                && let (Some(item), Some(Ok(reply))) = (resolved.last(), outcomes.last_mut())
            {
                add_settle(engine, &item.ctx, reply).await;
            }
            for (item, result) in resolved.into_iter().zip(outcomes) {
                let step_started = batch_started;
                let call_id = item.ctx.call_id;
                let effect = match &result {
                    Ok(reply) => reply.effect,
                    Err(error) => error.effect(),
                };
                if effect.may_have_landed() {
                    landed.locked().insert(call_id);
                } else {
                    landed.locked().remove(&call_id);
                }
                let response = match result {
                    Ok(mut reply) => {
                        windows_opened.collect(&reply.value);
                        bindings
                            .locked()
                            .learn(item.accepted.as_ref(), &reply.value);
                        let formatted = format_app_reply_response(item.method, &mut reply);
                        if formatted.halts_batch {
                            batch_halted_by = Some(call_id);
                        }
                        if formatted.halts_cell {
                            *cell_halted_by = Some(call_id);
                        }
                        let size = serde_json::to_vec(&formatted.response)
                            .map_or(usize::MAX, |bytes| bytes.len());
                        if size > app_limits.return_bytes as usize {
                            let landed = reply.effect.may_have_landed();
                            json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                        } else {
                            formatted.response
                        }
                    }
                    Err(error) => {
                        if error.code() == PERMISSION_PENDING {
                            actions.locked().permission_pending = true;
                        }
                        if batch_halted_by.is_none() {
                            batch_halted_by = Some(call_id);
                        }
                        if error.effect().may_have_landed() {
                            *cell_halted_by = Some(call_id);
                        }
                        serialize_app_error(&error)
                    }
                };
                let mut reply =
                    json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                reply
                    .as_object_mut()
                    .unwrap()
                    .extend(response.as_object().unwrap().clone());
                send_frame(input, &reply).await?;
                record_screen_call(actions, &item.frame, &response, step_started);
            }
            return Ok(Flow::Continue);
        }
        let last_call = resolved.last().map(|item| item.ctx.call_id);
        for item in resolved {
            if let Some(halted_id) = batch_halted_by {
                let resp = not_run_response(halted_id, *cell_halted_by == Some(halted_id));
                let mut reply =
                    json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                reply
                    .as_object_mut()
                    .unwrap()
                    .extend(resp.as_object().unwrap().clone());
                send_frame(input, &reply).await?;
                record_screen_call(actions, &item.frame, &resp, std::time::Instant::now());
                continue;
            }
            let step_started = std::time::Instant::now();
            let call_id = item.ctx.call_id;
            if item.method.is_effecting() {
                landed.locked().insert(call_id);
            }
            let settle_ctx = (wants_settle && last_call == Some(call_id)).then(|| item.ctx.clone());
            let mut result = engine.call(item.ctx, item.method, item.args).await;
            if let Some(ctx) = settle_ctx
                && group_goes_on(&result)
                && let Ok(reply) = result.as_mut()
            {
                add_settle(engine, &ctx, reply).await;
            }
            let effect = match &result {
                Ok(reply) => reply.effect,
                Err(error) => error.effect(),
            };
            if effect.may_have_landed() {
                landed.locked().insert(call_id);
            } else {
                landed.locked().remove(&call_id);
            }
            let response = match result {
                Ok(mut reply) => {
                    windows_opened.collect(&reply.value);
                    bindings
                        .locked()
                        .learn(item.accepted.as_ref(), &reply.value);
                    let formatted = format_app_reply_response(item.method, &mut reply);
                    if formatted.halts_batch {
                        batch_halted_by = Some(call_id);
                    }
                    if formatted.halts_cell {
                        *cell_halted_by = Some(call_id);
                    }
                    let size = serde_json::to_vec(&formatted.response)
                        .map_or(usize::MAX, |bytes| bytes.len());
                    if size > app_limits.return_bytes as usize {
                        let landed = reply.effect.may_have_landed();
                        json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                    } else {
                        formatted.response
                    }
                }
                Err(error) => {
                    if error.code() == PERMISSION_PENDING {
                        actions.locked().permission_pending = true;
                    }
                    batch_halted_by = Some(call_id);
                    if error.effect().may_have_landed() {
                        *cell_halted_by = Some(call_id);
                    }
                    serialize_app_error(&error)
                }
            };
            let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
            reply
                .as_object_mut()
                .unwrap()
                .extend(response.as_object().unwrap().clone());
            send_frame(input, &reply).await?;
            record_screen_call(actions, &item.frame, &response, step_started);
        }
        Ok(Flow::Continue)
    }
}

/// Whether the rest of a group may still run after this outcome.
fn group_goes_on(outcome: &Result<screen::app_port::AppReply, screen::app_port::AppError>) -> bool {
    let Ok(reply) = outcome else {
        return false;
    };
    let category = reply.value.get("category").and_then(Value::as_str);
    !matches!(category, Some("partial" | "suspected_noop" | "refused"))
}

/// Waits for the window to come to rest and puts how that went on the last step's reply.
async fn add_settle(
    engine: &Arc<dyn screen::app_port::AppEngine>,
    ctx: &screen::app_port::AppCallCtx,
    reply: &mut screen::app_port::AppReply,
) {
    let Some(settle) = engine.settle_action_batch(ctx).await else {
        return;
    };
    if let Some(body) = reply.value.as_object_mut() {
        if !body.get("result").is_some_and(Value::is_object) {
            body.insert("result".into(), json!({}));
        }
        body.insert("settle".into(), settle);
    }
}
