//! Actor methods: Accepting new input: admission flow, runtime-mode guards, and queue/steer handoff.

use super::resolve::err_refusal;
use super::*;
use goat2_host_kit::media_turn::input_summary;
use goat2_host_ports::bot::hub_files;

#[path = "accept/policy.rs"]
mod policy;

fn caller_inactive_refusal() -> Refusal {
    Refusal::passing(
        Reason::NoActiveRun,
        "the calling run is no longer active, so nothing was written",
    )
}

impl Actor {
    /// Accept a usage-limit retry input under a deterministic `retry_input_id` (persisted on
    /// `QueuedInput.input_id` so partial-admission holds and single-run replay grouping survive
    /// checkpoints, compaction and restarts). Timer-driven auto-resume passes `automatic = true`
    /// so it never clears a manual snooze; manual `RetryThread` passes `automatic = false`.
    #[inline(never)]
    pub(super) fn accept_with_retry(
        &mut self,
        input: NewInput,
        retry_input_id: InputId,
        automatic: bool,
    ) -> BoxFuture<'_, Result<InputAck, Refusal>> {
        Box::pin(self.accept_with_ceiling_inner(
            input,
            Vec::new(),
            automatic,
            None,
            None,
            None,
            Some(retry_input_id),
            None,
            None,
        ))
    }

    #[inline(never)]
    pub(super) fn accept_with_ceiling<'a>(
        &'a mut self,
        input: NewInput,
        pre: Vec<LogEvent>,
        automatic: bool,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
        child_report: Option<(&'a ChildOutcome, &'a str)>,
        approved: Option<&'a crate::bot::escalation::Pending>,
    ) -> BoxFuture<'a, Result<InputAck, Refusal>> {
        Box::pin(self.accept_with_ceiling_inner(
            input,
            pre,
            automatic,
            runtime_mode_ceiling,
            child_report,
            approved,
            None,
            None,
            None,
        ))
    }

    // discipline-allow: suppression-reason internal admission helper shared by accept_with_ceiling and accept_with_retry
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn accept_with_ceiling_inner(
        &mut self,
        input: NewInput,
        pre: Vec<LogEvent>,
        automatic: bool,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
        child_report: Option<(&ChildOutcome, &str)>,
        approved: Option<&crate::bot::escalation::Pending>,
        retry_input_id: Option<InputId>,
        resume: Option<goat2_host_ports::core::persistence::ResumeGuard>,
        ui: Option<UiSend>,
    ) -> Result<InputAck, Refusal> {
        if matches!(input.from, InputSource::System)
            && let Some(origin) = input
                .client_request_id
                .strip_prefix("guard:fake-async-promise:")
            && crate::bot::guards::nudge_is_stale(&self.host, &self.id, &RunId::new(origin))
        {
            return Err(Refusal::passing(
                Reason::NotAllowed,
                "promise guard superseded by a human message",
            ));
        }
        if matches!(input.from, InputSource::System)
            && self
                .host
                .bot_runtime()
                .held_wake_is_stale(&self.host, &input.client_request_id)
        {
            return Err(Refusal::passing(
                Reason::NotAllowed,
                "the results this wake asks for were told meanwhile",
            ));
        }
        // A mode this build does not know never reaches the log, from any sender.
        if matches!(input.mode, Some(InputMode::Unknown(_))) {
            return Err(unknown_send_mode());
        }
        // A fenced thread would never run it: refused, never accepted silently.
        if self.is_fenced() {
            if input
                .caller_run
                .as_ref()
                .is_some_and(|caller| caller.thread_id == self.id)
            {
                return Err(caller_inactive_refusal());
            }
            return Err(fenced_refusal());
        }
        if matches!(self.phase, Phase::Idle) && self.deferred_bot_switch.is_some() {
            self.apply_deferred_bot_switch().await;
        }
        // Pre-fence scheduled-origin check pinned to the exact active RunId (never awaited under
        // `send_fence_read()`). `validate_message_policy` re-verifies exact RunId match under fence.
        let is_mcp_agent_send = runtime_mode_ceiling.is_some()
            && matches!(input.created_by, Some(goat2_contracts::Actor::Agent))
            && input.sender_thread_id.is_some()
            && matches!(
                input.creation_source,
                Some(goat2_contracts::CreationSource::Mcp)
            );
        let verified_non_scheduled_run = if is_mcp_agent_send
            && approved.is_none()
            && let Some(sender_id) = input.sender_thread_id.as_ref()
            && let Some(active_run) = input
                .caller_run
                .as_ref()
                .map(|run| run.run_id.clone())
                .or_else(|| self.host.runtime_of(sender_id).and_then(|rt| rt.active_run))
            && crate::bot::capabilities::eligible_and_not_scheduled(
                &self.host,
                sender_id,
                &active_run,
            )
            .await
        {
            Some(active_run)
        } else {
            None
        };
        // Capability and tool profile writes hold this fence exclusively. Keep it through the
        // admission write so a policy cannot change after the recheck but before the input lands.
        let capability_fence = if is_mcp_agent_send {
            Some(self.host.inner.secrets.memory().send_fence_read().await)
        } else {
            None
        };
        let card = self
            .card()
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if capability_fence.is_some()
            && let Some(sender_id) = input.sender_thread_id.as_ref()
        {
            self.validate_message_policy(
                &input,
                &card,
                sender_id,
                approved,
                verified_non_scheduled_run.as_ref(),
            )?;
        }
        if let Some(ui) = ui {
            crate::core::commands::send_owner::check_send_owner(
                &self.host,
                &self.id,
                ui.expected_pool_owner.as_deref(),
            )?;
        }
        // After the last wait before the input is written: inside a fenced message, the Pool
        // brain deadline still holds.
        if let Some(refused) = brain_refusal() {
            return Err(refused);
        }
        if let Some(ref ceiling) = runtime_mode_ceiling {
            for mode in [Some(&card.engine.runtime_mode), self.turn_runtime_mode()]
                .into_iter()
                .flatten()
            {
                super::resolve::check_runtime_mode_ceiling(&self.id, mode, ceiling)?;
            }
        }
        // A Plan thread hands instructions only to threads in Plan (GOAT 1 resolveInteractionMode on
        // thread.send, OrchestratorMcpService.ts:3427). Checked under this thread's own admission, so
        // a sender or target whose mode changed after the router's Plan fence cannot slip through.
        if matches!(input.created_by, Some(goat2_contracts::Actor::Agent))
            && let Some(sender) = input.sender_thread_id.as_ref()
            && sender != &self.id
            && self.host.is_thread_in_plan_mode(sender)
            && !self.host.is_thread_in_plan_mode(&self.id)
            && !self.host.inner.store.card(sender).is_some_and(|card| {
                card.kind == goat2_contracts::ThreadKind::Worker
                    && card
                        .parent
                        .as_ref()
                        .is_some_and(|parent| parent.thread_id == self.id)
            })
        {
            return err_refusal(
                Reason::InteractionModeEscalationDenied,
                format!(
                    "Thread {} is not in Plan mode, so a thread in Plan mode cannot send it instructions.",
                    self.id
                ),
            );
        }
        // Only a parent, launcher or person undoes a person's Stop (GOAT 1
        // ThreadManagementService.ts:1261, docs/lanes/MCP-T3.md section 1).
        // The prefix counts only on the host's own agent input (a person's id is taken as sent).
        let peer_foreign = matches!(input.from, InputSource::System)
            && input.client_request_id.starts_with(FOREIGN_PEER_SEND);
        let foreign = peer_foreign
            || (input.sender_thread_id.as_ref())
                .is_some_and(|sender| !self.host.is_owned_child_or_launch(sender, &card));
        if foreign && (self.held || matches!(&self.phase, Phase::Running(run) if run.stopping)) {
            return err_refusal(Reason::NotAllowed, "a person stopped this thread");
        }
        if input.from.is_human()
            && let Some(reason) = unsupported_plan_reason_now(&self.host, &card)
        {
            return Err(Refusal::passing(Reason::NotAllowed, reason));
        }
        if !input.context_records.is_empty()
            && !super::ContextRecordGate::of(&self.host, &self.id).admits(&input)
        {
            return err_refusal(
                Reason::NotAllowed,
                "This thread cannot receive personal context.",
            );
        }
        let hub = card.kind == ThreadKind::Bot && self.host.hub_managed();
        if let Some(why) = hub_files::refusal(hub, input.attachments.iter().map(|f| f.size_bytes)) {
            return Err(Refusal::passing(Reason::PayloadTooLarge, why));
        }
        // Last of the refusals: an allowed message marks this thread as holding the sender's
        // Google Workspace data before any of it is written.
        (self.host.admit_input(&self.id, &input)).map_err(|refusal| {
            Refusal::new(Reason::NotAllowed, refusal.message()).with_details(refusal.details())
        })?;
        let mut mode = if is_agent_or_mcp_input(&input) {
            // An explicit Followup or Collect waits as asked; no mode (child results) steers.
            match input.mode {
                Some(InputMode::Interrupt) => InputMode::Interrupt,
                Some(InputMode::Followup) => InputMode::Followup,
                Some(InputMode::Collect) => InputMode::Collect,
                _ if self.engine_steers_now(&card) => InputMode::Steer,
                _ => InputMode::Followup,
            }
        } else {
            let mut resolved = crate::bot::input_mode(
                self.engine_steers_now(&card),
                &card,
                &input.from,
                input.mode.clone(),
            )
            .unwrap_or_else(|| input_mode_for(card.follow_up_mode.clone()));
            if resolved == InputMode::Steer && !self.engine_steers_now(&card) {
                resolved = InputMode::Followup;
            }
            resolved
        };
        // Native Codex compaction runs as its own turn (v1 Orchestrator.ts:4192-4202).
        // Record the follow-up mode before admission so it survives restarts and queue edits.
        // When a bot provider switch is queued behind an active run, queue new user messages
        // as follow-ups rather than steering them into the old provider's finishing turn.
        // A one-reply model override starts its own run on that model: never steered into a
        // running turn, which runs on the thread's model.
        if mode == InputMode::Steer
            && ((matches!(self.phase, Phase::Running(_))
                && self.is_codex_compact(
                    &input.text,
                    input.attachments.is_empty(),
                    input.context_records.is_empty(),
                ))
                || (self.deferred_bot_switch.is_some() && matches!(input.from, InputSource::User))
                || input.model_override.is_some())
        {
            mode = InputMode::Followup;
        }
        let releases_hold = super::writes::releases_hold(&input, &pre, automatic);
        let is_retry_admission = retry_input_id.is_some();
        let input_id = retry_input_id
            .or_else(|| resume.as_ref().map(|r| r.input_id.clone()))
            .unwrap_or_else(|| InputId::new(new_id("in")));
        let automatic = automatic || matches!(input.from, InputSource::Child { .. });
        // A person's own new message (never a retry of an earlier run, a host wake or an agent).
        let person = !automatic
            && !is_retry_admission
            && crate::core::queue_policy::is_person_authored(
                &input.from,
                input.created_by.as_ref(),
                input.sender_thread_id.as_ref(),
                input.creation_source.as_ref(),
            );
        let person_on_bot = card.kind == ThreadKind::Bot
            && input.from.is_human()
            && input.created_by != Some(goat2_contracts::Actor::Agent);
        let starts_run = self.admits_start(
            is_retry_admission && self.has_open_usage_limit(),
            &input.from,
            &mode,
            self.held && !releases_hold,
            person_on_bot,
            person,
        );
        let accepted = InputAccepted {
            created_by: input.created_by,
            sender_thread_id: input.sender_thread_id,
            creation_source: input.creation_source,
            input_id: input_id.clone(),
            from: input.from.clone(),
            mode: mode.clone(),
            text: input.text.clone(),
            attachments: input.attachments.clone(),
            context_records: input.context_records.clone(),
            client_request_id: input.client_request_id,
            kind: input.kind,
            source: input.source,
            request_hash: input.request_hash,
            starts_run,
            model_override: input.model_override.clone(),
            quoted_message: input.quoted_message.clone(),
            trigger: input.trigger.clone(),
        };
        if accepted.kind == Some(InputKind::MergeBack)
            && (input.target_boundary.is_none()
                || accepted.from != InputSource::System
                || accepted.mode != InputMode::Followup
                || accepted.source.is_none()
                || accepted.request_hash.is_none()
                || serde_json::to_value(&accepted)
                    .and_then(serde_json::from_value::<InputAccepted>)
                    .is_err())
        {
            return err_refusal(Reason::UnknownOutcome, "invalid checked merge input");
        }
        // The log takes no line over its limit: refused here, before the child registration below
        // touches the child's report or the parent's log (the same check as the store's).
        if super::resolve::event_exceeds_blob_limit(&LogEvent::InputAccepted(accepted.clone())) {
            return Err(Refusal::passing(
                Reason::PayloadTooLarge,
                "the message with its attachments and context is larger than 64 KB",
            ));
        }
        // Set once this admission changed a log before its own line (the child registration
        // below): a refusal of that line then fences, as any write after an outside effect does.
        let mut wrote_before = false;
        // A human can resume a completed child directly from its thread. Register the new
        // round before admitting the input so restart settlement can find the child.
        if let Some(guard) = &resume
            && !input
                .target_boundary
                .as_ref()
                .is_some_and(|b| self.can_resume(&card, guard, b))
        {
            return Err(persistence::stale());
        }
        let mut reset_child_report = false;
        let clear_report_event = || {
            LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                report: Some(None),
                ..Default::default()
            }))
        };
        if accepted.from.is_human()
            && matches!(self.phase, Phase::Idle)
            && let Some(parent) = &card.parent
        {
            let _registration = self
                .host
                .inner
                .child_waits
                .child_registrations
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(parent_fold) = self.host.inner.store.fold(&parent.thread_id)
                && !parent_fold.running_child_ids.contains(&self.id)
            {
                wrote_before = true;
                let child_fold = self.fold();
                let accepted_inputs_before = child_fold.as_ref().map(|fold| fold.counters.inputs);
                if child_fold.is_some_and(|fold| fold.report.is_some()) {
                    if resume.is_some() {
                        // Keep the checked cursor exact. Clear the report together with
                        // the input instead of advancing the child's log before admission.
                        reset_child_report = true;
                    } else {
                        self.write(vec![clear_report_event()])?;
                    }
                }
                self.host
                    .append(
                        &parent.thread_id,
                        vec![
                            LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                                child_registration: Some(goat2_contracts::ChildRegistration {
                                    child_thread_id: self.id.clone(),
                                    accepted_inputs_before,
                                }),
                                ..Default::default()
                            })),
                            LogEvent::ChildStarted(goat2_contracts::ChildStarted {
                                child_thread_id: self.id.clone(),
                                task: input_summary(&accepted),
                                by_item_id: ItemId::new(format!(
                                    "human:{}:{}",
                                    self.id, accepted.input_id
                                )),
                            }),
                        ],
                    )
                    .map_err(|_| {
                        Refusal::new(Reason::Internal, "cannot register child follow-up")
                    })?;
            }
        }
        // v1 dispatchMessage: an accepted message leaves Done, and a non-automatic one its
        // snooze, decided on the card the batch commits on (the auto-settle sweep or a pin may
        // write in between).
        let build = |card: &ThreadCard| {
            let mut events = pre.clone();
            if reset_child_report {
                events.push(clear_report_event());
            }
            policy::push_accepted_events(&mut events, card, automatic, accepted.clone());
            events
        };
        let seq = if let Some(boundary) = &input.target_boundary {
            let order = self.host.publish_order(&self.id);
            let _ordered =
                goat2_thread_store::lock_off_async_workers(&order).expect("publish order");
            let mut archived = false;
            let mut caller_ended = false;
            let mut refused = None;
            // The checked write runs off the async workers like every append (Host::ordered).
            let store = &self.host.inner.store;
            let appended = goat2_thread_store::off_async_workers(|| {
                store.append_recovery_decided(&self.id, boundary, &mut |card| {
                    if resume
                        .as_ref()
                        .is_some_and(|guard| !self.can_resume(card, guard, boundary))
                    {
                        return Vec::new();
                    }
                    // Store slot -> runtime mutex; runtime_update closures do not take store locks.
                    // For another thread its run can end after this snapshot and before the append.
                    let caller_live = input
                        .caller_run
                        .as_ref()
                        .is_none_or(|caller| self.caller_live(caller));
                    if !caller_live {
                        caller_ended = true;
                        Vec::new()
                    } else if accepted.kind == Some(InputKind::MergeBack)
                        && card.archived_at.is_some()
                    {
                        archived = true;
                        Vec::new()
                    } else {
                        build(card)
                    }
                })
            })
            .or_else(|err| {
                if resume.is_some() && matches!(err, crate::store::StoreError::InvalidCursor(_)) {
                    return Ok(None);
                }
                if err.is_refused_write() {
                    refused = Some(refused_write(&err));
                    return Ok(None);
                }
                tracing::error!(thread = %self.id, %err, "checked admission failed");
                self.trip_fence();
                Err(Refusal::new(
                    Reason::UnknownOutcome,
                    "checked input admission has an unknown outcome",
                ))
            })?;
            if (resume.is_some() || refused.is_some()) && appended.is_none() {
                drop(_ordered);
                if wrote_before && let Some(parent) = &card.parent {
                    self.host
                        .append(
                            &parent.thread_id,
                            vec![LogEvent::ChildReported(ChildReported {
                                child_thread_id: self.id.clone(),
                                child_run_id: None,
                                status: ChildResultStatus::NotStarted,
                                summary: "The paused session changed before resume.".into(),
                                child_cursor: boundary.clone(),
                            })],
                        )
                        .map_err(|_| {
                            Refusal::new(Reason::Internal, "cannot close child registration")
                        })?;
                }
                return Err(refused.unwrap_or_else(persistence::stale));
            }
            let appended = appended.ok_or_else(|| {
                if caller_ended {
                    return caller_inactive_refusal();
                }
                if archived {
                    return Refusal::new(Reason::NotAllowed, "merge target is archived");
                }
                self.trip_fence();
                Refusal::new(
                    Reason::UnknownOutcome,
                    "checked input admission returned no events",
                )
            })?;
            self.host.publish(&self.id, &appended);
            if appended
                .lines
                .iter()
                .filter(|line| matches!(&line.event, LogEvent::InputAccepted(a) if a == &accepted))
                .count()
                != 1
            {
                self.trip_fence();
                return err_refusal(
                    Reason::UnknownOutcome,
                    "checked input admission returned inconsistent metadata",
                );
            }
            policy::input_seq(&appended)
        } else {
            if accepted.kind == Some(InputKind::MergeBack) {
                return err_refusal(
                    Reason::UnknownOutcome,
                    "merge input requires a checked target boundary",
                );
            }
            let fresh = crate::thread_actions::title::never_used(&card);
            let first_message = accepted.from.is_human()
                && !automatic
                && !accepted.client_request_id.starts_with(CONTINUATION_PREFIX)
                && (fresh || crate::thread_actions::title::trivial_seed(&card));
            let title_candidate = if self.bot_conversation {
                // Channel threads keep their names. A routine can precede the first message.
                ((first_message && person && accepted.from == InputSource::User)
                    || (fresh && accepted.from == InputSource::System))
                    && crate::bot::registry::is_bot_thread(&self.host, &self.id)
            } else {
                first_message
            };
            // An agent run's send to its own thread (MCP thread.send_attachments): this actor ends
            // that run, so checking it here, before the write, is exact.
            if input
                .caller_run
                .as_ref()
                .is_some_and(|caller| !self.caller_live(caller))
            {
                return Err(caller_inactive_refusal());
            }
            // A plain input's line is the command's first effect: a line the store refuses fails
            // the send and leaves the thread writable. Lines written with it (a child's report, a
            // request's resolution) or after the child registration above may follow effects
            // outside this log, so a refusal there still fences.
            let on_refused = if pre.is_empty() && !wrote_before {
                OnRefused::Refuse
            } else {
                OnRefused::Fence
            };
            if matches!(accepted.from, InputSource::System)
                && accepted.client_request_id.starts_with("bot-wait:")
                && !crate::bot::waits::wake_fence_valid(&self.host, &self.id)
            {
                return err_refusal(Reason::NotAvailable, "wait wake brain fence expired");
            }
            let origin_tid = accepted.sender_thread_id.as_ref().or(match &accepted.from {
                InputSource::Child { thread_id } => Some(thread_id),
                _ => None,
            });
            if let Some(origin_tid) = origin_tid {
                self.host.inner.screen.bind_dispatched_input(
                    &self.id,
                    &accepted.client_request_id,
                    &accepted.input_id,
                    origin_tid,
                );
            }
            // The phones put a person's message where it was accepted, so an answer from before it goes first.
            if person && let Phase::Running(run) = &self.phase {
                let turn_id = run.turn_id.clone();
                self.release_held_reply(&turn_id).await;
            }
            let seq = self
                .write_accepted_async(
                    &pre,
                    &accepted,
                    automatic,
                    title_candidate,
                    runtime_mode_ceiling.as_ref(),
                    on_refused,
                )
                .await?;
            crate::send_trace::mark("write_accepted_done");
            seq
        };
        // Install before steering: the engine may send a result before steer() answers.
        if card.kind == ThreadKind::Bot
            && let Some((outcome, title)) = child_report
        {
            crate::bot::guards::watch_child_report(
                &self.host, &self.id, outcome, title, &input_id, None,
            );
        }
        drop(capability_fence);
        // A message reached the thread while a run waits on its model (a child's report, a
        // person's or agent's follow-up): thread activity, as any thread event is in v1's stall
        // watch (ProviderRetryStallWatch.ts:34-53).
        self.note_run_activity();
        if releases_hold {
            self.set_held(false);
        }
        // A person's new message supersedes an open usage limit when its run starts: until then the
        // hold picks it before any host work, and begin_run withdraws the limit with run.started.
        self.starts_admitted |= starts_run;
        crate::bot::input_accepted(&self.host, &card, &input_id, seq, &input.from, &input.text);
        if card.kind == ThreadKind::Bot
            && person
            && matches!(mode, InputMode::Steer | InputMode::Followup)
            && let Phase::Running(run) = &self.phase
            && !run.stopping
        {
            self.host
                .promote_inflight_waits(&self.id, &run.run_id, input_id.clone());
        }
        self.host.runtime_update(&self.id, |rt| rt.busy = true);
        let queued = QueuedInput {
            created_by: accepted.created_by.clone(),
            sender_thread_id: accepted.sender_thread_id.clone(),
            creation_source: accepted.creation_source.clone(),
            input_id: input_id.clone(),
            text: input.text,
            mode: mode.clone(),
            source: input.from.clone(),
            attachments: input.attachments,
            context_records: input.context_records,
            model_override: input.model_override,
            quoted_message: input.quoted_message,
        };
        let mut run_id = None;
        match mode {
            InputMode::Steer => run_id = self.steer_now(&queued, true).await?,
            InputMode::Interrupt => {
                if let Phase::Running(run) = &mut self.phase {
                    let already_stopping = std::mem::replace(&mut run.stopping, true);
                    let (turn, run_id) = (run.turn_id.clone(), run.run_id.clone());
                    self.host.runtime_update(&self.id, |rt| rt.stopping = true);
                    if !already_stopping {
                        // A person's interrupting message redirects the run; it is not Stop. Waits an
                        // earlier follow-up promoted to the background become plain background
                        // children here and keep running (SOTA-1); only Stop or a failed run stops them.
                        self.host.take_promoted_waits(&run_id);
                        self.stop_wait_children(&run_id);
                        if !turn.is_empty() {
                            self.host.set_run_stop(&self.id, &run_id, false);
                        }
                        self.interrupt_or_fence(&turn).await;
                    }
                }
            }
            InputMode::Collect => {
                self.not_before = Some(Instant::now() + self.host.inner.opts.collect_window);
                self.arm_tick();
            }
            InputMode::Followup | InputMode::Unknown(_) => {}
        }
        if matches!(input.from, InputSource::Child { .. }) && matches!(self.phase, Phase::Idle) {
            let until = Instant::now() + self.host.inner.opts.child_coalesce;
            self.not_before = Some(self.not_before.map_or(until, |t| t.max(until)));
            self.arm_tick();
        }
        if !is_retry_admission {
            self.maybe_start();
        }
        Ok(InputAck {
            input_id,
            run_id,
            repeated: false,
        })
    }
}
