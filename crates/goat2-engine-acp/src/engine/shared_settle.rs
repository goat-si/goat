//! Turn settlement: deferred, idle, background-hold and transcript finalization.

use super::*;
use goat2_engine_api::AccountErrorCode;

struct FinalizeOptions {
    generation: Option<u64>,
    mark_closing: bool,
    detach: bool,
    usage_limit: Option<(String, Option<String>)>,
}

impl Shared {
    // ---- turns ---------------------------------------------------------------------------

    /// The prompt of `turn_id` answered (or failed). Settles the turn unless a later prompt took over.
    /// Returns whether the answer was the turn's (it settled the turn, or the turn now waits for
    /// its background work with this answer).
    pub(super) fn settle(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
    ) -> bool {
        self.settle_with_closing(turn_id, prompt_seq, result, false)
    }

    pub(super) fn settle_with_closing(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
        mark_closing: bool,
    ) -> bool {
        self.settle_with_options(turn_id, prompt_seq, result, mark_closing, None)
    }

    pub(super) fn settle_with_options(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
        mark_closing: bool,
        usage_limit: Option<(String, Option<String>)>,
    ) -> bool {
        {
            let mut guard = self.state();
            let state = &mut *guard;
            let Some(turn) = state.turn.as_ref() else {
                return false;
            };
            if turn.turn_id != turn_id || turn.prompt_settled.is_some() {
                return false;
            }
            // A permission, elicitation or question still waits for the person: a prompt's clean
            // end does not settle its steers until the answer is known (a decline cancels them).
            let no_pending_request = state.pending.is_empty();
            // v1 `deferFinalizeForBackgroundWork`: a finished prompt with background tasks or
            // subagents still running keeps the turn open until they end.
            let finished = match &result {
                Ok(response) => {
                    let stop = response
                        .get("stopReason")
                        .and_then(Value::as_str)
                        .unwrap_or("end_turn");
                    stop != "cancelled"
                        && stop != "rate_limit"
                        && unfinished_stop_message(stop).is_none()
                        && !answer_limit::ended_prompt(self.flavor.as_ref(), turn, prompt_seq)
                }
                Err(_) => false,
            };
            // If a steered prompt errored (e.g. concurrent prompt refused while waiting on a
            // permission/question) and an earlier prompt has not yet settled, roll `prompt_seq`
            // back to that earlier prompt so the mismatch branch below cancels only the rejected
            // steer and returns `false` without failing the turn or restarting the process.
            let mut rolled_back = false;
            if result.is_err()
                && let Some(turn) = state.turn.as_mut()
                && turn.prompt_seq == prompt_seq
                && let Some(prior_seq) = turn.max_prior_active_prompt(prompt_seq)
            {
                turn.prompt_seq = prior_seq;
                rolled_back = true;
            }
            if state.active_turn().prompt_seq != prompt_seq {
                let turn = state.active_turn_mut();
                turn.note_prompt_finished(prompt_seq, finished);
                // An earlier steered prompt settled after a newer steer took over:
                // - Clean finish -> settle its untainted steer batch as Completed immediately so a
                //   later Stop cannot cancel it.
                // - Error / cancelled / unfinished stop -> cancel its steer batch immediately so a
                //   later Done on the newer steer can never falsely complete it.
                if finished && !turn.interrupted {
                    // The superseded prompt's reply ends here: close it (FinalAnswer when finished)
                    // before its steer completes, unless text arrived after its answer on the wire.
                    let mut boundary_events = Vec::new();
                    if turn.superseded_prompt_boundary_is_clean(prompt_seq) {
                        turn.projector.close_segments_for_prompt_boundary(
                            &turn.schedule_tool_calls,
                            &mut boundary_events,
                        );
                    }
                    let completed_steers = if no_pending_request {
                        turn.take_clean_steers_for_finished_prompt(prompt_seq)
                    } else {
                        Vec::new()
                    };
                    drop(guard);
                    for event in boundary_events {
                        emit(self, event);
                    }
                    self.steers_completed(turn_id, completed_steers);
                } else if !finished {
                    let cancelled_steers = turn.take_steers_for_failed_prompt(prompt_seq);
                    drop(guard);
                    if !cancelled_steers.is_empty() {
                        let reason = match &result {
                            Err(err) => err.clone(),
                            Ok(response) => {
                                let stop = response
                                    .get("stopReason")
                                    .and_then(Value::as_str)
                                    .unwrap_or("cancelled");
                                unfinished_stop_message(stop)
                                    .unwrap_or("steered prompt was cancelled before finishing")
                                    .to_owned()
                            }
                        };
                        emit(
                            self,
                            EngineEvent::SteerUpdated {
                                turn_id: turn_id.to_owned(),
                                input_ids: cancelled_steers,
                                status: SteerStatus::Cancelled { reason },
                            },
                        );
                    }
                } else {
                    drop(guard);
                }
                if rolled_back {
                    self.rearm_idle_settlement();
                    self.rearm_transcript_settlement();
                }
                return false;
            }
            state
                .active_turn_mut()
                .note_prompt_finished(prompt_seq, finished);
            let turn = state.active_turn();
            if finished && !turn.interrupted {
                let defers = self
                    .init
                    .get()
                    .is_some_and(|init| self.flavor.defers_finalize_for_initialized_agent(init));
                // A watched launch batch can still have workers with no inbox on disk. Keep
                // waiting for those workers without changing how ordinary agy calls settle.
                let watched = self.subagent_idle_watch.is_some()
                    && !self.flavor.account_profile().as_os_str().is_empty();
                let batch = watched && state.subagents.batch_blocks_turn(turn_id);
                // So does a single subagent whose own session the watch can read.
                let solo = watched && state.subagents.bound_child_blocks_turn(turn_id);
                // GOAT 1 #3822: a command the agent handed to a native background task holds the
                // run open after `end_turn` until the task reports, on every flavor; running
                // subagents hold it only where the flavor defers.
                let background_only = !defers
                    && (batch
                        || solo
                        || turn.projector.has_deferred_background_work()
                        || awaits_background_command_report(turn));
                if background_only || (defers && deferred_work(state, turn)) {
                    state.solo_child_hold = solo.then(|| turn_id.to_owned());
                    let turn = state.active_turn_mut();
                    turn.background_only_deferral = background_only;
                    turn.prompt_settled = Some(result);
                    let completed_steers = if turn.permission_decline_without_reply().is_some()
                        || !no_pending_request
                    {
                        Vec::new()
                    } else {
                        turn.take_clean_steers_for_finished_prompt(prompt_seq)
                    };
                    turn.background_hold_armed = background_only && !batch;
                    turn.last_deferred_update = std::time::Instant::now();
                    drop(guard);
                    self.steers_completed(turn_id, completed_steers);
                    if background_only && !batch {
                        self.arm_background_hold(turn_id.to_owned(), prompt_seq);
                    }
                    return true;
                }
            }
        }
        self.finalize_with_options(
            turn_id,
            prompt_seq,
            result,
            FinalizeOptions {
                generation: None,
                mark_closing,
                detach: false,
                usage_limit,
            },
        )
    }

