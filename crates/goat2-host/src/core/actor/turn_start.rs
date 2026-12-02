use goat2_contracts::{
    ChildResultStatus, DeliveredAs, DeliveryOutcome, EngineTurnRef, InputChanged, InputDelivered,
    InputId, InputSource, LogEvent, QueuedInput, RunAccepted, RunFinished, RunId, RunOutcome,
    RunStarted, ThreadId, ThreadKind,
};

use super::Actor;
use super::phase::{ActorPhase, RunSteers, RunningState, StartingTurnState, start_failed_hold};
use crate::core::sched::RunPermit;
use crate::core::side_chat::{engine_inputs, live_answers};
use crate::engine::{TurnSettings, TurnStartResult};
use crate::util::new_id;
use crate::worktree::lease::SharedHold;

fn portable_fork_input(
    store: &dyn crate::store::ThreadStore,
    target: &ThreadId,
    lineage: &goat2_contracts::ForkedFrom,
) -> Result<Option<crate::engine::EngineInput>, String> {
    let target_lines = crate::core::fork::source::read_source_lines(store, target)
        .map_err(|err| err.message.clone())?;
    let created = target_lines
        .first()
        .filter(|line| line.seq == 1)
        .and_then(|line| match &line.event {
            LogEvent::ThreadCreated(created) => Some(created),
            _ => None,
        })
        .ok_or_else(|| "cannot read fork target creation".to_string())?;
    if created.engine_ref.is_some()
        || target_lines
            .iter()
            .any(|line| matches!(line.event, LogEvent::RunAccepted(_)))
    {
        return Ok(None);
    }
    let lines = crate::core::fork::source::read_source_lines(store, &lineage.thread_id)
        .map_err(|err| err.message.clone())?;
    let text = crate::core::fork::history::portable_context(store, lineage, &lines, None)
        .map_err(|err| err.message.clone())?;
    Ok(Some(crate::engine::EngineInput {
        input_id: InputId::new(new_id("fork_context")),
        text,
        attachments: Vec::new(),
    }))
}

