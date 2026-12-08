//! Actor methods: helpers of [Actor::begin_run_inner], one phase of a turn's start each.

use super::*;

/// A prepared handoff: its completed item, the bot brief's handoff context, the fallback prompt.
pub(super) type TurnHandoff = (
    Option<ItemCompleted>,
    Option<crate::bot::brief::HandoffContext>,
    Option<String>,
);

pub(super) type RecallReceipt = (
    crate::memory::recall::TurnRecallRequest,
    crate::memory::recall::TurnRecallOutput,
);

/// Runs `work` to its end unless Stop marks the start cancelled first (`stopped`, woken through
/// `notify` by [Host::stop_pending_start]); then `work` is dropped where it waits and this
/// returns false. A Stop already marked before the first poll drops it unpolled.
pub(super) async fn run_unless_stopped(
    stopped: &std::sync::atomic::AtomicBool,
    notify: &tokio::sync::Notify,
    work: impl std::future::Future<Output = ()>,
) -> bool {
    tokio::pin!(work);
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if stopped.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        tokio::select! {
            () = &mut work => return true,
            () = &mut notified => {}
        }
    }
}

/// A start's pre-run checkpoint task. Aborted when the start itself is dropped (the host shutting
/// down drops the actor mid-start, as it dropped the inline wait before); a start that stops
/// waiting for it takes it out ([Self::0]) so it runs to its end.
pub(super) struct AbortOnDrop(pub(super) Option<tokio::task::JoinHandle<()>>);