    fn steers_completed(&self, turn_id: &str, input_ids: Vec<InputId>) {
        if !input_ids.is_empty() {
            let event = EngineEvent::SteerUpdated {
                turn_id: turn_id.to_owned(),
                input_ids,
                status: SteerStatus::Completed,
            };
            emit(self, event);
        }
    }

    /// v1 `makeRearmDeferredFinalize` / `makeDeferredFinalizeScheduler` (deferredBackground.ts:
    /// 131-181, 224-233): once a deferred turn's background work has ended, finish it after the
    /// debounce unless another update arrives first.
    pub(super) fn rearm_deferred_finalize(self: &Arc<Self>) {
        let (turn_id, prompt_seq, generation) = {
            let mut guard = self.state();
            let state = &mut *guard;
            let Some(turn) = state.turn.as_ref() else {
                return;
            };
            if turn.prompt_settled.is_none() || turn.interrupted {
                return;
            }
            if deferred_work(state, turn) {
                // Start the command timeout only once the last batch worker has finished.
                if turn.background_only_deferral
                    && !turn.background_hold_armed
                    && !state.subagents.batch_blocks_turn(&turn.turn_id)
                {
                    let turn = state.active_turn_mut();
                    turn.background_hold_armed = true;
                    turn.last_deferred_update = std::time::Instant::now();
                    let (turn_id, prompt_seq) = (turn.turn_id.clone(), turn.prompt_seq);
                    drop(guard);
                    self.arm_background_hold(turn_id, prompt_seq);
                }
                return;
            }
            let turn = state.active_turn_mut();
            turn.finalize_generation += 1;
            (
                turn.turn_id.clone(),
                turn.prompt_seq,
                turn.finalize_generation,
            )
        };
        let shared = Arc::clone(self);
        let debounce = self.deferred_finalize;
        tokio::spawn(async move {
            // The debounce is v1's settling window, not a synchronization: a newer update bumps the
            // generation and this run does nothing.
            if !debounce.is_zero() {
                tokio::time::sleep(debounce).await;
            }
            let result = {
                let state = shared.state();
                match state.turn.as_ref() {
                    Some(turn)
                        if turn.turn_id == turn_id
                            && turn.prompt_seq == prompt_seq
                            && turn.finalize_generation == generation
                            && !turn.interrupted
                            && !deferred_work(&state, turn) =>
                    {
                        turn.prompt_settled.clone()
                    }
                    _ => None,
                }
            };
            if let Some(result) = result {
                shared.finalize_deferred(&turn_id, prompt_seq, generation, result);
            }
        });
    }

