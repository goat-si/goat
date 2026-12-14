//! Actor methods: Provider and bot switches, overflow requeue and the start gate.

use super::*;

impl Actor {
    pub(super) fn persist_deferred_bot_switch(
        &self,
        pending: Option<goat2_contracts::ModelSelection>,
    ) -> Result<(), Refusal> {
        crate::bot::registry::set_pending_deferred_switch(&self.host, &self.id, pending)
            .map_err(|err| Refusal::new(Reason::Internal, err.to_string()))
    }

    pub(super) fn sync_bot_profile_after_deferred_switch(
        &self,
        active_selection: goat2_contracts::ModelSelection,
    ) {
        if let Err(err) = crate::bot::registry::sync_bot_after_deferred_switch(
            &self.host,
            &self.id,
            active_selection,
        ) {
            tracing::warn!(
                thread = %self.id,
                %err,
                "bot profile not reconciled after deferred switch"
            );
        }
    }

    /// G16 [Msg::SwitchProvider]: moves a started thread to another provider instance through a
    /// context handoff. Consecutive switches before a turn runs (A -> B -> C or A -> B -> A)
    /// supersede the pending handoff. For regular threads a switch during an active run cleanly
    /// interrupts/stops the run first so `handoff_pending` and `TurnItemBody::Handoff` never
    /// wedge. Bot threads (`defer_if_busy: true`) instead defer a switch made while a run is
    /// active, so running work finishes on its original model and the next turn starts on the
    /// new provider.
    #[inline(never)]
    pub(super) fn switch_provider(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        defer_if_busy: bool,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.switch_provider_inner(selection, defer_if_busy, runtime_mode, follow_up_mode))
    }

    pub(super) async fn switch_provider_inner(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        defer_if_busy: bool,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> Result<(), Refusal> {
        let store = self.host.inner.store.clone();
        let card = store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if defer_if_busy {
            let fold = store
                .fold(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
            if card.engine.provider_instance_id == selection.instance_id {
                if card.engine.model_selection != selection {
                    self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            model_selection: Some(selection.clone()),
                            ..Default::default()
                        },
                    ))])?;
                }
                self.deferred_bot_switch = None;
                self.sync_bot_profile_after_deferred_switch(selection);
                return Ok(());
            }
            if fold.counters.inputs == 0 && fold.counters.runs == 0 && card.engine_ref.is_none() {
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection: Some(selection.clone()),
                        provider_instance_id: Some(selection.instance_id.clone()),
                        ..Default::default()
                    },
                ))])?;
                self.deferred_bot_switch = None;
                self.sync_bot_profile_after_deferred_switch(selection);
                return Ok(());
            }
            let busy = !matches!(self.phase, Phase::Idle)
                || !self.fork_holds.is_empty()
                || switch_blocker(&fold, false).is_some()
                || (self.session.is_none() && switch_blocker(&fold, true).is_some());
            if busy {
                self.persist_deferred_bot_switch(Some(selection.clone()))?;
                self.deferred_bot_switch = Some(selection);
                return Ok(());
            }
            let applied = selection.clone();
            let result = self.write_switch(selection, None, None).await;
            if result.is_ok() {
                self.deferred_bot_switch = None;
                self.sync_bot_profile_after_deferred_switch(applied);
            }
            return result;
        }
        if card.engine.provider_instance_id == selection.instance_id {
            let model_selection = (card.engine.model_selection != selection).then_some(selection);
            if model_selection.is_some() || runtime_mode.is_some() || follow_up_mode.is_some() {
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection,
                        runtime_mode,
                        follow_up_mode,
                        ..Default::default()
                    },
                ))])?;
            }
            return Ok(());
        }
        let fold = store
            .fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if !self.fork_holds.is_empty() {
            // A fork is copying the head; the source keeps its provider until the copy is done.
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "The thread is being forked; switch providers once the fork is made.",
            ));
        }
        // Check non-running blockers BEFORE stopping an active run so a resend hold never causes
        // a gratuitous interrupt.
        if !fold.held_inputs.is_empty()
            || fold
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Resend)
        {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                "Resend or drop the unconfirmed message before switching providers.",
            ));
        }
        if !fold.pending_steers.is_empty() {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "A steer is currently in flight; switch providers once it settles.",
            ));
        }
        // Non-engine runless open requests are not closed by stopping the engine session, so
        // refuse before interrupting an active run or tearing down the live session.
        if fold.open_requests.iter().any(|r| {
            r.run_id.is_none()
                && !matches!(r.kind, RequestKind::Resend | RequestKind::UsageLimit)
                && !matches!(r.origin, Some(goat2_contracts::RequestOrigin::Agent))
                && !self.session_signins.contains(&r.request_id)
                && !self.preserved_signins.contains(&r.request_id)
                && !self
                    .session_requests
                    .iter()
                    .any(|(_, id)| id == &r.request_id)
        }) {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                "Answer the open request before switching providers.",
            ));
        }
        // Cleanly stop any in-flight start or active run before writing `provider.switched`,
        // deferring `maybe_start()` until after the switch is durable so queued work starts on
        // the new provider with the handoff context.
        match &mut self.phase {
            Phase::Idle => {}
            Phase::WaitingPermit | Phase::Starting(_) => {
                self.start_only = None;
                if let Some(wait) = self.permit_wait.take() {
                    wait.abort();
                }
                if let Some(wait) = self.plan_probe_wait.take() {
                    wait.abort();
                }
                self.host.inner.sched.withdraw(&self.id);
                if matches!(self.phase, Phase::Starting(_)) {
                    self.pgen += 1;
                    self.host.revoke_tokens(&self.id);
                }
                self.host.clear_start_hold_pending(&self.id, None);
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(Reason::NotAllowed, "provider switched");
                self.withdraw_starts();
            }
            Phase::Running(_) => {
                self.stop_screen().await?;
                let turn_id = {
                    let Phase::Running(run) = &mut self.phase else {
                        unreachable!("matched a running run");
                    };
                    run.stopping = true;
                    if run.interrupted_by.is_none() {
                        run.interrupted_by = Some(Box::new(InterruptedBy {
                            reason: Some("provider switched".to_owned()),
                            stopped_by: Some(goat2_contracts::StoppedBy::Person),
                        }));
                    }
                    run.turn_id.clone()
                };
                self.host.runtime_update(&self.id, |rt| rt.stopping = true);
                self.host.running_items_clear(&self.id);
                if !turn_id.is_empty()
                    && let Some(s) = &self.session
                {
                    let _ = s.session.interrupt(&turn_id).await;
                }
                if self.session.is_some() {
                    self.stop_session("provider switched").await;
                }
                self.finish_run_inner(
                    RunOutcome::Interrupted,
                    Some("provider switched".to_owned()),
                    false,
                )
                .await;
            }
        }
        let result = self
            .write_switch(selection, runtime_mode, follow_up_mode)
            .await;
        self.maybe_start();
        self.try_settle_after().await;
        result
    }

    /// Apply a bot provider switch deferred while the thread was busy. Returns `true` when a
    /// switch or same-provider model change was applied.
    #[inline(never)]
    pub(super) fn apply_deferred_bot_switch(&mut self) -> BoxFuture<'_, bool> {
        Box::pin(self.apply_deferred_bot_switch_inner())
    }

    pub(super) async fn apply_deferred_bot_switch_inner(&mut self) -> bool {
        if self.bot_conversation && self.host.bot_runtime().bot_writes_frozen(&self.host) {
            return false;
        }
        let Some(selection) = self.deferred_bot_switch.clone() else {
            return false;
        };
        if !matches!(self.phase, Phase::Idle)
            || !self.fork_holds.is_empty()
            || self.deleted
            || self.is_fenced()
            || self.host.is_shutting_down()
        {
            return false;
        }
        let store = self.host.inner.store.clone();
        let Some(card) = store.card(&self.id) else {
            self.deferred_bot_switch = None;
            let _ = self.persist_deferred_bot_switch(None);
            return false;
        };
        let Some(fold) = store.fold(&self.id) else {
            self.deferred_bot_switch = None;
            let _ = self.persist_deferred_bot_switch(None);
            return false;
        };
        // No silent downgrade (PRD v3 invariant 1): the pending selection is applied only as the
        // current catalog can run it (same model or a same-or-newer one, every option kept).
        // Otherwise it stays pending (here, on disk and as the bot's default) and the catalog
        // pass reports why; a later catalog change or turn end tries again.
        let selection = match crate::bot::models::deferred_selection(&self.host, &selection) {
            Ok(Some(valid)) => valid,
            Ok(None) => return false,
            Err(refusal) => {
                if first_report(
                    &mut self.deferred_switch_refusal,
                    (selection.clone(), refusal.clone()),
                ) {
                    tracing::warn!(
                        thread = %self.id,
                        target = %selection.instance_id,
                        model = %selection.model,
                        refusal = ?refusal,
                        "deferred bot provider switch waits: {refusal}"
                    );
                }
                return false;
            }
        };
        self.deferred_switch_refusal = None;
        if card.engine.provider_instance_id == selection.instance_id {
            self.deferred_bot_switch = None;
            if card.engine.model_selection != selection {
                let _ = self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection: Some(selection.clone()),
                        ..Default::default()
                    },
                ))]);
            }
            self.sync_bot_profile_after_deferred_switch(selection);
            return true;
        }
        if (card.kind != ThreadKind::Bot && fold.pending_handoff.is_some())
            || switch_blocker(&fold, false).is_some()
        {
            return false;
        }
        if fold.counters.inputs == 0 && fold.counters.runs == 0 && card.engine_ref.is_none() {
            self.deferred_bot_switch = None;
            let _ = self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    model_selection: Some(selection.clone()),
                    provider_instance_id: Some(selection.instance_id.clone()),
                    ..Default::default()
                },
            ))]);
            self.sync_bot_profile_after_deferred_switch(selection);
            return true;
        }
        if !self
            .host
            .inner
            .providers
            .instance(selection.instance_id.as_str())
            .is_some_and(|i| i.enabled)
        {
            tracing::warn!(
                thread = %self.id,
                target = %selection.instance_id,
                "deferred bot provider switch dropped: target provider is no longer enabled"
            );
            self.deferred_bot_switch = None;
            self.sync_bot_profile_after_deferred_switch(crate::bot::registry::thread_selection(
                &card,
            ));
            return false;
        }
        match self.write_switch(selection.clone(), None, None).await {
            Ok(()) => {
                self.deferred_bot_switch = None;
                self.sync_bot_profile_after_deferred_switch(selection);
                true
            }
            Err(refusal) => {
                tracing::warn!(
                    thread = %self.id,
                    target = %selection.instance_id,
                    reason = %refusal.code.as_str(),
                    message = %refusal.message,
                    "deferred bot provider switch waiting for blocker to clear"
                );
                false
            }
        }
    }

    /// Write `provider.switched` (C5-24): the old instance's session ends first, so the next run
    /// starts on the new instance; the handoff stays pending until that run delivers it (H2).
    /// Consecutive switches before delivery supersede the pending handoff cleanly.
    #[inline(never)]
    pub(super) fn write_switch(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.write_switch_inner(selection, runtime_mode, follow_up_mode))
    }

    pub(super) async fn write_switch_inner(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> Result<(), Refusal> {
        let store = self.host.inner.store.clone();
        let card = store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if card.engine.provider_instance_id == selection.instance_id {
            let model_selection = (card.engine.model_selection != selection).then_some(selection);
            if model_selection.is_some() || runtime_mode.is_some() || follow_up_mode.is_some() {
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection,
                        runtime_mode,
                        follow_up_mode,
                        ..Default::default()
                    },
                ))])?;
            }
            return Ok(());
        }
        // The store refuses a move with something in flight (C5-24, lane A); a refused append
        // would fence the thread, so the same conditions are answered here first: what ending
        // the session cannot clear before it ends, its runless requests after.
        if let Some(fold) = store.fold(&self.id)
            && let Some(why) = switch_blocker(&fold, false)
        {
            return Err(Refusal::new(Reason::InvalidRequest, why));
        }
        if self.session.is_some() {
            // Ends the old instance's session; its runless requests close with it.
            self.stop_session("provider switched").await;
        }
        if let Some(fold) = store.fold(&self.id)
            && let Some(why) = switch_blocker(&fold, true)
        {
            return Err(Refusal::new(Reason::InvalidRequest, why));
        }
        let switched = goat2_contracts::ProviderSwitched {
            context_handoff_id: goat2_contracts::ContextHandoffId::new(new_id("handoff")),
            provider_instance_id: selection.instance_id.clone(),
            model_selection: selection,
            from_provider_instance_id: card.engine.provider_instance_id.clone(),
            from_model_selection: card.engine.model_selection.clone(),
            strategy: goat2_contracts::HandoffStrategy::FullThreadSummary,
        };
        let mut events = vec![LogEvent::ProviderSwitched(Box::new(switched))];
        if store.card(&self.id).is_some_and(|card| card.goal.is_some()) {
            events.push(LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                goal: None,
            }));
        }
        if runtime_mode.is_some() || follow_up_mode.is_some() {
            events.push(LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode,
                    follow_up_mode,
                    ..Default::default()
                },
            )));
        }
        events.extend(self.withdraw_usage_limit_events("provider switched"));
        self.write_durable(events)?;
        Ok(())
    }

    pub(super) fn delay_disk_retry(&mut self) {
        if let Some(wait) = self.disk_retry_wait.take() {
            wait.abort();
        }
        let at = Instant::now() + std::time::Duration::from_secs(1);
        self.disk_retry_until = Some(at);
        let tx = self.tx.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep_until(at.into()).await;
            let _ = tx.send(Msg::Tick);
        });
        self.disk_retry_wait = Some(task.abort_handle());
    }

    pub(super) fn requeue_overflow(&mut self, permit: RunPermit) {
        self.phase = Phase::Idle;
        self.withdraw_starts();
        drop(permit);
        self.maybe_start();
    }

    pub(super) fn maybe_start(&mut self) {
        if self.bot_conversation && self.host.bot_runtime().bot_writes_frozen(&self.host) {
            return;
        }
        // Idle with no run: a hold left by a start that did not become a run goes now.
        if matches!(self.phase, Phase::Idle) {
            self.workspace_hold = None;
        }
        if !matches!(self.phase, Phase::Idle)
            || (self.held && self.start_only.is_none())
            || self.auth_held
            || self.host.inner.store.card(&self.id).is_some_and(|c| {
                self.host
                    .inner
                    .providers
                    .is_auth_transition_active(c.engine.provider_instance_id.as_str())
            })
            || !self.fork_holds.is_empty()
            || self.resend_blocked()
            || self.usage_limit_retry_pending()
            || self.is_fenced()
        {
            return;
        }
        if let Some(until) = self.disk_retry_until {
            if Instant::now() < until {
                return;
            }
            self.disk_retry_until = None;
            self.disk_retry_wait = None;
        }
        let pending = self.pending();
        let batch = self.batch_from(&pending);
        let Some(head) = batch.first() else {
            // A queued start's input left the queue while it waited: nothing starts.
            self.start_only = None;
            return;
        };
        // A worktree is prepared before the first run asks for a permit (PRD part5/worktree §3):
        // nothing is sent until it is ready, and a failed preparation holds the queue until
        // Retry (never retried by itself).
        if self.preparation_blocks() {
            return;
        }
        // The worktree folder is gone (a cleanup removed it while work was queued): restore it
        // first, as GOAT 1 does before every turn start; the start waits for it.
        if self.workspace_restoring || self.restore_missing_worktree() {
            return;
        }
        // A queued start runs its input now; a collect window waits only for the queue.
        if self.start_only.is_none()
            && let Some(at) = self.not_before
        {
            if Instant::now() < at {
                return;
            }
            self.not_before = None;
        }
        let priority = priority_of(&head.source);
        self.phase = Phase::WaitingPermit;
        self.permit_generation = self.permit_generation.wrapping_add(1);
        let mut rx = self.host.inner.sched.acquire_for(priority, self.id.clone());
        let tx = self.tx.clone();
        // Decided by the acquisition itself (a snapshot taken before it could race another
        // thread for the last slot): granted now, or the run waits and its inputs are queued.
        if let Ok(permit) = rx.try_recv() {
            self.start_admitted = true;
            // Granted in place: no wait to track (an older one is withdrawn, as on_permit does).
            if let Some(wait) = self.permit_wait.take() {
                wait.abort();
                self.host.inner.sched.withdraw(&self.id);
            }
            let _ = tx.send(Msg::Permit(permit));
            return;
        }
        self.start_admitted = false;
        self.withdraw_starts();
        let wait = tokio::spawn(async move {
            if let Ok(permit) = rx.await {
                let _ = tx.send(Msg::Permit(permit));
            }
        });
        self.permit_wait = Some(wait.abort_handle());
    }

    /// Starts the restore of this thread's worktree when its folder is missing and the thread
    /// records a worktree and branch; true while that restore runs (the start waits for
    /// [Msg::WorkspaceRecreated]). GOAT 1 restores before every local turn start
    /// (ProviderTurnStartService.ts:532-583, prepareTurnWorkspace.ts:27-86 @ 916b5ccc1b2). After a
    /// failed restore the next start fails without starting the engine, and the person's Retry
    /// or drop names the reason ([Actor::on_permit], [Actor::fail_before_send]).
    pub(super) fn restore_missing_worktree(&mut self) -> bool {
        if self.restore_failure.is_some() {
            return false;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return false;
        };
        let Some(workspace) = card.workspace.as_ref() else {
            return false;
        };
        let cwd = card.resolved_cwd();
        let recorded = workspace
            .worktree_path
            .as_deref()
            .map(str::trim)
            .is_some_and(|path| !path.is_empty() && path == cwd);
        let branch = workspace
            .branch
            .as_deref()
            .is_some_and(|b| !b.trim().is_empty());
        // exists() follows a symlink: a dangling one counts as missing, and the restore refuses it.
        if !recorded || !branch || std::path::Path::new(cwd).exists() {
            return false;
        }
        self.workspace_restoring = true;
        self.withdraw_starts();
        tracing::info!(thread = %self.id, "the worktree folder is missing: restoring it before the start");
        let (host, thread, tx) = (self.host.clone(), self.id.clone(), self.tx.clone());
        let task = tokio::spawn(async move {
            let result = crate::worktree::restore::restore_missing_for_start(&host, &thread)
                .await
                .map(|restored| crate::worktree::restore::restore_notice(&restored))
                .map_err(|e| e.message);
            let _ = tx.send(Msg::WorkspaceRecreated(result));
        });
        self.host.track(&task);
        true
    }
}