impl AbortOnDrop {
    /// Waits for the task's end; a panic in it is logged, never raised in the actor.
    pub(super) async fn join(&mut self) {
        if let Some(task) = self.0.as_mut()
            && let Err(error) = task.await
        {
            tracing::warn!(%error, "the pre-run checkpoint task failed");
        }
        // A finished handle is never polled again: dropping it below is a no-op abort.
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

/// Clears a start's stop registration ([Host::set_start_hold_pending]) when the start is dropped
/// before it clears the registration itself; [Self::disarm] once it has.
pub(super) struct StartWatchGuard {
    host: Host,
    thread: ThreadId,
    run_id: RunId,
    armed: bool,
}

impl StartWatchGuard {
    pub(super) fn new(host: &Host, thread: &ThreadId, run_id: &RunId) -> Self {
        Self {
            host: host.clone(),
            thread: thread.clone(),
            run_id: run_id.clone(),
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StartWatchGuard {
    fn drop(&mut self) {
        if self.armed {
            self.host
                .clear_start_hold_pending(&self.thread, Some(&self.run_id));
        }
    }
}

/// This turn's recalled memory, recorded only once the turn is accepted.
pub(super) struct TurnRecall {
    pub(super) newly_recalled_keys: Vec<(String, String)>,
    pub(super) pending_provided_l1: Option<crate::memory::context::FrozenL1Context>,
    pub(super) pending_recall_receipt: Option<RecallReceipt>,
    /// P0-01.8: the input's text before the recalled block, the session's recalled chunks
    /// before this turn.
    pub(super) recall_fence: Option<(String, std::collections::HashSet<(String, String)>)>,
}

impl Actor {
    /// The fork history this run still has to deliver (or why it cannot be loaded).
    pub(super) async fn portable_fork_payload(
        &mut self,
        card: &ThreadCard,
    ) -> Result<Option<crate::engine::EngineInput>, String> {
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
        portable
    }

    /// G16 H2: prepares the pending provider-switch handoff for this run, if one is due:
    /// (its completed item, the bot brief's handoff context, the fallback prompt).
    pub(super) async fn prepare_turn_handoff(
        &self,
        eligible: bool,
        card: &ThreadCard,
        run_id: &RunId,
        input_ids: &[InputId],
        context_awareness: bool,
        inputs: &mut [crate::engine::EngineInput],
    ) -> TurnHandoff {
        let pending_handoff = if eligible {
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
                    &self.id, run_id, card, &pending, &now,
                )),
            );
            let store = self.host.inner.store.clone();
            let thread_id = self.id.clone();
            let card_for_handoff = card.clone();
            let pending_for_handoff = pending.clone();
            let run_for_handoff = run_id.clone();
            let inputs_for_handoff = input_ids.to_vec();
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
                        crate::core::handoff::prepend_handoff_context(prompt_context, inputs);
                    }
                    Some(crate::core::handoff::completed_handoff_item(
                        &self.id,
                        run_id,
                        card,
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
                        run_id,
                        card,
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
        (handoff_completed, bot_handoff_ctx, fallback_handoff_prompt)
    }

    /// The capability mask to commit once this turn is accepted, after prepending any
    /// capability delta block to the first input.
    pub(super) async fn live_capability_update(
        &self,
        inputs: &mut [crate::engine::EngineInput],
    ) -> Option<crate::skills::builtin::SessionCapabilityMask> {
        let mut pending_caps_update: Option<crate::skills::builtin::SessionCapabilityMask> = None;
        let sess = self.session.as_ref()?;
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
        pending_caps_update
    }

    /// Screen binding hints from this batch's trusted context records.
    pub(super) fn screen_binding_hints(
        &self,
        batch: &[QueuedInput],
    ) -> crate::screen::ScreenBindingHints {
        let mut binding_hints = crate::screen::ScreenBindingHints::default();
        for q in batch {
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
        binding_hints
    }

    /// Publishes a starting run for the MCP checks before its engine reports TurnStarted.
    pub(super) fn publish_starting_run(
        &self,
        run_id: &RunId,
        pgen: u64,
        slot: Arc<crate::core::sched::RunSlot>,
        binding_hints: crate::screen::ScreenBindingHints,
    ) {
        self.host.runtime_update(&self.id, |rt| {
            if rt.active_run.as_ref() != Some(run_id) {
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

    /// Memory v2 §4.1 + §4.2: appends this turn's recalled memories to the last input.
    #[allow(clippy::too_many_arguments)] // reason: the recall phase reads this many values of the start, kept as they were inline
    pub(super) async fn recall_turn_memory(
        &mut self,
        eligible: bool,
        card: &ThreadCard,
        run_id: &RunId,
        batch: &[QueuedInput],
        native_compact: bool,
        brief_present: bool,
        raw_user_query: Option<&str>,
        cwd: &str,
        inputs: &mut [crate::engine::EngineInput],
        stopped_during_start: &std::sync::atomic::AtomicBool,
        start_stop_notify: &tokio::sync::Notify,
    ) -> TurnRecall {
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
        if eligible {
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

            if let Some(current_msg) = raw_user_query {
                let bot_profile = resolve_owning_bot(&self.host, card);
                let memory_settings = self.host.inner.settings.get();
                let is_slash = native_compact
                    || crate::core::handoff::is_deferred_slash_command(batch)
                    || crate::memory::recall::is_bare_slash_input(current_msg);
                let brief_included_bot_notes = brief_present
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
                    cwd: Some(cwd.to_owned()),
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
        TurnRecall {
            newly_recalled_keys,
            pending_provided_l1,
            pending_recall_receipt,
            recall_fence,
        }
    }

    /// Why the turn must not start now: the card is gone or its configuration changed.
    pub(super) fn turn_start_refusal(
        &self,
        card: &ThreadCard,
        settings: &TurnSettings,
    ) -> (Option<ThreadCard>, Option<String>) {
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
        (current, refusal)
    }

    /// The memory receipts and session memory state of an accepted turn.
    pub(super) fn record_accepted_turn_memory(
        &mut self,
        run_id: &RunId,
        pending_provided_l1: &Option<crate::memory::context::FrozenL1Context>,
        pending_recall_receipt: &Option<RecallReceipt>,
        raw_user_query: &Option<String>,
    ) {
        self.host
            .inner
            .memory
            .receipts()
            .configure_persistence_root(self.host.inner.memory.memory_root());
        self.host
            .inner
            .memory
            .begin_turn_receipt(&self.id, run_id.as_str());
        if let Some(frozen) = pending_provided_l1 {
            crate::memory::context::record_frozen_l1_receipt(
                &self.host.inner.memory,
                &self.id,
                Some(run_id.as_str()),
                frozen,
            );
        }
        let recalled_this_turn = if let Some((req, recalled)) = pending_recall_receipt {
            crate::memory::recall::record_recall_receipt(&self.host.inner.memory, req, recalled);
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
            if let Some(msg) = raw_user_query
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
    }
}
