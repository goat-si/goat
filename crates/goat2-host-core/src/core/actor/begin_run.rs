//! Actor methods: Beginning a run: building and sending the turn.

use super::*;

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
            self.host.inner.checkpoints.wait_while_restoring(cwd).await;
        }
        let run_id = RunId::new(new_id("run"));
        let input_ids: Vec<InputId> = batch.iter().map(|q| q.input_id.clone()).collect();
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
        if self
            .write_durable(vec![LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids: input_ids.clone(),
                generation: self.host.inner.opts.host_generation,
                engine_ref,
            })])
            .is_err()
        {
            self.phase = Phase::Idle;
            return;
        }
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
        // The folder before the run, when its checkpoint is missing (lane P3-D, v1
        // RunExecutionBaseline.ts): bounded by v1's 5 s budget, never fails the run.
        match &checkpoint_cwd {
            Ok(cwd) => {
                self.host
                    .inner
                    .checkpoints
                    .before_run_with(&self.id, cwd, &run_id, previous_run)
                    .await;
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
        let portable = if !self.portable_delivered
            && card.latest_run_outcome == Some(goat2_contracts::LatestRunOutcome::Completed)
        {
            self.portable_delivered = true;
            Ok(None)
        } else if !self.portable_delivered {
            if let Some(lineage) = card.forked_from.clone() {
                let store = self.host.inner.store.clone();
                let target = self.id.clone();
                match tokio::task::spawn_blocking(move || {
                    portable_fork_input(store.as_ref(), &target, &lineage)
                })
                .await
                {
                    Ok(result) => result,
                    Err(err) => Err(format!("cannot load fork history: {err}")),
                }
            } else {
                self.portable_delivered = true;
                Ok(None)
            }
        } else {
            Ok(None)
        };
        if matches!(portable, Ok(None)) {
            self.portable_delivered = true;
        }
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
        let context_awareness =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .context_awareness;
        let pending_handoff = if continuation.is_none()
            && portable.is_ok()
            && !native_compact
            && !crate::core::handoff::is_deferred_slash_command(&batch)
        {
            self.host
                .inner
                .store
                .fold(&self.id)
                .and_then(|fold| fold.pending_handoff)
        } else {
            None
        };
        let consolidate_bot_handoff =
            card.kind == ThreadKind::Bot && self.brief_due.is_some() && pending_handoff.is_some();
        let mut bot_handoff_ctx: Option<crate::bot::brief::HandoffContext> = None;
        let mut fallback_handoff_prompt: Option<String> = None;
        let handoff_completed = if let Some(pending) = pending_handoff {
            let now = crate::util::now_rfc3339();
            self.host.item_started(
                &self.id,
                Box::new(crate::core::handoff::pending_handoff_item(
                    &self.id, &run_id, &card, &pending, &now,
                )),
            );
            let store = self.host.inner.store.clone();
            let thread_id = self.id.clone();
            let card_for_handoff = card.clone();
            let pending_for_handoff = pending.clone();
            let run_for_handoff = run_id.clone();
            let inputs_for_handoff = input_ids.clone();
            let values = self.host.inner.approval_values.clone();
            let prepared = match tokio::task::spawn_blocking(move || {
                crate::core::handoff::prepare_provider_handoff(
                    store.as_ref(),
                    &thread_id,
                    &card_for_handoff,
                    &pending_for_handoff,
                    &run_for_handoff,
                    &inputs_for_handoff,
                    &values,
                )
            })
            .await
            {
                Ok(result) => result,
                Err(err) => Err(format!("cannot prepare provider handoff: {err}")),
            };
            let done_at = crate::util::now_rfc3339();
            match &prepared {
                Ok(ready) => {
                    if consolidate_bot_handoff {
                        // Bot threads consolidate provider handoff inside the single bot session
                        // brief (redacted recent conversation + concise handoff line, 0 raw tool
                        // frames, no double-wrapping with `prepend_handoff_context`). Keep the
                        // prepared prompt as a fallback in case `apply_brief` returns None.
                        let (from_provider, to_provider) = crate::core::commands::provider_names(
                            &self.host,
                            pending.from_provider_instance_id.as_str(),
                            pending.to_provider_instance_id.as_str(),
                        );
                        bot_handoff_ctx = Some(crate::bot::brief::HandoffContext {
                            from_provider,
                            from_model: pending.from_model_selection.model.clone(),
                            to_provider,
                            to_model: card.engine.model_selection.model.clone(),
                            covered_runs: ready.covered_run_ordinals,
                        });
                        fallback_handoff_prompt = ready.prompt_context.clone();
                    } else if context_awareness && let Some(prompt_context) = &ready.prompt_context
                    {
                        crate::core::handoff::prepend_handoff_context(prompt_context, &mut inputs);
                    }
                    Some(crate::core::handoff::completed_handoff_item(
                        &self.id,
                        &run_id,
                        &card,
                        &pending,
                        Ok(ready),
                        &self.host.inner.approval_values,
                        &done_at,
                    ))
                }
                Err(reason) => {
                    // TurnItemBody::Handoff contract: when handoff preparation fails, record a
                    // failed handoff item on the accepted run and let the run go on without it;
                    // the provider move itself is never undone.
                    tracing::warn!(
                        thread = %self.id,
                        run = %run_id,
                        handoff = %pending.context_handoff_id,
                        reason,
                        "provider handoff preparation failed; continuing run without handoff context"
                    );
                    Some(crate::core::handoff::completed_handoff_item(
                        &self.id,
                        &run_id,
                        &card,
                        &pending,
                        Err(reason),
                        &self.host.inner.approval_values,
                        &done_at,
                    ))
                }
            }
        } else {
            None
        };
        // P0-01.8: the memory policy this turn's memory (the bot brief's notes, the recalled
        // block) is gathered under; checked again right before the send.
        let turn_memory_generation = self.host.inner.memory.policy_generation_for(&self.id);
        let turn_memory_ceiling = self.host.inner.memory.thread_ceiling(&self.id);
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
            && context_awareness
            && let Some(prompt_context) = &fallback_handoff_prompt
        {
            crate::core::handoff::prepend_handoff_context(prompt_context, &mut inputs);
        }
        // Dynamic mid-thread capability delta injection: if capabilities (e.g. Computer Use,
        // browser relay, code-mode) expanded since the session started or the last accepted turn,
        // materialize any missing built-in SKILL.md files and prepend a compact
        // `<goat_capability_update>` block to `inputs[0].text` (never mutating persisted
        // `InputAccepted.text`). Only committed to `session.injected_caps` on `Accepted`.
        let mut pending_caps_update: Option<crate::skills::builtin::SessionCapabilityMask> = None;
        if continuation.is_none()
            && portable.is_ok()
            && !native_compact
            && !crate::core::handoff::is_deferred_slash_command(&batch)
            && !inputs.is_empty()
            && let Some(sess) = self.session.as_ref()
        {
            let prev_caps = sess.injected_caps;
            let live_settings = self.host.inner.settings.get();
            let current_caps = compute_live_capability_mask(
                &self.host,
                sess.has_goat_tools,
                sess.screen_capable,
                &sess.provider_instance_id,
                sess.driver.driver_kind(),
                &live_settings,
            );
            if current_caps != prev_caps {
                if current_caps.has_expansion_from(prev_caps) {
                    let data_dir = self.host.inner.opts.data_dir.clone();
                    let delta = tokio::task::spawn_blocking(move || {
                        crate::skills::builtin::materialize_capability_delta(
                            &data_dir,
                            prev_caps,
                            current_caps,
                            crate::mcp::listed,
                        )
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(delta_block) = delta {
                        if inputs[0].text.is_empty() {
                            inputs[0].text = delta_block;
                        } else {
                            inputs[0].prepend_context(&format!("{delta_block}\n\n"));
                        }
                        pending_caps_update = Some(current_caps);
                    }
                } else {
                    pending_caps_update = Some(current_caps);
                }
            }
        }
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
        let mut binding_hints = crate::screen::ScreenBindingHints::default();
        for q in &batch {
            if crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .context_awareness
                && is_trusted_context_input(q)
                && !q.context_records.is_empty()
            {
                binding_hints.merge(crate::screen::ScreenBindingHints::from_context_records(
                    &q.context_records,
                ));
            }
        }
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
            self.host.runtime_update(&self.id, |rt| {
                if rt.active_run.as_ref() != Some(&run_id) {
                    rt.report = None;
                    rt.notified.clear();
                    rt.last_answer.clear();
                }
                rt.busy = true;
                rt.active_run = Some(run_id.clone());
                rt.stopping = false;
                rt.start_hold = None;
                rt.start_hold_pending_run = None;
                rt.pending_start = None;
                rt.run_stop = None;
                rt.screen_turn_id = None;
                rt.screen_binding_hints = binding_hints;
                rt.run_slot = Some(slot);
                rt.session_alive = true;
                rt.process_generation = pgen;
            });
        }
        let (stopped_during_start, start_stop_notify) = self.host.set_start_hold_pending(
            &self.id,
            pgen,
            Some(&run_id),
            Some(Arc::clone(&session)),
        );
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
        let mut newly_recalled_keys: Vec<(String, String)> = Vec::new();
        let mut pending_provided_l1: Option<crate::memory::context::FrozenL1Context> = None;
        let mut pending_recall_receipt: Option<(
            crate::memory::recall::TurnRecallRequest,
            crate::memory::recall::TurnRecallOutput,
        )> = None;
        // P0-01.8: what to restore if memory was turned off (or the ceiling changed) before the
        // send: (the input's text before the recalled block, the session's recalled chunks
        // before this turn).
        let mut recall_fence = None;
        if portable.is_ok() && continuation.is_none() {
            let (receipt_l1, prior_recalled_chunks, prior_recall_turns, prev_user_msg) =
                if let Some(live) = self.session.as_ref() {
                    let l1 = if !live.provided_receipt_recorded {
                        live.frozen_l1.clone()
                    } else {
                        None
                    };
                    (
                        l1,
                        live.recalled_chunks.clone(),
                        live.recalled_turns_count,
                        live.last_user_message.clone(),
                    )
                } else {
                    (None, std::collections::HashSet::new(), 0, None)
                };
            pending_provided_l1 = receipt_l1;

            if let Some(current_msg) = raw_user_query.as_deref() {
                let bot_profile = resolve_owning_bot(&self.host, &card);
                let memory_settings = self.host.inner.settings.get();
                let is_slash = native_compact
                    || crate::core::handoff::is_deferred_slash_command(&batch)
                    || crate::memory::recall::is_bare_slash_input(current_msg);
                let brief_included_bot_notes = brief.is_some()
                    && inputs.first().is_some_and(|i| {
                        i.text.contains("## Standing notes\n")
                            && !i.text.contains("## Standing notes\n(none)")
                    });
                let recall_req = crate::memory::recall::TurnRecallRequest {
                    thread_id: self.id.clone(),
                    turn_id: Some(run_id.as_str().to_owned()),
                    memory_enabled: memory_settings.memory_enabled
                        && crate::bot::capabilities::personal_memory_access(&self.host, &self.id),
                    thread_kind: card.kind.clone(),
                    ceiling: self.host.inner.memory.thread_ceiling(&self.id),
                    incognito: false,
                    is_continuation: false,
                    is_bare_slash_command: is_slash,
                    bot_id: bot_profile.as_ref().map(|b| b.bot_id.as_str().to_owned()),
                    exclude_shared_memory:
                        !crate::bot::capabilities::effective_thread_capabilities(
                            &self.host, &self.id,
                        )
                        .personal_memory,
                    current_user_message: current_msg.to_owned(),
                    previous_user_message: prev_user_msg,
                    project_key: card.project_id.as_ref().map(|p| p.as_str().to_owned()),
                    cwd: Some(cwd.clone()),
                    prior_recall_turns,
                    brief_included_bot_notes,
                };
                let prior_chunks = prior_recalled_chunks.clone();
                let mut dedup_set = prior_recalled_chunks;
                let recalled_opt = if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst)
                {
                    None
                } else {
                    let notified = start_stop_notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                        None
                    } else {
                        tokio::select! {
                            biased;
                            () = &mut notified => None,
                            recalled = crate::memory::recall::recall_for_turn(
                                &self.host.inner.memory,
                                &recall_req,
                                &mut dedup_set,
                            ) => recalled,
                        }
                    }
                };
                if let Some(recalled) = recalled_opt
                    && let Some(last_input) = inputs.last_mut()
                {
                    recall_fence = Some((last_input.text.clone(), prior_chunks));
                    if last_input.text.is_empty() {
                        last_input.text = recalled.rendered_block.clone();
                    } else {
                        last_input.text.push_str("\n\n");
                        last_input.text.push_str(&recalled.rendered_block);
                    }
                    newly_recalled_keys = recalled
                        .chunks
                        .iter()
                        .map(|c| c.chunk_key.clone())
                        .collect();
                    pending_recall_receipt = Some((recall_req, recalled));
                    if let Some(live) = self.session.as_mut() {
                        live.recalled_chunks = dedup_set;
                    }
                }
            }
        }
        #[cfg(test)]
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
        #[cfg(test)]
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
        let current = self.host.inner.store.card(&self.id);
        let refusal = if let Some(current) = current.as_ref() {
            unsupported_plan_reason_now(&self.host, current).or_else(|| {
                let current_plan = effective_card_plan(&self.host, current);
                let sent_plan = matches!(
                    settings.interaction_mode,
                    goat2_contracts::ProviderInteractionMode::Plan
                );
                (current_plan != sent_plan
                    || current.engine.provider_instance_id != card.engine.provider_instance_id
                    || current.engine.runtime_mode != settings.runtime_mode)
                    .then(|| {
                        "thread configuration changed before turn start; retry the input".to_owned()
                    })
            })
        } else {
            None
        };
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
        let stopped_by_person = stopped_during_start.load(std::sync::atomic::Ordering::SeqCst);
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
                self.host
                    .inner
                    .memory
                    .receipts()
                    .configure_persistence_root(self.host.inner.memory.memory_root());
                self.host
                    .inner
                    .memory
                    .begin_turn_receipt(&self.id, run_id.as_str());
                if let Some(frozen) = &pending_provided_l1 {
                    crate::memory::context::record_frozen_l1_receipt(
                        &self.host.inner.memory,
                        &self.id,
                        Some(run_id.as_str()),
                        frozen,
                    );
                }
                let recalled_this_turn = if let Some((req, recalled)) = &pending_recall_receipt {
                    crate::memory::recall::record_recall_receipt(
                        &self.host.inner.memory,
                        req,
                        recalled,
                    );
                    true
                } else {
                    false
                };
                if self.host.inner.memory.receipts().has_receipts(&self.id) {
                    self.host
                        .inner
                        .memory
                        .receipts()
                        .persist_thread_receipts_async(
                            self.host.inner.memory.memory_root().to_path_buf(),
                            self.id.clone(),
                        );
                }
                if let Some(live) = self.session.as_mut() {
                    if pending_provided_l1.is_some() {
                        live.provided_receipt_recorded = true;
                    }
                    if recalled_this_turn {
                        live.recalled_turns_count = live.recalled_turns_count.saturating_add(1);
                    }
                    if let Some(msg) = &raw_user_query
                        && !msg.trim().is_empty()
                        && !crate::memory::recall::is_bare_slash_input(msg)
                    {
                        live.last_user_message = Some(msg.clone());
                    }
                    crate::memory::context::persist_session_memory_state(
                        self.host.inner.memory.memory_root().to_path_buf(),
                        self.id.clone(),
                        crate::memory::context::PersistedSessionMemoryState {
                            engine_ref: live.engine_ref.clone(),
                            frozen_l1: live.frozen_l1.clone(),
                            provided_receipt_recorded: live.provided_receipt_recorded,
                            recalled_chunks: live.recalled_chunks.iter().cloned().collect(),
                            recalled_turns_count: live.recalled_turns_count,
                            last_user_message: live.last_user_message.clone(),
                        },
                    );
                }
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
                    stopping: stopped_by_person,
                    no_cascade: false,
                    cascade_hold: false,
                    interrupted_by: stopped_by_person.then(|| {
                        Box::new(InterruptedBy {
                            reason: None,
                            stopped_by: Some(goat2_contracts::StoppedBy::Person),
                        })
                    }),
                    steers: RunSteers::default(),
                    digest_capture: Box::new(digest_capture),
                });
                if stopped_by_person {
                    self.set_held(true);
                    self.host.set_run_stop(&self.id, &accepted_run_id, false);
                    self.interrupt_or_fence(&accepted_turn_id).await;
                }
            }
            TurnStartResult::Declined { .. } | TurnStartResult::RefusedUnowned { .. }
                if stopped_by_person =>
            {
                if let Some((engine_ref, _)) = brief {
                    self.brief_due = Some(engine_ref);
                }
                let run_id_for_report = run_id.clone();
                let mut events = delivered(DeliveryOutcome::Declined);
                events.push(LogEvent::RunFinished(RunFinished {
                    stopped_by: Some(goat2_contracts::StoppedBy::Person),
                    token_usage: None,
                    run_id,
                    outcome: RunOutcome::Interrupted,
                    reason: Some("stopped".to_owned()),
                    model_unavailable: None,
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                self.set_held(true);
                drop(permit);
                self.phase = Phase::Idle;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Interrupted,
                    Some("stopped"),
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
                });
                // Keep finish_run's large state out of the reused-session start future: this
                // path is nested inside the actor handler on the worker's stack.
                Box::pin(self.finish_run(RunOutcome::KnownUnknown, Some(reason))).await;
                if stopped_by_person {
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
