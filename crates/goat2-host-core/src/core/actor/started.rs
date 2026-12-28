//! Actor methods: Session started, goal control, turn model resolution and pre-send failures.

use super::*;

/// After so many starts in a row the person hears about it.
const MOST_FENCE_RESTARTS: u8 = 4;
const FENCE_CHANGED: &str =
    "What this session may access changed while it started. Ask for the goal again.";
const FENCE_DOES_NOT_HOLD: &str = "This session was started several times, and its Vault fence did not hold each time. Send the message again, or turn the Vault fence off.";

impl Actor {
    #[inline(never)]
    pub(super) fn on_started(&mut self, started: StartedPayload) -> BoxFuture<'_, ()> {
        Box::pin(self.on_started_inner(started))
    }

    pub(super) async fn on_started_inner(&mut self, started: StartedPayload) {
        let StartedPayload {
            pgen,
            start,
            cwd,
            result,
            usage_epoch,
            mut capabilities,
            approval_guards,
            frozen_l1,
            resumed_memory_state,
            memory_policy,
            memory_free_instructions,
        } = started;
        // Every way out settles the start, after any engine shutdown below has finished.
        let _settle = SettleStart(self.host.clone(), start);
        if pgen != self.pgen {
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            return;
        }
        let Phase::Starting(permit) = std::mem::replace(&mut self.phase, Phase::Idle) else {
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            return;
        };
        if self.is_fenced() {
            // Started after the fence tripped: shut it down, start no run.
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            drop(permit);
            self.workspace_hold = None;
            self.fail_pending_goal_control(Reason::RestartRequired, FENCED);
            return;
        }
        match result {
            Ok(handle) => {
                // A provider can return a fresh thread even when given a resume id.
                // Reject that handle before registering it or replacing session memory.
                if self.pending_goal_control.is_none()
                    && let Some(card) = self.host.inner.store.card(&self.id)
                    && !self.valid_resume_batch(
                        &card,
                        &self.batch_after_continuation_rule(&self.pending()),
                        Some(&handle.engine_ref),
                    )
                {
                    handle.session.shutdown().await;
                    self.host.revoke_tokens(&self.id);
                    self.fail_before_send(permit, "The paused session could not be restored.")
                        .await;
                    return;
                }
                // External MCP servers are registered once when the provider process starts. If a
                // server write raced that start, never admit a process built from the older epoch.
                if !mcp_server_snapshot_is_current(
                    &self.host,
                    capabilities.mcp_servers_epoch,
                    capabilities.mcp_servers_fingerprint,
                ) {
                    handle.session.shutdown().await;
                    drop(permit);
                    self.maybe_start();
                    return;
                }
                // The same for the Vault fence. The access mode can have changed during the start, and the next turn takes
                // the one that is saved now.
                let fence = capabilities.vault_fence.as_deref();
                if let Some(card) = self.host.inner.store.card(&self.id)
                    && (self.host)
                        .is_fence_outdated(&self.id, fence, &card.engine.runtime_mode)
                        .await
                {
                    handle.session.shutdown().await;
                    // Only messages start a session again by themselves.
                    if self.pending_goal_control.is_some() {
                        self.workspace_hold = None;
                        self.fail_pending_goal_control(Reason::NotAvailable, FENCE_CHANGED);
                    }
                    self.fence_restarts += 1;
                    if self.fence_restarts >= MOST_FENCE_RESTARTS {
                        self.fence_restarts = 0;
                        self.fail_before_send(permit, FENCE_DOES_NOT_HOLD).await;
                        return;
                    }
                    drop(permit);
                    self.not_before = Some(Instant::now() + std::time::Duration::from_secs(1));
                    self.arm_tick();
                    return;
                }
                self.fence_restarts = 0;
                // Provider start may finish after the policy changed, even if it had no L1
                // memory. Do not admit a session built for an earlier capability generation.
                let policy_fence = self.host.inner.secrets.memory().send_fence_read().await;
                let bot_reset_fenced = capabilities.bot_reset_epoch.as_ref().is_some_and(
                    |(bot_id, captured_epoch)| {
                        goat2_host_ports::core::bot_reset_fence::current_epoch(
                            &self.host.options().data_dir,
                            bot_id,
                        ) != *captured_epoch
                            || goat2_host_ports::core::bot_reset_fence::is_in_progress(
                                &self.host.options().data_dir,
                                bot_id,
                            )
                            || goat2_host_ports::core::bot_reset_fence::invalidates_ref(
                                &self.host.options().data_dir,
                                bot_id,
                                &handle.engine_ref.id,
                            )
                    },
                ) || self.host.inner.store.card(&self.id).is_some_and(|c| {
                    resolve_owning_bot(&self.host, &c).is_some_and(|bot| {
                        goat2_host_ports::core::bot_reset_fence::is_in_progress(
                            &self.host.options().data_dir,
                            bot.bot_id.as_str(),
                        ) || goat2_host_ports::core::bot_reset_fence::invalidates_ref(
                            &self.host.options().data_dir,
                            bot.bot_id.as_str(),
                            &handle.engine_ref.id,
                        )
                    })
                });
                // So can the access mode, which an engine that fixes it at launch cannot follow.
                let instance = &capabilities.provider_instance_id;
                let mode_changed = !self.switches_of(handle.session.as_ref(), instance).1
                    && self.wanted_modes() != capabilities.modes;
                if self.memory_reset_pending
                    || bot_reset_fenced
                    || mode_changed
                    || !capability_policy_current(&self.host, &self.id, capabilities.policy)
                {
                    self.memory_reset_pending = false;
                    // Nothing of it is admitted: a policy change never waits on its engine's stop.
                    drop(policy_fence);
                    handle.session.shutdown().await;
                    drop(permit);
                    self.fail_pending_goal_control(Reason::NotAvailable, FENCE_CHANGED);
                    self.maybe_start();
                    return;
                }
                // Durable: a brief whose turn never ran is sent again, also after a restart.
                if self.host.inner.store.card(&self.id).is_some_and(|c| {
                    crate::bot::brief_needed(&self.host, &c, &handle.engine_ref)
                        || (!crate::bot::capabilities::personal_memory_access(&self.host, &c.id)
                            && resolve_owning_bot(&self.host, &c).is_some())
                }) {
                    self.brief_due = Some(handle.engine_ref.clone());
                }
                let session: Arc<dyn EngineSession> = Arc::from(handle.session);
                if !self
                    .host
                    .register_session(&self.id, start, pgen, session.clone())
                {
                    // The host is shutting down: this engine is not registered, it stops.
                    drop(policy_fence);
                    session.shutdown().await;
                    drop(permit);
                    self.workspace_hold = None;
                    self.fail_pending_goal_control(
                        Reason::NotAvailable,
                        "the host is shutting down",
                    );
                    return;
                }
                if let Some(config) = capabilities.mcp_config.clone() {
                    self.host.inner.mcp.mcp_telemetry().session_registered(
                        self.id.as_str(),
                        pgen,
                        config,
                        chrono::Utc::now().timestamp_millis(),
                    );
                }
                self.host.engine_groups_changed();
                let vault_fence = capabilities.vault_fence.take();
                (self.host).runtime_update(&self.id, |rt| rt.vault_fence = vault_fence);
                let (
                    provided_receipt_recorded,
                    recalled_chunks,
                    recalled_turns_count,
                    last_user_message,
                ) = match resumed_memory_state {
                    Some(restored) if restored.engine_ref == handle.engine_ref => (
                        restored.provided_receipt_recorded,
                        restored.recalled_chunks.into_iter().collect(),
                        restored.recalled_turns_count,
                        restored.last_user_message,
                    ),
                    _ => (false, std::collections::HashSet::new(), 0, None),
                };
                crate::memory::context::persist_session_memory_state(
                    self.host.inner.secrets.memory().memory_root().to_path_buf(),
                    self.id.clone(),
                    crate::memory::context::PersistedSessionMemoryState {
                        engine_ref: handle.engine_ref.clone(),
                        frozen_l1: frozen_l1.clone(),
                        provided_receipt_recorded,
                        recalled_chunks: recalled_chunks.iter().cloned().collect(),
                        recalled_turns_count,
                        last_user_message: last_user_message.clone(),
                    },
                );
                if self
                    .session
                    .replace(Session {
                        pgen,
                        session,
                        cwd,
                        modes: capabilities.modes,
                        engine_ref: handle.engine_ref.clone(),
                        driver: handle.engine_ref.driver.clone(),
                        usage_epoch,
                        has_goat_tools: capabilities.has_goat_tools,
                        screen_capable: capabilities.screen_capable,
                        transfer_fingerprint: self
                            .host
                            .transfer_fingerprint(&capabilities.provider_instance_id)
                            // Replaced during the start, nobody knows which one the engine read.
                            .filter(|now| capabilities.transfer_fingerprint.as_ref() == Some(now)),
                        provider_instance_id: capabilities.provider_instance_id,
                        mcp_servers_epoch: capabilities.mcp_servers_epoch,
                        mcp_servers_fingerprint: capabilities.mcp_servers_fingerprint,
                        injected_caps: capabilities.initial_caps,
                        _secret_guards: approval_guards,
                        capability_policy: capabilities.policy,
                        memory_policy: memory_policy.filter(|_| frozen_l1.is_some()),
                        memory_free_instructions: memory_free_instructions
                            .filter(|_| frozen_l1.is_some()),
                        memory_withdrawal: None,
                        memory_forced_withdrawn: false,
                        frozen_l1,
                        provided_receipt_recorded,
                        recalled_chunks,
                        recalled_turns_count,
                        last_user_message,
                    })
                    .is_none()
                {
                    self.host.inner.secrets.memory().on_session_started();
                }
                let mut events = handle.events;
                let tx = self.tx.clone();
                let (host, thread) = (self.host.clone(), self.id.clone());
                tokio::spawn(async move {
                    let mut exited = false;
                    while let Some(event) = events.recv().await {
                        exited |= matches!(event, EngineEvent::Exited { .. });
                        if let EngineEvent::TurnStarted { run_id, turn } = &event {
                            host.bind_start_gate(&thread, pgen, run_id, &turn.id);
                        }
                        if let EngineEvent::StartHoldChanged { run_id, hold } = &event {
                            host.publish_start_hold(&thread, pgen, run_id, hold.clone());
                        }
                        if tx.send(Msg::Engine { pgen, event }).is_err() {
                            return;
                        }
                    }
                    if !exited {
                        let _ = tx.send(Msg::Engine {
                            pgen,
                            event: EngineEvent::Exited {
                                reason: "engine event stream closed".to_owned(),
                            },
                        });
                    }
                });
                self.host
                    .inner
                    .secrets
                    .memory_withdrawals()
                    .session_started(&self.id, pgen);
                drop(policy_fence);
                if let Some(pending) = self.pending_goal_control.take() {
                    self.finish_goal_control(
                        pending.action,
                        Some(permit),
                        Some(handle.engine_ref),
                        pending.reply,
                    )
                    .await;
                } else {
                    Box::pin(self.begin_run(permit, Some(handle.engine_ref))).await;
                }
                // P0-01.8: a memory-off or ceiling change that committed while this session was
                // starting found no session here to withdraw from. A run on a withdrawn session
                // stops it above; one still live withdraws now.
                if self.session.as_ref().is_some_and(|s| s.pgen == pgen) {
                    self.withdraw_session_memory();
                }
            }
            Err(reason) => {
                self.fence_restarts = 0;
                self.host.revoke_tokens(&self.id);
                if let Some(pending) = self.pending_goal_control.take() {
                    drop(permit);
                    self.workspace_hold = None;
                    let _ = pending
                        .reply
                        .send(Err(Refusal::new(Reason::Internal, reason)));
                    self.maybe_start();
                } else {
                    self.fail_before_send(permit, &reason).await;
                }
            }
        }
    }

    pub(super) fn fail_pending_goal_control(&mut self, reason: Reason, message: impl Into<String>) {
        if let Some(pending) = self.pending_goal_control.take() {
            let _ = pending.reply.send(Err(Refusal::new(reason, message)));
        }
    }

    #[inline(never)]
    pub(super) fn on_goal_control(
        &mut self,
        action: goat2_contracts::GoalControlAction,
        reply: Reply<goat2_contracts::GoalControlResult>,
    ) -> Option<BoxFuture<'_, ()>> {
        if self.is_fenced() {
            let _ = reply.send(Err(fenced_refusal()));
            return None;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            let _ = reply.send(Err(Refusal::new(
                Reason::ThreadNotFound,
                format!("thread {} not found", self.id),
            )));
            return None;
        };
        if card.archived_at.is_some() {
            let _ = reply.send(Err(Refusal::new(
                Reason::NotAllowed,
                "cannot control the goal of an archived thread",
            )));
            return None;
        }
        if self.pending_goal_control.is_some() {
            let _ = reply.send(Err(Refusal::new(
                Reason::ThreadRunning,
                "a goal control request is already in flight",
            )));
            return None;
        }
        let has_live_session = self
            .session
            .as_ref()
            .is_some_and(|s| !s.session.is_exited());
        // Pause and Clear on an already-live session run immediately, including while a turn runs.
        if has_live_session && !matches!(action, goat2_contracts::GoalControlAction::Resume) {
            return Some(self.finish_goal_control(action, None, None, reply));
        }
        if !matches!(self.phase, Phase::Idle) {
            let _ = reply.send(Err(Refusal::new(
                Reason::ThreadRunning,
                "a turn is already running in this thread",
            )));
            return None;
        }
        if !has_live_session && card.engine_ref.is_none() {
            let _ = reply.send(Err(Refusal::new(
                Reason::NotAvailable,
                "this thread has no active provider session yet",
            )));
            return None;
        }
        self.pending_goal_control = Some(PendingGoalControl { action, reply });
        self.phase = Phase::WaitingPermit;
        self.permit_generation = self.permit_generation.wrapping_add(1);
        let mut rx = self
            .host
            .inner
            .sched
            .acquire_for(Priority::Human, self.id.clone());
        let tx = self.tx.clone();
        if let Ok(permit) = rx.try_recv() {
            self.start_admitted = true;
            if let Some(wait) = self.permit_wait.take() {
                wait.abort();
                self.host.inner.sched.withdraw(&self.id);
            }
            // Route through the mailbox like `maybe_start` so `on_goal_control` never nests
            // `on_permit`'s debug future on the `Actor::handle` stack.
            let _ = tx.send(Msg::Permit(permit));
            return None;
        }
        self.start_admitted = false;
        let task = tokio::spawn(async move {
            if let Ok(permit) = rx.await {
                let _ = tx.send(Msg::Permit(permit));
            }
        });
        if let Some(prev) = self.permit_wait.replace(task.abort_handle()) {
            prev.abort();
        }
        None
    }

    #[inline(never)]
    pub(super) fn finish_goal_control(
        &mut self,
        action: goat2_contracts::GoalControlAction,
        permit: Option<RunPermit>,
        engine_ref: Option<goat2_contracts::EngineRef>,
        reply: Reply<goat2_contracts::GoalControlResult>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // Archived while its engine started: a goal goes on only in an open thread (#7240).
            let archived = action == goat2_contracts::GoalControlAction::Resume && self.archived();
            let session = self.session.as_ref().filter(|_| !archived);
            let Some((session, driver, pgen)) =
                session.map(|s| (s.session.clone(), s.driver.clone(), s.pgen))
            else {
                let had_permit = permit.is_some();
                drop(permit);
                if had_permit {
                    self.phase = Phase::Idle;
                    self.workspace_hold = None;
                }
                let _ = reply.send(Err(match archived {
                    true => Refusal::new(Reason::NotAllowed, "the thread is archived"),
                    false => Refusal::new(
                        Reason::NotAvailable,
                        "no provider session is running for this thread",
                    ),
                }));
                if had_permit {
                    self.maybe_start();
                }
                return;
            };
            let Some(card) = self.host.inner.store.card(&self.id) else {
                if permit.is_some() {
                    self.phase = Phase::Idle;
                    self.workspace_hold = None;
                }
                let _ = reply.send(Err(Refusal::new(
                    Reason::ThreadNotFound,
                    format!("thread {} not found", self.id),
                )));
                return;
            };
            let is_resume = matches!(action, goat2_contracts::GoalControlAction::Resume);
            if is_resume
                && let Some(refusal) = self
                    .host
                    .thread_transfer_refusal(&self.id, &card.engine.model_selection)
                    .or_else(|| {
                        // The goal goes on in the live session, which has the old sign-in.
                        self.transfer_account_changed().then_some(
                            crate::core::google_ai_transfer::TransferRefusal::Unavailable,
                        )
                    })
            {
                let had_permit = permit.is_some();
                drop(permit);
                if had_permit {
                    self.phase = Phase::Idle;
                    self.workspace_hold = None;
                }
                let _ = reply.send(Err(Refusal::new(Reason::NotAllowed, refusal.message())));
                if had_permit {
                    self.maybe_start();
                }
                return;
            }
            if is_resume {
                self.record_transfer_receiver(&card.engine.model_selection);
            }
            let run_id = is_resume.then(|| RunId::new(new_id("run")));
            if let (Some(run_id), Some(permit)) = (run_id.as_ref(), permit.as_ref()) {
                let slot = permit.slot();
                self.host.runtime_update(&self.id, |rt| {
                    // A resumed goal carries no message.
                    rt.run_has_person = false;
                    rt.run_mode = Some((run_id.clone(), card.engine.runtime_mode.clone()));
                });
                if session.reports_turn_started() {
                    self.host.open_start_gate(
                        &self.id,
                        run_id,
                        pgen,
                        slot,
                        crate::screen::ScreenBindingHints::default(),
                    );
                } else {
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
                        rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
                        rt.run_slot = Some(slot);
                        rt.session_alive = true;
                        rt.process_generation = pgen;
                    });
                }
            }
            let settings = self.settings_of(&card, run_id.clone());
            let ready = match is_resume {
                true => self.set_changed_modes(&settings).await,
                false => Ok(()),
            };
            let result = match ready {
                Ok(()) => session.goal_control(action, run_id.clone()).await,
                Err(refused) => Err(refused),
            };
            match result {
                Ok(outcome) => {
                    let mut events = Vec::new();
                    if card.goal != outcome.goal {
                        events.push(LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                            goal: outcome.goal.clone(),
                        }));
                    }
                    match (outcome.resumed_turn_id, run_id, permit) {
                        (Some(turn_id), Some(run_id), Some(permit)) => {
                            permit.turn_accepted();
                            events.push(LogEvent::RunStarted(RunStarted {
                                run_id: run_id.clone(),
                                input_ids: Vec::new(),
                                generation: self.host.inner.opts.host_generation,
                                engine_ref,
                            }));
                            events.push(LogEvent::RunAccepted(RunAccepted {
                                run_id: run_id.clone(),
                                engine_turn_ref: Some(EngineTurnRef {
                                    driver,
                                    id: turn_id.clone(),
                                }),
                                actual_execution: self.actual_execution(&settings, None),
                            }));
                            let recorded = self.append(events).is_some();
                            session.goal_recorded(outcome.goal.clone(), recorded);
                            if recorded {
                                self.forget_settled_turn();
                                self.turn_runs.push_back((turn_id.clone(), run_id.clone()));
                                let wait = self.new_wait(&run_id);
                                self.phase = Phase::Running(ActiveRun {
                                    started_ms: goat2_engine_api::now_ms(),
                                    persistent: false,
                                    pause_requested: false,
                                    wait,
                                    run_id,
                                    turn_id,
                                    permit,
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
                                    held_reply: None,
                                });
                            } else {
                                self.host.refuse_start_gate(&self.id, &run_id);
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                            }
                        }
                        (_, run_id, permit) => {
                            if let Some(run_id) = run_id.as_ref() {
                                self.host.refuse_start_gate(&self.id, run_id);
                            }
                            let recorded = if events.is_empty() {
                                true
                            } else {
                                self.append(events).is_some()
                            };
                            session.goal_recorded(outcome.goal.clone(), recorded);
                            let had_permit = permit.is_some();
                            drop(permit);
                            if had_permit {
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                            }
                            let _ = reply.send(Ok(goat2_contracts::GoalControlResult {
                                goal: outcome.goal,
                                cleared: outcome.cleared,
                            }));
                            if had_permit {
                                self.maybe_start();
                            }
                            return;
                        }
                    }
                    let _ = reply.send(Ok(goat2_contracts::GoalControlResult {
                        goal: outcome.goal,
                        cleared: outcome.cleared,
                    }));
                }
                Err(err) => {
                    if let Some(run_id) = run_id.as_ref() {
                        self.host.refuse_start_gate(&self.id, run_id);
                    }
                    let had_permit = permit.is_some();
                    drop(permit);
                    if had_permit {
                        self.phase = Phase::Idle;
                        self.workspace_hold = None;
                    }
                    let reason = match &err {
                        goat2_engine_api::EngineError::Unsupported(_) => Reason::NotAvailable,
                        goat2_engine_api::EngineError::NotAllowed(_) => Reason::NotAllowed,
                        _ => Reason::Internal,
                    };
                    let _ = reply.send(Err(Refusal::new(reason, err.to_string())));
                    if had_permit {
                        self.maybe_start();
                    }
                }
            }
        })
    }

    /// True iff `batch` is non-empty and consists exclusively of non-terminal PR watch progress
    /// wakes (`pr-watch:progress:`). Uses the in-memory set on the hot path and falls back to
    /// durable `LogEvent::InputAccepted` lines so a host restart between input acceptance and
    /// run start preserves `backgroundWake`.
    pub(super) async fn classify_background_wake_batch(&mut self, batch: &[QueuedInput]) -> bool {
        self.host.note_run_inputs(batch); // The doorbell's wake from the same sources (push/wake.rs).
        let result = if batch.is_empty()
            || !batch
                .iter()
                .all(|q| q.source == goat2_contracts::InputSource::System)
        {
            false
        } else if batch
            .iter()
            .all(|q| self.progress_wake_inputs.contains(&q.input_id))
        {
            true
        } else {
            let store = self.host.store().clone();
            let thread = self.id.clone();
            let missing: std::collections::HashSet<InputId> = batch
                .iter()
                .filter(|q| !self.progress_wake_inputs.contains(&q.input_id))
                .map(|q| q.input_id.clone())
                .collect();
            tokio::task::spawn_blocking(move || {
                let Ok(lines) = store.read_after(&thread, 0) else {
                    return false;
                };
                let mut matched = std::collections::HashSet::new();
                for line in lines {
                    if let LogEvent::InputAccepted(accepted) = line.event
                        && missing.contains(&accepted.input_id)
                        && accepted.client_request_id.starts_with("pr-watch:progress:")
                    {
                        matched.insert(accepted.input_id);
                    }
                }
                matched.len() == missing.len()
            })
            .await
            .unwrap_or(false)
        };
        for q in batch {
            self.progress_wake_inputs.remove(&q.input_id);
        }
        result
    }

    /// The engine never got the inputs: record a failed run whose inputs wait behind a resend
    /// request (resend or drop), visible and kept across a restart, so they are not retried in a
    /// loop. Resend is safe: nothing reached the engine.
    /// The bot model policy for the run starting now ([crate::bot::model_policy]): None runs the
    /// thread's own model as it is; Some((selection, None)) runs the thread's own model as the
    /// catalog verified it (its resolved slug); Some((selection, Some(why))) runs this one reply on
    /// a one-reply override or an approved backup, after the Pool brain fence confirmed this
    /// machine answers for the thread. Err is why nothing may be sent, with the model refusal
    /// when it is one.
    #[inline(never)]
    pub(super) fn turn_model<'a>(&'a self, card: &'a ThreadCard) -> BoxFuture<'a, TurnModelResult> {
        Box::pin(async move {
            let plan = self.turn_model_inner(card).await?;
            if self.batch_from(&self.pending()).is_empty()
                || (self.held && self.start_only.is_none())
            {
                return Ok(plan);
            }
            // Before an engine starts, on the model that will really run.
            let selection = plan
                .as_ref()
                .map_or(&card.engine.model_selection, |(selection, _)| selection);
            match self.host.thread_transfer_refusal(&self.id, selection) {
                Some(refusal) => Err((refusal.message(), None)),
                None => Ok(plan),
            }
        })
    }

    /// Remembers which sign-in the live session's turn goes to, for its tool calls.
    pub(super) fn record_transfer_receiver(&self, selection: &goat2_contracts::ModelSelection) {
        let Some(session) = &self.session else {
            return;
        };
        let receiver = crate::core::google_ai_transfer::TransferReceiver {
            process_generation: session.pgen,
            selection: selection.clone(),
            fingerprint: session.transfer_fingerprint.clone(),
        };
        self.host.runtime_update(&self.id, |rt| {
            rt.transfer_receiver = Some(receiver);
            rt.transfer_session_stale = false;
        });
    }

    /// The thread holds Google Workspace data and the session was started for another account.
    pub(super) fn transfer_account_changed(&self) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        let holds_data = goat2_thread_store::off_async_workers(|| {
            self.host
                .workspace_data_of(&self.id)
                .is_ok_and(|data| !data.is_empty())
        });
        let refused_call = self
            .host
            .runtime_of(&self.id)
            .is_some_and(|rt| rt.transfer_session_stale);
        (holds_data || refused_call)
            && self
                .host
                .transfer_fingerprint(&session.provider_instance_id)
                != session.transfer_fingerprint
    }

    pub(super) async fn turn_model_inner(&self, card: &ThreadCard) -> TurnModelResult {
        let planned = self.policy_turn_model(card).await?;
        let batch = self.batch_from(&self.pending());
        let own = planned.as_ref().map(|p| &p.0);
        let (rt, brief) = (self.host.bot_runtime(), self.brief_due.is_some());
        let routed = (planned.as_ref().is_none_or(|p| p.1.is_none()) && !batch.is_empty())
            .then(|| rt.fast_route(&self.host, card, &batch, brief, own))
            .flatten();
        let Some((selection, why)) = routed else {
            return Ok(planned);
        };
        crate::bot::output_allowed(&self.host, &self.id)
            .await
            .map_err(|why| (why, None))?;
        Ok(Some((selection, Some(why))))
    }

    async fn policy_turn_model(&self, card: &ThreadCard) -> TurnModelResult {
        use crate::bot::model_policy;
        let batch = self.batch_from(&self.pending());
        if batch.is_empty() || (self.held && self.start_only.is_none()) {
            return Ok(None);
        }
        let model_override = batch[0].model_override.as_ref();
        if !model_policy::enabled(&self.host) {
            return match model_override {
                Some(_) => Err((
                    "The bot model policy is off on this host, so this reply's model override was not sent.".to_owned(),
                    None,
                )),
                None => Ok(None),
            };
        }
        let host = &self.host;
        let own = &card.engine.model_selection;
        let plan = match model_override {
            Some(model_override) => {
                model_policy::plan_override(own, model_override, |s| model_policy::check(host, s))
                    .map(|(selection, why)| Some((selection, Some(why))))
            }
            None => match (card.kind == ThreadKind::Bot)
                .then(|| crate::bot::registry::bot_of_thread(host, &self.id))
                .flatten()
            {
                Some(bot) => model_policy::plan_bot_turn(
                    own,
                    &bot.default_model_selection,
                    &bot.approved_fallbacks,
                    |s| model_policy::check(host, s),
                ),
                None => Ok(None),
            },
        };
        match plan {
            Ok(Some((selection, None))) => Ok(Some((selection, None))),
            Ok(Some(plan)) => {
                // The Pool's quorum fence (pool_brain): a reply on another model is still this
                // thread's reply, sent only while this machine answers for it.
                crate::bot::output_allowed(host, &self.id)
                    .await
                    .map_err(|why| (why, None))?;
                Ok(Some(plan))
            }
            Ok(None) => Ok(None),
            Err(unavailable) => Err((model_policy::describe(&unavailable), Some(unavailable))),
        }
    }

    /// `run.accepted.actualExecution` with the bot model policy on: what the live session
    /// accepted ([crate::bot::model_policy::actual_execution]).
    pub(super) fn actual_execution(
        &self,
        settings: &TurnSettings,
        fallback_reason: Option<goat2_contracts::FallbackReason>,
    ) -> Option<Box<goat2_contracts::ActualExecution>> {
        let fast = goat2_host_ports::bot::fast_route::fast_why(fallback_reason.as_ref()).is_some();
        if !fast && !crate::bot::model_policy::enabled(&self.host) {
            return None;
        }
        let provider = &self.session.as_ref()?.provider_instance_id;
        let machine = self
            .host
            .inner
            .mesh
            .machine()
            .and_then(Result::ok)
            .map(|m| m.node_id);
        Some(Box::new(crate::bot::model_policy::actual_execution(
            &settings.model_selection,
            provider,
            machine,
            fallback_reason,
        )))
    }

    #[inline(never)]
    pub(super) fn fail_before_send<'a>(
        &'a mut self,
        permit: RunPermit,
        reason: &'a str,
    ) -> BoxFuture<'a, ()> {
        self.fail_before_send_with(permit, reason, None)
    }

    /// [Self::fail_before_send] recording the model refusal it failed on (bot model policy).
    #[inline(never)]
    pub(super) fn fail_before_send_with<'a>(
        &'a mut self,
        permit: RunPermit,
        reason: &'a str,
        unavailable: Option<Box<goat2_contracts::ModelUnavailable>>,
    ) -> BoxFuture<'a, ()> {
        Box::pin(self.fail_before_send_with_inner(permit, reason, unavailable))
    }

    pub(super) async fn fail_before_send_with_inner(
        &mut self,
        permit: RunPermit,
        reason: &str,
        unavailable: Option<Box<goat2_contracts::ModelUnavailable>>,
    ) {
        let batch = self.batch_from(&self.pending());
        let selected = self.start_only.take().is_some();
        // A missing worktree that could not be restored: the hold and the run say why.
        let restore_failure = self.restore_failure.take();
        // Nothing left to run (the person cancelled the inputs while the engine was starting):
        // no run is written, as in begin_run. A resend request would have nothing to hold.
        if batch.is_empty() {
            drop(permit);
            self.phase = Phase::Idle;
            return;
        }
        let run_id = RunId::new(new_id("run"));
        let input_ids: Vec<InputId> = batch.iter().map(|q| q.input_id.clone()).collect();
        let is_background_wake = self.classify_background_wake_batch(&batch).await;
        self.host.runtime_update(&self.id, |rt| {
            rt.latest_run_background_wake = is_background_wake;
        });
        // Held behind a resend request the person answers: no guard line for them.
        crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
        // Clear any live running items so no pending handoff card ever dangles, while preserving
        // `fold.pending_handoff` so Resend (or a follow-up switch) still delivers the conversation
        // context on a fresh session (GOAT 1 ProviderHandoffPending.ts:17-27).
        self.host
            .running_items_end(&self.id, &self.outlived_items());
        let reason = match &restore_failure {
            Some(why) => format!("{reason}; the missing worktree could not be restored: {why}"),
            None => reason.to_owned(),
        };
        let written = self.append(vec![
            LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids,
                generation: self.host.inner.opts.host_generation,
                engine_ref: None,
            }),
            match &unavailable {
                // The bot model policy refused the model: say so, not that the engine failed.
                Some(_) => model_refused_hold(&run_id),
                None => {
                    let ctx = restore_failure
                        .map(|why| format!("GOAT could not restore the missing worktree: {why}"));
                    start_failed_hold(&run_id, Some(ctx.as_deref().unwrap_or(&reason)))
                }
            },
            LogEvent::RunFinished(RunFinished {
                stopped_by: None,
                token_usage: None,
                run_id: run_id.clone(),
                outcome: RunOutcome::Failed,
                reason: Some(reason.clone()),
                model_unavailable: unavailable,
            }),
        ]);
        if selected
            && written.is_some()
            && let Some(reply) = self.start_reply.take()
        {
            let _ = reply.send(Ok(Some(run_id.clone())));
        }
        drop(permit);
        self.phase = Phase::Idle;
        self.host.runtime_update(&self.id, |rt| {
            rt.report = None;
            rt.notified.clear();
            rt.last_answer.clear();
        });
        self.settle_after_run_ended(&run_id, &RunOutcome::Failed, &RunSteers::default());
        self.last_run_end = Some((run_id.clone(), RunOutcome::Failed, RunSteers::default()));
        self.after_run(Some(run_id), ChildResultStatus::Failed, Some(&reason))
            .await;
    }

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
    ) -> bool {
        if batch.is_empty() || inputs.is_empty() {
            return false;
        }
        // Capture the trusted original before skill bodies, sender notes, screen context, or
        // side-chat/fork material can be interpreted as part of the author's message.
        let personal_skills =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id)
                .personal_skills;
        let snapshot = if let Some(session) = self.session.as_ref().filter(|_| personal_skills) {
            // Discovery failing or stalling (a hung network folder) leaves the input as written,
            // with no native dispatch: the turn never waits on it past the deadline.
            tokio::time::timeout(
                NATIVE_SKILL_DISCOVERY_DEADLINE,
                session.session.native_skill_snapshot(),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
        } else {
            None
        };
        let native_names: Vec<String> = snapshot
            .as_ref()
            .map(|s| s.0.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        for input in inputs.iter_mut() {
            input.native_skills = snapshot.clone();
        }
        let settings = self.host.inner.settings.get();
        let skills = self.host.inner.skills.clone();
        let data_dir = self.host.inner.opts.data_dir.clone();
        let home_dir = self.host.inner.opts.skills_home_dir.clone();
        let cwd_path = (!cwd.is_empty()).then(|| std::path::PathBuf::from(cwd));
        // B-14: a skill the bot may not load is never read into a turn (checked by its own name).
        let card = self.host.inner.store.card(&self.id);
        let scope = card
            .map(|c| crate::bot::tools::skill_scope(&self.host, &c))
            .unwrap_or_default();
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
                    .as_ref()
                    .map(|s| s.driver.driver_kind().to_owned())
            });
        let active_source = active_driver
            .as_deref()
            .and_then(crate::skills::skill_source_for_driver);
        let context_gate = super::ContextRecordGate::of(&self.host, &self.id);
        let trusted_record_slices: Vec<&[goat2_contracts::ComposerContextRecord]> = batch
            .iter()
            .zip(inputs.iter())
            .map(|(q, _)| {
                if context_gate.delivers(q) {
                    q.context_records.as_slice()
                } else {
                    &[]
                }
            })
            .collect();
        let resolved_remote_threads =
            crate::mcp::remote_dispatch::resolve_remote_thread_contexts_for_batch(
                &self.host,
                &self.id,
                &trusted_record_slices,
            )
            .await;
        let card_for_delegation = self.host.inner.store.card(&self.id);
        let slack_rt = crate::channels::slack_runtime::runtime(&self.host);
        let slack_tools = slack_rt.as_ref().map(|rt| rt.tools());
        let channels = self
            .host
            .bot_channels()
            .filter(|_| self.host.bot_channels_enabled());
        let provenances = goat2_host_channels::provenance::resolve_batch_provenance(
            batch,
            slack_tools.as_ref(),
            channels.as_deref(),
            || super::turn_prep::channel_caller_access(&self.host, &self.id),
        );
        let pairs: Vec<_> = batch
            .iter()
            .zip(inputs.iter())
            .zip(resolved_remote_threads)
            .zip(provenances)
            .map(|(((q, eng), resolved), prov)| {
                let delegated_local_history = card_for_delegation.as_ref().is_some_and(|c| {
                    crate::bot::capabilities::is_local_owner_delegated_worker_message(
                        &self.host, c, q,
                    )
                });
                (
                    q.clone(),
                    eng.clone(),
                    resolved,
                    delegated_local_history,
                    prov,
                )
            })
            .collect();
        let (store, thread) = (self.host.inner.store.clone(), self.id.clone());
        let quoted = batch.to_vec();
        let transformed = tokio::task::spawn_blocking(move || {
            let quotes = goat2_host_ports::core::quoted_message::prompt_blocks(
                store.as_ref(),
                &thread,
                &quoted,
            );
            let effective_cwd =
                crate::skills::effective_workspace_cwd(cwd_path.as_deref(), home_dir.as_deref());
            let discovered_roots = if personal_skills {
                crate::skills::discover_skill_roots_for_driver(
                    &data_dir,
                    cwd_path.as_deref(),
                    home_dir.as_deref(),
                    active_source,
                    true,
                )
            } else {
                Vec::new()
            };
            let ctx = crate::skills::TurnSkillContext {
                disabled_global_skills: &disabled_global,
                disabled_built_in_skills: &disabled_builtin,
                search_roots: &[],
                discovered_roots: &discovered_roots,
                workspace_boundary: effective_cwd,
                skill_scope: Some(&scope),
            };
            pairs
                .into_iter()
                .zip(quotes)
                .map(|((q, mut eng, resolved_threads, delegated_local_history, external_provenance), quote)| {
                    let (range, can_dispatch) = prepare_turn_source(&mut eng, &q.text);
                    let allow = is_trusted_context_input(&q);
                    let eligible: Vec<String> = goat2_engine_api::native_skill_mentions(&q.text)
                        .into_iter()
                        .filter(|(_, name)| {
                            can_dispatch && native_names.iter().any(|native| native == name)
                        })
                        .map(|(_, name)| name.to_owned())
                        .collect();
                    let skill_text = if allow && personal_skills {
                        skills.turn_skill_prefix_excluding(
                            &q.text,
                            &ctx,
                            crate::mcp::listed,
                            &eligible,
                        )
                    } else if allow {
                        skills.turn_builtin_skill_prefix(&q.text, &ctx, crate::mcp::listed)
                    } else {
                        String::new()
                    };
                    let note = crate::core::instructions::with_message_sender_note(
                        &crate::core::instructions::MessageSender::from_queued_with_provenance(
                            &q,
                            external_provenance,
                        ),
                        "",
                    );
                    let mut added = String::new();
                    if !note.is_empty() {
                        added.push_str(&note);
                        if delegated_local_history {
                            added.push(' ');
                            added.push_str(
                                goat2_host_ports::bot::prompts::DELEGATED_LOCAL_HISTORY_SENDER_ADDENDUM,
                            );
                        }
                        added.push_str("\n\n");
                    }
                    if !skill_text.is_empty() {
                        added.push_str(&skill_text);
                        added.push_str("\n\n");
                    }
                    let insertion = range.as_ref().map_or(0, |range| range.start);
                    eng.text.insert_str(insertion, &added);
                    if let Some(authored) = &mut eng.authored_range {
                        authored.start += added.len();
                        authored.end += added.len();
                    }
                    eng.source_range =
                        range.map(|range| range.start + added.len()..range.end + added.len());
                    if context_gate.delivers(&q)
                        && !q.context_records.is_empty()
                        && let Some(block) =
                            crate::screen::format_context_records_for_prompt_with_threads(
                                &q.context_records,
                                &resolved_threads,
                            )
                    {
                        if !eng.text.is_empty() {
                            eng.text.push_str("\n\n");
                        }
                        eng.text.push_str(&block);
                    }
                    if let Some(block) = quote {
                        if !eng.text.is_empty() {
                            eng.text.push_str("\n\n");
                        }
                        eng.text.push_str(&block);
                    }
                    (eng, !skill_text.is_empty() || !eligible.is_empty())
                })
                .collect::<Vec<_>>()
        })
        .await;
        let mut skills_injected = false;
        if let Ok(texts) = transformed {
            for (eng, (updated, used_skill)) in inputs.iter_mut().zip(texts) {
                *eng = updated;
                skills_injected |= used_skill;
            }
        }
        skills_injected
    }
}