    /// v1 Antigravity `postSettleCommandHold` (`AntigravityAdapterV2.ts:266-271`,
    /// `deferredBackground.ts:183-220`): a finished prompt held only for native background
    /// commands ends after [Self::background_command_hold] without any update, as done, with a
    /// notice, when agy never reports the command's end.
    pub(super) fn arm_background_hold(self: &Arc<Self>, turn_id: String, prompt_seq: u64) {
        let shared = Arc::clone(self);
        let hold = self.background_command_hold;
        // Each look also measures the records of the run's running subagents (outliving.rs).
        let look_every = (hold / 4).max(Duration::from_millis(50));
        tokio::spawn(async move {
            loop {
                let Some(lengths) = shared.measure_held_run_children(&turn_id, prompt_seq).await
                else {
                    return;
                };
                let wait = {
                    let mut guard = shared.state();
                    let state = &mut *guard;
                    let Some(turn) = state.turn.as_mut() else {
                        return;
                    };
                    if turn.turn_id != turn_id
                        || turn.prompt_seq != prompt_seq
                        || turn.prompt_settled.is_none()
                        || turn.interrupted
                    {
                        return;
                    }
                    if !deferred_work(state, state.active_turn()) {
                        // Ended normally; the deferred finalize owns it. A later hold re-arms.
                        state.active_turn_mut().background_hold_armed = false;
                        return;
                    }
                    // Applied only to the same held run (checked above) and to children it still
                    // has running: a measure taken while the run ended or a child finished is dropped.
                    let children_progressed = state
                        .subagents
                        .note_child_record_lengths(&turn_id, &lengths);
                    let waits_for_child = state.subagents.blocks_turn(&turn_id)
                        && !awaits_background_command_report(state.active_turn());
                    let turn = state.active_turn_mut();
                    if children_progressed {
                        turn.last_deferred_update = std::time::Instant::now();
                    }
                    let left = hold.saturating_sub(turn.last_deferred_update.elapsed());
                    if left.is_zero() {
                        // Nothing will report these commands any more: end the run with them.
                        let mut out = Vec::new();
                        turn.projector.notice(
                            format!(
                                "No update for {} min while waiting for a {} to report; the turn ended without its result.",
                                hold.as_secs().div_ceil(60),
                                if waits_for_child { "subagent" } else { "background command" }
                            ),
                            true,
                            &mut out,
                        );
                        for task in std::mem::take(&mut turn.background_command_tasks) {
                            turn.projector.background_task(
                                &task,
                                BackgroundStatus::Completed,
                                None,
                                &mut out,
                            );
                        }
                        turn.unnamed_background_command_tasks.clear();
                        turn.projector.end_background_tasks(&mut out);
                        let result = turn.prompt_settled.clone();
                        drop(guard);
                        for event in out {
                            emit(&shared, event);
                        }
                        if let Some(result) = result {
                            shared.finalize(&turn_id, prompt_seq, result);
                        }
                        return;
                    }
                    left.min(look_every)
                };
                tokio::time::sleep(wait).await;
            }
        });
    }

