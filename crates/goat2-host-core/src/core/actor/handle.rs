//! Actor methods: Message dispatch: the main handle loop and its lifecycle, input and control arms.

use super::*;
use goat2_host_ports::thread_rules::accepted_input;

impl Actor {
    #[inline(never)]
    pub(super) fn handle(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        if self.deleted {
            return self.handle_deleted(msg);
        }
        match msg_part(&msg) {
            0 => self.handle_lifecycle(msg),
            1 => self.handle_inputs(msg),
            2 => self.handle_controls(msg),
            3 => self.handle_permits(msg),
            _ => self.handle_engine_and_workspace(msg),
        }
    }

    #[inline(never)]
    pub(super) fn handle_deleted(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                // A start answered after the delete: on_started sees the old pgen, shuts the engine
                // down and settles the host's start record (never left holding a process group).
                Msg::Started {
                    pgen,
                    start,
                    cwd,
                    result,
                    usage_epoch,
                    capabilities,
                    approval_guards,
                    frozen_l1,
                    resumed_memory_state,
                    memory_policy,
                    memory_free_instructions,
                } => {
                    self.on_started(StartedPayload {
                        pgen,
                        start,
                        cwd,
                        result,
                        usage_epoch,
                        capabilities,
                        approval_guards,
                        frozen_l1,
                        resumed_memory_state,
                        memory_policy,
                        memory_free_instructions,
                    })
                    .await;
                    self.pending_starts -= 1;
                }
                Msg::Forget => self.forgotten = true,
                other => refuse_deleted(other),
            }
        })
    }

    #[inline(never)]
    pub(super) fn handle_lifecycle(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                // The mailbox loop unwraps the one wrapper `ask` adds; a nested one is never sent. It
                // is dropped unanswered (fail closed) rather than handled here: a recursive
                // `self.handle(..)` would keep a whole handle future on the stack in debug builds.
                Msg::BotReceipt(_, _, inner) | Msg::Fenced(_, inner) | Msg::Ceiling(_, inner) => {
                    drop(inner)
                }
                msg @ (Msg::Delete(_) | Msg::DeleteIdle(..)) => {
                    let (idle, reply) = match msg {
                        Msg::Delete(reply) => (None, reply),
                        Msg::DeleteIdle(idle, reply) => (Some(idle), reply),
                        _ => unreachable!(),
                    };
                    if let Some(idle) = idle {
                        let busy = !matches!(self.phase, Phase::Idle)
                            || self.preparing
                            || !self.fork_holds.is_empty()
                            || self.is_fenced()
                            || (!self.held
                                && !self.preparation_failed()
                                && !self.resend_blocked()
                                && !self.pending().is_empty());
                        // MCP launches hold this run's fence through creation. A run cannot
                        // become idle until that fence drains, so a launch either made its card
                        // before this scan or can no longer pass caller liveness.
                        // An existing linked child can be resumed independently, including while
                        // its runtime snapshot still says idle. Refuse conservatively until it is
                        // detached or deleted; a stale folded child count is not proof of liveness.
                        let linked_child = self.host.inner.store.cards().iter().any(|card| {
                            card.id != self.id && self.host.is_owned_child_or_launch(&self.id, card)
                        });
                        let seq = self.host.inner.store.last_seq(&self.id);
                        if busy || linked_child || idle.at_seq.is_some_and(|at| seq != Some(at)) {
                            let _ = reply.send(Err(Refusal::passing(
                                Reason::NotAllowed,
                                "Stop the thread and remove or detach its linked children before deleting it",
                            )));
                            return;
                        }
                    }
                    // v1 cancels queued, starting and active runs (ThreadDeletion.ts:70-88). A run
                    // going ends as interrupted, so a waiting parent hears the child ended
                    // (after_run); a slot wait is withdrawn and a start in progress is fenced, as
                    // stop() does.
                    self.settle_after = None;
                    match self.phase {
                        Phase::Running(_) => {
                            self.finish_run(
                                RunOutcome::Interrupted,
                                Some("the thread was deleted".to_owned()),
                            )
                            .await;
                        }
                        Phase::WaitingPermit | Phase::Starting(_) => _ = self.stop(true).await,
                        Phase::Idle => {}
                    }
                    self.stop_session("deleted").await;
                    self.host
                        .inner
                        .secrets
                        .memory_withdrawals()
                        .forget(&self.id);
                    self.set_held(false);
                    // A queued start still deciding (its engine start admitted) never starts now:
                    // answer it here, since a deleted actor answers nothing else until it ends, which
                    // waits for that engine start.
                    self.start_only = None;
                    if let Some(reply) = self.start_reply.take() {
                        let _ = reply.send(Err(Refusal::new(
                            Reason::ThreadNotFound,
                            "the thread was deleted",
                        )));
                    }
                    self.end_bg_processes().await;
                    self.deleted = true;
                    let _ = reply.send(Ok(()));
                }
                Msg::StopForPurge { clear, reply } => {
                    let _ = reply.send(self.stop_for_purge(clear).await);
                }
                // Only sent after Msg::Delete (handled above for a deleted actor).
                Msg::Forget => {}
                Msg::AcquireForkHead {
                    id,
                    expected_engine_ref,
                    expected_seq,
                    reply,
                } => {
                    let valid = matches!(self.phase, Phase::Idle)
                            && !self.held
                            && !self.is_fenced()
                            && !self.resend_blocked()
                            && self.fork_holds.is_empty()
                            // Queued input could otherwise advance the native head while it is held.
                            && self.pending().is_empty()
                            && self.host.inner.store.card(&self.id).is_some_and(|card| {
                                card.engine_ref.as_ref() == Some(&expected_engine_ref)
                            })
                            && self.host.inner.store.last_seq(&self.id) == Some(expected_seq);
                    if valid {
                        self.fork_holds.insert(id.clone());
                        if reply.send(Ok(())).is_err() {
                            self.fork_holds.remove(&id);
                            self.maybe_start();
                        }
                    } else {
                        let _ = reply.send(Err(Refusal::new(
                            Reason::NotAvailable,
                            "source head is busy or changed",
                        )));
                    }
                }
                Msg::ReleaseForkHead { id } => {
                    if self.fork_holds.remove(&id) {
                        self.apply_deferred_bot_switch().await;
                        self.maybe_start();
                    }
                }
                Msg::Interrupt {
                    run_id,
                    hold,
                    reason,
                    stopped_by,
                    cascade,
                    reply,
                } => {
                    if let Some(refused) = brain_refusal() {
                        let _ = reply.send(Err(refused));
                        return;
                    }
                    // Refused (nothing interrupted) when the fence wait outlasted the brain permit.
                    let outcome = self
                        .interrupt(run_id, hold, reason, stopped_by, cascade)
                        .await;
                    let _ = reply.send(outcome);
                }
                Msg::StopStalled {
                    run_id,
                    last_activity_at,
                    reply,
                } => {
                    let matches_run =
                        matches!(&self.phase, Phase::Running(run) if run.run_id == run_id);
                    let result = if matches_run
                        && crate::bot::watchdog::stall_can_stop(
                            &self.host,
                            &self.id,
                            &run_id,
                            &last_activity_at,
                        ) {
                        self.stop_inner_fenced(true, true, false, Some(&run_id))
                            .await
                    } else {
                        Ok(None)
                    };
                    let _ = reply.send(result);
                }
                Msg::InterruptWithCeiling {
                    run_id,
                    hold,
                    reason,
                    stopped_by,
                    ceiling,
                    reply,
                } => {
                    if let Some(refused) = brain_refusal() {
                        let _ = reply.send(Err(refused));
                        return;
                    }
                    let result = self
                        .interrupt_with_ceiling(run_id, hold, reason, stopped_by, ceiling)
                        .await;
                    let _ = reply.send(result);
                }
                Msg::Stop { hold, fence, reply } => {
                    // A run gets its id when it leaves the phases before Running: what waits or prepares is newer.
                    let newer = |fence: StopFence| match &self.phase {
                        Phase::Running(run) => run.run_id != fence.run,
                        Phase::Idle => self.preparing || fence.overtaken.initialized(),
                        Phase::WaitingPermit | Phase::Starting(_) => true,
                    };
                    let stale = fence.is_some_and(newer);
                    if let Some(refused) = brain_refusal().or_else(|| stale.then(stale_stop)) {
                        if let Some(reply) = reply {
                            let _ = reply.send(Err(refused));
                        }
                        return;
                    }
                    // Refused (nothing stopped) when the fence wait outlasted the brain permit.
                    let stopped = match self.stop(hold).await {
                        Ok(stopped) => stopped,
                        Err(refused) => {
                            if let Some(reply) = reply {
                                let _ = reply.send(Err(refused));
                            }
                            return;
                        }
                    };
                    self.end_watches_and_bg_processes(false).await;
                    if hold {
                        self.auto_pause_goal_on_user_stop().await;
                    }
                    if let Some(reply) = reply {
                        let _ = reply.send(Ok(stopped));
                    }
                }
                Msg::StopCascade { hold } => {
                    let _ = self.stop_inner(hold, false, hold).await;
                    self.end_watches_and_bg_processes(false).await;
                }
                Msg::CancelTask {
                    reason,
                    stopped_by,
                    hold,
                    reply,
                } => {
                    // Refused (nothing cancelled) when the fence wait outlasted the brain permit.
                    let outcome = self.cancel_task(reason, stopped_by, hold).await;
                    let _ = reply.send(outcome);
                }
                Msg::StopIdleForWorkspace(expected_generation, reply) => {
                    // A cleanup of the Pool's main bot whose brain permit ran out: nothing is stopped.
                    if let Some(refused) = brain_refusal() {
                        let _ = reply.send(Err(refused));
                        return;
                    }
                    self.prune_ended_subagents();
                    let busy = expected_generation.is_some_and(|generation| {
                        self.session.as_ref().is_none_or(|s| s.pgen != generation)
                    }) || !matches!(self.phase, Phase::Idle)
                        || self.pending_starts > 0
                        || !self.pending().is_empty()
                        || !self.session_requests.is_empty()
                        || !self.live_subagents.is_empty();
                    if busy {
                        let _ = reply.send(Err(Refusal::new(Reason::NotAllowed, "thread is busy")));
                    } else {
                        let cwd_changed = self.session.as_ref().is_some_and(|s| {
                            self.host.inner.store.card(&self.id).is_some_and(|c| {
                                s.cwd != crate::worktree::wiring::engine_in_workspace(&c).cwd
                            })
                        });
                        if self.session.is_some() {
                            self.stop_session(if cwd_changed {
                                "workspace changed"
                            } else {
                                "workspace restored"
                            })
                            .await;
                        }
                        let _ = reply.send(Ok(()));
                    }
                }
                Msg::StopForProviderAuthChange {
                    mode: goat2_host_engines::AuthStopMode::Release,
                    reply,
                } => {
                    self.auth_held = false;
                    self.maybe_start();
                    let _ = reply.send(false);
                }
                msg @ (Msg::StopForProviderLogout(_)
                | Msg::StopForProviderAuthChange { .. }
                | Msg::ForceStop(..)) => {
                    // None holds the queue (sign-out, force stop); Hold and Recycle hold sign-in.
                    let (reason, auth, reply) = match msg {
                        Msg::StopForProviderLogout(r) => ("provider signed out".into(), None, r),
                        Msg::ForceStop(why, run, r) => {
                            if !stop_fence_matches(run.as_ref(), self.active_run_id().as_ref()) {
                                return r.send(false).unwrap_or(());
                            } else if let Some(s) = &self.session {
                                s.session.force_shutdown(&why).await;
                            }
                            (why, None, r)
                        }
                        Msg::StopForProviderAuthChange { mode, reply } => {
                            ("provider account changed".into(), Some(mode), reply)
                        }
                        _ => unreachable!(),
                    };
                    let had_active = !matches!(self.phase, Phase::Idle);
                    let had_session = self.session.is_some() || had_active;
                    if auth.is_none() && (had_active || !self.pending().is_empty()) {
                        self.set_held(true);
                    }
                    let prev_auth_held = self.auth_held;
                    self.auth_held |= auth.is_some();
                    match self.phase {
                        Phase::Running(_) => {
                            self.finish_run(RunOutcome::Interrupted, Some(reason.clone()))
                                .await;
                        }
                        Phase::WaitingPermit | Phase::Starting(_) => _ = self.stop(true).await,
                        Phase::Idle => {}
                    }
                    if self.session.is_some() {
                        self.stop_session(&reason).await;
                    }
                    if auth == Some(goat2_host_engines::AuthStopMode::Recycle) {
                        self.auth_held = prev_auth_held;
                        self.maybe_start();
                    }
                    let _ = reply.send(had_session);
                }
                Msg::StopForCapabilityChange(reason, reply) => {
                    let result = self
                        .cancel_task(
                            Some(reason.clone()),
                            Some(goat2_contracts::StoppedBy::CapabilitiesChanged),
                            false,
                        )
                        .await;
                    if result.is_ok() {
                        if matches!(self.phase, Phase::Running(_)) {
                            self.finish_run(RunOutcome::Interrupted, Some(reason)).await;
                        }
                        if self.session.is_some() {
                            self.stop_session("bot capabilities changed").await;
                        }
                    }
                    let _ = reply.send(result.map(|_| ()));
                }
                Msg::RestartIfStale(reply) => {
                    // Busy threads are skipped: the check in on_permit catches them before their
                    // next turn. An ask read after its deadline (the asker gave up and counted it
                    // as not stopped) is skipped too.
                    let stop = !reply.is_closed()
                        && matches!(self.phase, Phase::Idle)
                        && self.pending_starts == 0
                        && self.stale_session_restartable();
                    if stop {
                        tracing::info!(thread = %self.id, "the provider program changed: stopping the idle engine session");
                        self.stop_session("the provider program changed").await;
                    }
                    let _ = reply.send(Ok(stop));
                }
                Msg::MemoryLimit { pgen, bytes } => {
                    if pgen == self.pgen && self.session.is_some() {
                        self.host.inner.stall.note(
                            "memory_limit",
                            serde_json::json!({ "thread": self.id, "rssBytes": bytes }),
                        );
                        self.stop_session("memory_limit").await;
                        if matches!(self.phase, Phase::Running(_)) {
                            self.finish_run(RunOutcome::Failed, Some("memory_limit".to_owned()))
                                .await;
                        }
                    }
                }
                Msg::WithdrawMemory => self.withdraw_session_memory(),
                Msg::ForceWithdrawMemory { reply } => {
                    let hit = self.force_withdraw_session_memory().await;
                    let _ = reply.send(hit);
                }
                Msg::ClearSession { reason, reply } => {
                    let result = self.clear_session(reason).await;
                    let _ = reply.send(result);
                }
                Msg::RewindBranch { req, reply } => {
                    let _ = reply.send(self.rewind_branch(req).await);
                }
                Msg::SwitchBranch {
                    target_run_id,
                    authority,
                    reply,
                } => {
                    let _ = reply.send(self.switch_branch(target_run_id, authority).await);
                }
                Msg::MemoryWithdrawalFailed { pgen } => {
                    if pgen == self.pgen && self.session.is_some() {
                        self.stop_session(MEMORY_WITHDRAWAL_FAILED).await;
                        if matches!(self.phase, Phase::Running(_)) {
                            self.finish_run(
                                RunOutcome::Failed,
                                Some(MEMORY_WITHDRAWAL_FAILED.to_owned()),
                            )
                            .await;
                        }
                    }
                }
                _ => unreachable!("msg_part routed non-lifecycle message to handle_lifecycle"),
            }
        })
    }

    /// The running turn's first input was a person's own message (fixed when the run begins).
    fn person_started_run(&self) -> bool {
        matches!(&self.phase, Phase::Running(run) if run.digest_capture.started_by_person == Some(true))
    }

    #[inline(never)]
    pub(super) fn accept(&mut self, input: NewInput) -> BoxFuture<'_, Result<InputAck, Refusal>> {
        self.accept_with(input, Vec::new(), false)
    }

    /// Accept an input, writing `pre` in the same append (a child's `child.reported` and its
    /// wake input land together, so a crash cannot keep one without the other).
    /// `automatic`: an engine continuation (set by the actor itself, never from a client's
    /// request id); a child's result is automatic by its source. Automatic inputs keep a snooze.
    #[inline(never)]
    pub(super) fn accept_with(
        &mut self,
        input: NewInput,
        pre: Vec<LogEvent>,
        automatic: bool,
    ) -> BoxFuture<'_, Result<InputAck, Refusal>> {
        self.accept_with_ceiling(input, pre, automatic, None, None, None)
    }

    async fn admit_with_ceiling(
        &mut self,
        input: NewInput,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> Result<InputAck, Refusal> {
        self.check_tui_free().await?;
        // A lost seal can cause redelivery. Check in the mailbox so concurrent
        // retries cannot both append, even if the first caller was cancelled.
        let channel = input.from.is_human() && input.from != InputSource::User;
        if channel && let Some(old) = self.prior_input(&input.client_request_id)? {
            if old.from != input.from || old.text != input.text {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    "Conflicting channel receipt",
                ));
            }
            return Ok(InputAck::prior(old.input_id));
        }
        self.accept_with_ceiling(input, Vec::new(), false, Some(ceiling), None, None)
            .await
    }

    #[inline(never)]
    pub(super) fn handle_inputs(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                Msg::ChatApproval(cmd, reply) => {
                    let result = self.chat_approve(*cmd).await;
                    let _ = reply.send(result);
                }
                Msg::UiInput(input, reply, ui, _) => {
                    let result = match self.check_tui_free().await {
                        Ok(()) => {
                            Box::pin(self.accept_with_ceiling_inner(
                                input,
                                Vec::new(),
                                false,
                                None,
                                None,
                                None,
                                None,
                                None,
                                Some(ui),
                            ))
                            .await
                        }
                        Err(refusal) => Err(refusal),
                    };
                    let _ = reply.send(result);
                }
                Msg::Input(input, reply) | Msg::TracedInput(input, reply, _) => {
                    let wait_wake = matches!(input.from, InputSource::System)
                        && input.client_request_id.starts_with("bot-wait:");
                    let _wake_fence = if wait_wake {
                        match crate::bot::waits::claim_wake_fence(
                            &self.host,
                            &self.id,
                            &input.client_request_id,
                        ) {
                            Some(guard) => Some(guard),
                            None => {
                                let _ = reply.send(Err(Refusal::new(
                                    Reason::NotAvailable,
                                    "wait wake fence expired",
                                )));
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    // The wait outbox may replay after acceptance but before its removal is durable.
                    // This check runs in the actor, serialized with input acceptance.
                    let prior = if wait_wake {
                        let store = self.host.store().clone();
                        let thread = self.id.clone();
                        let request = input.client_request_id.clone();
                        tokio::task::spawn_blocking(move || {
                            store.read_after(&thread, 0).map(|lines| {
                                accepted_input(lines, |i| {
                                    i.client_request_id == request
                                        && matches!(i.from, InputSource::System)
                                })
                                .map(|i| InputAck::prior(i.input_id))
                            })
                        })
                        .await
                        .map_err(|_| Refusal::new(Reason::Internal, "failed to check wait wake"))
                        .and_then(|result| {
                            result.map_err(|_| {
                                Refusal::new(Reason::Internal, "failed to read wait wake")
                            })
                        })
                    } else {
                        Ok(None)
                    };
                    let result = if wait_wake
                        && !crate::bot::waits::wake_fence_valid(&self.host, &self.id)
                    {
                        Err(Refusal::new(
                            Reason::NotAvailable,
                            "wait wake brain fence expired",
                        ))
                    } else {
                        match prior {
                            Ok(Some(ack)) => Ok(ack),
                            Ok(None) => match self.check_tui_free().await {
                                Ok(())
                                    if wait_wake
                                        && !crate::bot::waits::wake_fence_valid(
                                            &self.host, &self.id,
                                        ) =>
                                {
                                    Err(Refusal::new(
                                        Reason::NotAvailable,
                                        "wait wake brain fence expired",
                                    ))
                                }
                                Ok(()) => self.accept(input).await,
                                Err(refusal) => Err(refusal),
                            },
                            Err(refusal) => Err(refusal),
                        }
                    };
                    let _ = reply.send(result);
                }
                Msg::InputWithCeiling(input, ceiling, reply) => {
                    let result = self.admit_with_ceiling(input, ceiling).await;
                    let _ = reply.send(result);
                }
                Msg::FreshSessionInput(input, reply) => {
                    drop(reply.send(self.fresh_session_input(input).await))
                }
                Msg::BoardWake(input, urgent, reply) => {
                    drop(reply.send(self.board_wake(input, urgent).await))
                }
                Msg::ApprovedInput(delivery, reply) => {
                    let result = self.accept_approved(delivery).await;
                    let _ = reply.send(result);
                }
                Msg::Wake(mut input, reply) => {
                    let automatic = input.client_request_id.starts_with("pr-watch:");
                    let is_progress_wake =
                        input.client_request_id.starts_with("pr-watch:progress:");
                    let once = automatic
                        || (input.client_request_id)
                            .starts_with(crate::bot::runtime::EXCHANGE_RETURN_KEY);
                    let prior = if once {
                        self.prior_wake(&input.client_request_id).await
                    } else {
                        Ok(None)
                    };
                    let result = match prior {
                        Ok(Some(ack)) => Ok(ack),
                        // While a turn runs that the engine can steer, the watch's updates are
                        // steered into it (one input for every update waiting at that moment).
                        // Routine progress waits for a person's turn to end (below).
                        Ok(None)
                            if automatic
                                && !self.held
                                && self.wake_steers_now()
                                && !crate::core::queue_policy::watch_update_waits_for_turn_end(
                                    &input.client_request_id,
                                    &input.text,
                                    self.person_started_run(),
                                ) =>
                        {
                            input.mode = Some(InputMode::Steer);
                            self.steering_watch_wake = true;
                            let accepted = self.accept_with(input, Vec::new(), automatic).await;
                            self.steering_watch_wake = false;
                            accepted
                        }
                        // Otherwise a watch update never becomes a queued row while a turn runs:
                        // it waits with the watch, which sends the thread's updates together
                        // when this actor is idle again. A person's Stop with hold keeps them
                        // queued as before (they see them when they resume).
                        Ok(None)
                            if automatic && !self.held && !matches!(self.phase, Phase::Idle) =>
                        {
                            self.watch_updates_held = true;
                            Err(Refusal::new(
                                Reason::NotAvailable,
                                crate::core::pr_watch::HELD,
                            ))
                        }
                        // A held queue keeps one row per PR (unwatching one cancels just it).
                        Ok(None)
                            if automatic
                                && self.held
                                && crate::core::pr_watch::is_block(&input.client_request_id) =>
                        {
                            Err(Refusal::new(
                                Reason::NotAvailable,
                                crate::core::pr_watch::SPLIT,
                            ))
                        }
                        Ok(None) => self.accept_with(input, Vec::new(), automatic).await,
                        Err(error) => Err(error),
                    };
                    // A steered update never starts a run of its own.
                    if is_progress_wake
                        && let Ok(ref ack) = result
                        && ack.run_id.is_none()
                    {
                        self.progress_wake_inputs.insert(ack.input_id.clone());
                    }
                    let _ = reply.send(result);
                }
                Msg::CancelWatchWakes(ids, reply) => {
                    let _ = reply.send(self.cancel_watch_wakes(Some(&ids)));
                }
                Msg::Withdraw(inputs, reply) => {
                    let _ = reply.send(self.withdraw(&inputs));
                    self.maybe_start();
                }
                Msg::TuiReleased => {
                    self.tui_wait_armed = false;
                    self.maybe_start();
                }
                Msg::OpenTui(size, reply) => {
                    let result = self.open_tui(size).await;
                    let _ = reply.send(result);
                }
                Msg::ResumeQueue(reply) => {
                    let result = self.check_tui_free().await;
                    if result.is_ok() {
                        self.set_held(false);
                        self.apply_deferred_bot_switch().await;
                        self.maybe_start();
                    }
                    let _ = reply.send(result);
                }
                Msg::HoldQueue {
                    held,
                    expected_queue_revision,
                    reply,
                } => {
                    let result = match self.check_queue_cas(expected_queue_revision) {
                        Err(refused) => Err(refused),
                        Ok(()) if held => {
                            self.set_held(true);
                            Ok(())
                        }
                        Ok(()) => {
                            let res = self.check_tui_free().await;
                            if res.is_ok() {
                                self.set_held(false);
                                self.apply_deferred_bot_switch().await;
                                self.maybe_start();
                            }
                            res
                        }
                    };
                    let _ = reply.send(result);
                }
                Msg::StartQueued(input_id, reply) => self.start_queued(input_id, reply).await,
                Msg::Queue(edit, reply) => {
                    let result = self.edit_queue(edit).await;
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::Detach(ceiling, reply) => drop(reply.send(self.detach(ceiling).await)),
                Msg::ChildResult {
                    outcome,
                    only_if_running,
                } => self.child_result(outcome, only_if_running).await,
                _ => unreachable!("msg_part routed non-input message to handle_inputs"),
            }
        })
    }

    #[inline(never)]
    pub(super) fn handle_controls(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                Msg::SwitchProvider {
                    selection,
                    defer_if_busy,
                    runtime_mode,
                    follow_up_mode,
                    reply,
                } => {
                    #[cfg(any(test, feature = "test-support"))]
                    crate::core::commands::pause_test_memory(&format!("switch-pause:{}", self.id))
                        .await;
                    let result = self
                        .switch_provider(selection, defer_if_busy, runtime_mode, follow_up_mode)
                        .await;
                    let _ = reply.send(result);
                }
                Msg::MoveAccount(selection, reply) => {
                    let _ = reply.send(self.move_account(selection).await);
                }
                Msg::TellUntold => self.failover_ended(),
                Msg::ReconcileBotProvider {
                    bot_id,
                    selection,
                    expected_profile,
                    expected,
                    reply,
                } => {
                    #[cfg(any(test, feature = "test-support"))]
                    crate::core::commands::pause_test_memory(&format!("switch-pause:{}", self.id))
                        .await;
                    let providers = &self.host.inner.providers;
                    let still_wanted = !self.host.is_shutting_down()
                        && self.host.bot(&bot_id).is_some_and(|bot| {
                            bot.archived_at.is_none()
                                && bot.session_thread_id == self.id
                                && bot.default_model_selection == expected_profile
                        })
                        && self.host.inner.store.card(&self.id).is_some_and(|card| {
                            crate::bot::registry::thread_selection(&card) == expected
                        })
                        && providers
                            .instance(selection.instance_id.as_str())
                            .is_some_and(|instance| instance.enabled)
                        && providers
                            .model_elsewhere(selection.instance_id.as_str(), &selection.model)
                            .is_none()
                        // The catalog may have changed since the pass checked it: the selection must
                        // still run as chosen (no stripped options, no other model).
                        && matches!(
                            crate::bot::models::deferred_selection(&self.host, &selection),
                            Ok(Some(ref valid)) if *valid == selection
                        );
                    let result = if still_wanted {
                        self.switch_provider(selection, true, None, None).await
                    } else {
                        Ok(())
                    };
                    let _ = reply.send(result);
                }
                Msg::ChangeThread(changed, reply) => {
                    let result = if self.host.inner.store.card(&self.id).is_none() {
                        Err(Refusal::new(Reason::ThreadNotFound, "thread not found"))
                    } else {
                        self.host
                            .append(&self.id, vec![LogEvent::ThreadChanged(changed)])
                            .map(|_| ())
                            .map_err(|e| match e {
                                crate::store::StoreError::ThreadMissing(id) => Refusal::new(
                                    Reason::ThreadNotFound,
                                    format!("thread {id} not found"),
                                ),
                                other => Refusal::new(Reason::Internal, other.to_string()),
                            })
                    };
                    let _ = reply.send(result);
                }
                Msg::PersistenceControl {
                    action,
                    expected,
                    reply,
                } => {
                    let _ = reply.send(Box::pin(self.persistence_control(action, expected)).await);
                }
                Msg::GoalControl { action, reply } => {
                    if let Some(fut) = self.on_goal_control(action, reply) {
                        fut.await;
                    }
                }
                Msg::Resolve(resolution, reply) => {
                    let result = if crate::bot::escalation::is_request(&resolution.request_id) {
                        Err(Refusal::new(
                            Reason::NotAllowed,
                            "this approval requires a person in the local app",
                        ))
                    } else {
                        self.resolve(resolution).await
                    };
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::ResolveEscalation(resolution, reply) => {
                    let result = if crate::bot::escalation::is_request(&resolution.request_id) {
                        self.resolve(resolution).await
                    } else {
                        Err(Refusal::new(
                            Reason::NotAllowed,
                            "invalid escalation approval",
                        ))
                    };
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::ResolveWithCeiling(resolution, ceiling, reply) => {
                    let result = if crate::bot::escalation::is_request(&resolution.request_id) {
                        Err(Refusal::new(
                            Reason::NotAllowed,
                            "this approval requires a person in the local app",
                        ))
                    } else {
                        match self.host.inner.store.card(&self.id) {
                            None => Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
                            Some(card)
                                if crate::bot::routing::exceeds(
                                    &ceiling,
                                    &card.engine.runtime_mode,
                                ) =>
                            {
                                Err(Refusal::new(
                                    Reason::RuntimeModeEscalationDenied,
                                    format!(
                                        "Thread {} runs in {} mode, above the caller's {} mode; nothing was changed.",
                                        card.id,
                                        card.engine.runtime_mode.as_str(),
                                        ceiling.as_str()
                                    ),
                                ))
                            }
                            Some(_) => self.resolve(resolution).await,
                        }
                    };
                    let _ = reply.send(result);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                Msg::Organize(op, reply) => self.handle_organize(op, None, reply).await,
                Msg::OrganizeWithCeiling(op, ceiling, reply) => {
                    self.handle_organize(op, Some(ceiling), reply).await;
                }
                Msg::ArmSettleAfter { run_id, reply } => {
                    // The run is going (or published and still starting: no steer yet). A repeat
                    // re-arms the same run (v1: it settles that run once however often it is
                    // armed); steers count from the newest request.
                    let steers = match &self.phase {
                        Phase::Running(run) if run.run_id == run_id => {
                            Some((run.steers.accepted, run.steered.clone()))
                        }
                        _ if self
                            .host
                            .runtime_of(&self.id)
                            .and_then(|rt| rt.active_run)
                            .as_ref()
                            == Some(&run_id) =>
                        {
                            Some((0, Vec::new()))
                        }
                        _ => None,
                    };
                    let ended = self
                        .last_run_end
                        .clone()
                        .filter(|(ended, ..)| *ended == run_id);
                    let armed = if let Some((steers, unread)) = steers {
                        self.settle_after = Some(SettleAfter {
                            run_id,
                            steers,
                            unread,
                            run_done: false,
                            deadline: Instant::now() + SETTLE_AFTER_RUN_WAIT,
                        });
                        true
                    } else if let Some((ended, outcome, steers)) = ended {
                        // The run ended just before this reached the actor: decide as at its end
                        // (no steer can follow the request).
                        self.settle_after = Some(SettleAfter {
                            run_id: ended.clone(),
                            steers: steers.accepted,
                            unread: Vec::new(),
                            run_done: false,
                            deadline: Instant::now() + SETTLE_AFTER_RUN_WAIT,
                        });
                        self.settle_after_run_ended(&ended, &outcome, &steers);
                        self.try_settle_after().await;
                        true
                    } else {
                        false
                    };
                    let _ = reply.send(Ok(armed));
                }
                Msg::Settled => {
                    let settled = self.host.inner.store.card(&self.id).is_some_and(|c| {
                        c.settled_override == Some(goat2_contracts::SettledOverride::Settled)
                    });
                    if settled {
                        self.end_watches_and_bg_processes(true).await;
                    }
                    if settled && matches!(self.phase, Phase::Idle) && self.session.is_some() {
                        self.stop_session("settled").await;
                    }
                }
                _ => unreachable!("msg_part routed non-control message to handle_controls"),
            }
        })
    }

    async fn handle_organize(
        &mut self,
        op: crate::thread_actions::OrganizeOp,
        ceiling: Option<goat2_contracts::RuntimeMode>,
        reply: oneshot::Sender<Result<goat2_contracts::ThreadCard, Refusal>>,
    ) {
        let result = self.organize_with_ceiling(op, ceiling).await;
        if result
            .as_ref()
            .is_ok_and(|c| !crate::core::pr_watch::eligible(Some(c)))
        {
            self.end_watches_and_bg_processes(true).await;
        }
        let _ = reply.send(result);
        self.apply_deferred_bot_switch().await;
        self.maybe_start();
    }

    async fn end_bg_processes(&self) {
        if self.host.bg_processes().end_thread(&self.id).await > 0 {
            self.host.refresh_overlay_card(&self.id);
        }
    }

    async fn end_watches_and_bg_processes(&mut self, cancel_by_ids: bool) {
        self.end_bg_processes().await;
        match crate::core::pr_watch::end_thread(&self.host, &self.id).await {
            Ok(ids) => {
                if let Err(err) = self.cancel_watch_wakes(cancel_by_ids.then_some(ids.as_slice())) {
                    tracing::warn!(thread = %self.id, error = %err.message, "could not cancel pull request wakes");
                }
            }
            Err(err) => {
                tracing::warn!(thread = %self.id, %err, "could not stop pull request watches")
            }
        }
    }
}
