//! Actor methods: helpers of [Actor::begin_run_inner], one phase of a turn's start each.

use super::*;

/// A prepared handoff: completed item, bot brief handoff ctx, fallback prompt, carryover error.
pub(super) type TurnHandoff = (
    Option<ItemCompleted>,
    Option<crate::bot::brief::HandoffContext>,
    Option<String>,
    Option<String>,
);

pub(super) type RecallReceipt = (
    crate::memory::recall::TurnRecallRequest,
    crate::memory::recall::TurnRecallOutput,
);

/// Runs `work` to its end unless Stop marks the start cancelled first (`stopped`, woken through
/// `notify` by [Host::stop_thread]); then `work` is dropped where it waits and this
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
    pub(super) pending_provided_l1: Option<crate::memory::context::FrozenL1Context>,
    pub(super) pending_recall_receipt: Option<RecallReceipt>,
    pub(super) pending_recalled_dedup: Option<std::collections::HashSet<(String, String)>>,
    pub(super) recall_fence: Option<String>,
}

impl Actor {
    /// The fork history this run still has to deliver (or why it cannot be loaded).
    pub(super) async fn portable_fork_payload(
        &mut self,
        card: &ThreadCard,
    ) -> Result<Option<crate::engine::EngineInput>, String> {
        let checkpoint_summary_pending = self
            .host
            .inner
            .store
            .fold(&self.id)
            .and_then(|fold| fold.pending_handoff)
            .is_some_and(|pending| {
                pending.strategy == goat2_contracts::HandoffStrategy::CheckpointSummary
            });
        let portable = if checkpoint_summary_pending
            || (!self.portable_delivered
                && card.latest_run_outcome == Some(goat2_contracts::LatestRunOutcome::Completed))
        {
            self.portable_delivered = true;
            Ok(None)
        } else if !self.portable_delivered {
            if let Some(lineage) = card.forked_from.clone() {
                let store = self.host.inner.store.clone();
                let target = self.id.clone();
                match tokio::task::spawn_blocking(move || {
                    goat2_host_ports::core::fork::portable_input::portable_fork_input(
                        store.as_ref(),
                        &target,
                        &lineage,
                    )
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
        // Only the full bot brief carries the handoff note; the restricted one has none.
        let consolidate_bot_handoff = card.kind == ThreadKind::Bot
            && self.brief_due.is_some()
            && pending_handoff.is_some()
            && crate::bot::capabilities::personal_memory_access(&self.host, &self.id);
        let mut bot_handoff_ctx: Option<crate::bot::brief::HandoffContext> = None;
        let mut fallback_handoff_prompt: Option<String> = None;
        let mut carryover_error: Option<String> = None;
        let handoff_completed = if let Some(pending) = pending_handoff {
            let now = crate::util::now_rfc3339();
            self.host.item_started(
                &self.id,
                Box::new(crate::core::handoff::pending_handoff_item(
                    &self.id, run_id, card, &pending, &now,
                )),
            );
            let store = self.host.inner.store.clone();
            let card_for_handoff = card.clone();
            let pending_for_handoff = pending.clone();
            let run_for_handoff = run_id.clone();
            let inputs_for_handoff = input_ids.to_vec();
            let values = self.host.inner.secrets.approval_values().clone();
            let secret_values = self.host.inner.providers.redaction_values();
            let prepared = match tokio::task::spawn_blocking(move || {
                goat2_host_ports::core::handoff::prepare_provider_handoff_with_secrets(
                    store.as_ref(),
                    &card_for_handoff,
                    &pending_for_handoff,
                    &run_for_handoff,
                    &inputs_for_handoff,
                    &values,
                    &secret_values,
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
                    } else if let Some(prompt_context) = &ready.prompt_context {
                        crate::core::handoff::prepend_handoff_context(prompt_context, inputs);
                    }
                    Some(crate::core::handoff::completed_handoff_item(
                        &self.id,
                        run_id,
                        card,
                        &pending,
                        Ok(ready),
                        self.host.inner.secrets.approval_values(),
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
                        self.host.inner.secrets.approval_values(),
                        &done_at,
                    ))
                }
            }
        } else {
            if eligible
                && let Some(carryover) = self
                    .host
                    .inner
                    .store
                    .fold(&self.id)
                    .and_then(|f| f.branch_state)
                    .and_then(|b| b.pending_carryover)
            {
                let (store, thread_id, run_id_c, input_ids_c) = (
                    self.host.inner.store.clone(),
                    self.id.clone(),
                    run_id.clone(),
                    input_ids.to_vec(),
                );
                let (values, secret_values) = (
                    self.host.inner.secrets.approval_values().clone(),
                    self.host.inner.providers.redaction_values(),
                );
                match tokio::task::spawn_blocking(move || {
                    goat2_host_ports::core::branch::prepare_branch_carryover(
                        store.as_ref(),
                        &thread_id,
                        &carryover.target_head_run_id,
                        &run_id_c,
                        &input_ids_c,
                        &values,
                        &secret_values,
                    )
                })
                .await
                {
                    Ok(Ok(Some(ctx))) => {
                        crate::core::handoff::prepend_handoff_context(&ctx, inputs);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(err)) => {
                        carryover_error = Some(format!("cannot prepare branch carryover: {err}"));
                    }
                    Err(err) => {
                        carryover_error = Some(format!("cannot prepare branch carryover: {err}"));
                    }
                }
            }
            None
        };
        (
            handoff_completed,
            bot_handoff_ctx,
            fallback_handoff_prompt,
            carryover_error,
        )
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
        let phone_access = super::phone_device_access(&self.host, &self.id).await;
        let current_caps = compute_live_capability_mask(
            &self.host,
            sess.has_goat_tools,
            sess.screen_capable,
            phone_access,
            &sess.provider_instance_id,
            sess.driver.driver_kind(),
            &live_settings,
        );
        // B-14: the bot's skill limits hold for live capability changes too.
        let scope = (self.host.inner.store.card(&self.id))
            .map(|c| crate::bot::tools::skill_scope(&self.host, &c))
            .unwrap_or_default();
        let current_caps = current_caps.keep_to_scope(&scope);
        if current_caps != prev_caps {
            if current_caps.has_expansion_from(prev_caps) {
                let data_dir = self.host.inner.opts.data_dir.clone();
                let delta = tokio::task::spawn_blocking(move || {
                    crate::skills::builtin::materialize_capability_delta_in_scope(
                        &data_dir,
                        prev_caps,
                        current_caps,
                        crate::mcp::listed,
                        &scope,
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
        let context_gate = super::ContextRecordGate::of(&self.host, &self.id);
        for q in batch {
            if context_gate.delivers(q) && !q.context_records.is_empty() {
                binding_hints.merge(super::turn_prep::hints_of(q));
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

    /// Starts turn-start parallel memory prewarming before the pre-run checkpoint/handoff work.
    #[allow(clippy::too_many_arguments)] // reason: captures turn policy and query inputs once for parallel prewarm
    pub(super) fn start_turn_memory_prewarm(
        &self,
        card: &ThreadCard,
        run_id: &RunId,
        batch: &[QueuedInput],
        eligible: bool,
        native_compact: bool,
        raw_user_query: Option<&str>,
        cwd: &str,
    ) -> (
        u64,
        crate::memory::LaunchMemoryCeiling,
        Option<crate::memory::recall::TurnMemoryPrewarm>,
    ) {
        let memory = self.host.inner.secrets.memory();
        let generation = memory.policy_generation_for(&self.id);
        let ceiling = memory.thread_ceiling(&self.id);
        if !eligible {
            return (generation, ceiling, None);
        }
        let Some(current_msg) = raw_user_query else {
            return (generation, ceiling, None);
        };
        let (prior_chunks, prior_recall_turns, prev_user_msg) = self
            .session
            .as_ref()
            .map(|live| {
                (
                    live.recalled_chunks.clone(),
                    live.recalled_turns_count,
                    live.last_user_message.clone(),
                )
            })
            .unwrap_or_default();
        let bot_profile = resolve_owning_bot(&self.host, card);
        let memory_settings = self.host.inner.settings.get();
        let is_slash = native_compact
            || crate::core::handoff::is_deferred_slash_command(batch)
            || crate::memory::recall::is_bare_slash_input(current_msg);
        let recall_req = crate::memory::recall::TurnRecallRequest {
            thread_id: self.id.clone(),
            turn_id: Some(run_id.as_str().to_owned()),
            memory_enabled: memory_settings.memory_enabled
                && crate::bot::capabilities::personal_memory_access(&self.host, &self.id),
            thread_kind: card.kind.clone(),
            ceiling,
            incognito: false,
            is_continuation: false,
            is_bare_slash_command: is_slash,
            bot_id: bot_profile.as_ref().map(|b| b.bot_id.as_str().to_owned()),
            exclude_shared_memory: !crate::bot::capabilities::effective_thread_capabilities(
                &self.host, &self.id,
            )
            .personal_memory,
            current_user_message: current_msg.to_owned(),
            previous_user_message: prev_user_msg,
            project_key: card.project_id.as_ref().map(|p| p.as_str().to_owned()),
            cwd: Some(cwd.to_owned()),
            prior_recall_turns,
            brief_included_bot_notes: false,
        };
        let allow_embed_prewarm =
            !goat2_host_kit::idle_reclaim::memory_pressure_active(&self.host.pressure());
        let prewarm = crate::memory::recall::TurnMemoryPrewarm::start_with_embed_prewarm(
            Arc::clone(memory),
            recall_req,
            prior_chunks,
            generation,
            ceiling,
            allow_embed_prewarm,
        );
        (generation, ceiling, Some(prewarm))
    }

    /// Awaits the parallel turn-start memory prewarm and appends `<recalled_memories>` to inputs.
    #[allow(clippy::too_many_arguments)] // reason: collects prewarmed recall with live brief/isolation/stop guards
    pub(super) async fn finish_turn_memory_prewarm(
        &self,
        prewarm: Option<crate::memory::recall::TurnMemoryPrewarm>,
        eligible: bool,
        card: &ThreadCard,
        brief_present: bool,
        inputs: &mut [crate::engine::EngineInput],
        stopped_during_start: &std::sync::atomic::AtomicBool,
        start_stop_notify: &tokio::sync::Notify,
    ) -> TurnRecall {
        let pending_provided_l1 = if eligible {
            self.session
                .as_ref()
                .filter(|live| !live.provided_receipt_recorded)
                .and_then(|live| live.frozen_l1.clone())
        } else {
            None
        };
        let Some(prewarm) = prewarm else {
            return TurnRecall {
                pending_provided_l1,
                pending_recall_receipt: None,
                pending_recalled_dedup: None,
                recall_fence: None,
            };
        };
        let brief_included_bot_notes = brief_present
            && inputs.first().is_some_and(|i| {
                i.text.contains("## Standing notes\n")
                    && !i.text.contains("## Standing notes\n(none)")
            });
        let current_exclude_shared =
            !crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .personal_memory;
        let current_bot_id =
            resolve_owning_bot(&self.host, card).map(|b| b.bot_id.as_str().to_owned());
        let Some(ready) = prewarm
            .finish(
                eligible,
                brief_included_bot_notes,
                current_exclude_shared,
                current_bot_id.as_deref(),
                stopped_during_start,
                start_stop_notify,
            )
            .await
        else {
            return TurnRecall {
                pending_provided_l1,
                pending_recall_receipt: None,
                pending_recalled_dedup: None,
                recall_fence: None,
            };
        };
        let recall_fence = crate::memory::recall::append_recalled_block_to_inputs(
            inputs,
            &ready.output.rendered_block,
        );
        let (pending_recall_receipt, pending_recalled_dedup) = if recall_fence.is_some() {
            (
                Some((ready.req, ready.output)),
                Some(ready.updated_dedup_set),
            )
        } else {
            (None, None)
        };
        TurnRecall {
            pending_provided_l1,
            pending_recall_receipt,
            pending_recalled_dedup,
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
        let refusal = current.as_ref().and_then(|current| {
            unsupported_plan_reason_now(&self.host, current)
                .or_else(|| crate::bot::tools::refusal(&self.host, current))
                .or_else(|| {
                    // After the inputs were built: a side chat's parent text is already in them.
                    self.host
                        .thread_transfer_refusal(&self.id, &settings.model_selection)
                        .map(|refusal| refusal.message())
                })
                .or_else(|| {
                    let current_plan = effective_card_plan(&self.host, current);
                    let sent_plan = matches!(
                        settings.interaction_mode,
                        goat2_contracts::ProviderInteractionMode::Plan
                    );
                    (current_plan != sent_plan
                        || current.engine.provider_instance_id != card.engine.provider_instance_id
                        || current.engine.runtime_mode != settings.runtime_mode)
                        .then(|| {
                            "thread configuration changed before turn start; retry the input"
                                .to_owned()
                        })
                })
        });
        (current, refusal)
    }

    /// The memory receipts and session memory state of an accepted turn.
    pub(super) fn record_accepted_turn_memory(
        &mut self,
        run_id: &RunId,
        pending_provided_l1: &Option<crate::memory::context::FrozenL1Context>,
        pending_recall_receipt: &Option<RecallReceipt>,
        pending_recalled_dedup: Option<std::collections::HashSet<(String, String)>>,
        raw_user_query: &Option<String>,
    ) {
        self.host
            .inner
            .secrets
            .memory()
            .receipts()
            .configure_persistence_root(self.host.inner.secrets.memory().memory_root());
        self.host
            .inner
            .secrets
            .memory()
            .begin_turn_receipt(&self.id, run_id.as_str());
        if let Some(frozen) = pending_provided_l1 {
            crate::memory::context::record_frozen_l1_receipt(
                self.host.inner.secrets.memory(),
                &self.id,
                Some(run_id.as_str()),
                frozen,
            );
        }
        let recalled_this_turn = if let Some((req, recalled)) = pending_recall_receipt {
            crate::memory::recall::record_recall_receipt(
                self.host.inner.secrets.memory(),
                req,
                recalled,
            );
            true
        } else {
            false
        };
        if self
            .host
            .inner
            .secrets
            .memory()
            .receipts()
            .has_receipts(&self.id)
        {
            self.host
                .inner
                .secrets
                .memory()
                .receipts()
                .persist_thread_receipts_async(
                    self.host.inner.secrets.memory().memory_root().to_path_buf(),
                    self.id.clone(),
                );
        }
        if let Some(live) = self.session.as_mut() {
            if let Some(dedup) = pending_recalled_dedup {
                live.recalled_chunks = dedup;
            }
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
                self.host.inner.secrets.memory().memory_root().to_path_buf(),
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
