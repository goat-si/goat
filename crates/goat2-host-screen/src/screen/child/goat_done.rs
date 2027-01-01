//! Completions of spawned `goat.*` reads and writes: journal, reply, or needs-human abort.
use super::*;
use crate::screen;

impl CellState<'_> {
    /// A finished `goat.*` read or write task.
    pub(super) async fn on_goat_done(
        &mut self,
        env: &CellEnv<'_>,
        done: GoatDone,
    ) -> Result<Flow, ChildError> {
        let CellEnv {
            thread,
            cell_id,
            code_ctx,
            landed,
            code_limits,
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
            notifications_truncated,
            ..
        } = self;
        let input = &mut **input;
        let output = &mut **output;
        let ctx = code_ctx
            .as_ref()
            .expect("code_ctx present for goat.* completions");
        match done.outcome {
            screen::goat_port::GoatCallOutcome::Ok { value } => {
                match prepare_code_tool_reply(value, done.is_read, code_limits.return_bytes) {
                    PreparedCodeReply::Value(bounded) => {
                        if let (Some(step), Some(fp), Some(key)) =
                            (done.step_index, done.fingerprint, done.key)
                            && ctx
                                .journal
                                .record_completed(
                                    thread,
                                    &ctx.lineage_id,
                                    step,
                                    &done.path,
                                    fp,
                                    key,
                                    bounded.clone(),
                                )
                                .is_err()
                        {
                            return Err(ChildError::Protocol);
                        }
                        send_frame(
                            input,
                            &json!({
                                "t": "reply",
                                "cellId": cell_id,
                                "callId": done.call_id,
                                "result": {"v": bounded}
                            }),
                        )
                        .await?;
                    }
                    PreparedCodeReply::Error { error, original } => {
                        if let (Some(step), Some(fp), Some(key)) =
                            (done.step_index, done.fingerprint, done.key)
                            && ctx
                                .journal
                                .record_completed(
                                    thread,
                                    &ctx.lineage_id,
                                    step,
                                    &done.path,
                                    fp,
                                    key,
                                    original,
                                )
                                .is_err()
                        {
                            return Err(ChildError::Protocol);
                        }
                        send_frame(
                            input,
                            &json!({
                                "t": "reply",
                                "cellId": cell_id,
                                "callId": done.call_id,
                                "error": error
                            }),
                        )
                        .await?;
                    }
                }
                if !done.is_read
                    && write_inflight.is_none()
                    && let Some(next_write) = write_queue.pop_front()
                {
                    *write_inflight = Some(spawn_write_task(
                        next_write,
                        thread,
                        &ctx.lineage_id,
                        ctx.journal.clone(),
                        ctx.port.clone(),
                        landed.clone(),
                    ));
                }
            }
            screen::goat_port::GoatCallOutcome::Error {
                code,
                reason,
                message,
                retryable,
                effect_started,
            } => {
                if effect_started
                    && let (Some(step), Some(fp), Some(key)) =
                        (done.step_index, done.fingerprint, done.key)
                    && ctx
                        .journal
                        .record_unknown_outcome(thread, &ctx.lineage_id, step, &done.path, fp, key)
                        .is_err()
                {
                    return Err(ChildError::Protocol);
                }
                send_frame(
                    input,
                    &json!({
                        "t": "reply",
                        "cellId": cell_id,
                        "callId": done.call_id,
                        "error": {
                            "code": code,
                            "reason": reason,
                            "message": message,
                            "retryable": retryable,
                            "effectStarted": effect_started,
                            "safety": {"possibleCommit": effect_started}
                        }
                    }),
                )
                .await?;
                if !done.is_read
                    && write_inflight.is_none()
                    && let Some(next_write) = write_queue.pop_front()
                {
                    *write_inflight = Some(spawn_write_task(
                        next_write,
                        thread,
                        &ctx.lineage_id,
                        ctx.journal.clone(),
                        ctx.port.clone(),
                        landed.clone(),
                    ));
                }
            }
            screen::goat_port::GoatCallOutcome::NeedsHuman { handoff, next } => {
                // Triple-guard abort:
                // 1. Immediately cancel all in-flight reads & stop admitting new writes.
                read_set.abort_all();
                write_queue.clear();

                // 2. Immediately send uncatchable `abort` frame to child and wait
                //    briefly (<= 500ms) for its `result` frame.
                let _ = send_frame(
                    input,
                    &json!({
                        "t": "abort",
                        "cellId": cell_id,
                        "callId": done.call_id,
                        "reason": "needs_human"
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

                // 3. If a write was ALREADY in flight when a concurrent read triggered
                //    `NeedsHuman`, NEVER abort it blindly: await it bounded by the
                //    remaining cell wall clock so its outcome is journaled accurately
                //    (completed -> replayable without double execution; effect_started
                //    error / timeout -> marked `unknown_outcome` so resume fails closed).
                if let Some(mut inflight) = write_inflight.take() {
                    let wait_left = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if let Ok(Ok(write_done)) = timeout(wait_left, &mut inflight.handle).await {
                        inflight.mark_settled();
                        match write_done.outcome {
                            screen::goat_port::GoatCallOutcome::Ok { value } => {
                                if ctx
                                    .journal
                                    .record_completed(
                                        thread,
                                        &ctx.lineage_id,
                                        inflight.step_index,
                                        &inflight.path,
                                        inflight.fingerprint.clone(),
                                        inflight.key.clone(),
                                        value,
                                    )
                                    .is_err()
                                {
                                    return Err(ChildError::Protocol);
                                }
                            }
                            screen::goat_port::GoatCallOutcome::Error {
                                effect_started: false,
                                ..
                            }
                            | screen::goat_port::GoatCallOutcome::NeedsHuman { .. } => {
                                landed.lock().unwrap().remove(&inflight.call_id);
                            }
                            screen::goat_port::GoatCallOutcome::Error {
                                effect_started: true,
                                ..
                            } => {
                                if ctx
                                    .journal
                                    .record_unknown_outcome(
                                        thread,
                                        &ctx.lineage_id,
                                        inflight.step_index,
                                        &inflight.path,
                                        inflight.fingerprint.clone(),
                                        inflight.key.clone(),
                                    )
                                    .is_err()
                                {
                                    return Err(ChildError::Protocol);
                                }
                                landed.lock().unwrap().insert(inflight.call_id);
                            }
                        }
                    }
                    // On timeout or JoinError, `inflight` drops with `settled == false`:
                    // `InFlightWrite::drop` aborts the handle, marks `landed`, and
                    // durably records `unknown_outcome` in the SQLite journal.
                }

                let possibly_landed_call_ids: Vec<u64> =
                    landed.lock().unwrap().iter().copied().collect();
                let blocked_step = done.step_index.unwrap_or(0);
                let raw_args_summary =
                    (!goat2_contracts::is_vault_call(Some(&done.path), &done.args))
                        .then(|| screen::journal::canonical_json(&done.args));
                let cell_abort = ctx.journal.abort_summary(
                    thread,
                    &ctx.lineage_id,
                    blocked_step,
                    &done.path,
                    done.line,
                    raw_args_summary.as_deref(),
                    possibly_landed_call_ids,
                    |s| ctx.port.redact_text(s),
                );
                if let (Some(fp), Some(key)) = (done.fingerprint, done.key) {
                    ctx.journal.record_blocked(
                        thread,
                        &ctx.lineage_id,
                        blocked_step,
                        &done.path,
                        fp,
                        key,
                        handoff.handoff_id.clone(),
                        done.line,
                        cell_abort.blocked_call.args_summary.clone(),
                    );
                }
                let completed_steps = ctx.journal.completed_steps_meta(thread, &ctx.lineage_id);
                return Ok(Flow::Finish(ChildRunOutput {
                    frame: abort_frame,
                    needs_human: Some(Box::new(screen::goat_port::CellNeedsHumanAbort {
                        handoff,
                        next,
                        blocked_step,
                        blocked_path: done.path,
                        blocked_line: done.line,
                        blocked_args: done.args,
                        cell_abort,
                        completed_steps,
                    })),
                    unknown_outcome: None,
                    poisoned: true,
                }));
            }
        }
        Ok(Flow::Continue)
    }
}