    /// Arm (or cancel) the idle turn-settlement watchdog when the flavor opts into
    /// [AcpFlavor::idle_turn_settlement]. Every active update resets the timer so streaming never
    /// triggers it; when `idle_settlement_plan` returns a plan, the turn either settles cleanly as
    /// `Done` (Tier 1: native turn-holding `schedule` call) or fails with an explicit warning
    /// notice (Tier 2: long silence timeout), and the wedged agent process is recycled so queued
    /// follow-ups run on a fresh resumed session.
    pub(super) fn rearm_idle_settlement(self: &Arc<Self>) {
        self.rearm_idle_settlement_for(None);
    }

    pub(super) fn rearm_idle_settlement_for(self: &Arc<Self>, expected: Option<&str>) {
        if self.idle_turn_settlement.is_none() {
            return;
        }
        let armed = {
            let mut guard = self.state();
            let state = &mut *guard;
            let Some(turn) = state.turn.as_ref() else {
                return;
            };
            if expected.is_some_and(|id| {
                id != turn.turn_id || turn.interrupted || turn.prompt_settled.is_some()
            }) {
                return;
            }
            let plan = idle_settlement_plan(self.idle_turn_settlement, state, turn);
            let turn = state.active_turn_mut();
            if let Some(prev) = turn.idle_timer.take() {
                prev.abort();
            }
            turn.idle_generation += 1;
            plan.map(|plan| {
                (
                    turn.turn_id.clone(),
                    turn.prompt_seq,
                    turn.idle_generation,
                    plan,
                )
            })
        };
        let Some((turn_id, prompt_seq, generation, plan)) = armed else {
            return;
        };
        let shared = Arc::clone(self);
        let task_turn_id = turn_id.clone();
        let handle = tokio::spawn(async move {
            if !plan.delay.is_zero() {
                tokio::time::sleep(plan.delay).await;
            }
            if plan.outcome == IdleOutcome::Done {
                shared
                    .capture_transcript_usage_before_settle(&task_turn_id, prompt_seq)
                    .await;
            }
            shared.finalize_idle(&task_turn_id, prompt_seq, generation, plan.outcome);
        });
        let mut state = self.state();
        if let Some(turn) = state.turn.as_mut()
            && turn.turn_id == turn_id
            && turn.prompt_seq == prompt_seq
            && turn.idle_generation == generation
        {
            turn.idle_timer = Some(handle.abort_handle());
        } else {
            handle.abort();
        }
    }

