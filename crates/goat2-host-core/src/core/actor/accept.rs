//! Actor methods: Accepting new input: message policy, durable acceptance and the capability ceiling.

use super::*;
use goat2_host_kit::media_turn::input_summary;
use goat2_host_ports::bot::hub_files;
use goat2_host_ports::thread_rules::accepted_input;

impl Actor {
    pub(super) fn prior_input(&self, key: &str) -> Result<Option<InputAccepted>, Refusal> {
        let lines = self
            .host
            .store()
            .read_after(&self.id, 0)
            .map_err(|_| Refusal::new(Reason::Internal, "cannot verify input history"))?;
        Ok(accepted_input(lines, |i| i.client_request_id == key))
    }

    #[inline(never)]
    pub(super) async fn accept_approved(
        &mut self,
        delivery: Box<ApprovedDelivery>,
    ) -> Result<InputAck, Refusal> {
        let ApprovedDelivery {
            input,
            pending,
            grant,
        } = *delivery;
        if !crate::bot::escalation::consume_grant(&grant, &pending.digest) {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "the approval grant is invalid or already consumed",
            ));
        }
        if let Some(prior) = self.prior_input(&input.client_request_id)? {
            return Ok(InputAck::prior(prior.input_id));
        }
        self.check_tui_free().await?;
        self.accept_with_ceiling(
            input,
            Vec::new(),
            false,
            Some(pending.recipient_mode()),
            None,
            Some(pending.as_ref()),
        )
        .await
    }

    #[inline(never)]
    pub(super) fn validate_message_policy(
        &self,
        input: &NewInput,
        card: &ThreadCard,
        sender_id: &ThreadId,
        approved: Option<&crate::bot::escalation::Pending>,
        verified_non_scheduled_run: Option<&RunId>,
    ) -> Result<(), Refusal> {
        let sender = self
            .host
            .inner
            .store
            .card(sender_id)
            .ok_or_else(|| Refusal::new(Reason::NotAllowed, "calling thread not found"))?;
        let real_run_id = input
            .caller_run
            .as_ref()
            .map(|run| run.run_id.clone())
            .or_else(|| self.host.runtime_of(sender_id).and_then(|rt| rt.active_run));
        let mut sender_caps =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, sender_id);
        if approved.is_none()
            && sender_caps != goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES
            && let (Some(actual), Some(verified)) =
                (real_run_id.as_ref(), verified_non_scheduled_run)
            && actual == verified
            && crate::bot::capabilities::owner_interactive_remote_launch_cross_thread_sync(
                &self.host, sender_id, actual, true,
            )
        {
            sender_caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
        }
        let recipient_caps =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id);
        let sender_bot = resolve_owning_bot(&self.host, &sender);
        let recipient_bot = resolve_owning_bot(&self.host, card);
        let run_id = approved
            .map(|p| p.run.clone())
            .or(real_run_id)
            .unwrap_or_else(|| RunId::new("admission"));
        let verdict = crate::bot::capabilities::evaluate_message_escalation(
            &sender,
            card,
            &run_id,
            &input.text,
            sender_caps,
            recipient_caps,
            sender_bot.as_ref(),
            recipient_bot.as_ref(),
            self.host.supplied_card_in_plan_mode(&sender),
            approved.is_some(),
        );
        let runtime_escalated =
            crate::bot::routing::exceeds(&sender.engine.runtime_mode, &card.engine.runtime_mode);
        if approved.is_some_and(|pending| {
            !crate::bot::escalation::approval_matches(
                &self.host,
                pending,
                sender_id,
                &self.id,
                &input.text,
                &verdict,
            )
        }) {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "approved message or policy has changed",
            ));
        }
        if runtime_escalated && approved.is_none() {
            return Err(Refusal::new(
                Reason::RuntimeModeEscalationDenied,
                "recipient runtime mode exceeds the sender's current mode",
            ));
        }
        match verdict {
            crate::bot::capabilities::EscalationVerdict::Allow => {}
            crate::bot::capabilities::EscalationVerdict::HardBlock { reason, message } => {
                let code = if reason == "read_only_worker_parent_only" {
                    Reason::ReadOnlyWorkerParentOnly
                } else {
                    Reason::CrossContextCapabilityDenied
                };
                return Err(Refusal::new(code, message));
            }
            crate::bot::capabilities::EscalationVerdict::NeedsHumanApproval(_)
                if approved.is_some() => {}
            crate::bot::capabilities::EscalationVerdict::NeedsHumanApproval(_) => {
                return Err(Refusal::new(
                    Reason::CrossContextCapabilityDenied,
                    "message escalation requires human approval",
                ));
            }
        }
        let direct_parent = sender.kind == ThreadKind::Worker
            && sender
                .parent
                .as_ref()
                .is_some_and(|parent| parent.thread_id == card.id);
        if !sender_caps.chats && !direct_parent {
            return Err(Refusal::new(
                Reason::CapabilityDenied,
                "message capability was denied at admission",
            ));
        }
        Ok(())
    }

    /// Writes an accepted input in one append on the current card: v1 dispatchMessage's leaving
    /// Done and (for a non-automatic input) the snooze, decided on the card the batch commits on
    /// (the auto-settle sweep or a pin may write in between), and with `title_candidate` a person's
    /// first message's title request, whose job starts once the append is on disk. The title
    /// running set is held across the write (inside `spawn_blocking`, after `async_publish_order`
    /// and before `publish_order`), as a regeneration holds it, so the two never both start.
    ///
    /// Lock DAG: `pr_watch_lock` -> `async_publish_order(id)` -> `title_running` ->
    /// `publish_order(id)` -> `store`. `_watch_guard` is held across `spawn_blocking.await`
    /// safely because actor message futures are only cancelled during `Host::shutdown`.
    pub(super) async fn write_accepted_async(
        &self,
        pre: &[LogEvent],
        accepted: &InputAccepted,
        automatic: bool,
        title_candidate: bool,
        runtime_mode_ceiling: Option<&goat2_contracts::RuntimeMode>,
        on_refused: OnRefused,
    ) -> Result<(), Refusal> {
        enum WriteAcceptedErr {
            Refusal(Refusal),
            Store(crate::store::StoreError),
        }

        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let pr_watch = automatic && accepted.client_request_id.starts_with("pr-watch:");
        // Contention leaves the persisted wake pending for a later sweep; successful admission
        // and unwatch are serialized around the log append.
        let _watch_guard =
            if pr_watch {
                Some(
                    self.host.inner.forge.try_lock_pr_watch().map_err(|_| {
                        Refusal::new(Reason::NotAvailable, crate::core::pr_watch::BUSY)
                    })?,
                )
            } else {
                None
            };
        let title_request = title_candidate.then(|| {
            (
                RequestId::new(format!("title_{}", uuid::Uuid::new_v4().simple())),
                crate::thread_actions::format_ms(crate::thread_actions::now_ms()),
            )
        });
        let async_guard = self.host.async_publish_order(&self.id).lock_owned().await;
        let deadline = goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
            .try_with(|d| *d)
            .ok();
        let host = self.host.clone();
        let id = self.id.clone();
        let pre = pre.to_vec();
        let accepted_owned = accepted.clone();
        let runtime_mode_ceiling = runtime_mode_ceiling.cloned();
        let title_request_blocking = title_request.clone();
        let blocking = tokio::task::spawn_blocking(move || {
            let _async_guard = async_guard;
            let run =
                move || -> Result<(crate::store::Appended, Option<String>), WriteAcceptedErr> {
                    if pr_watch
                        && !crate::core::pr_watch::pending_wake(
                            &host,
                            &id,
                            &accepted_owned.client_request_id,
                        )
                        .map_err(|_| {
                            WriteAcceptedErr::Refusal(Refusal::new(
                                Reason::Internal,
                                "could not read pull request watches",
                            ))
                        })?
                    {
                        return Err(WriteAcceptedErr::Refusal(Refusal::new(
                            Reason::NotAllowed,
                            "pull request watch has ended",
                        )));
                    }
                    let mut title_jobs = title_request_blocking
                        .as_ref()
                        .map(|_| {
                            host.inner
                                .text_jobs
                                .title_running
                                .lock()
                                .expect("title jobs")
                        })
                        .filter(|running| !running.contains(&id));
                    let mut title_started: Option<String> = None;
                    let mut refused_watch = false;
                    let mut refused_archived = false;
                    let mut refused_ceiling: Option<goat2_contracts::RuntimeMode> = None;
                    let appended = host
                        .append_decided_blocking(&id, |card| {
                            // This check and the input append share the card's write lock. A sweep's
                            // earlier snapshot cannot protect against an archive, settle, or
                            // runtime-mode raise racing with this admission.
                            if let Some(ceiling) = &runtime_mode_ceiling
                                && crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
                            {
                                refused_ceiling = Some(card.engine.runtime_mode.clone());
                                return Vec::new();
                            }
                            // An agent's send (every ceiling admission) never reaches an archived
                            // thread (GOAT 1 ThreadManagementService.ts:1320, docs/lanes/MCP-T3.md §1).
                            if runtime_mode_ceiling.is_some() && card.archived_at.is_some() {
                                refused_archived = true;
                                return Vec::new();
                            }
                            if pr_watch && !crate::core::pr_watch::eligible(Some(card)) {
                                refused_watch = true;
                                return Vec::new();
                            }
                            let mut events = pre.clone();
                            if let Some(change) = crate::thread_actions::on_input_accepted(
                                card,
                                automatic,
                                crate::thread_actions::now_ms(),
                            ) {
                                events.push(LogEvent::ThreadChanged(Box::new(change)));
                            }
                            events.push(LogEvent::InputAccepted(accepted_owned.clone()));
                            title_started = None;
                            if let (Some(_), Some((request_id, now))) =
                                (&title_jobs, &title_request_blocking)
                                && let Some(change) =
                                    crate::thread_actions::title::initial_title_request(
                                        card,
                                        &accepted_owned,
                                        request_id,
                                        now,
                                    )
                            {
                                title_started = change
                                    .title_regeneration
                                    .is_some()
                                    .then(|| card.title.clone());
                                events.push(LogEvent::ThreadChanged(Box::new(change)));
                            }
                            events
                        })
                        .map_err(WriteAcceptedErr::Store)?;
                    let appended = match appended {
                        Some(appended) => appended,
                        None => {
                            let refusal = if let Some(actual) = refused_ceiling {
                                let ceiling_str = runtime_mode_ceiling
                                    .as_ref()
                                    .map_or("unknown", |c| c.as_str());
                                Refusal::new(
                                    Reason::RuntimeModeEscalationDenied,
                                    format!(
                                        "Thread {} runs in {} mode, above caller ceiling {}.",
                                        id,
                                        actual.as_str(),
                                        ceiling_str
                                    ),
                                )
                            } else if refused_archived {
                                Refusal::new(Reason::NotAllowed, "the thread is archived")
                            } else if refused_watch {
                                Refusal::new(
                                    Reason::NotAllowed,
                                    "pull request watch target is archived or done",
                                )
                            } else {
                                Refusal::new(Reason::Internal, "nothing to write")
                            };
                            return Err(WriteAcceptedErr::Refusal(refusal));
                        }
                    };
                    // Insert into `title_running` before dropping the lock so a concurrent
                    // `regenerate_thread_title` cannot start a duplicate title job.
                    let spawned_title = if let (Some(mut running), Some(start_title)) =
                        (title_jobs.take(), title_started)
                    {
                        running.insert(id.clone());
                        Some(start_title)
                    } else {
                        None
                    };
                    Ok((appended, spawned_title))
                };
            match deadline {
                Some(d) => goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE.sync_scope(d, run),
                None => run(),
            }
        })
        .await;
        let (appended, spawned_title) = match blocking {
            Ok(Ok(out)) => out,
            Ok(Err(WriteAcceptedErr::Refusal(refusal))) => return Err(refusal),
            Ok(Err(WriteAcceptedErr::Store(err))) => {
                return Err(self.write_failed(&err, on_refused));
            }
            Err(err) => {
                let store_err = crate::store::StoreError::Io(std::io::Error::other(format!(
                    "write_accepted blocking task failed: {err}"
                )));
                return Err(self.write_failed(&store_err, on_refused));
            }
        };
        if let (Some((request_id, _)), Some(start_title)) = (title_request, spawned_title) {
            let start_seq = appended.lines.last().map_or(0, |l| l.seq);
            self.host.spawn_initial_title(
                &self.id,
                request_id,
                start_title,
                input_summary(accepted),
                start_seq,
            );
        }
        Ok(())
    }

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
                return Err(Refusal::passing(
                    Reason::NoActiveRun,
                    "the calling run is no longer active, so nothing was written",
                ));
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
            .host
            .inner
            .store
            .card(&self.id)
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
        if let Some(ref ceiling) = runtime_mode_ceiling
            && let Some(above) = [Some(&card.engine.runtime_mode), self.turn_runtime_mode()]
                .into_iter()
                .flatten()
                .find(|mode| crate::bot::routing::exceeds(ceiling, mode))
        {
            return Err(Refusal::new(
                Reason::RuntimeModeEscalationDenied,
                format!(
                    "Thread {} runs in {} mode, above caller ceiling {}.",
                    self.id,
                    above.as_str(),
                    ceiling.as_str()
                ),
            ));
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
            return Err(Refusal::new(
                Reason::InteractionModeEscalationDenied,
                format!(
                    "Thread {} is not in Plan mode, so a thread in Plan mode cannot send it instructions.",
                    self.id
                ),
            ));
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
            return Err(Refusal::new(
                Reason::NotAllowed,
                "a person stopped this thread",
            ));
        }
        if input.from.is_human()
            && let Some(reason) = unsupported_plan_reason_now(&self.host, &card)
        {
            return Err(Refusal::passing(Reason::NotAllowed, reason));
        }
        if !input.context_records.is_empty()
            && !super::ContextRecordGate::of(&self.host, &self.id).admits(&input)
        {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "This thread cannot receive personal context.",
            ));
        }
        let hub = card.kind == ThreadKind::Bot && self.host.hub_managed();
        if let Some(why) = hub_files::refusal(hub, input.attachments.iter().map(|f| f.size_bytes)) {
            return Err(Refusal::passing(Reason::PayloadTooLarge, why));
        }
        // Last of the refusals: an allowed message marks this thread as holding the sender's
        // Google Workspace data before any of it is written.
        (self.host.admit_input(&self.id, &input))
            .map_err(|refusal| Refusal::new(Reason::NotAllowed, refusal.message()))?;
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
        if mode == InputMode::Steer
            && matches!(self.phase, Phase::Running(_))
            && self.is_codex_compact(
                &input.text,
                input.attachments.is_empty(),
                input.context_records.is_empty(),
            )
        {
            mode = InputMode::Followup;
        }
        // When a bot provider switch is queued behind an active run, queue new user messages
        // as follow-ups rather than steering them into the old provider's finishing turn.
        if self.deferred_bot_switch.is_some()
            && matches!(input.from, InputSource::User)
            && mode == InputMode::Steer
        {
            mode = InputMode::Followup;
        }
        // A one-reply model override starts its own run on that model: never steered into a
        // running turn, which runs on the thread's model.
        if input.model_override.is_some() && mode == InputMode::Steer {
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
            return Err(Refusal::new(
                Reason::UnknownOutcome,
                "invalid checked merge input",
            ));
        }
        // The log takes no line over its limit: refused here, before the child registration below
        // touches the child's report or the parent's log (the same check as the store's).
        if serde_json::to_vec(&LogEvent::InputAccepted(accepted.clone())).map_or(true, |line| {
            line.len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES
        }) {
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
                let child_fold = self.host.inner.store.fold(&self.id);
                let accepted_inputs_before = child_fold.as_ref().map(|fold| fold.counters.inputs);
                if child_fold.is_some_and(|fold| fold.report.is_some()) {
                    if resume.is_some() {
                        // Keep the checked cursor exact. Clear the report together with
                        // the input instead of advancing the child's log before admission.
                        reset_child_report = true;
                    } else {
                        self.write(vec![LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                report: Some(None),
                                ..Default::default()
                            },
                        ))])?;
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
                events.push(LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        report: Some(None),
                        ..Default::default()
                    },
                )));
            }
            if let Some(change) = crate::thread_actions::on_input_accepted(
                card,
                automatic,
                crate::thread_actions::now_ms(),
            ) {
                events.push(LogEvent::ThreadChanged(Box::new(change)));
            }
            events.push(LogEvent::InputAccepted(accepted.clone()));
            events
        };
        if let Some(boundary) = &input.target_boundary {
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
                    return Refusal::passing(
                        Reason::NoActiveRun,
                        "the calling run is no longer active, so nothing was written",
                    );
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
                return Err(Refusal::new(
                    Reason::UnknownOutcome,
                    "checked input admission returned inconsistent metadata",
                ));
            }
        } else {
            if accepted.kind == Some(InputKind::MergeBack) {
                return Err(Refusal::new(
                    Reason::UnknownOutcome,
                    "merge input requires a checked target boundary",
                ));
            }
            // Only a person's first message triggers an automatic title; merge-back is System.
            let title_candidate = accepted.from.is_human()
                && !automatic
                && !accepted.client_request_id.starts_with(CONTINUATION_PREFIX)
                && (crate::thread_actions::title::never_used(&card)
                    || crate::thread_actions::title::trivial_seed(&card));
            // An agent run's send to its own thread (MCP thread.send_attachments): this actor ends
            // that run, so checking it here, before the write, is exact.
            if input
                .caller_run
                .as_ref()
                .is_some_and(|caller| !self.caller_live(caller))
            {
                return Err(Refusal::passing(
                    Reason::NoActiveRun,
                    "the calling run is no longer active, so nothing was written",
                ));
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
                return Err(Refusal::new(
                    Reason::NotAvailable,
                    "wait wake brain fence expired",
                ));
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
            self.write_accepted_async(
                &pre,
                &accepted,
                automatic,
                title_candidate,
                runtime_mode_ceiling.as_ref(),
                on_refused,
            )
            .await?;
            crate::send_trace::mark("write_accepted_done");
        }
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
        crate::bot::input_accepted(&self.host, &card, &input_id, &input.from, &input.text);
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
