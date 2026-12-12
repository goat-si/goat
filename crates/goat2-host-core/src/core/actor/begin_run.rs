//! Actor methods: Beginning a run: building and sending the turn.

use super::*;

#[path = "begin_run_helpers.rs"]
mod helpers;

use helpers::TurnRecall;

impl Actor {
    #[inline(never)]
    pub(super) fn begin_run(
        &mut self,
        permit: RunPermit,
        engine_ref: Option<goat2_contracts::EngineRef>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(self.begin_run_inner(permit, engine_ref))
    }

    pub(super) async fn begin_run_inner(
        &mut self,
        permit: RunPermit,
        engine_ref: Option<goat2_contracts::EngineRef>,
    ) {
        if self.host.new_run_pressure_held() {
            self.requeue_overflow(permit);
            return;
        }
        // The engine started: an earlier restore failure no longer explains anything.
        self.restore_failure = None;
        let Some(card) = self.host.inner.store.card(&self.id) else {
            self.phase = Phase::Idle;
            return;
        };
        if let Some(reason) = unsupported_plan_reason_now(&self.host, &card) {
            self.fail_before_send(permit, &reason).await;
            return;
        }
        // Again here: a start that passed the fence before the bot's tools narrowed must not run
        // once its engine is ready (review R1 P1; GOAT 1 checks again before each send,
        // channelSessionProfileFence.ts:115-137).
        if let Some(reason) = crate::bot::tools::refusal(&self.host, &card) {
            self.fail_before_send(permit, &reason).await;
            return;
        }
        // Bot model policy: this reply's model (the thread's, a one-reply override or an approved
        // backup), checked right before the send; nothing is sent when it cannot run.
        let turn_model_result = self.turn_model(&card).await;
        if self.host.new_run_pressure_held() {
            self.requeue_overflow(permit);
            return;
        }
        let turn_model = match turn_model_result {
            Ok(plan) => plan,
            Err((reason, unavailable)) => {
                self.fail_before_send_with(permit, &reason, unavailable)
                    .await;
                return;
            }
        };
        let mut batch = self.batch_from(&self.pending());
        // A queued start's pick is consumed by this start, whatever happens to it.
        let selected = self.start_only.is_some();
        // A continuation never shares a batch: start_continuation takes it alone, and inside a
        // larger batch it would go out with start_turn as a prompt. First: it runs alone;
        // later: the batch stops before it.
        if let Some(at) = batch
            .iter()
            .position(|q| self.continuations.iter().any(|(id, _)| *id == q.input_id))
        {
            batch.truncate(at.max(1));
        }
        if batch.is_empty() || (self.held && !selected) {
            self.start_only.take();
            self.phase = Phase::Idle;
            return;
        }
        // A continuation the engine offered runs alone, through start_continuation; it is
        // consumed by this start whatever the engine answers.
        let continuation = match batch.as_slice() {
            [only] => self
                .continuations
                .iter()
                .find(|(id, _)| *id == only.input_id)
                .map(|(_, key)| key.clone()),
            _ => None,
        };
        // Never write `run.started` or start an engine while a `revert_checkpoint` restore is
        // mutating this folder (R2 P1-1): wait with no timeout budget until the restore finishes.
        let checkpoint_cwd = crate::worktree::wiring::resolve_thread_cwd(&card).await;
        if let Ok(cwd) = &checkpoint_cwd {
            self.host
                .inner
                .forge
                .checkpoints()
                .wait_while_restoring(cwd)
                .await;
        }
        let run_id = RunId::new(new_id("run"));
        let input_ids: Vec<InputId> = batch.iter().map(|q| q.input_id.clone()).collect();
        // Who wrote these inputs, from the durable queue: the doorbell rings a run's end only for a person's.
        self.host.note_run_inputs(&batch);
        let is_background_wake = self.classify_background_wake_batch(&batch).await;
        if self.host.new_run_pressure_held() {
            self.requeue_overflow(permit);
            return;
        }
        self.start_only.take();
        if self.settle_after.as_ref().is_some_and(|s| s.run_done) {
            let continuations: Vec<InputId> =
                self.continuations.iter().map(|(i, _)| i.clone()).collect();
            if !batch
                .iter()
                .all(|q| crate::thread_actions::rules::is_automatic(q, &continuations))
            {
                self.settle_after = None;
            }
        }
        if continuation.is_some() {
            self.continuations
                .retain(|(id, _)| *id != batch[0].input_id);
        }
        self.host.runtime_update(&self.id, |rt| {
            rt.latest_run_background_wake = is_background_wake;
        });
        // The run before this one by the durable log, read before this run's run.started: only its
        // own checkpoint may be this run's start (lane P3-D, final review r5).
        let previous_run = match self.host.inner.store.latest_run_started(&self.id) {
            Ok(Some(previous)) => crate::checkpoint::PreviousRun::Run(previous),
            Ok(None) => crate::checkpoint::PreviousRun::None,
            Err(err) => {
                tracing::warn!(thread = %self.id, %err, "could not read the previous run for its checkpoint");
                crate::checkpoint::PreviousRun::Unreadable
            }
        };
        // Send boundary: on disk before anything reaches the engine.
        // A failed write fences the thread (inside the fence like every actor write).
        let mut start_events = self.withdraw_usage_limit_events("a new run started");
        start_events.push(LogEvent::RunStarted(RunStarted {
            run_id: run_id.clone(),
            input_ids: input_ids.clone(),
            generation: self.host.inner.opts.host_generation,
            engine_ref,
        }));
        let carry = self.carry_cua_answers(&run_id, &input_ids);
        start_events.extend(carry.with_start);
        if self.write_durable(start_events).is_err() {
            self.phase = Phase::Idle;
            return;
        }
        self.carry_always_allows(&run_id, &carry.always_allows);
        if selected && let Some(reply) = self.start_reply.take() {
            let _ = reply.send(Ok(Some(run_id.clone())));
        }
        let Some((session, driver)) = self
            .session
            .as_ref()
            .map(|s| (s.session.clone(), s.driver.clone()))
        else {
            self.phase = Phase::Idle;
            return;
        };
        // Stop is watched from here on: the pre-run checkpoint below can take seconds on a large
        // repository (the previous run's seal, the undo refs, the baseline capture), and a Stop
        // that finds no pending start waits behind it in this actor's mailbox. Registered now, a
        // Stop marks this start cancelled at once, the checkpoint wait ends, and the start ends as
        // stopped before it reaches the engine (carried over at the second registration below).
        let (stopped_before_publish, checkpoint_stop_notify, checkpoint_stop_cause) =
            self.host.set_start_hold_pending(
                &self.id,
                self.pgen,
                Some(&run_id),
                Some(Arc::clone(&session)),
            );
        // The registration holds the engine session in the host's runtime: if this start is
        // dropped before it clears it below (the host shutting down drops the actor mid-start),
        // the guard clears it, so the session cannot keep the host alive.
        let mut start_watch = helpers::StartWatchGuard::new(&self.host, &self.id, &run_id);
        // The folder before the run, when its checkpoint is missing (lane P3-D, v1
        // RunExecutionBaseline.ts): bounded by v1's 5 s budget, never fails the run. It runs on its
        // own task, after any checkpoint an earlier stopped start left running, so checkpoints of
        // one thread stay in order. A Stop ends only this start's wait: the checkpoint still
        // finishes (the revert Undo is invalidated and the undo refs archived, as for any run that
        // was written as started), and no run of this start reaches the engine.
        match &checkpoint_cwd {
            Ok(cwd) => {
                let earlier = self.abandoned_checkpoint.take();
                let mut checkpoint = self.host.inner.forge.checkpoints().spawn_before_run(
                    &self.id,
                    cwd,
                    &run_id,
                    previous_run,
                    earlier,
                );
                if !helpers::run_unless_stopped(
                    &stopped_before_publish,
                    &checkpoint_stop_notify,
                    checkpoint.finished(),
                )
                .await
                {
                    // The run stays active until its start is marked in the folder: a revert
                    // (refused while a run is active) or another thread's restore can only begin
                    // after the mark, and then waits for this checkpoint to end, so the checkpoint
                    // never takes away a newer revert's Undo. Only a restore already running holds
                    // the mark back.
                    checkpoint.marked().await;
                    self.abandoned_checkpoint = Some(checkpoint);
                    tracing::info!(thread = %self.id, run = %run_id, "stopped during the pre-run checkpoint; the checkpoint finishes on its own");
                }
            }
            Err(err) => {
                tracing::warn!(
                    thread = %self.id,
                    %err,
                    "skipping pre-run checkpoint because thread worktree is missing or unreadable"
                );
            }
        }
        let (turn_selection, fallback_reason) = match turn_model {
            Some((selection, reason)) => (selection, reason),
            None => (card.engine.model_selection.clone(), None),
        };
        let settings = TurnSettings {
            run_id: Some(run_id.clone()),
            model_selection: turn_selection,
            runtime_mode: card.engine.runtime_mode.clone(),
            interaction_mode: if self.host.is_thread_in_plan_mode(&self.id) {
                goat2_contracts::ProviderInteractionMode::Plan
            } else {
                goat2_contracts::ProviderInteractionMode::Default
            },
        };
        // Native compaction has no prompt payload. Keep a pending bot/worker brief for
        // the next regular turn instead of turning the command into ordinary model text.
        let native_compact = is_native_compaction(&driver, &batch, continuation.is_some());
        // A completed run proves the engine accepted this fork's context before this start.
        // Other outcomes may be declines, so retain the log check for those cases.
        let portable = self.portable_fork_payload(&card).await;
        let host = &self.host;
        let mut inputs = engine_inputs(
            &host.inner.store,
            card.side_chat_of.as_ref(),
            &batch,
            |parent| live_answers(host, parent),
        )
        .await;
        classify_engine_inputs(&driver, &batch, &mut inputs);
        let cwd = crate::worktree::wiring::engine_in_workspace(&card).cwd;
        self.apply_turn_skills_and_sender(&cwd, &batch, &mut inputs)
            .await;
        if let Ok(Some(input)) = &portable {
            inputs.insert(0, input.clone());
        }
        // Capture the raw user query before any handoff/brief wrapping so bot BM25 note recall
        // always matches the person's actual message rather than wrapped context.
        let raw_user_query = batch.first().map(|q| q.text.clone());
        // G16 H2: deliver a pending provider-switch context handoff on the first run on the new
        // provider instance (v1 ContextHandoffDelivery / ProviderTurnDeliverySession). Deferred on
        // bare `/compact` so the slash command reaches the engine unchanged and the handoff waits
        // for the next regular turn.
        let handoff_eligible = continuation.is_none()
            && portable.is_ok()
            && !native_compact
            && !crate::core::handoff::is_deferred_slash_command(&batch);
        let (handoff_completed, bot_handoff_ctx, fallback_handoff_prompt) = self
            .prepare_turn_handoff(handoff_eligible, &card, &run_id, &input_ids, &mut inputs)
            .await;
        // P0-01.8: the memory policy this turn's memory (the bot brief's notes, the recalled
        // block) is gathered under; checked again right before the send.
        let turn_memory_generation = self
            .host
            .inner
            .secrets
            .memory()
            .policy_generation_for(&self.id);
        let turn_memory_ceiling = self.host.inner.secrets.memory().thread_ceiling(&self.id);
        let personal_memory_allowed =
            crate::bot::capabilities::personal_memory_access(&self.host, &self.id);
        let mut brief = (!native_compact)
            .then(|| self.brief_due.take())
            .flatten()
            .and_then(|engine_ref| {
                if personal_memory_allowed {
                    crate::bot::apply_brief(
                        &self.host,
                        &card,
                        &engine_ref,
                        &mut inputs,
                        raw_user_query.as_deref(),
                        bot_handoff_ctx.as_ref(),
                    )
                } else {
                    crate::bot::apply_restricted_brief(&self.host, &card, &engine_ref, &mut inputs)
                }
                .map(|b| (engine_ref, b))
            });
        if !crate::bot::capabilities::personal_memory_access(&self.host, &self.id)
            && let Some((_, pending)) = brief.as_mut()
            && let Some(first) = inputs.first_mut()
        {
            pending.withhold_notes_in(first);
        }
        if brief.is_none()
            && let Some(prompt_context) = &fallback_handoff_prompt
        {
            crate::core::handoff::prepend_handoff_context(prompt_context, &mut inputs);
        }
        // Dynamic mid-thread capability delta injection: if capabilities (e.g. Computer Use,
        // browser relay, code-mode) expanded since the session started or the last accepted turn,
        // materialize any missing built-in SKILL.md files and prepend a compact
        // `<goat_capability_update>` block to `inputs[0].text` (never mutating persisted
        // `InputAccepted.text`). Only committed to `session.injected_caps` on `Accepted`.
        let pending_caps_update = if continuation.is_none()
            && portable.is_ok()
            && !native_compact
            && !crate::core::handoff::is_deferred_slash_command(&batch)
            && !inputs.is_empty()
        {
            self.live_capability_update(&mut inputs).await
        } else {
            None
        };
        // Bound before the engine can call goat_send_to_user for this run (the start window).
        // A bot's quick message (fast tier) carries the one-reply hint in its engine text.
        if continuation.is_none() && !native_compact {
            crate::bot::frame_turn(
                &self.host,
                &card,
                &run_id,
                &batch,
                &mut inputs,
                brief.is_some(),
            );
        }
        crate::bot::inputs_bound(&self.host, &run_id, &input_ids);
        let binding_hints = self.screen_binding_hints(&batch);
        let (pgen, slot) = (self.pgen, permit.slot());
        // The TurnStarted promise covers start_turn only; a continuation start publishes early.
        if continuation.is_none() && session.reports_turn_started() {
            // The engine names the turn GOAT started (EngineEvent::TurnStarted, bound by the
            // event-forwarding task): until then the agent's GOAT calls wait, bounded, instead
            // of counting for this run, since during Codex's start guard an older turn GOAT
            // stopped can still call with this engine process's token (E-RACE). Residual: such
            // a call that arrives within turn_started_hold before this turn's TurnStarted is
            // bound to this run.
            self.host
                .open_start_gate(&self.id, &run_id, pgen, slot, binding_hints);
        } else {
            // The engine can call GOAT's MCP as soon as its turn starts, before start_turn
            // answers: publish this run (and the live session) for the MCP checks now, not
            // only when this message is done. A start that is not accepted ends the run through
            // end_unstarted_run (or finish_run for Unknown), which settles any MCP work done in
            // the window. Known gap for engines without TurnStarted: a call from an older turn
            // the driver is still waiting out counts for this run.
            self.publish_starting_run(&run_id, pgen, slot, binding_hints);
        }
        if let Some(hook) = self.host.inner.opts.before_start_registration_hook.clone() {
            hook(&self.id, &run_id).await;
        }
        let (stopped_during_start, start_stop_notify, start_stop_cause) = self
            .host
            .set_start_hold_pending(&self.id, pgen, Some(&run_id), Some(Arc::clone(&session)));
        // A stop taken by the first registration (during the checkpoint or the preparation after
        // it) applies to this one too, with the cause it recorded: publishing the run above
        // cleared that registration.
        if stopped_before_publish.load(std::sync::atomic::Ordering::SeqCst) {
            let cause = checkpoint_stop_cause
                .lock()
                .expect("start stop cause")
                .clone()
                .unwrap_or(crate::core::StartStopCause::Person);
            self.host.carry_start_stop(&self.id, &run_id, cause);
        }
        let delivered = |outcome: DeliveryOutcome| {
            input_ids
                .iter()
                .map(|id| {
                    LogEvent::InputDelivered(InputDelivered {
                        input_id: id.clone(),
                        run_id: run_id.clone(),
                        delivered_as: DeliveredAs::Turn,
                        outcome: outcome.clone(),
                    })
                })
                .collect::<Vec<_>>()
        };
        let portable_failed = portable.is_err();
        if portable_failed && let Some(key) = &continuation {
            self.continuations
                .push((batch[0].input_id.clone(), key.clone()));
        }
        // Memory v2 §4.1 + §4.2: perform universal per-turn `<recalled_memories>` append-only
        // input injection (120ms hard deadline) right before `session.start_turn(inputs, &settings)`.
        // Both `Provided` and `Recalled` turn receipts are recorded ONLY after `TurnStartResult::Accepted`
        // so declined or refused turns never leave phantom receipts (F9).
        let TurnRecall {
            mut newly_recalled_keys,
            pending_provided_l1,
            mut pending_recall_receipt,
            mut recall_fence,
        } = self
            .recall_turn_memory(
                portable.is_ok() && continuation.is_none(),
                &card,
                &run_id,
                &batch,
                native_compact,
                brief.is_some(),
                raw_user_query.as_deref(),
                &cwd,
                &mut inputs,
                &stopped_during_start,
                &start_stop_notify,
            )
            .await;
        #[cfg(any(test, feature = "test-support"))]
        crate::core::commands::pause_test_memory(&format!("recall-pause:{}", self.id)).await;
        // P0-01.8 (v1 #3973): memory turned off, or this thread's ceiling changed, after this
        // turn's memory was gathered (the bot brief's notes; the recalled block, an await of up
        // to 120 ms): the turn goes without it, and nothing of it counts as delivered. Nothing
        // awaits between this check and start_turn below.
        // Still allowed: an engine that supports it passes its real provider write through a gate
        // that checks the same policy again under the memory send fence (the engine half of
        // P0-01.8); for the others this check is the last one.
        let mut memory_gate: Option<Arc<dyn crate::engine::SendGate>> = None;
        // The session's own frozen memory (coordinator decision 2026-12-04): withdrawn since the
        // session started, this turn does not go on it (the run ends unsent, its inputs go back to
        // the queue, and a fresh session without that memory takes them); still allowed, a
        // supporting engine passes it through the gate with the turn.
        let session_policy = self
            .session
            .as_ref()
            .filter(|s| s.frozen_l1.is_some())
            .and_then(|s| s.memory_policy);
        let turn_memory_allowed = memory_send_allowed(
            &self.host,
            &self.id,
            turn_memory_generation,
            turn_memory_ceiling,
        );
        if !turn_memory_allowed {
            if let Some((before, prior_chunks)) = recall_fence.take() {
                if let Some(last_input) = inputs.last_mut() {
                    last_input.text = before;
                }
                newly_recalled_keys.clear();
                pending_recall_receipt = None;
                if let Some(live) = self.session.as_mut() {
                    live.recalled_chunks = prior_chunks;
                }
            }
            if let Some((_, pending)) = brief.as_mut()
                && let Some(first) = inputs.first_mut()
            {
                pending.withhold_notes_in(first);
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        crate::core::commands::pause_test_memory(&format!("session-check-pause:{}", self.id)).await;
        // After the turn's check: a change that lands between the two is seen here, and one
        // after this by the gate below (whatever the turn check found, the session's own memory
        // is gated on its own policy).
        let session_capability_policy = self.session.as_ref().and_then(|s| s.capability_policy);
        let mut withdraw_session = self.session_memory_withdrawn()
            || !capability_policy_current(&self.host, &self.id, session_capability_policy);
        let mut policies: Vec<MemoryPolicy> = Vec::new();
        if turn_memory_allowed && (recall_fence.is_some() || brief.is_some()) {
            policies.push((turn_memory_generation, turn_memory_ceiling));
        }
        policies.extend(session_policy);
        if session.send_gate_support()
            && (!policies.is_empty() || session_capability_policy.is_some())
            && !withdraw_session
        {
            memory_gate = Some(Arc::new(MemorySendGate {
                host: Arc::downgrade(&self.host.inner),
                thread: self.id.clone(),
                policies,
                capability_policy: session_capability_policy,
            }));
        }
        let (current, refusal) = self.turn_start_refusal(&card, &settings);
        let result = if let Some(reason) = refusal {
            TurnStartResult::Declined { reason }
        } else if current.is_none() {
            TurnStartResult::Declined {
                reason: "thread disappeared before turn start".to_owned(),
            }
        } else if withdraw_session {
            TurnStartResult::Declined {
                reason: crate::engine::SEND_REFUSED_MEMORY_WITHDRAWN.to_owned(),
            }
        } else {
            match portable {
                Err(reason) => TurnStartResult::Declined { reason },
                // The fork history must reach the engine before it can be marked delivered. Native
                // compaction carries no prompt, so do not send the history and command as model text
                // or record the history as delivered without sending it.
                Ok(Some(_)) if native_compact => TurnStartResult::Declined {
                    reason: "Send a regular message to deliver the fork history before compacting this thread.".into(),
                },
                Ok(_) => {
                    if let Some(hook) = self.host.inner.opts.before_start_dispatch_hook.clone() {
                        hook(&self.id, &run_id).await;
                    }
                    let sent = if memory_gate.is_some() {
                        inputs.clone()
                    } else {
                        Vec::new()
                    };
                    let first = if !self.host.begin_start_dispatch(&self.id, &run_id) {
                        // Stop arrived before engine dispatch was armed: never send the input to
                        // the engine; finish cleanly as Interrupted (Person) with the input held
                        // queued.
                        TurnStartResult::Declined {
                            reason: "stopped".into(),
                        }
                    } else {
                        if let Some(hook) =
                            self.host.inner.opts.after_start_dispatch_arm_hook.clone()
                        {
                            hook(&self.id, &run_id).await;
                        }
                        await_start_with_stop_watch(
                            session.as_ref(),
                            &stopped_during_start,
                            &start_stop_notify,
                            async {
                                match &continuation {
                                    Some(key) => {
                                        session
                                            .start_continuation_gated(
                                                key,
                                                inputs,
                                                &settings,
                                                memory_gate.clone(),
                                            )
                                            .await
                                    }
                                    None => {
                                        session
                                            .start_turn_gated(
                                                inputs,
                                                &settings,
                                                memory_gate.clone(),
                                            )
                                            .await
                                    }
                                }
                            },
                        )
                        .await
                    };
                    match first {
                        // P0-01.8 (v1 #3973): memory was turned off after the check above but
                        // before the engine wrote the turn, and nothing reached the provider. The
                        // session carries frozen memory that is now withdrawn: the turn is not
                        // resent on it (it goes on a fresh session, below).
                        TurnStartResult::Declined { reason }
                            if memory_gate.is_some()
                                && crate::engine::is_send_refused(&reason)
                                && (self.session_memory_withdrawn()
                                    || !capability_policy_current(&self.host, &self.id, session_capability_policy)) =>
                        {
                            withdraw_session = true;
                            TurnStartResult::Declined { reason }
                        }
                        // Only this turn's memory (recall, brief notes) was withdrawn: send the
                        // turn without it, as the check above would have.
                        TurnStartResult::Declined { reason }
                            if memory_gate.is_some() && crate::engine::is_send_refused(&reason) =>
                        {
                            let mut inputs = sent;
                            if let Some((before, prior_chunks)) = recall_fence.take() {
                                if let Some(last_input) = inputs.last_mut() {
                                    last_input.text = before;
                                }
                                newly_recalled_keys.clear();
                                pending_recall_receipt = None;
                                if let Some(live) = self.session.as_mut() {
                                    live.recalled_chunks = prior_chunks;
                                }
                            }
                            if let Some((_, pending)) = brief.as_mut()
                                && let Some(first) = inputs.first_mut()
                            {
                                pending.withhold_notes_in(first);
                            }
                            let resent = if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                                TurnStartResult::Declined {
                                    reason: "stopped".into(),
                                }
                            } else {
                                await_start_with_stop_watch(
                                    session.as_ref(),
                                    &stopped_during_start,
                                    &start_stop_notify,
                                    async {
                                        match &continuation {
                                            Some(key) => {
                                                session
                                                    .start_continuation(key, inputs, &settings)
                                                    .await
                                            }
                                            None => session.start_turn(inputs, &settings).await,
                                        }
                                    },
                                )
                                .await
                            };
                            match resent {
                                // ACP review R1 P3: the resend has no gate of ours, yet an engine
                                // passes a turn that carries the session's own memory through the
                                // gate it was started with (ACP's first prompt with the preamble,
                                // the SDK helper's and Pi's turn starts). Refused there, the
                                // session's memory was withdrawn meanwhile: like the arm above,
                                // the inputs go to a fresh session, never the declined-resend
                                // hold.
                                TurnStartResult::Declined { reason }
                                    if crate::engine::is_send_refused(&reason)
                                        && (self.session_memory_withdrawn()
                                            || !capability_policy_current(&self.host, &self.id, session_capability_policy)) =>
                                {
                                    withdraw_session = true;
                                    TurnStartResult::Declined { reason }
                                }
                                resent => resent,
                            }
                        }
                        first => first,
                    }
                }
            }
        };
        self.host.clear_start_hold_pending(&self.id, Some(&run_id));
        start_watch.disarm();
        let start_stopped = stopped_during_start.load(std::sync::atomic::Ordering::SeqCst);
        // Who stopped the start while it waited: a person's Stop, or task.cancel with its reason.
        let start_stop = start_stopped.then(|| {
            start_stop_cause
                .lock()
                .expect("start stop cause")
                .clone()
                .unwrap_or(crate::core::StartStopCause::Person)
        });
        // Declined, refused or unknown: the turn never ran for GOAT, so held calls are refused.
        // Accepted alone binds nothing: TurnStarted (or the turn's end) settles the gate.
        if !matches!(result, TurnStartResult::Accepted { .. }) {
            self.host.refuse_start_gate(&self.id, &run_id);
            if let Some(live) = self.session.as_mut() {
                for key in &newly_recalled_keys {
                    live.recalled_chunks.remove(key);
                }
            }
        }
        match result {
            TurnStartResult::Accepted { turn_id } => {
                if let (Some(next_caps), Some(sess)) = (pending_caps_update, self.session.as_mut())
                {
                    sess.injected_caps = next_caps;
                }
                // G15, v1 parity (owner 2026-11-30): the turn is accepted, so this run no longer
                // counts as starting and gives back the critical-pressure slot now; the next
                // waiting run is admitted at once. v1 frees its critical start lane at this same
                // point (EffectOutbox.ts:215-219 with RunExecutionService.ts:1900-1906
                // @916b5ccc1b2, see RunSlot::turn_accepted). The run keeps its run slot.
                permit.turn_accepted();
                let mut events = vec![LogEvent::RunAccepted(RunAccepted {
                    run_id: run_id.clone(),
                    engine_turn_ref: EngineTurnRef {
                        driver,
                        id: turn_id.clone(),
                    },
                    actual_execution: self.actual_execution(&settings, fallback_reason.clone()),
                })];
                events.extend(delivered(DeliveryOutcome::Accepted));
                if let Some(handoff_item) = handoff_completed {
                    events.push(LogEvent::ItemCompleted(Box::new(handoff_item)));
                }
                if self.append(events).is_some() {
                    self.portable_delivered = true;
                } else {
                    self.host.running_items_clear(&self.id);
                }
                self.forget_settled_turn();
                self.turn_runs.push_back((turn_id.clone(), run_id.clone()));
                if let Some((_, brief)) = brief {
                    crate::bot::brief_taken(&self.host, brief);
                }
                self.record_accepted_turn_memory(
                    &run_id,
                    &pending_provided_l1,
                    &pending_recall_receipt,
                    &raw_user_query,
                );
                let mut digest_capture = RunDigestCapture::default();
                for input in &batch {
                    digest_capture.capture_input(input);
                }
                let wait = self.new_wait(&run_id);
                let accepted_run_id = run_id.clone();
                let accepted_turn_id = turn_id.clone();
                self.phase = Phase::Running(ActiveRun {
                    wait,
                    run_id,
                    turn_id,
                    permit,
                    runtime_mode: Box::new(settings.runtime_mode.clone()),
                    engine_requests: Vec::new(),
                    signins: Vec::new(),
                    usage: None,
                    steered: Vec::new(),
                    stopping: start_stopped,
                    no_cascade: false,
                    cascade_hold: false,
                    interrupted_by: start_stop
                        .as_ref()
                        .and_then(crate::core::StartStopCause::interruption)
                        .map(|(reason, stopped_by)| Box::new(InterruptedBy { reason, stopped_by })),
                    steers: RunSteers::default(),
                    digest_capture: Box::new(digest_capture),
                    usage_limited: false,
                });
                if let Some(stop) = &start_stop {
                    if stop.holds_once_accepted() {
                        self.set_held(true);
                    }
                    self.host.set_run_stop(&self.id, &accepted_run_id, false);
                    self.interrupt_or_fence(&accepted_turn_id).await;
                }
            }
            TurnStartResult::Declined { .. } | TurnStartResult::RefusedUnowned { .. }
                if let Some(stop) = start_stop =>
            {
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                let run_id_for_report = run_id.clone();
                let reason = stop.unstarted_reason();
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: stop.stopped_by(),
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Interrupted,
                    reason: Some(reason.clone()),
                    model_unavailable: None,
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                self.set_held(true);
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Interrupted,
                    Some(&reason),
                )
                .await;
                self.apply_deferred_bot_switch().await;
            }
            TurnStartResult::RefusedUnowned { reason } => {
                crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                // A start onto a native turn GOAT never owned fails closed: the inputs leave the
                // queue and are never retried (v1 CodexTurnStartGuard.ts:113-172). `end_unstarted_run`
                // clears live running items so no live `Pending` handoff dangles, while `pending_handoff`
                // remains intact so the next turn still receives the conversation context.
                let run_id_for_report = run_id.clone();
                let mut events = delivered(DeliveryOutcome::Refused);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: None,
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Failed,
                    reason: Some(reason.clone()),
                    model_unavailable: None,
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Failed,
                    Some(&reason),
                )
                .await;
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason }
                if withdraw_session
                    && continuation.is_none()
                    && crate::engine::is_send_refused(&reason) =>
            {
                // P0-01.8 (coordinator decision 2026-12-04): the session's frozen memory was
                // withdrawn and nothing was sent. The run ends unsent; its inputs go back to the
                // front of the queue (declined in their send window) and run on a fresh session
                // started without that memory, never on this one, with no resend request.
                crate::bot::inputs_unbound(&self.host, &run_id, &input_ids);
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                let run_id_for_report = run_id.clone();
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: None,
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Failed,
                    reason: Some(MEMORY_WITHDRAWN_RESTART.to_owned()),
                    model_unavailable: None,
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.stop_session(MEMORY_WITHDRAWN_RESTART).await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason } if continuation.is_some() && !portable_failed => {
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                // The engine no longer holds the continuation: dropped, never sent as a fresh
                // prompt, and the queue goes on (nothing to retry).
                let run_id_for_report = run_id.clone();
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: None,
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Failed,
                    reason: Some(reason.clone()),
                    model_unavailable: None,
                }));
                events.extend(input_ids.iter().map(|id| {
                    LogEvent::InputChanged(InputChanged {
                        input_id: id.clone(),
                        text: None,
                        mode: None,
                        cancelled: Some(true),
                        position: None,
                        starts_run: None,
                    })
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Failed,
                    Some(&reason),
                )
                .await;
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason } => {
                // Held behind a resend request the person answers: no guard line for them.
                crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                // Declined before anything ran: the inputs wait behind a resend request (resend or
                // drop), so they are not retried in a loop; nothing reached the engine.
                // Written like a start that failed (no input.delivered declined): a declined
                // delivery takes the input off the run, and the store holds only the inputs still
                // on the run when it finishes. The run's reason records the engine's answer.
                // If an agent already acted for this run in the start window (its request counts
                // as reaching the engine for the store), the start-failure request would hold
                // nothing and the inputs would be lost: they are held as maybe delivered instead,
                // behind the same resend:<runId> request.
                let run_id_for_report = run_id.clone();
                let reason_for_report = reason.clone();
                self.end_unstarted_run(&run_id_for_report, |actor| {
                    let fold = actor.host.inner.store.fold(&actor.id).unwrap_or_default();
                    let reached = fold.active_run_id.as_ref() == Some(&run_id)
                        && fold.active_run_reached_engine;
                    let mut events = if reached {
                        actor.unknown_deliveries(&run_id)
                    } else {
                        vec![start_failed_hold(&run_id, None)]
                    };
                    events.push(LogEvent::RunFinished(RunFinished {
                        stopped_by: None,
                        token_usage: None,
                        run_id,
                        outcome: RunOutcome::Failed,
                        reason: Some(reason),
                        model_unavailable: None,
                    }));
                    events
                })
                .await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Failed,
                    Some(&reason_for_report),
                )
                .await;
            }
            TurnStartResult::Unknown { reason } => {
                let dropped_continuation = continuation.is_some().then(|| run_id.clone());
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                let wait = self.new_wait(&run_id);
                self.phase = Phase::Running(ActiveRun {
                    wait,
                    run_id,
                    turn_id: String::new(),
                    permit,
                    runtime_mode: Box::new(settings.runtime_mode.clone()),
                    engine_requests: Vec::new(),
                    signins: Vec::new(),
                    usage: None,
                    steered: Vec::new(),
                    stopping: false,
                    no_cascade: false,
                    cascade_hold: false,
                    interrupted_by: None,
                    steers: RunSteers::default(),
                    digest_capture: Box::default(),
                    usage_limited: false,
                });
                // Keep finish_run's large state out of the reused-session start future: this
                // path is nested inside the actor handler on the worker's stack.
                Box::pin(self.finish_run(RunOutcome::KnownUnknown, Some(reason))).await;
                if start_stopped {
                    self.set_held(true);
                }
                // A continuation is never resent: a resend would go out as a fresh prompt (the
                // engine's key is spent). Its resend request is dropped at once.
                if let Some(run_id) = dropped_continuation {
                    self.drop_resend(&run_id, "an engine continuation is never resent");
                    // The resend no longer blocks the queue: apply any deferred bot switch, then
                    // let inputs behind it go on.
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
            }
        }
    }

    // ------------------------------------------------------------------ provider wait
}