    /// Atomically verify that the idle watchdog generation is still current and the settlement
    /// plan still matches, then finish the turn, emit all turn events BEFORE cancelling/killing
    /// the agent process, and mark `closing` before `TurnFinished` so the host recycles the
    /// session cleanly on the next turn.
    pub(super) fn finalize_idle(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        generation: u64,
        expected_outcome: IdleOutcome,
    ) -> bool {
        let mut out = Vec::new();
        let mut limit = None;
        let terminate_reason;
        let settled_tx = {
            let mut guard = self.state();
            let state = &mut *guard;
            let plan = state.turn.as_ref().and_then(|turn| {
                (turn.turn_id == turn_id
                    && turn.prompt_seq == prompt_seq
                    && turn.idle_generation == generation)
                    .then(|| idle_settlement_plan(self.idle_turn_settlement, state, turn))
                    .flatten()
            });
            let Some(plan) = plan else {
                return false;
            };
            if plan.outcome != expected_outcome {
                return false;
            }
            // Mark closing before emitting TurnFinished so the host drops this wedged process
            // instead of racing a queued EngineEvent::Exited on the next turn.
            self.closing.store(true, Ordering::SeqCst);
            let turn = state.turn.as_mut().expect("turn");
            let (outcome, item_status, turn_succeeded) = match plan.outcome {
                IdleOutcome::Done => {
                    terminate_reason =
                        "recycled ACP session after idle schedule turn completion".to_owned();
                    let (outcome, item_status, found) =
                        answer_limit::done_outcome(self.flavor.as_ref(), turn);
                    limit = found;
                    let turn_succeeded = matches!(outcome, TurnOutcome::Done);
                    (outcome, item_status, turn_succeeded)
                }
                IdleOutcome::SilenceTimeout(delay) => {
                    let reason = silence_timeout_message(self.flavor.driver(), delay);
                    turn.projector.notice(reason.clone(), true, &mut out);
                    terminate_reason = reason.clone();
                    (
                        TurnOutcome::Failed { reason },
                        TurnItemStatus::Failed,
                        false,
                    )
                }
            };
            if turn_succeeded {
                state.settle_held(&mut out);
            }
            let turn = state.turn.as_mut().expect("turn");
            state.subagents.release_held_tools(&mut turn.projector);
            turn.projector.finish(item_status, &mut out);
            state.subagents.turn_settled(
                self.flavor.as_ref(),
                turn_id,
                turn_succeeded,
                false,
                &mut out,
            );
            let turn = state.active_turn_mut();
            turn.abort_prompts();
            state.emit_turn_token_usage(turn_id, None, &mut out);
            let turn = state.turn.as_mut().expect("turn");
            if turn_succeeded {
                turn.note_prompt_finished(prompt_seq, true);
            }
            emit_remaining_steers(turn_id, turn, &outcome, !state.pending.is_empty(), &mut out);
            let ordinal = turn.projector.next_ordinal();
            let settled_tx = state.turn.take().expect("turn").settled_tx.clone();
            state.ordinal = ordinal;
            self.cancel_pending(state, &mut out, false);
            answer_limit::report(turn_id, limit, Some(AccountErrorCode::UsageLimit), &mut out);
            out.push(EngineEvent::TurnFinished {
                turn_id: turn_id.to_owned(),
                outcome,
            });
            settled_tx
        };
        // Emit all turn events (notice, completed/failed items, TurnFinished) before signaling
        // settled_tx or cancelling/killing the child so a fast process exit can never emit
        // EngineEvent::Exited first.
        for event in out {
            emit(self, event);
        }
        let _ = settled_tx.send(true);
        let mut cancel = CancelNotification::new(self.session_id());
        if let Some(meta) = meta_of(self.flavor.cancel_meta()) {
            cancel = cancel.meta(meta);
        }
        let _ = self.notify("session/cancel", json_or_null(&cancel));
        self.terminate(terminate_reason);
        true
    }

    /// Arm (or cancel) the transcript fast-`DONE` settlement watchdog when the flavor opts into
    /// [AcpFlavor::transcript_settlement] and the session has an inspectable transcript.
    ///
    /// After assistant output goes quiet for `settle_delay` (`3s`), polls the session transcript
    /// off the async runtime (and fallback polls every `poll_interval` (`10s`) up to `ceiling`
    /// (`30s`)). Never settles while any foreground tool, native `schedule` call, pending request,
    /// subagent, deferred work, tracked background command task, open reasoning, or unfinished
    /// markdown is active.
    pub(super) fn rearm_transcript_settlement(self: &Arc<Self>) {
        self.rearm_transcript_settlement_for(None);
    }

