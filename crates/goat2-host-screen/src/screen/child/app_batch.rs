//! Grouped `Promise.all` desktop app calls, preflighted atomically before any member runs.
use super::*;
use crate::screen;

impl CellState<'_> {
    /// One member of a desktop batch: buffer until the group is complete, then preflight and run it.
    pub(super) async fn on_app_batch(
        &mut self,
        env: &CellEnv<'_>,
        frame: Value,
        method: screen::app_port::AppMethod,
        engine: &Arc<dyn screen::app_port::AppEngine>,
        call_started: std::time::Instant,
        batch_meta: (usize, usize),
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
            readiness,
            ..
        } = self;
        let input = &mut **input;
        let (index, size) = batch_meta;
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
                actions.lock().unwrap().note_app(item.method);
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
                actions.lock().unwrap().note_app(item.method);
                let resp = not_run_response(*halted_id);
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
            actions.lock().unwrap().note_app(item.method);
            let mut args = item.frame["args"]
                .as_array()
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or_else(|| json!({}));
            let target = item.frame.get("targetRef");
            let argument_target = args.get("targetRef");
            let binding = bindings
                .lock()
                .unwrap()
                .resolve(turn_id, target, argument_target);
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
                    not_run_response(bad_call_id)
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
                    .unwrap_or_else(|| not_run_response(item.ctx.call_id));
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
        // C3 fast-path: a preflighted same-target `Promise.all`
        // group of >= 2 `press_key` calls dispatches as a single
        // `run_steps` driver RPC when the engine supports it.
        let press_key_batch_target = if batch_halted_by.is_none()
            && resolved.len() >= 2
            && resolved
                .iter()
                .all(|item| item.method == screen::app_port::AppMethod::PressKey)
        {
            let first = resolved[0].ctx.binding;
            first.filter(|b| {
                b.pid > 0
                    && b.window_id > 0
                    && resolved.iter().all(|item| item.ctx.binding == first)
            })
        } else {
            None
        };
        let batched_outcomes = if press_key_batch_target.is_some() {
            for item in &resolved {
                landed.lock().unwrap().insert(item.ctx.call_id);
            }
            let batch_inputs: Vec<(AppCallCtx, Value)> = resolved
                .iter()
                .map(|item| (item.ctx.clone(), item.args.clone()))
                .collect();
            let batch_started = std::time::Instant::now();
            match engine.call_press_key_batch(&batch_inputs).await {
                Some(outcomes) if outcomes.len() == resolved.len() => {
                    Some((outcomes, batch_started))
                }
                _ => {
                    // Engine fell back to sequential dispatch:
                    // unmark speculative landed flags before running
                    // steps individually.
                    let mut landed_guard = landed.lock().unwrap();
                    for item in &resolved {
                        landed_guard.remove(&item.ctx.call_id);
                    }
                    None
                }
            }
        } else {
            None
        };
        if let Some((outcomes, batch_started)) = batched_outcomes {
            for (item, result) in resolved.into_iter().zip(outcomes) {
                let step_started = batch_started;
                let call_id = item.ctx.call_id;
                let effect = match &result {
                    Ok(reply) => reply.effect,
                    Err(error) => error.effect(),
                };
                if effect.may_have_landed() {
                    landed.lock().unwrap().insert(call_id);
                } else {
                    landed.lock().unwrap().remove(&call_id);
                }
                let response = match result {
                    Ok(mut reply) => {
                        windows_opened.collect(&reply.value);
                        bindings
                            .lock()
                            .unwrap()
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
                            actions.lock().unwrap().permission_pending = true;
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
        for item in resolved {
            if let Some(halted_id) = batch_halted_by {
                let resp = not_run_response(halted_id);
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
                landed.lock().unwrap().insert(call_id);
            }
            let result = engine.call(item.ctx, item.method, item.args).await;
            let effect = match &result {
                Ok(reply) => reply.effect,
                Err(error) => error.effect(),
            };
            if effect.may_have_landed() {
                landed.lock().unwrap().insert(call_id);
            } else {
                landed.lock().unwrap().remove(&call_id);
            }
            let response = match result {
                Ok(mut reply) => {
                    windows_opened.collect(&reply.value);
                    bindings
                        .lock()
                        .unwrap()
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
                        actions.lock().unwrap().permission_pending = true;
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