impl Actor {
    /// Applies `$skill` turn injection (built-in named skills + host global skills +
    /// workspace/user global skills) and `[GOAT: ...]` sender attribution to each engine input
    /// before dispatch. Persisted `InputAccepted.text` is never mutated.
    ///
    /// Preserves any leading `<side_chat>` prefix produced by `side_chat::engine_inputs` while
    /// scanning `$skill` mentions strictly from the authored `QueuedInput::text` (never from
    /// `<parent_thread>` reference blocks).
    pub(super) async fn apply_turn_skills_and_sender(
        &self,
        cwd: &str,
        batch: &[QueuedInput],
        inputs: &mut [crate::engine::EngineInput],
    ) {
        if batch.is_empty() || inputs.is_empty() {
            return;
        }
        let settings = self.host.inner.settings.get();
        let skills = self.host.inner.skills.clone();
        let data_dir = self.host.inner.opts.data_dir.clone();
        let home_dir = self.host.inner.opts.skills_home_dir.clone();
        let cwd_path = (!cwd.is_empty()).then(|| std::path::PathBuf::from(cwd));
        let disabled_global = settings.disabled_global_skills.clone();
        let disabled_builtin = settings.disabled_built_in_skills.clone();
        let active_driver = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|card| {
                self.host
                    .inner
                    .providers
                    .instance(card.engine.provider_instance_id.as_str())
                    .map(|inst| inst.driver)
            })
            .or_else(|| {
                self.session
                    .live
                    .as_ref()
                    .map(|s| s.driver.driver_kind().to_owned())
            });
        let active_source = active_driver
            .as_deref()
            .and_then(crate::skills::skill_source_for_driver);
        let pairs: Vec<(QueuedInput, String)> = batch
            .iter()
            .zip(inputs.iter())
            .map(|(q, eng)| (q.clone(), eng.text.clone()))
            .collect();
        let transformed = tokio::task::spawn_blocking(move || {
            let effective_cwd =
                crate::skills::effective_workspace_cwd(cwd_path.as_deref(), home_dir.as_deref());
            let discovered_roots = crate::skills::discover_skill_roots_for_driver(
                &data_dir,
                cwd_path.as_deref(),
                home_dir.as_deref(),
                active_source,
                true,
            );
            let ctx = crate::skills::TurnSkillContext {
                disabled_global_skills: &disabled_global,
                disabled_built_in_skills: &disabled_builtin,
                search_roots: &[],
                discovered_roots: &discovered_roots,
                workspace_boundary: effective_cwd,
            };
            pairs
                .into_iter()
                .map(|(q, eng_text)| {
                    let prefix_len = if eng_text.ends_with(&q.text) {
                        eng_text.len() - q.text.len()
                    } else {
                        0
                    };
                    let leading_prefix = &eng_text[..prefix_len];
                    // Only locally authored user prompts (`InputSource::User`) or explicit
                    // agent-sent prompts may trigger `$skill` injection; remote Slack messages
                    // (`InputSource::Slack`), child completion wakes (`InputSource::Child`), and
                    // host-generated system wakes (`InputSource::System` with `created_by: None`)
                    // embed untrusted text and must never expand `$skill` tokens.
                    let allow_skills = matches!(q.source, InputSource::User)
                        || matches!(q.created_by, Some(goat2_contracts::Actor::Agent));
                    let with_skills = if allow_skills {
                        skills.prepare_turn_text(&q.text, &ctx, crate::mcp::listed)
                    } else {
                        q.text.clone()
                    };
                    let sender = crate::core::instructions::MessageSender::from_queued(&q);
                    let framed =
                        crate::core::instructions::with_message_sender_note(&sender, &with_skills);
                    if leading_prefix.is_empty() {
                        framed
                    } else {
                        format!("{leading_prefix}{framed}")
                    }
                })
                .collect::<Vec<String>>()
        })
        .await;
        if let Ok(texts) = transformed {
            for (eng, text) in inputs.iter_mut().zip(texts) {
                eng.text = text;
            }
        }
    }

    pub(super) async fn begin_run(
        &mut self,
        permit: RunPermit,
        workspace_hold: SharedHold,
        engine_ref: Option<goat2_contracts::EngineRef>,
    ) {
        let mut batch = self.batch_from(&self.pending());
        // A queued start's pick is consumed by this start, whatever happens to it.
        let selected = self.queue.start_only.take().is_some();
        // A continuation never shares a batch: start_continuation takes it alone, and inside a
        // larger batch it would go out with start_turn as a prompt. First: it runs alone;
        // later: the batch stops before it.
        if let Some(at) = batch.iter().position(|q| {
            self.queue
                .continuations
                .iter()
                .any(|(id, _)| *id == q.input_id)
        }) {
            batch.truncate(at.max(1));
        }
        if batch.is_empty() || (self.queue.held && !selected) {
            return;
        }
        // A follow-up that is not an automatic wake leaves an end-of-turn settle undone (v1
        // ThreadSettlementAfterRun.ts:37-56).
        if self.settle.after.as_ref().is_some_and(|s| s.run_done) {
            let continuations: Vec<InputId> = self
                .queue
                .continuations
                .iter()
                .map(|(i, _)| i.clone())
                .collect();
            if !batch
                .iter()
                .all(|q| crate::thread_actions::rules::is_automatic(q, &continuations))
            {
                self.settle.after = None;
            }
        }
        // A continuation the engine offered runs alone, through start_continuation; it is
        // consumed by this start whatever the engine answers.
        let continuation = match batch.as_slice() {
            [only] => self
                .queue
                .continuations
                .iter()
                .find(|(id, _)| *id == only.input_id)
                .map(|(_, key)| key.clone()),
            _ => None,
        };
        if continuation.is_some() {
            self.queue
                .continuations
                .retain(|(id, _)| *id != batch[0].input_id);
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        // Never write `run.started` or start an engine while a `revert_checkpoint` restore is
        // mutating this folder (R2 P1-1): wait with no timeout budget until the restore finishes.
        self.host
            .inner
            .checkpoints
            .wait_while_restoring(&card.engine.cwd)
            .await;
        let run_id = RunId::new(new_id("run"));
        let input_ids: Vec<InputId> = batch.iter().map(|q| q.input_id.clone()).collect();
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
            return;
        }
        if selected && let Some(reply) = self.queue.start_reply.take() {
            let _ = reply.send(Ok(Some(run_id.clone())));
        }
        let Some((session, driver)) = self
            .session
            .live
            .as_ref()
            .map(|s| (s.session.clone(), s.driver.clone()))
        else {
            return;
        };
        // The folder before the run, when its checkpoint is missing (lane P3-D, v1
        // RunExecutionBaseline.ts): bounded by v1's 5 s budget, never fails the run.
        self.host
            .inner
            .checkpoints
            .before_run_with(&self.id, &card.engine.cwd, &run_id, previous_run)
            .await;
        let settings = TurnSettings {
            run_id: Some(run_id.clone()),
            model_selection: card.engine.model_selection.clone(),
            runtime_mode: card.engine.runtime_mode.clone(),
        };
        // A completed run proves the engine accepted this fork's context before this start.
        // Other outcomes may be declines, so retain the log check for those cases.
        let portable = if !self.fork.portable_delivered
            && card.latest_run_outcome == Some(goat2_contracts::LatestRunOutcome::Completed)
        {
            self.fork.portable_delivered = true;
            Ok(None)
        } else if !self.fork.portable_delivered {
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
                self.fork.portable_delivered = true;
                Ok(None)
            }
        } else {
            Ok(None)
        };
        if matches!(portable, Ok(None)) {
            self.fork.portable_delivered = true;
        }
        let host = &self.host;
        let mut inputs = engine_inputs(
            &host.inner.store,
            card.side_chat_of.as_ref(),
            &batch,
            |parent| live_answers(host, parent),
        )
        .await;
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
        let pending_handoff = if continuation.is_none()
            && portable.is_ok()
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
        let consolidate_bot_handoff = card.kind == ThreadKind::Bot
            && self.session.brief_due.is_some()
            && pending_handoff.is_some();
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
                    } else if let Some(prompt_context) = &ready.prompt_context {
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
        let brief = self.session.brief_due.take().and_then(|engine_ref| {
            crate::bot::apply_brief(
                &self.host,
                &card,
                &engine_ref,
                &mut inputs,
                raw_user_query.as_deref(),
                bot_handoff_ctx.as_ref(),
            )
            .map(|b| (engine_ref, b))
        });
        if brief.is_none()
            && let Some(prompt_context) = &fallback_handoff_prompt
        {
            crate::core::handoff::prepend_handoff_context(prompt_context, &mut inputs);
        }
        // Bound before the engine can call goat_send_to_user for this run (the start window).
        crate::bot::inputs_bound(&self.host, &run_id, &input_ids);
        let (pgen, slot) = (self.session.pgen, permit.slot());
        let gated = continuation.is_none() && session.reports_turn_started();
        // The TurnStarted promise covers start_turn only; a continuation start publishes early.
        if gated {
            // The engine names the turn GOAT started (EngineEvent::TurnStarted, bound by the
            // event-forwarding task): until then the agent's GOAT calls wait, bounded, instead
            // of counting for this run, since during Codex's start guard an older turn GOAT
            // stopped can still call with this engine process's token (E-RACE). Residual: such
            // a call that arrives within turn_started_hold before this turn's TurnStarted is
            // bound to this run.
            self.host.open_start_gate(&self.id, &run_id, pgen, slot);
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
                rt.screen_turn_id = None;
                rt.run_slot = Some(slot);
                rt.session_alive = true;
                rt.process_generation = pgen;
            });
        }
        // Enter `StartingTurn` before awaiting the engine's start response (H4/H6).
        self.phase = ActorPhase::StartingTurn(StartingTurnState {
            run_id: run_id.clone(),
            permit,
            workspace_hold,
            gated,
        });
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
            self.queue
                .continuations
                .push((batch[0].input_id.clone(), key.clone()));
        }
        let result = match portable {
            Err(reason) => TurnStartResult::Declined { reason },
            Ok(_) => match &continuation {
                Some(key) => session.start_continuation(key, inputs, &settings).await,
                None => session.start_turn(inputs, &settings).await,
            },
        };
        // Declined, refused or unknown: the turn never ran for GOAT, so held calls are refused.
        // Accepted alone binds nothing: TurnStarted (or the turn's end) settles the gate.
        let was_gated = matches!(&self.phase, ActorPhase::StartingTurn(s) if s.gated);
        if was_gated && !matches!(result, TurnStartResult::Accepted { .. }) {
            self.host.refuse_start_gate(&self.id, &run_id);
        }
        match result {
            TurnStartResult::Accepted { turn_id } => {
                // G15, v1 parity (owner 2026-11-30): the turn is accepted, so this run no longer
                // counts as starting and gives back the critical-pressure slot now; the next
                // waiting run is admitted at once. v1 frees its critical start lane at this same
                // point (EffectOutbox.ts:215-219 with RunExecutionService.ts:1900-1906
                // @916b5ccc1b2, see RunSlot::turn_accepted). The run keeps its run slot.
                if let ActorPhase::StartingTurn(starting) = &self.phase {
                    starting.permit.turn_accepted();
                }
                let mut events = vec![LogEvent::RunAccepted(RunAccepted {
                    run_id: run_id.clone(),
                    engine_turn_ref: EngineTurnRef {
                        driver,
                        id: turn_id.clone(),
                    },
                })];
                events.extend(delivered(DeliveryOutcome::Accepted));
                if let Some(handoff_item) = handoff_completed {
                    events.push(LogEvent::ItemCompleted(Box::new(handoff_item)));
                }
                if self.append(events).is_some() {
                    self.fork.portable_delivered = true;
                } else {
                    self.host.running_items_clear(&self.id);
                    // `append` tripped the fence and already transitioned `StartingTurn` -> `Fenced`.
                    return;
                }
                self.forget_settled_turn();
                self.session
                    .turn_runs
                    .push_back((turn_id.clone(), run_id.clone()));
                if let Some((_, brief)) = brief {
                    crate::bot::brief_taken(&self.host, brief);
                }
                let ActorPhase::StartingTurn(StartingTurnState {
                    run_id,
                    permit,
                    workspace_hold,
                    ..
                }) = std::mem::replace(&mut self.phase, ActorPhase::Idle)
                else {
                    return;
                };
                self.phase = ActorPhase::Running(RunningState {
                    run_id,
                    turn_id: Some(turn_id),
                    permit,
                    workspace_hold,
                    engine_requests: Vec::new(),
                    signins: Vec::new(),
                    usage: None,
                    steered: Vec::new(),
                    steers: RunSteers::default(),
                });
            }
            TurnStartResult::RefusedUnowned { reason } => {
                crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
                if let Some((engine_ref, _)) = brief {
                    self.session.brief_due = Some(engine_ref);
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
                }));
                self.end_unstarted_run(&run_id_for_report, |_| events).await;
                self.after_run(
                    Some(run_id_for_report),
                    ChildResultStatus::Failed,
                    Some(&reason),
                )
                .await;
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            TurnStartResult::Declined { reason } if continuation.is_some() && !portable_failed => {
                if let Some((engine_ref, _)) = brief {
                    self.session.brief_due = Some(engine_ref);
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
                    self.session.brief_due = Some(engine_ref);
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
                        vec![start_failed_hold(&run_id)]
                    };
                    events.push(LogEvent::RunFinished(RunFinished {
                        stopped_by: None,
                        token_usage: None,
                        run_id,
                        outcome: RunOutcome::Failed,
                        reason: Some(reason),
                    }));
                    events
                })
                .await;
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
                    self.session.brief_due = Some(engine_ref);
                }
                // Settles `StartingTurn` directly via `finish_run(KnownUnknown)` without entering
                // a synthetic `Running` phase (H6).
                self.finish_run(RunOutcome::KnownUnknown, Some(reason))
                    .await;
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
