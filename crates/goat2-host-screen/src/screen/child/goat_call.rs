//! Code Mode host-bridge calls: the journaled KV store and universal `goat.call` dispatch.
use super::*;
use crate::screen;

const SCREEN_CELL_BRIDGE_NEXT_STEP: &str = "Do not retry in goat_screen_run. Call GOAT tools directly with goat_call (for large workspace files, pass path on artifact.create or artifact.update), or use code.run (goat_run) when Code Mode is enabled in this session.";

fn missing_code_bridge_error(mode: screen::goat_port::CellMode, api: &str) -> Value {
    if mode != screen::goat_port::CellMode::Code {
        json!({
            "code": "unsupported",
            "reason": "code_mode_bridge_unsupported_in_screen_cell",
            "message": format!("{api} is not supported inside goat_screen_run screen cells."),
            "retryable": false,
            "effectStarted": false,
            "nothingSent": true,
            "nextStep": SCREEN_CELL_BRIDGE_NEXT_STEP,
        })
    } else {
        json!({
            "code": "unavailable",
            "reason": "code_mode_bridge_not_attached",
            "message": "Code Mode host bridge is not attached.",
            "retryable": false,
            "effectStarted": false,
            "nothingSent": true,
            "nextStep": "Call GOAT tools directly with goat_call (for large workspace files, pass path on artifact.create or artifact.update), or use code.run (goat_run) when Code Mode is enabled in this session.",
        })
    }
}

