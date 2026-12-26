//! Actor methods: Beginning a run: building and sending the turn.

use super::*;
use crate::{checkpoint::PreviousRun, core::settle};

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
        if let Err(v) = self
            .host
            .inner
            .providers
            .check_model_provider_allowed(card.engine.provider_instance_id.as_str())
        {
            self.fail_before_send(permit, &v.to_string()).await;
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
        let batch = self.batch_after_continuation_rule(&self.pending());
        // A queued start's pick is consumed by this start, whatever happens to it.
        let selected = self.start_only.is_some();
        if batch.is_empty() || (self.held && !selected) {
            self.start_only.take();
            self.phase = Phase::Idle;
            return;
        }
        if !self.valid_resume_batch(&card, &batch, self.session.as_ref().map(|s| &s.engine_ref)) {
            self.fail_before_send(permit, "The paused session could not be restored.")
                .await;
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
        let is_background_wake = self.classify_background_wake_batch(&batch).await;
        // Read before run.started so the checkpoint and tool note refer to the same prior run.
        let (previous_run, warn_tools) = match settle::previous_run(&self.host, &self.id).await {
            Ok(Some((previous, warn))) => (PreviousRun::Run(previous), warn),
            Ok(None) => (PreviousRun::None, false),
            Err(err) => {
                tracing::warn!(thread = %self.id, %err, "could not read the previous run for checkpoint and tool recovery");
                (PreviousRun::Unreadable, false)
            }
        };
        enum StartWriteOutcome {
            Written,
            Requeue,
        }

        if self.is_fenced() {
            self.start_only.take();
            self.phase = Phase::Idle;
            return;
        }
        // Snapshot usage-limit snooze fields before building withdrawal events; if the blocking
        // pressure/purge gate requeues this start, restore them so no actor state is lost.
        let saved_usage_limit_snooze = self.usage_limit_snooze.clone();
        let saved_usage_limit_snooze_attempted = self.usage_limit_snooze_attempted_until.clone();
        let mut start_events = self.withdraw_usage_limit_events("a new run started");
        start_events.push(LogEvent::RunStarted(RunStarted {
            run_id: run_id.clone(),
            input_ids: input_ids.clone(),
            generation: self.host.inner.opts.host_generation,
            engine_ref,
        }));
        let carry = self.peek_cua_answers(&run_id, &input_ids);
        start_events.extend(carry.with_start);
        let run_has_person = batch.iter().any(|q| q.source.is_human());
        // An engine can take seconds to get here. A disconnect that put up its fence meanwhile did
        // not see this start, and the run would read text that is about to go. Hold
        // `google_purges.starts.read()` inside `spawn_blocking` across the check and the durable
        // `run.started` write (strict DAG: `async_publish_order(id)` -> `google_purges.starts` ->
        // `publish_order(id)`).
        let connectors = self.host.inner.mcp.connectors().cloned();
        let async_guard = self.host.async_publish_order(&self.id).lock_owned().await;
        let host = self.host.clone();
        let id = self.id.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let _async_guard = async_guard;
            let _starting = connectors.as_ref().map(|svc| {
                svc.google_purges
                    .starts
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
            });
            if host.new_run_pressure_held() || host.purge_fences(&id) {
                return Ok(StartWriteOutcome::Requeue);
            }
            host.runtime_update(&id, |rt| {
                rt.latest_run_background_wake = is_background_wake;
                rt.run_has_person = run_has_person;
            });
            // Send boundary: on disk before anything reaches the engine.
            host.append_with_blocking(&id, start_events, None, true)?;
            Ok(StartWriteOutcome::Written)
        })
        .await
        .map_err(|err| {
            crate::store::StoreError::Io(std::io::Error::other(format!(
                "begin_run durable write blocking task failed: {err}"
            )))
        })
        .and_then(|res| res);
        match outcome {
            Ok(StartWriteOutcome::Requeue) => {
                self.usage_limit_snooze = saved_usage_limit_snooze;
                self.usage_limit_snooze_attempted_until = saved_usage_limit_snooze_attempted;
                self.requeue_overflow(permit);
                return;
            }
            Ok(StartWriteOutcome::Written) => {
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
                self.commit_cua_answers(&input_ids);
            }
            Err(err) => {
                self.start_only.take();
                self.write_failed(&err, OnRefused::Fence);
                self.phase = Phase::Idle;
                return;
            }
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
        let native_compact = is_native_compaction(&driver, &batch, continuation.is_some());
        let native_control = native_compact
            || (warn_tools
                && matches!(batch.as_slice(), [q] if q.attachments.is_empty() && q.context_records.is_empty() && settle::goal_control(&q.text)));
        let raw_user_query = batch.first().map(|q| q.text.clone());
        let cwd = crate::worktree::wiring::engine_in_workspace(&card).cwd;
        // Turn-start parallel memory prewarming: capture P0-01.8 policy generation/ceiling once
        // and overlap recall + Bekko prewarm with pre-run checkpoint, fork, skills, and handoff.
        let (turn_memory_generation, turn_memory_ceiling, memory_prewarm) = self
            .start_turn_memory_prewarm(
                &card,
                &run_id,
                &batch,
                continuation.is_none(),
                native_control,
                raw_user_query.as_deref(),
                &cwd,
            );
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
        let skills_injected = self
            .apply_turn_skills_and_sender(&cwd, &batch, &mut inputs)
            .await;
        if let Ok(Some(input)) = &portable {
            inputs.insert(0, input.clone());
        }
        // G16 H2: deliver a pending provider-switch context handoff on the first run on the new
        // provider instance (v1 ContextHandoffDelivery / ProviderTurnDeliverySession). Deferred on
        // bare `/compact` so the slash command reaches the engine unchanged and the handoff waits
        // for the next regular turn.
        let handoff_eligible = continuation.is_none()
            && portable.is_ok()
            && !native_control
            && !crate::core::handoff::is_deferred_slash_command(&batch);
        let (handoff_completed, bot_handoff_ctx, fallback_handoff_prompt, carryover_error) = self
            .prepare_turn_handoff(handoff_eligible, &card, &run_id, &input_ids, &mut inputs)
            .await;
        let personal_memory_allowed =
            crate::bot::capabilities::personal_memory_access(&self.host, &self.id);
        let mut brief = (!native_control)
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
        if warn_tools
            && !native_control
            && let Some(first) = inputs.first_mut()
        {
            first.prepend_context("[System note] An earlier tool call has an uncertain outcome and may have taken effect. Verify the workspace and any affected external state before retrying.\n\n");
        }
        // Commit capability changes only after the engine accepts the turn.
        let pending_caps_update = if handoff_eligible && !inputs.is_empty() {
            self.live_capability_update(&mut inputs).await
        } else {
            None
        };
        // Bound before the engine can call goat_send_to_user for this run (the start window).
        // A bot's quick message (fast tier) carries the one-reply hint in its engine text.
        if continuation.is_none() && !native_control {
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
        let TurnRecall {
            pending_provided_l1,
            mut pending_recall_receipt,
            mut pending_recalled_dedup,
            mut recall_fence,
        } = self
            .finish_turn_memory_prewarm(
                memory_prewarm,
                portable.is_ok() && continuation.is_none(),
                &card,
                brief.is_some(),
                &mut inputs,
                &stopped_during_start,
                &start_stop_notify,
            )
            .await;
        if let Some(svc) = self.host.inner.mcp.connectors() {
            let direct = !batch.is_empty() && batch.iter().all(is_person_queued);
            svc.provenance.record_run_start(
                self.id.as_str(),
                run_id.as_str(),
                direct,
                is_background_wake,
                card.kind == ThreadKind::Bot,
                card.parent.is_some(),
                pending_recall_receipt.is_some(),
                skills_injected,
            );
        }
        #[cfg(any(test, feature = "test-support"))]
        crate::core::commands::pause_test_memory(&format!("recall-pause:{}", self.id)).await;
        let mut memory_gate: Option<Arc<dyn crate::engine::SendGate>> = None;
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
            if let Some(before) = recall_fence.take() {
                if let Some(last_input) = inputs.last_mut() {
                    last_input.text = before;
                }
                pending_recall_receipt = None;
                pending_recalled_dedup = None;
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
            || self.transfer_account_changed()
            || !capability_policy_current(&self.host, &self.id, session_capability_policy);
        let mut policies: Vec<MemoryPolicy> = Vec::new();
        if turn_memory_allowed && (recall_fence.is_some() || brief.is_some()) {
            policies.push((turn_memory_generation, turn_memory_ceiling));
        }
        policies.extend(session_policy);
        let transfer_to = self
            .host
            .workspace_data_of(&self.id)
            .map_or(true, |data| !data.is_empty())
            .then(|| settings.model_selection.clone());
        if session.send_gate_support()
            && (!policies.is_empty()
                || session_capability_policy.is_some()
                || transfer_to.is_some())
            && !withdraw_session
        {
            memory_gate = Some(Arc::new(MemorySendGate {
                host: Arc::downgrade(&self.host.inner),
                thread: self.id.clone(),
                policies,
                capability_policy: session_capability_policy,
                transfer_to,
            }));
        }
        let (current, refusal) = self.turn_start_refusal(&card, &settings);
        if refusal.is_none() {
            self.record_transfer_receiver(&settings.model_selection);
        }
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
        } else if let Some(reason) = carryover_error {
            TurnStartResult::Declined { reason }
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
                    let first = if batch.iter().any(|q| goat2_host_ports::core::persistence::is_resume(&q.input_id))
                        && self.host.inner.store.card(&self.id).is_none_or(|live| {
                            settings.model_selection != live.engine.model_selection
                                || !self.valid_resume_batch(&live, &batch, self.session.as_ref().map(|s| &s.engine_ref))
                        })
                    {
                        TurnStartResult::Declined {
                            reason: "The paused session changed before dispatch.".to_owned(),
                        }
                    } else if !self.host.begin_start_dispatch(&self.id, &run_id) {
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
                                let gate = memory_gate.clone();
                                match &continuation {
                                    Some(key) => session.start_continuation_gated(key, inputs, &settings, gate).await,
                                    None => session.start_turn_gated(inputs, &settings, gate).await,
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
                        // The AI-transfer policy changed at the last moment: never resend past it.
                        TurnStartResult::Declined { reason }
                            if memory_gate.is_some()
                                && crate::engine::is_send_refused(&reason)
                                && self
                                    .host
                                    .thread_transfer_refusal(&self.id, &settings.model_selection)
                                    .is_some() =>
                        {
                            TurnStartResult::Declined {
                                reason: crate::core::google_ai_transfer::REFUSED_AT_SEND.into(),
                            }
                        }
                        // Only this turn's memory (recall, brief notes) was withdrawn: send the
                        // turn without it, as the check above would have.
                        TurnStartResult::Declined { reason }
                            if memory_gate.is_some() && crate::engine::is_send_refused(&reason) =>
                        {
                            let mut inputs = sent;
                            if let Some(before) = recall_fence.take() {
                                if let Some(last_input) = inputs.last_mut() {
                                    last_input.text = before;
                                }
                                pending_recall_receipt = None;
                                pending_recalled_dedup = None;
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
            if let Some((engine_ref, _)) = brief.take() {
                self.brief_due = Some(engine_ref);
            }
        }
        let failed = |reason: &str| {
            LogEvent::RunFinished(RunFinished {
                stopped_by: None,
                token_usage: None,
                run_id: run_id.clone(),
                outcome: RunOutcome::Failed,
                reason: Some(reason.into()),
                model_unavailable: None,
            })
        };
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
                    engine_turn_ref: Some(EngineTurnRef {
                        driver,
                        id: turn_id.clone(),
                    }),
                    actual_execution: self.actual_execution(&settings, fallback_reason.clone()),
                })];
                events.extend(delivered(DeliveryOutcome::Accepted));
                if let Some(handoff_item) = handoff_completed {
                    events.push(LogEvent::ItemCompleted(Box::new(handoff_item)));
                }
                if self.append_async(events).await.is_some() {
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
                    pending_recalled_dedup,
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
                    started_ms: goat2_engine_api::now_ms(),
                    wait,
                    run_id,
                    turn_id,
                    permit,
                    persistent: settings.model_selection.persistence_mode() == Some(true),
                    pause_requested: false,
                    settings: Box::new(settings),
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
                    steers: Box::default(),
                    digest_capture: Box::new(digest_capture),
                    usage_limited: false,
                    retry_recovery: Box::default(),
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
                let reason = stop.unstarted_reason();
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: stop.stopped_by(),
                    token_usage: None,
                    run_id: run_id.clone(),
                    outcome: RunOutcome::Interrupted,
                    reason: Some(reason.clone()),
                    model_unavailable: None,
                }));
                self.end_unstarted_run(&run_id, |_| events).await;
                self.set_held(true);
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(Some(run_id), ChildResultStatus::Interrupted, Some(&reason))
                    .await;
                self.apply_deferred_bot_switch().await;
            }
            TurnStartResult::RefusedUnowned { reason } => {
                crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
                // A start onto a native turn GOAT never owned fails closed: the inputs leave the
                // queue and are never retried (v1 CodexTurnStartGuard.ts:113-172). `end_unstarted_run`
                // clears live running items so no live `Pending` handoff dangles, while `pending_handoff`
                // remains intact so the next turn still receives the conversation context.
                let mut events = delivered(DeliveryOutcome::Refused);
                events.push(failed(&reason));
                self.end_unstarted_run(&run_id, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(Some(run_id), ChildResultStatus::Failed, Some(&reason))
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
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(failed(MEMORY_WITHDRAWN_RESTART));
                self.end_unstarted_run(&run_id, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.stop_session(MEMORY_WITHDRAWN_RESTART).await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason } if continuation.is_some() && !portable_failed => {
                // The engine no longer holds the continuation: dropped, never sent as a fresh
                // prompt, and the queue goes on (nothing to retry).
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(failed(&reason));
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
                self.end_unstarted_run(&run_id, |_| events).await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(Some(run_id), ChildResultStatus::Failed, Some(&reason))
                    .await;
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason } => {
                // Held behind a resend request the person answers: no guard line for them.
                crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
                // Declined before anything ran: the inputs wait behind a resend request (resend or
                // drop), so they are not retried in a loop; nothing reached the engine.
                // Written like a start that failed (no input.delivered declined): a declined
                // delivery takes the input off the run, and the store holds only the inputs still
                // on the run when it finishes. The run's reason records the engine's answer.
                // If an agent already acted for this run in the start window (its request counts
                // as reaching the engine for the store), the start-failure request would hold
                // nothing and the inputs would be lost: they are held as maybe delivered instead,
                // behind the same resend:<runId> request.
                self.end_unstarted_run(&run_id, |actor| {
                    let fold = actor.host.inner.store.fold(&actor.id).unwrap_or_default();
                    let reached = fold.active_run_id.as_ref() == Some(&run_id)
                        && fold.active_run_reached_engine;
                    let mut events = if reached {
                        actor.unknown_deliveries(&run_id)
                    } else {
                        vec![start_failed_hold(&run_id, Some(&reason))]
                    };
                    events.push(failed(&reason));
                    events
                })
                .await;
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(Some(run_id), ChildResultStatus::Failed, Some(&reason))
                    .await;
            }
            TurnStartResult::Unknown { reason } => {
                let dropped_continuation = continuation.is_some().then(|| run_id.clone());
                let wait = self.new_wait(&run_id);
                self.phase = Phase::Running(ActiveRun {
                    started_ms: goat2_engine_api::now_ms(),
                    wait,
                    run_id,
                    turn_id: String::new(),
                    permit,
                    persistent: settings.model_selection.persistence_mode() == Some(true),
                    pause_requested: false,
                    settings: Box::new(settings),
                    engine_requests: Vec::new(),
                    signins: Vec::new(),
                    usage: None,
                    steered: Vec::new(),
                    stopping: false,
                    no_cascade: false,
                    cascade_hold: false,
                    interrupted_by: None,
                    steers: Box::default(),
                    digest_capture: Box::default(),
                    usage_limited: false,
                    retry_recovery: Box::default(),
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
}

#[cfg(test)]
#[path = "resume_warning_tests.rs"]
mod resume_warning_tests;
