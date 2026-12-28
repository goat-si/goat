//! Actor methods: Message dispatch for permits, engine and workspace messages, and the session terminal UI.

use super::*;

impl Actor {
    #[inline(never)]
    pub(super) fn handle_permits(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
                Msg::Permit(permit) => {
                    if let Some(card) = self
                        .host
                        .inner
                        .store
                        .card(&self.id)
                        .filter(|c| effective_card_plan(&self.host, c))
                    {
                        let host = self.host.clone();
                        let tx = self.tx.clone();
                        let generation = self.permit_generation;
                        let task = tokio::spawn(async move {
                            let reason = unsupported_plan_reason(&host, &card).await;
                            let _ = tx.send(Msg::PlanPermit {
                                generation,
                                permit,
                                engine: card.engine,
                                reason,
                            });
                        });
                        self.plan_probe_wait = Some(task.abort_handle());
                        self.host.track(&task);
                    } else {
                        self.on_permit(permit).await;
                    }
                }
                Msg::DiskPermit {
                    generation,
                    permit,
                    inputs,
                    cwd,
                    fresh,
                } => {
                    if generation == self.permit_generation
                        && matches!(self.phase, Phase::WaitingPermit)
                    {
                        self.permit_wait = None;
                        let for_goal = self.pending_goal_control.is_some();
                        let current = self.host.inner.store.card(&self.id);
                        let same_cwd = current.as_ref().is_some_and(|card| {
                            crate::worktree::wiring::engine_in_workspace(card).cwd == cwd
                        });
                        let current_inputs: Vec<_> = self
                            .batch_from(&self.pending())
                            .iter()
                            .map(|input| input.input_id.clone())
                            .collect();
                        if self.host.new_run_pressure_held() {
                            if for_goal {
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                                drop(permit);
                                self.fail_pending_goal_control(
                                    Reason::NotAvailable,
                                    "resource pressure held this start",
                                );
                                self.maybe_start();
                            } else {
                                self.requeue_overflow(permit);
                            }
                        } else if !fresh {
                            self.delay_disk_retry();
                            if for_goal {
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                                drop(permit);
                                self.fail_pending_goal_control(
                                    Reason::NotAvailable,
                                    "disk space preflight refused this start",
                                );
                            } else {
                                self.requeue_overflow(permit);
                            }
                        } else if same_cwd
                            && (for_goal || inputs == current_inputs)
                            && !self.host.is_shutting_down()
                        {
                            self.on_checked_permit(permit).await;
                        } else {
                            self.phase = Phase::Idle;
                            self.workspace_hold = None;
                            drop(permit);
                            self.fail_pending_goal_control(
                                Reason::NotAvailable,
                                "goal control cannot start right now",
                            );
                            self.maybe_start();
                        }
                    }
                }
                Msg::DiskStartSlot {
                    pgen,
                    inputs,
                    cwd,
                    fresh,
                    reply,
                } => {
                    let for_goal = self.pending_goal_control.is_some();
                    let current_inputs: Vec<_> = self
                        .batch_from(&self.pending())
                        .iter()
                        .map(|input| input.input_id.clone())
                        .collect();
                    let same_cwd = self.host.inner.store.card(&self.id).is_some_and(|card| {
                        crate::worktree::wiring::engine_in_workspace(&card).cwd == cwd
                    });
                    let current = pgen == self.pgen && matches!(self.phase, Phase::Starting(_));
                    let overflow = self.host.new_run_pressure_held();
                    let valid = current
                        && (for_goal || inputs == current_inputs)
                        && same_cwd
                        && fresh
                        && !overflow
                        && !self.is_fenced()
                        && (for_goal || !(self.held && self.start_only.is_none()))
                        && (for_goal || !self.resend_blocked())
                        && !self.host.is_shutting_down();
                    if current && !valid {
                        if !fresh && !overflow {
                            self.delay_disk_retry();
                        }
                        self.pgen = self.pgen.wrapping_add(1);
                        self.phase = Phase::Idle;
                        self.workspace_hold = None;
                        self.fail_pending_goal_control(
                            Reason::NotAvailable,
                            "goal control cannot start right now",
                        );
                        self.withdraw_starts();
                        self.maybe_start();
                    }
                    let _ = reply.send(valid);
                }
                Msg::OverflowDuringStart { pgen } => {
                    if pgen == self.pgen && matches!(self.phase, Phase::Starting(_)) {
                        self.pgen = self.pgen.wrapping_add(1);
                        self.phase = Phase::Idle;
                        self.workspace_hold = None;
                        self.fail_pending_goal_control(
                            Reason::NotAvailable,
                            "resource pressure held this start",
                        );
                        self.withdraw_starts();
                        self.maybe_start();
                    }
                }
                Msg::PlanPermit {
                    generation,
                    permit,
                    engine,
                    reason,
                } => {
                    if generation == self.permit_generation
                        && matches!(self.phase, Phase::WaitingPermit)
                    {
                        let current = self.host.inner.store.card(&self.id);
                        let reason = reason.or_else(|| {
                            (!current.as_ref().is_some_and(|card| {
                                card.engine == engine && effective_card_plan(&self.host, card)
                            }))
                            .then(|| {
                                "thread configuration changed while checking Plan mode; retry the input"
                                    .to_owned()
                            })
                        });
                        if let Some(reason) = reason {
                            if self.pending_goal_control.is_some() {
                                self.phase = Phase::Idle;
                                self.workspace_hold = None;
                                drop(permit);
                                self.fail_pending_goal_control(Reason::NotAvailable, reason);
                                self.maybe_start();
                            } else {
                                self.fail_before_send(permit, &reason).await;
                            }
                        } else {
                            self.on_permit(permit).await;
                        }
                    }
                }
                _ => unreachable!("msg_part routed non-permit message to handle_permits"),
            }
        })
    }

    #[inline(never)]
    pub(super) fn handle_engine_and_workspace(&mut self, msg: Msg) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match msg {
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
                Msg::Engine { pgen, event } => {
                    if pgen == self.pgen {
                        self.on_engine(event).await;
                    }
                }
                Msg::Tick => self.maybe_start(),
                Msg::WorkspaceRecreated(result) => {
                    self.workspace_restoring = false;
                    // A session left from before the folder went runs in a deleted folder: it never
                    // takes the next turn, whether the restore worked or not (a failed one must end
                    // in Retry or drop, never in that process).
                    if matches!(self.phase, Phase::Idle) && self.session.is_some() {
                        self.stop_session("the worktree folder was removed").await;
                    }
                    match result {
                        // A restore that reports success while the folder is still missing (never
                        // expected) counts as failed, so the start never loops on it.
                        Ok(_)
                            if self.host.inner.store.card(&self.id).is_some_and(|card| {
                                let cwd = card.resolved_cwd();
                                !cwd.is_empty() && !std::path::Path::new(cwd).exists()
                            }) =>
                        {
                            self.restore_failure =
                                Some("the restored worktree folder is still missing".to_owned());
                        }
                        Ok(notice) => {
                            self.append(vec![LogEvent::UserNotified(
                                goat2_contracts::UserNotified {
                                    work: None,
                                    run_id: None,
                                    kind: goat2_contracts::NotifyKind::Result,
                                    text: notice,
                                    source: Some(goat2_contracts::NotificationSource::Fixed),
                                    stall: None,
                                    webhook: None,
                                },
                            )]);
                        }
                        Err(why) => {
                            tracing::info!(thread = %self.id, why = %why, "the missing worktree could not be restored");
                            // Stopped meanwhile: that start is over, the next one restores again.
                            if !self.held {
                                self.restore_failure = Some(why);
                            }
                        }
                    }
                    self.maybe_start();
                }
                Msg::Prepared(generation, result) if generation == self.preparation_gen => {
                    self.on_prepared(result);
                }
                Msg::PreparationCreated(generation, created)
                    if generation == self.preparation_gen =>
                {
                    self.on_preparation_created(&created);
                }
                // From an earlier, stopped attempt: the current one owns the card.
                Msg::Prepared(..) | Msg::PreparationCreated(..) => {}
                #[cfg(test)]
                Msg::InspectPreparation(f) => f(self),
                Msg::RetryPreparation(skip_setup, expected_run_id, reply) => {
                    // A run the host gave up on (its provider did not recover) or a usage-limited
                    // run waiting for reset is retried by sending its messages again; otherwise
                    // only a failed workspace preparation is retried.
                    let usage_limited = if skip_setup {
                        Ok(None)
                    } else {
                        self.usage_limited_retryable_run(expected_run_id.as_ref())
                    };
                    let stalled = self.exhausted_run().filter(|run| {
                        !skip_setup
                            && expected_run_id
                                .as_ref()
                                .is_none_or(|expected| expected == run)
                    });
                    let result = match (usage_limited, stalled) {
                        (Err(err), _) => Err(err),
                        (Ok(Some(run_id)), _) => self
                            .retry_usage_limited_run(
                                run_id,
                                "retrying usage-limited run".to_owned(),
                                None,
                                false,
                            )
                            .await
                            .and_then(|had_inputs| {
                                if had_inputs {
                                    Ok(())
                                } else {
                                    Err(Refusal::new(
                                        Reason::NotAllowed,
                                        "The stopped run has no message to send again; send a new message instead.",
                                    ))
                                }
                            }),
                        (Ok(None), Some(run_id)) => self.retry_stalled_run(run_id).await,
                        (Ok(None), None) => self.retry_preparation(skip_setup, expected_run_id),
                    };
                    let _ = reply.send(result);
                }
                Msg::ApproveWorktreeScript(expected_run_id, expected_digest, reply) => {
                    let result = self
                        .approve_worktree_script(expected_run_id, expected_digest)
                        .await;
                    let _ = reply.send(result);
                }
                Msg::ProviderWaitCheck => self.on_wait_check().await,
                Msg::AutoResumeUsageLimited {
                    request_id,
                    reset_at,
                    reply,
                } => {
                    let outcome = self.auto_resume_usage_limited(request_id, reset_at).await;
                    let _ = reply.send(outcome);
                }
                Msg::IdleCheck(gen_) => {
                    let read_only = std::mem::take(&mut self.idle_read_only);
                    if gen_ != self.idle_gen || !matches!(self.phase, Phase::Idle) {
                        return;
                    }
                    // #6113: retry a stranded head; holds and open requests spend no attempts.
                    let now = std::time::Instant::now();
                    let held = self.held || !self.session_requests.is_empty();
                    if !read_only
                        && self
                            .stranded
                            .due(self.host.store().fold(&self.id), held, now)
                    {
                        self.maybe_start();
                        if matches!(self.phase, Phase::WaitingPermit) {
                            self.stranded.attempted(self.id.as_str(), now);
                        }
                    }
                    if matches!(self.phase, Phase::Idle) && self.session.is_some() {
                        self.prune_ended_subagents();
                        if !self.session_requests.is_empty() {
                            // An open runless request lives as long as its session: the person may
                            // still answer it, so the engine keeps running. Look again later.
                            self.arm_idle();
                        } else if !self.native.holds_engine() {
                            self.reclaim_idle_engine().await;
                        } else if self.native.all_ended() {
                            // Only finished items are still on the way: look again later.
                            self.arm_idle();
                        }
                    }
                    // A stranded head keeps a timer even when reclaim armed none (Keep).
                    if matches!(self.phase, Phase::Idle)
                        && self.idle_gen == gen_
                        && let Some(delay) = self.stranded.retry_in(now)
                    {
                        self.arm_idle_in(delay);
                    }
                }
                _ => unreachable!(
                    "msg_part routed non-engine/workspace message to handle_engine_and_workspace"
                ),
            }
        })
    }

    /// Try the queue again when one of this host's terminals finishes, or after
    /// [TUI_RECHECK] when the core is offline or an event was missed. One waiter per thread.
    pub(super) fn arm_tui_wait(&mut self, mut released: tokio::sync::watch::Receiver<u64>) {
        if self.tui_wait_armed {
            return;
        }
        self.tui_wait_armed = true;
        // The waiter holds only a weak mailbox sender, never the actor or the host. The actor
        // keeps its own strong sender, so this does not decide when the actor ends (shutdown
        // aborts it); once the actor is dropped the upgrade fails and the waiter just ends.
        let tx = self.tx.downgrade();
        tokio::spawn(async move {
            let finished = async {
                if released.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            let _ = tokio::time::timeout(TUI_RECHECK, finished).await;
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Msg::TuiReleased);
            }
        });
    }

    pub(super) async fn check_tui_free(&mut self) -> Result<(), Refusal> {
        if !self.tui_check_needed {
            return Ok(());
        }
        match self
            .host
            .inner
            .files
            .terminals()
            .tui_holds(self.id.as_str())
            .await
        {
            Ok(false) => {
                self.tui_check_needed = false;
                Ok(())
            }
            Ok(true) => Err(Refusal::passing(Reason::NotAllowed, TUI_HOLDS)),
            Err(_) => Err(Refusal::passing(
                Reason::NotAvailable,
                "Could not verify that the session's terminal UI has closed. Try again when the terminal core is available.",
            )),
        }
    }

    #[inline(never)]
    pub(super) fn open_tui(
        &mut self,
        size: (u16, u16),
    ) -> BoxFuture<'_, Result<TerminalInfo, Refusal>> {
        Box::pin(self.open_tui_inner(size))
    }

    pub(super) async fn open_tui_inner(
        &mut self,
        size: (u16, u16),
    ) -> Result<TerminalInfo, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        self.prune_ended_subagents();
        if !matches!(self.phase, Phase::Idle)
            || self.pending_starts != 0
            || !self.pending().is_empty()
            || self.native.holds_engine()
            || !self.session_requests.is_empty()
        {
            return Err(Refusal::passing(Reason::NotAllowed, TUI_WAITS_FOR_WORK));
        }
        self.check_tui_free().await?;
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let native = card.engine_ref.clone().ok_or_else(|| {
            Refusal::new(
                Reason::NotAllowed,
                "Send a message in this thread to create an engine session first.",
            )
        })?;
        // Until stop_session below nothing was sent or written, so the not_available refusals
        // up to there are passing (P3-T). terminal_resume may lay out the instance's home and
        // read launch-argument files first: repeating that is harmless. Whether an engine has a
        // terminal UI is its factory's answer (Unsupported), not a list kept here.
        let unsupported = || {
            Refusal::passing(
                Reason::NotAvailable,
                "This engine has no terminal UI to resume",
            )
        };
        if native.id.is_empty() || native.id.starts_with('-') || native.id.contains('\0') {
            return Err(Refusal::passing(
                Reason::NotAvailable,
                "The engine session has no usable native ID.",
            ));
        }
        if !tokio::fs::metadata(card.resolved_cwd())
            .await
            .is_ok_and(|meta| meta.is_dir())
        {
            return Err(Refusal::passing(
                Reason::NotAvailable,
                "The thread's working directory is unavailable.",
            ));
        }
        // Its program would run without the fence and read what fenced agents wrote.
        if goat2_engine_api::vault_fence::active().is_some() {
            return Err(Refusal::passing(
                Reason::NotAllowed,
                "The provider's own terminal UI does not open while the Vault fence is on.",
            ));
        }
        let (factory, target, _) = self
            .host
            .inner
            .providers
            .factory_for_start(card.engine.provider_instance_id.as_str())
            .map_err(|message| Refusal::passing(Reason::NotAvailable, message))?;
        // An instance home may be materialized and launch-argument files read: off the runtime.
        let engine = crate::worktree::wiring::engine_in_workspace(&card);
        let mut launch =
            tokio::task::spawn_blocking(move || factory.terminal_resume(&target, &native, &engine))
                .await
                .map_err(|_| {
                    Refusal::passing(
                        Reason::NotAvailable,
                        "Could not prepare the provider instance's terminal UI.",
                    )
                })?
                .map_err(|err| match err {
                    EngineError::Unsupported(_) => unsupported(),
                    // The engine's fixed text for the person (Pi off full access).
                    EngineError::NotAllowed(message) => {
                        Refusal::passing(Reason::NotAllowed, message)
                    }
                    _ => Refusal::passing(
                        Reason::NotAvailable,
                        "Could not prepare the provider instance's terminal UI.",
                    ),
                })?;
        let configured = self.host.inner.opts.skills_home_dir.clone();
        let home = configured.or_else(goat2_engine_api::home::home_dir);
        let tui_cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
            .await
            .map_err(|err| Refusal::new(Reason::NotAvailable, err.to_string()))?;
        if let Some(scratch_dir) = resolve_thread_scratch_dir(
            card.workspace.as_ref(),
            &tui_cwd,
            home.as_deref(),
            &self.host.inner.opts.data_dir,
        ) {
            let _ = std::fs::create_dir_all(&scratch_dir);
            launch
                .env
                .entry(std::ffi::OsString::from("GOAT_SCRATCH"))
                .or_insert_with(|| scratch_dir.into_os_string());
        }
        self.stop_session("handing off to terminal UI").await;
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        self.tui_check_needed = true;
        self.host
            .inner
            .files
            .terminals()
            .open_tui(self.id.as_str(), &tui_cwd, size, launch)
            .await
            .map_err(|_| Refusal::new(Reason::NotAvailable, TUI_OPEN_FAILED))
    }

    // ------------------------------------------------------------------ inputs
}