    pub(super) fn rearm_transcript_settlement_for(self: &Arc<Self>, expected: Option<&str>) {
        if self.transcript_settlement.is_none() {
            return;
        }
        let armed = {
            let mut guard = self.state();
            let state = &mut *guard;
            let Some(turn) = state.turn.as_ref() else {
                return;
            };
            if expected.is_some_and(|id| {
                id != turn.turn_id || turn.interrupted || turn.prompt_settled.is_some()
            }) {
                return;
            }
            let policy = can_fast_settle_from_transcript(self.transcript_settlement, state, turn);
            let turn = state.active_turn_mut();
            if let Some(prev) = turn.transcript_timer.take() {
                prev.abort();
            }
            turn.transcript_generation += 1;
            policy.map(|policy| {
                (
                    turn.turn_id.clone(),
                    turn.prompt_seq,
                    turn.transcript_generation,
                    policy,
                )
            })
        };
        let Some((turn_id, prompt_seq, generation, policy)) = armed else {
            return;
        };
        let shared = Arc::clone(self);
        let task_turn_id = turn_id.clone();
        let session_id = self.session_id();
        let handle = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + policy.ceiling;
            let first_wait = policy.settle_delay.min(policy.ceiling);
            if !first_wait.is_zero() {
                tokio::time::sleep(first_wait).await;
            }
            loop {
                let baseline = {
                    let state = shared.state();
                    state.turn.as_ref().and_then(|turn| {
                        (turn.turn_id == task_turn_id
                            && turn.prompt_seq == prompt_seq
                            && turn.transcript_generation == generation)
                            .then(|| {
                                can_fast_settle_from_transcript(
                                    shared.transcript_settlement,
                                    &state,
                                    turn,
                                )
                                .and(turn.transcript_baseline)
                            })
                            .flatten()
                    })
                };
                let Some(baseline) = baseline else {
                    return;
                };
                let flavor = Arc::clone(&shared.flavor);
                let sid = session_id.clone();
                let inspected = tokio::task::spawn_blocking(move || {
                    flavor.inspect_session_transcript(&sid, baseline)
                })
                .await
                .ok()
                .flatten();
                if let Some(info) = inspected
                    && info.turn_done
                {
                    let usage = info.has_turn_usage.then_some(info.usage).flatten();
                    shared.finalize_transcript_done(&task_turn_id, prompt_seq, generation, usage);
                    return;
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return;
                }
                let remaining = deadline.saturating_duration_since(now);
                let step = if policy.poll_interval.is_zero() {
                    remaining
                } else {
                    policy.poll_interval.min(remaining)
                };
                if step.is_zero() {
                    return;
                }
                tokio::time::sleep(step).await;
            }
        });
        let mut state = self.state();
        if let Some(turn) = state.turn.as_mut()
            && turn.turn_id == turn_id
            && turn.prompt_seq == prompt_seq
            && turn.transcript_generation == generation
        {
            turn.transcript_timer = Some(handle.abort_handle());
        } else {
            handle.abort();
        }
    }

    /// Atomically verify that the transcript watchdog generation is still current and all
    /// in-flight safety guards still hold, then emit `TokenUsage` (if available) + all turn
    /// completion events BEFORE cancelling/recycling the still-open ACP session.
    pub(super) fn finalize_transcript_done(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        generation: u64,
        usage: Option<ThreadTokenUsageSnapshot>,
    ) -> bool {
        let mut out = Vec::new();
        let settled_tx = {
            let mut guard = self.state();
            let state = &mut *guard;
            let ready = state.turn.as_ref().is_some_and(|turn| {
                turn.turn_id == turn_id
                    && turn.prompt_seq == prompt_seq
                    && turn.transcript_generation == generation
                    && can_fast_settle_from_transcript(self.transcript_settlement, state, turn)
                        .is_some()
            });
            if !ready {
                return false;
            }
            // Mark closing before emitting TurnFinished so the host recycles this wedged process
            // cleanly on the next turn without racing EngineEvent::Exited.
            self.closing.store(true, Ordering::SeqCst);
            let turn = state.turn.as_mut().expect("turn");
            let (outcome, item_status, limit) =
                answer_limit::done_outcome(self.flavor.as_ref(), turn);
            let turn_succeeded = matches!(outcome, TurnOutcome::Done);
            if turn_succeeded {
                state.settle_held(&mut out);
            }
            let turn = state.turn.as_mut().expect("turn");
            state.subagents.release_held_tools(&mut turn.projector);
            turn.projector.finish(item_status, &mut out);
            state.subagents.turn_settled(
                self.flavor.as_ref(),
                turn_id,
                turn_succeeded,
                false,
                &mut out,
            );
            let turn = state.active_turn_mut();
            turn.abort_prompts();
            state.emit_turn_token_usage(turn_id, usage, &mut out);
            let turn = state.turn.as_mut().expect("turn");
            if turn_succeeded {
                turn.note_prompt_finished(prompt_seq, true);
            }
            emit_remaining_steers(turn_id, turn, &outcome, !state.pending.is_empty(), &mut out);
            let ordinal = turn.projector.next_ordinal();
            let settled_tx = state.turn.take().expect("turn").settled_tx.clone();
            state.ordinal = ordinal;
            self.cancel_pending(state, &mut out, false);
            answer_limit::report(turn_id, limit, Some(AccountErrorCode::UsageLimit), &mut out);
            out.push(EngineEvent::TurnFinished {
                turn_id: turn_id.to_owned(),
                outcome,
            });
            settled_tx
        };
        // Emit all turn events (items, TokenUsage, TurnFinished) before signaling settled_tx or
        // cancelling/killing the child so EngineEvent::Exited can never overtake turn completion.
        for event in out {
            emit(self, event);
        }
        let _ = settled_tx.send(true);
        let mut cancel = CancelNotification::new(self.session_id());
        if let Some(meta) = meta_of(self.flavor.cancel_meta()) {
            cancel = cancel.meta(meta);
        }
        let _ = self.notify("session/cancel", json_or_null(&cancel));
        self.terminate("recycled ACP session after transcript DONE settlement".into());
        true
    }

    /// Read session transcript token usage off the async runtime before normal turn settlement so
    /// `finalize` / `finalize_idle` can emit `EngineEvent::TokenUsage` once without blocking the
    /// Tokio worker.
    pub(super) async fn capture_transcript_usage_before_settle(
        &self,
        turn_id: &str,
        prompt_seq: u64,
    ) {
        let baseline = {
            let state = self.state();
            state.turn.as_ref().and_then(|turn| {
                (turn.turn_id == turn_id
                    && turn.prompt_seq == prompt_seq
                    && !turn.token_usage_emitted
                    && turn.pending_token_usage.is_none())
                .then_some(turn.transcript_baseline)
                .flatten()
            })
        };
        let Some(baseline) = baseline else {
            return;
        };
        let flavor = Arc::clone(&self.flavor);
        let session_id = self.session_id();
        let usage = tokio::task::spawn_blocking(move || {
            flavor
                .inspect_session_transcript(&session_id, baseline)
                .filter(|info| info.has_turn_usage)
                .and_then(|info| info.usage)
        })
        .await
        .ok()
        .flatten();
        if let Some(usage) = usage {
            let mut state = self.state();
            if let Some(turn) = state.turn.as_mut()
                && turn.turn_id == turn_id
                && turn.prompt_seq == prompt_seq
                && !turn.token_usage_emitted
            {
                turn.pending_token_usage = Some(usage);
            }
        }
    }

    /// End the turn with its prompt's answer. Returns whether it ended the turn.
    pub(super) fn finalize_deferred(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        generation: u64,
        result: Result<Value, String>,
    ) -> bool {
        self.finalize_checked(turn_id, prompt_seq, Some(generation), result, false, false)
    }

    pub(super) fn finalize(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
    ) -> bool {
        self.finalize_checked(turn_id, prompt_seq, None, result, false, false)
    }

    pub(super) fn finalize_with_closing(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
        mark_closing: bool,
    ) -> bool {
        self.finalize_checked(turn_id, prompt_seq, None, result, mark_closing, false)
    }

    pub(super) fn finalize_checked(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        generation: Option<u64>,
        result: Result<Value, String>,
        mark_closing: bool,
        detach: bool,
    ) -> bool {
        self.finalize_with_options(
            turn_id,
            prompt_seq,
            result,
            FinalizeOptions {
                generation,
                mark_closing,
                detach,
                usage_limit: None,
            },
        )
    }

    fn finalize_with_options(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
        options: FinalizeOptions,
    ) -> bool {
        let FinalizeOptions {
            generation,
            mark_closing,
            detach,
            mut usage_limit,
        } = options;
        let mut out = Vec::new();
        let mut restart = false;
        let settled_tx = {
            let mut guard = self.state();
            let state = &mut *guard;
            if let Some(generation) = generation
                && state.turn.as_ref().is_none_or(|turn| {
                    turn.finalize_generation != generation
                        || turn.interrupted
                        || deferred_work(state, turn)
                })
            {
                return false;
            }
            let nothing_pending = state.pending.is_empty();
            let children_running = detach && state.subagents.blocks_turn(turn_id);
            let Some(turn) = state.turn.as_mut() else {
                return false;
            };
            if turn.turn_id != turn_id || turn.prompt_seq != prompt_seq {
                return false;
            }
            if detach {
                if !outliving::detachable(turn, nothing_pending, children_running) {
                    return false;
                }
                turn.projector.notice(
                    outliving::DETACHED_COMMAND_NOTICE.to_owned(),
                    false,
                    &mut out,
                );
            }
            let interrupted = turn.interrupted;
            if let Ok(response) = &result
                && let Some(usage_val) = response.get("usage")
                && let Some(parsed) = prompt_usage::parse_acp_usage(usage_val, self.flavor.driver())
            {
                let existing = turn.pending_token_usage.take();
                turn.pending_token_usage = Some(prompt_usage::merge_prompt_usage(existing, parsed));
            }
            let (outcome, tool_status) = match &result {
                Ok(response) => {
                    let stop = response
                        .get("stopReason")
                        .and_then(Value::as_str)
                        .unwrap_or("end_turn");
                    if interrupted || stop == "cancelled" {
                        (TurnOutcome::Interrupted, TurnItemStatus::Interrupted)
                    } else if stop == "rate_limit" {
                        let (message, reset_at) = usage_limit.take().unwrap_or_else(|| {
                            crate::usage_limit::resolve_rate_limit_stop(
                                self.flavor.as_ref(),
                                response,
                                &self.extra_secrets,
                            )
                        });
                        usage_limit = Some((message.clone(), reset_at));
                        (
                            TurnOutcome::Failed { reason: message },
                            TurnItemStatus::Failed,
                        )
                    } else if let Some(message) = unfinished_stop_message(stop) {
                        let message = message.to_owned();
                        if goat2_engine_api::is_policy_refusal(stop) {
                            let failure = goat2_engine_api::policy_refusal_failure(message.clone());
                            turn.projector.failure(failure, &mut out);
                        } else {
                            turn.projector.notice(message.clone(), true, &mut out);
                        }
                        (
                            TurnOutcome::Failed { reason: message },
                            TurnItemStatus::Failed,
                        )
                    } else {
                        let (outcome, status, limit) =
                            answer_limit::done_outcome(self.flavor.as_ref(), turn);
                        usage_limit = limit;
                        (outcome, status)
                    }
                }
                Err(_) if interrupted => (TurnOutcome::Interrupted, TurnItemStatus::Interrupted),
                Err(reason) => (
                    TurnOutcome::Failed {
                        reason: reason.clone(),
                    },
                    TurnItemStatus::Failed,
                ),
            };
            let preserve_runtime = turn.preserve_runtime;
            // A turn that failed may be one the process ended in: its next one can still ask.
            if !matches!(outcome, TurnOutcome::Failed { .. }) {
                state.settle_held(&mut out);
            }
            let turn = state.turn.as_mut().expect("turn");
            state.subagents.release_held_tools(&mut turn.projector);
            turn.projector.finish(tool_status, &mut out);
            state.subagents.turn_settled(
                self.flavor.as_ref(),
                turn_id,
                matches!(outcome, TurnOutcome::Done),
                preserve_runtime,
                &mut out,
            );
            let turn = state.active_turn_mut();
            turn.abort_prompts();
            state.emit_turn_token_usage(turn_id, None, &mut out);
            let turn = state.turn.as_mut().expect("turn");
            emit_remaining_steers(turn_id, turn, &outcome, !state.pending.is_empty(), &mut out);
            let ordinal = turn.projector.next_ordinal();
            // A stopped run keeps its old stop behavior; one that finished leaves the commands it
            // started running (outliving.rs).
            if !matches!(outcome, TurnOutcome::Interrupted)
                && let Some(turn) = state.turn.as_ref()
            {
                outliving::keep_outliving(
                    &mut state.outliving_commands,
                    turn,
                    detach,
                    self.background_command_hold,
                );
            }
            let settled_tx = state.turn.take().expect("turn").settled_tx.clone();
            state.ordinal = ordinal;
            let failed = matches!(outcome, TurnOutcome::Failed { .. });
            self.cancel_pending(state, &mut out, failed);
            if mark_closing {
                self.closing.store(true, Ordering::SeqCst);
            }
            if interrupted && self.flavor.restart_after_interrupt() && !preserve_runtime {
                restart = true;
                self.closing.store(true, Ordering::SeqCst);
            }
            if !interrupted && matches!(outcome, TurnOutcome::Failed { .. }) {
                let code = answer_limit::account_code(&result);
                answer_limit::report(turn_id, usage_limit, code, &mut out);
            }
            out.push(EngineEvent::TurnFinished {
                turn_id: turn_id.to_owned(),
                outcome,
            });
            settled_tx
        };
        for event in out {
            emit(self, event);
        }
        let _ = settled_tx.send(true);
        if restart {
            // v1 `restartRuntimeAfterInterrupt`: the next turn starts a fresh process.
            let shared = Arc::clone(self);
            tokio::spawn(async move {
                shared.force_stop("restart after interrupt".into()).await;
            });
        }
        true
    }
}

pub(super) use super::turn::emit_remaining_steers;