impl CellState<'_> {
    /// `goat.store` / `goat.load` / `goat.delete`: journaled KV steps.
    pub(super) async fn on_kv_call(
        &mut self,
        env: &CellEnv<'_>,
        frame: Value,
        id: u64,
    ) -> Result<Flow, ChildError> {
        let CellEnv {
            thread,
            cell_id,
            mode,
            code_ctx,
            landed,
            code_limits,
            ..
        } = *env;
        let CellState {
            input,
            output,
            read_buf,
            write_inflight,
            write_queue,
            read_set,
            next_step_index,
            notifications_truncated,
            ..
        } = self;
        let input = &mut **input;
        let output = &mut **output;
        let method_name = frame["method"].as_str().unwrap_or_default();
        let Some(ctx) = code_ctx
            .as_ref()
            .filter(|_| mode == screen::goat_port::CellMode::Code)
        else {
            let api = if method_name.is_empty() {
                "goat.store"
            } else {
                method_name
            };
            let err = missing_code_bridge_error(mode, api);
            send_frame(
                input,
                &json!({"t":"reply","cellId":cell_id,"callId":id,"error":err}),
            )
            .await?;
            return Ok(Flow::Continue);
        };
        if frame["parallel"] == true && method_name != "goat.load" {
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"parallel_read_only","message":"goat.parallel only allows read-only tools.","effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }
        let args = frame["args"]
            .as_array()
            .and_then(|a| a.first())
            .cloned()
            .unwrap_or(Value::Null);
        let step = *next_step_index;
        *next_step_index = next_step_index.saturating_add(1);
        let mut decision =
            ctx.journal
                .kv_execute_step(thread, &ctx.lineage_id, step, method_name, &args);
        if decision.as_ref().is_err_and(|err| err.effect_started) {
            landed.lock().unwrap().insert(id);
            ctx.journal
                .record_unknown_outcome(
                    thread,
                    &ctx.lineage_id,
                    step,
                    method_name,
                    screen::journal::step_fingerprint(method_name, &args),
                    screen::journal::step_key(&ctx.lineage_id, step),
                )
                .map_err(|_| ChildError::Protocol)?;
            decision = Ok(screen::journal::ReplayDecision::UnknownOutcome {
                step_index: step,
                path: method_name.to_owned(),
            });
        }
        if let Ok(screen::journal::ReplayDecision::UnknownOutcome { step_index, path }) = &decision
        {
            read_set.abort_all();
            write_queue.clear();
            if let Some(w) = write_inflight.take() {
                w.handle.abort();
            }
            let _ = send_frame(
                input,
                &json!({"t":"abort","cellId":cell_id,"callId":id,"reason":"unknown_outcome"}),
            )
            .await;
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
            .unwrap_or_else(
                || json!({"t":"result","cellId":cell_id,"status":"aborted","console":[]}),
            );
            if *notifications_truncated {
                abort_frame["notificationsTruncated"] = json!(true);
            }
            return Ok(Flow::Finish(ChildRunOutput {
                frame: abort_frame,
                needs_human: None,
                unknown_outcome: Some((*step_index, path.clone())),
                poisoned: true,
            }));
        }
        let reply = match decision {
            Ok(screen::journal::ReplayDecision::ReplayHit { result, .. }) => {
                if serde_json::to_vec(&result).map_or(true, |v| {
                    v.len().saturating_add(RESULT_WRAPPER_BYTES) > code_limits.return_bytes as usize
                }) {
                    json!({"error":{"code":"reply_too_large","reason":"reply_too_large","message":"The KV reply exceeded the cell return limit.","retryable":false,"effectStarted":false}})
                } else {
                    json!({"result":{"v":result}})
                }
            }
            Ok(screen::journal::ReplayDecision::IdempotencyConflict { .. }) => {
                json!({"error":{"code":"idempotency_conflict","message":"KV step conflicts with the recorded journal.","effectStarted":false}})
            }
            Ok(screen::journal::ReplayDecision::UnknownOutcome { .. }) => {
                json!({"error":{"code":"unknown_outcome","message":"KV step has an unknown outcome.","effectStarted":true}})
            }
            Ok(screen::journal::ReplayDecision::Execute { .. }) => {
                return Err(ChildError::Protocol);
            }
            Err(err) => {
                json!({"error":{"code":err.code,"reason":err.reason,"message":err.message,"retryable":false,"effectStarted":err.effect_started}})
            }
        };
        let mut reply = reply;
        reply["t"] = json!("reply");
        reply["cellId"] = json!(cell_id);
        reply["callId"] = json!(id);
        send_frame(input, &reply).await?;
        Ok(Flow::Continue)
    }

    /// Universal Code Mode (`goat.call`, `goat.describe`, `goat.task`).
    pub(super) async fn on_goat_call(
        &mut self,
        env: &CellEnv<'_>,
        mut parsed: ParsedGoatCall,
        id: u64,
    ) -> Result<Flow, ChildError> {
        let CellEnv {
            thread,
            cell_id,
            mode,
            code_ctx,
            landed,
            code_limits,
            read_sem,
            ..
        } = *env;
        let CellState {
            input,
            output,
            read_buf,
            write_inflight,
            write_queue,
            read_set,
            per_tool_counts,
            cell_task_count,
            next_step_index,
            notifications_truncated,
            ..
        } = self;
        let input = &mut **input;
        let output = &mut **output;
        let Some(ctx) = code_ctx
            .as_ref()
            .filter(|_| mode == screen::goat_port::CellMode::Code)
        else {
            let api = if parsed.is_describe {
                "goat.describe"
            } else if parsed.is_task {
                "goat.task"
            } else {
                "goat.call"
            };
            let err = missing_code_bridge_error(mode, api);
            send_frame(
                input,
                &json!({"t":"reply","cellId":cell_id,"callId":id,"error":err}),
            )
            .await?;
            return Ok(Flow::Continue);
        };
        if parsed.path.is_empty() {
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"goat.call requires a non-empty tool path.","effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }
        // Canonicalize aliases (e.g. `goat_thread_wait`, `goat_task_create`,
        // `goat_thread_read`) BEFORE all guards, counters, and journal fingerprints.
        let raw_path = parsed.path;
        let canonical_path = ctx
            .port
            .canonical_path(&raw_path)
            .unwrap_or_else(|| raw_path.clone());
        parsed.path = canonical_path;
        if parsed.path == "goat.describe" {
            parsed.is_describe = true;
        }

        // Defense-in-depth host block on blocking `*.wait` / `*_wait` / `mode: "wait"`.
        if parsed.path.ends_with(".wait")
            || raw_path.ends_with("_wait")
            || matches!(parsed.path.as_str(), "thread.wait" | "operation.wait")
            || parsed.args.get("mode").and_then(Value::as_str) == Some("wait")
        {
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"Blocking wait calls are not permitted inside a code cell; use async delegation or return to the turn.","effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }

        // Recursion guard on canonical path (`code.run`, `screen.run`, `surface.call`).
        if matches!(
            parsed.path.as_str(),
            "code.run" | "screen.run" | "surface.call"
        ) {
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":format!("Tool '{}' cannot be called recursively inside a goat_run cell.", parsed.path),"effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }

        // Treat BOTH `task.create` and `thread.start` (plus `goat.task`) as task calls.
        if matches!(parsed.path.as_str(), "task.create" | "thread.start") {
            parsed.is_task = true;
        }
        if parsed.is_task {
            if let Some(obj) = parsed.args.as_object_mut() {
                obj.insert("mode".to_owned(), json!("async"));
            } else {
                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"goat.task requires an object argument.","effectStarted":false}})).await?;
                return Ok(Flow::Continue);
            }
        }

        let is_read = parsed.is_describe || ctx.port.is_read_only(&parsed.path) == Some(true);

        // `goat.parallel` strictly allows read-only tools.
        if parsed.parallel && !is_read {
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"parallel_read_only","message":"goat.parallel only allows read-only tools.","effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }

        // Per-tool cap (16 calls per distinct canonical tool per cell).
        let count = per_tool_counts.entry(parsed.path.clone()).or_insert(0);
        if *count >= goat2_contracts::CODE_PER_TOOL_CALLS_MAX {
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"tool_call_limit","message":"Per-tool call limit reached in this code cell.","effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }
        *count += 1;

        if parsed.is_describe {
            let sem = read_sem.clone();
            let port = ctx.port.clone();
            let path = parsed.path;
            let args = parsed.args;
            let line = parsed.line;
            let parallel = parsed.parallel;
            read_set.spawn(async move {
                let _permit = sem.acquire_owned().await;
                let meta = screen::goat_port::CodeCellCallMeta {
                    step_index: None,
                    fingerprint: None,
                    call_line: line,
                    parallel,
                };
                let outcome = port.call(&path, args.clone(), None, meta).await;
                GoatDone {
                    call_id: id,
                    step_index: None,
                    path,
                    args,
                    key: None,
                    fingerprint: None,
                    line,
                    is_read: true,
                    outcome,
                }
            });
            return Ok(Flow::Continue);
        }

        let step_index = *next_step_index;
        *next_step_index = next_step_index.saturating_add(1);
        match ctx.journal.replay_or_admit(
            thread,
            &ctx.lineage_id,
            step_index,
            &parsed.path,
            &parsed.args,
        ) {
            screen::journal::ReplayDecision::ReplayHit { result, .. } => {
                match prepare_code_tool_reply(result, is_read, code_limits.return_bytes) {
                    PreparedCodeReply::Value(bounded) => {
                        send_frame(
                            input,
                            &json!({
                                "t": "reply",
                                "cellId": cell_id,
                                "callId": id,
                                "result": {"v": bounded}
                            }),
                        )
                        .await?;
                    }
                    PreparedCodeReply::Error { error, .. } => {
                        send_frame(
                            input,
                            &json!({
                                "t": "reply",
                                "cellId": cell_id,
                                "callId": id,
                                "error": error
                            }),
                        )
                        .await?;
                    }
                }
                return Ok(Flow::Continue);
            }
            screen::journal::ReplayDecision::IdempotencyConflict {
                step_index,
                expected_path,
                actual_path,
            } => {
                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"idempotency_conflict","message":format!("Step {step_index} conflicts with recorded journal call (expected {expected_path}, got {actual_path})."),"effectStarted":false}})).await?;
                return Ok(Flow::Continue);
            }
            screen::journal::ReplayDecision::UnknownOutcome { step_index, path } => {
                read_set.abort_all();
                write_queue.clear();
                if let Some(w) = write_inflight.take() {
                    w.handle.abort();
                }
                let _ = send_frame(
                    input,
                    &json!({
                        "t": "abort",
                        "cellId": cell_id,
                        "callId": id,
                        "reason": "unknown_outcome"
                    }),
                )
                .await;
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
                .unwrap_or_else(|| {
                    json!({
                        "t": "result",
                        "cellId": cell_id,
                        "status": "aborted",
                        "console": []
                    })
                });
                if *notifications_truncated {
                    abort_frame["notificationsTruncated"] = json!(true);
                }
                return Ok(Flow::Finish(ChildRunOutput {
                    frame: abort_frame,
                    needs_human: None,
                    unknown_outcome: Some((step_index, path)),
                    poisoned: true,
                }));
            }
            screen::journal::ReplayDecision::Execute { key, fingerprint } => {
                if parsed.is_task {
                    if *cell_task_count >= goat2_contracts::CODE_TASKS_PER_CELL_MAX {
                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"task_limit","message":"Per-cell goat.task limit (4) reached.","effectStarted":false}})).await?;
                        return Ok(Flow::Continue);
                    }
                    let turn_ok = ctx
                        .turn_task_count
                        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                            (cur < goat2_contracts::CODE_TASKS_PER_TURN_MAX).then_some(cur + 1)
                        })
                        .is_ok();
                    if !turn_ok {
                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"task_limit","message":"Per-turn goat.task limit (8) reached.","effectStarted":false}})).await?;
                        return Ok(Flow::Continue);
                    }
                    *cell_task_count += 1;
                }
                if is_read {
                    let sem = read_sem.clone();
                    let port = ctx.port.clone();
                    let path = parsed.path;
                    let args = parsed.args;
                    let line = parsed.line;
                    let parallel = parsed.parallel;
                    let fp_for_meta = fingerprint.clone();
                    read_set.spawn(async move {
                        let _permit = sem.acquire_owned().await;
                        let meta = screen::goat_port::CodeCellCallMeta {
                            step_index: Some(step_index),
                            fingerprint: Some(fp_for_meta),
                            call_line: line,
                            parallel,
                        };
                        let outcome = port
                            .call(&path, args.clone(), Some(key.clone()), meta)
                            .await;
                        GoatDone {
                            call_id: id,
                            step_index: Some(step_index),
                            path,
                            args,
                            key: Some(key),
                            fingerprint: Some(fingerprint),
                            line,
                            is_read: true,
                            outcome,
                        }
                    });
                } else {
                    let pending = PendingWrite {
                        call_id: id,
                        step_index,
                        path: parsed.path,
                        args: parsed.args,
                        key,
                        fingerprint,
                        line: parsed.line,
                        parallel: parsed.parallel,
                    };
                    if write_inflight.is_none() {
                        *write_inflight = Some(spawn_write_task(
                            pending,
                            thread,
                            &ctx.lineage_id,
                            ctx.journal.clone(),
                            ctx.port.clone(),
                            landed.clone(),
                        ));
                    } else {
                        write_queue.push_back(pending);
                    }
                }
            }
        }
        Ok(Flow::Continue)
    }
}
