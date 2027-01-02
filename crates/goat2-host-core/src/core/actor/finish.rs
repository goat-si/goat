//! Actor methods: Ending runs, settling after a run and child results.

use super::*;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

#[path = "finish/children.rs"]
mod children;

pub(super) fn resolved_request_event(
    request_id: RequestId,
    outcome: RequestOutcome,
    text: Option<String>,
) -> LogEvent {
    LogEvent::RequestResolved(RequestResolved {
        request_id,
        outcome,
        option_id: None,
        text,
        answers: None,
    })
}

impl Actor {
    /// input.delivered {turn, unknown} for the active run's inputs that are still queued: the
    /// store holds each behind resend:<runId> (maybe delivered, never re-sent by itself).
    pub(super) fn unknown_deliveries(&self, run_id: &RunId) -> Vec<LogEvent> {
        let fold = self.fold().unwrap_or_default();
        if fold.active_run_id.as_ref() != Some(run_id) {
            return Vec::new();
        }
        fold.active_run_input_ids
            .iter()
            .filter(|id| fold.queued_inputs.iter().any(|q| &q.input_id == *id))
            .map(|id| {
                LogEvent::InputDelivered(InputDelivered {
                    input_id: id.clone(),
                    run_id: run_id.clone(),
                    delivered_as: DeliveredAs::Turn,
                    outcome: DeliveryOutcome::KnownUnknown,
                })
            })
            .collect()
    }

    /// Values that other machines sent for this run end with it.
    pub(super) fn forget_from_other_vaults(&self) {
        if let Some(secrets) = self.host.secret_requests() {
            secrets.forget_from_other_vaults(&self.id);
        }
    }

    async fn lock_run_fence(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.host.inner.screen.supervisor().cancel(self.id.as_str());
        let fence = self.host.fence_lock(&self.id);
        let fenced = fence.lock_owned().await;
        self.host.inner.screen.supervisor().cancel(self.id.as_str());
        fenced
    }

    fn clear_active_run_runtime(&self, expected_run: Option<&RunId>) {
        if let Some(run_id) = expected_run {
            self.host.finish_cursor_run(run_id.as_str());
        }
        self.host.runtime_update(&self.id, |rt| {
            if expected_run.is_none_or(|run_id| rt.active_run.as_ref() == Some(run_id)) {
                rt.active_run = None;
                rt.stopping = false;
                rt.run_slot = None;
                rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
            }
            rt.start_hold = None;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            rt.run_stop = None;
            // A late TurnStarted must not republish the ended run.
            let take_gate = match expected_run {
                Some(run_id) => rt.start_gate.take_if(|g| g.run_id == *run_id),
                None => rt.start_gate.take(),
            };
            if let Some(gate) = take_gate {
                if expected_run.is_some() {
                    rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
                }
                gate.state.send_if_modified(crate::core::refuse);
            }
        });
    }

    pub(super) fn cancel_captchas(&self, requests: &[RequestOpened], events: &mut Vec<LogEvent>) {
        use crate::screen::handoff_lease::is_captcha;
        for r in requests.iter().filter(|r| is_captcha(r)) {
            let id = r.request_id.clone();
            events.push(resolved_request_event(id, RequestOutcome::Cancel, None));
        }
    }

    pub(super) fn release_cancelled(&self, appended: &crate::store::Appended) {
        let leases = &self.host.inner.screen.engine_router().handoffs;
        for line in &appended.lines {
            if let LogEvent::RequestResolved(r) = &line.event {
                leases.resolved(&self.id, &r.request_id);
            }
        }
    }

    fn push_run_end_request_cancellations(
        &self,
        open_requests: &[RequestOpened],
        run_id: &RunId,
        finished_outcome: Option<&RunOutcome>,
        events: &mut Vec<LogEvent>,
    ) {
        if finished_outcome == Some(&RunOutcome::Interrupted) {
            self.cancel_captchas(open_requests, events);
        }
        for request in open_requests {
            let keeps_person_card = finished_outcome.is_some_and(|outcome| {
                *outcome != RunOutcome::Interrupted
                    && crate::cua::desk::is_person_cua_card(&self.id, request)
            });
            let close_desk = request.run_id.as_ref() == Some(run_id)
                && !keeps_person_card
                && (crate::cua::desk::is_desk_request(&request.request_id)
                    || crate::grants::is_grant_request(&request.request_id));
            let close_secret = finished_outcome.is_some()
                && request.kind == RequestKind::Secret
                && (request.run_id.is_none() || request.run_id.as_ref() == Some(run_id));
            if close_desk || close_secret {
                events.push(resolved_request_event(
                    request.request_id.clone(),
                    RequestOutcome::Cancel,
                    Some("the run ended".to_owned()),
                ));
            }
        }
    }

    /// Ends a run whose turn never started (the engine declined or refused the start) the way
    /// [Actor::finish_run] ends a running one. The run was published for MCP before the start
    /// was answered, so an agent may have acted for it: a write in progress commits first under
    /// the fence, later ones see the run ended, and wait-mode children it started stop.
    pub(super) async fn end_unstarted_run(
        &mut self,
        run_id: &RunId,
        events: impl FnOnce(&Self) -> Vec<LogEvent>,
    ) {
        self.host.runtime_update(&self.id, |rt| {
            if rt.active_run.as_ref() == Some(run_id) {
                rt.stopping = true;
            }
        });
        let fenced = self.lock_run_fence().await;
        self.clear_active_run_runtime(Some(run_id));
        self.forget_from_other_vaults();
        // Built under the fence: MCP writes for the run in the start window are all in by now.
        let mut combined = Vec::new();
        if let Some(fold) = self.fold() {
            self.push_run_end_request_cancellations(
                &fold.open_requests,
                run_id,
                None,
                &mut combined,
            );
        }
        combined.extend(events(self));
        self.host
            .running_items_end(&self.id, &self.outlived_items());
        self.append_async(combined).await;
        drop(fenced);
        self.stop_wait_children(run_id);
        self.host.forget_wait_mode(run_id);
    }

    /// End the active run: `run.finished`, engine requests closed, checkpoint, child report.
    #[inline(never)]
    pub(super) fn finish_run(
        &mut self,
        outcome: RunOutcome,
        reason: Option<String>,
    ) -> BoxFuture<'_, ()> {
        self.finish_run_inner(outcome, reason, true)
    }

    #[inline(never)]
    pub(super) fn finish_run_inner(
        &mut self,
        outcome: RunOutcome,
        reason: Option<String>,
        start_next: bool,
    ) -> BoxFuture<'_, ()> {
        Box::pin(self.finish_run_body(outcome, reason, start_next))
    }

    pub(super) async fn finish_run_body(
        &mut self,
        outcome: RunOutcome,
        reason: Option<String>,
        start_next: bool,
    ) {
        if !matches!(self.phase, Phase::Running(_)) {
            return;
        }
        // MCP writes for this run commit under the same fence: one in progress finishes first,
        // later ones see the run ended and write nothing.
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        let fenced = self.lock_run_fence().await;
        let Phase::Running(mut run) = std::mem::replace(&mut self.phase, Phase::Idle) else {
            return;
        };
        // The host stopped the turn because the provider did not recover: the run failed.
        let (outcome, reason) = match (run.wait.given_up(), outcome) {
            (Some(failure), RunOutcome::Interrupted) => (RunOutcome::Failed, Some(failure.message)),
            (_, outcome) => (outcome, reason),
        };
        self.host.finish_cursor_run(run.run_id.as_str());
        if let Some(svc) = self.host.inner.mcp.connectors() {
            svc.provenance
                .clear_run(self.id.as_str(), run.run_id.as_str());
        }
        self.workspace_hold = None;
        run.aside_turn = None;
        // Publish the end alongside the phase change, before any async cleanup.
        self.clear_active_run_runtime(None);
        let mut events = Vec::new();
        // A start whose answer was lost (its turn was never accepted): the inputs still queued
        // are held as maybe delivered. Without this, an agent's request in the start window
        // (which counts as reaching the engine) would let run.finished take them off the queue
        // with nothing held.
        if outcome == RunOutcome::KnownUnknown && run.turn_id.is_empty() {
            events.extend(self.unknown_deliveries(&run.run_id));
        }
        for (_, request_id) in &run.engine_requests {
            if self.is_open(request_id) {
                events.push(resolved_request_event(
                    request_id.clone(),
                    RequestOutcome::Cancel,
                    Some("the run ended".to_owned()),
                ));
            }
        }
        // Preserve open in-turn sign-in requests when the run failed while the session is still
        // alive (e.g. Codex/Claude/ACP emit AuthRequired right before TurnFinished(Failed)), so
        // the person actually sees and can answer the sign-in request. Successful completion,
        // explicit cancel/interrupt, unknown outcome, or a dead session closes them cleanly.
        let preserve_run_signins = outcome == RunOutcome::Failed && self.session.is_some();
        if preserve_run_signins {
            for request_id in &run.signins {
                if self.is_open(request_id) && !self.preserved_signins.contains(request_id) {
                    self.preserved_signins.push(request_id.clone());
                }
            }
            self.retry_undeclined_signin_keys().await;
        } else {
            let mut to_close = std::mem::take(&mut self.preserved_signins);
            to_close.extend(run.signins.iter().cloned());
            for request_id in &to_close {
                if let Some(index) = self.signin_keys.iter().position(|(id, _)| id == request_id) {
                    let (_, key) = self.signin_keys.remove(index);
                    if self.is_open(request_id) {
                        self.decline_signin_key(&key, "the run ended").await;
                    }
                }
            }
            self.retry_undeclined_signin_keys().await;
            events.extend(self.close_signins(&to_close, "the run ended"));
        }
        let reason = match (&outcome, reason) {
            (RunOutcome::Interrupted, None) => {
                run.interrupted_by.as_ref().and_then(|i| i.reason.clone())
            }
            (_, reason) => reason,
        };
        let reason_for_report = reason.clone();
        // stoppedBy only on an interrupted end (the store refuses it on any other outcome).
        let stopped_by = match outcome {
            RunOutcome::Interrupted => run
                .interrupted_by
                .as_ref()
                .and_then(|i| i.stopped_by.clone()),
            _ => None,
        };
        // Text the run streamed for an item that never completed (Stop, failure, engine exit) is
        // kept in the run as an interrupted item, as v1 keeps the cut-off text in the interrupted
        // turn; otherwise it would vanish on reload (deltas are never stored).
        for redundant in run.retry_recovery.unfinished_retirements() {
            self.host.stream_done(&self.id, &redundant);
        }
        let now = crate::util::now_rfc3339();
        // Files the run attached go with its answer, in one line.
        let mut files = Vec::new();
        self.host.runtime_update(&self.id, |rt| {
            files = rt.reply_files.take(&run.run_id);
        });
        if let Some(line) = goat2_host_kit::reply_files::finish(
            run.held_reply.take().map(|line| *line),
            files,
            &self.id,
            &run.run_id,
            &run.turn_id,
            &now,
        ) {
            self.host.stream_done(&self.id, &line.item.id);
            events.push(LogEvent::ItemCompleted(Box::new(line)));
        }
        let cut: Vec<ItemCompleted> = self
            .host
            .unfinished_streams(&self.id)
            .into_iter()
            .filter_map(|stream| cut_off_item(&self.id, &run, stream, &now))
            .collect();
        if !cut.is_empty() && outcome == RunOutcome::Completed {
            // A driver that completes a run without completing every item it streamed: the
            // text is still kept (as interrupted: the item never completed), and the gap shows.
            tracing::warn!(thread = %self.id, run = %run.run_id, items = cut.len(), "a completed run left streamed items without item.completed");
        }
        // Only while the run's turn is still tracked (the rule of [Actor::cut_items]): an engine
        // that exited took its turns with it (drop_session emptied turn_runs before this finish),
        // so none of its late items can come, and its next session may reuse the ids (an ACP
        // agent relaunched on its resumed session numbers its turns from 1 again). A kept entry
        // would drop that later run's own item as "already stored".
        if self.turn_runs.iter().any(|(turn, _)| *turn == run.turn_id) {
            self.cut_items
                .extend(cut.iter().map(|c| (c.item.id.clone(), run.turn_id.clone())));
        }
        // A bot run stopped mid-answer reports the cut answer, not the previous one (the run's
        // report reads last_answer below): the last cut assistant message, as a completed one
        // would have set it.
        if let Some(text) = cut.iter().rev().find_map(|c| match &c.item.body {
            TurnItemBody::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                Some(goat2_host_kit::genui_sanitize::sanitize_owned(text))
            }
            _ => None,
        }) {
            self.host
                .runtime_update(&self.id, |rt| rt.last_answer = text);
        }
        events.extend(
            cut.into_iter()
                .map(|c| LogEvent::ItemCompleted(Box::new(c))),
        );
        self.forget_from_other_vaults();
        // Lane P3-U (cua::desk) and Blocker S6 (RequestKind::Secret): read `fold.open_requests`
        // AFTER all sign-in `.await`s, under `fenced` and right before `self.append(events)`, so
        // no concurrent `HostSecretLedger::record` can interleave and have its `Saved` overwritten.
        if let Some(fold) = self.fold() {
            // A person's computer use card outlives a normal run end so they can answer, and a
            // report waking the thread must not dismiss it. It closes only on answer, Stop (an
            // interrupted run, closed here), or expiry (bot::expiry); a late answer carries into
            // the next run (resolve.rs, begin_run.rs).
            self.push_run_end_request_cancellations(
                &fold.open_requests,
                &run.run_id,
                Some(&outcome),
                &mut events,
            );
            // Never mark unconfirmed steers read on TurnFinished without consumption evidence.
            // Any accepted steer that received neither `SteerUpdated(Completed)` nor
            // `SteerUpdated(Cancelled)` before the run ended is held behind one grouped resend
            // request for this run so it is preserved across restarts for the person to resend or
            // drop.
            if !run.steered.is_empty() {
                let mut seen = std::collections::HashSet::new();
                let unconfirmed: Vec<InputId> = run
                    .steered
                    .iter()
                    .filter(|input_id| {
                        seen.insert((*input_id).clone())
                            && fold.steered_inputs.iter().any(|q| &q.input_id == *input_id)
                    })
                    .cloned()
                    .collect();
                if !unconfirmed.is_empty() {
                    let resend_id = crate::store::resend_request_id(&run.run_id);
                    if !fold.open_requests.iter().any(|r| r.request_id == resend_id) {
                        let total = unconfirmed.len() + fold.pending_steers.len();
                        let summary = if total > 1 {
                            format!(
                                "{total} earlier messages may not have been read. Resend unread or drop all?"
                            )
                        } else {
                            "Not sure a message reached the agent. Resend or drop it?".to_owned()
                        };
                        events.push(LogEvent::RequestOpened(RequestOpened::new(
                            resend_id,
                            Some(run.run_id.clone()),
                            RequestKind::Resend,
                            summary,
                        )));
                    }
                    for input_id in unconfirmed {
                        events.push(LogEvent::InputDelivered(InputDelivered {
                            input_id,
                            run_id: run.run_id.clone(),
                            delivered_as: DeliveredAs::Steer,
                            outcome: DeliveryOutcome::KnownUnknown,
                        }));
                    }
                }
            }
        }
        // A retry still shown when the run ends keeps its row, settled as the run ended (v1
        // settles the retry item with the turn's terminal). One the host gave up on is failed with
        // the cause, unless the turn completed after all. The card keeps only a wait the run
        // failed on, until the next run starts.
        let settled_row = match (run.wait.retrying(), run.wait.exhausted_end()) {
            (Some((failure, retry, since)), _) => Some((
                run.wait.episode(),
                failure.clone(),
                retry.clone(),
                since,
                match outcome {
                    RunOutcome::Completed => TurnItemStatus::Completed,
                    RunOutcome::Failed => TurnItemStatus::Failed,
                    _ => TurnItemStatus::Interrupted,
                },
            )),
            (None, Some(end)) => {
                let completed = outcome == RunOutcome::Completed;
                let failure = if completed {
                    end.failure.clone()
                } else {
                    run.wait.given_up().unwrap_or_else(|| end.failure.clone())
                };
                let status = if completed {
                    TurnItemStatus::Completed
                } else {
                    TurnItemStatus::Failed
                };
                Some((
                    end.episode,
                    failure,
                    end.retry.clone(),
                    end.since_ms,
                    status,
                ))
            }
            (None, None) => None,
        };
        if let Some((episode, failure, retry, since, status)) = settled_row {
            let item = self.retry_item(&run, episode, failure, retry, since, status);
            events.push(LogEvent::ItemCompleted(Box::new(ItemCompleted::new(
                run.run_id.clone(),
                item,
                None,
            ))));
        }
        run.wait.on_turn_end();
        let kept_wait = run.wait.view().filter(|w| {
            w.state == goat2_contracts::ProviderWaitState::Exhausted
                && outcome != RunOutcome::Completed
        });
        self.publish_wait(kept_wait);
        let keep_usage_limit = outcome == RunOutcome::Failed
            && (run.usage_limited
                || run
                    .wait
                    .given_up()
                    .is_some_and(|f| f.class == goat2_contracts::ProviderFailureClass::UsageLimit));
        if outcome == RunOutcome::Completed {
            // A run got through: the next unknown-reset usage limit starts its backoff again.
            self.usage_limit_recheck_streak = 0;
        }
        let crashed_resume =
            matches!(outcome, RunOutcome::Failed | RunOutcome::KnownUnknown) && !keep_usage_limit;
        if let Ok(Some(notice)) =
            goat2_host_kit::auto_resume_breaker::AutoResumeBreaker::record_run_outcome_if_tracked(
                &self.host.inner.opts.data_dir,
                self.id.as_str(),
                outcome == RunOutcome::Completed,
                crashed_resume,
                crate::thread_actions::now_ms(),
                Some(&self.host.inner.settings),
            )
        {
            events.push(
                goat2_host_ports::core::usage_limit::auto_resume_stopped_notice_event(&notice),
            );
        }
        if keep_usage_limit {
            // Keep open RequestKind::UsageLimit across a failed usage-limited run. If this run
            // owns an active usage-limit snooze, refresh snoozedAt in this commit so
            // `lastRunCompletedAt` never appears newer than `snoozedAt`.
            if let Some((owned_until, owned_at)) = self.usage_limit_snooze.clone()
                && let Some(card) = self.card()
                && card.snoozed_until.as_deref() == Some(owned_until.as_str())
                && card.snoozed_at.as_deref() == Some(owned_at.as_str())
            {
                let refreshed_at =
                    crate::thread_actions::format_ms(crate::thread_actions::now_ms());
                events.push(LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        snoozed_at: Some(Some(refreshed_at.clone())),
                        ..Default::default()
                    },
                )));
                self.usage_limit_snooze = Some((owned_until, refreshed_at));
            }
        } else {
            events.extend(self.withdraw_usage_limit_events("the run ended"));
        }
        let pause_selection = (stopped_by == Some(goat2_contracts::StoppedBy::PersistencePause))
            .then_some(&run.settings.model_selection);
        events.push(LogEvent::RunFinished(RunFinished {
            stopped_by,
            run_id: run.run_id.clone(),
            outcome: outcome.clone(),
            reason,
            token_usage: run.usage.clone(),
            model_unavailable: None,
        }));
        if outcome == RunOutcome::KnownUnknown {
            events.push(LogEvent::RequestOpened(RequestOpened::new(
                crate::store::resend_request_id(&run.run_id),
                Some(run.run_id.clone()),
                RequestKind::Resend,
                "Not sure the last message reached the agent. Resend or drop it?".to_owned(),
            )));
        }
        // The folder as this turn's checkpoint (lane P3-D, v1 CheckpointCaptureService.ts), queued before
        // run.finished is written so a list read never sees the run ended with no capture pending. The
        // capture is queued on its own task; the next run's baseline waits for it within its budget.
        if let Some(card) = self.card() {
            match crate::worktree::thread_cwd::resolve_cwd_for_person(&card).await {
                Ok(cwd) => {
                    self.host
                        .inner
                        .forge
                        .checkpoints()
                        .after_run(&self.id, &cwd, &run.run_id);
                }
                Err(err) => {
                    tracing::warn!(
                        thread = %self.id,
                        %err,
                        "skipping post-run checkpoint seal because thread worktree is missing or unreadable"
                    );
                }
            }
        }
        // Mark observed check in-flight BEFORE run.finished is appended (same rule as checkpoints
        // above), so a consumer woken by run.finished never sees a premature `pending: false`.
        if outcome == RunOutcome::Completed {
            self.host
                .inner
                .forge
                .project_scripts()
                .mark_in_flight(&self.id, &run.run_id);
        }
        // Every stream of the run leaves the live set before its cut items and run.finished are
        // appended (core/mod.rs StreamingText); the run's phase is already Idle, so no delta of
        // it starts a stream again (on_engine's turn check). Nothing is awaited from here to the
        // append.
        // The turn's native work first: it decides which subagents of the run go on.
        self.end_turn_live_work(&run.turn_id, outcome == RunOutcome::Completed);
        self.host.stream_end(&self.id, &self.outlived_items());
        let private_output = self.settle_private_output();
        if let Some(usage) = run.usage.as_deref()
            && let Some(card) = self.card()
        {
            let driver = card
                .engine_ref
                .as_ref()
                .map(|r| r.driver.driver_kind())
                .unwrap_or_else(|| card.engine.provider_instance_id.as_str());
            self.host.inner.usage_ledger.record_run_token_usage(
                driver,
                card.engine.provider_instance_id.as_str(),
                self.id.as_str(),
                run.run_id.as_str(),
                &card.engine.model_selection.model,
                usage,
            );
        }
        let goes_on = self.goes_on(keep_usage_limit, reason_for_report.as_deref());
        let appended = self
            .host
            .append_with_async(&self.id, events, pause_selection.cloned(), true)
            .await
            .map_err(|err| {
                self.write_failed(&err, OnRefused::Fence);
                // Also for a refused line: only the fence's recovery ends this run in the log.
                self.trip_fence();
            })
            .ok();
        if let (RunOutcome::Interrupted, Some(written)) = (&outcome, &appended) {
            self.release_cancelled(written);
        }
        let memory = self.host.inner.secrets.memory();
        memory.end_turn_receipt(&self.id);
        if memory.receipts().has_receipts(&self.id) {
            memory
                .receipts()
                .persist_thread_receipts_async(memory.memory_root().to_path_buf(), self.id.clone());
        }
        if outcome == RunOutcome::Completed {
            if appended.is_some() {
                crate::projects::scripts::on_run_completed(
                    &self.host,
                    self.id.clone(),
                    run.run_id.clone(),
                );
                if let Some(card) = self.card() {
                    let settings = self.host.inner.settings.get();
                    let memory_enabled = settings.memory_enabled
                        && crate::bot::capabilities::personal_memory_access(&self.host, &self.id);
                    let ceiling = memory
                        .thread_ceiling(&self.id)
                        .resolve(memory_enabled, &card.kind);
                    let bot_profile = resolve_owning_bot(&self.host, &card);
                    let runtime = self.host.runtime_of(&self.id);
                    let final_answer = runtime.map(|rt| rt.last_answer).unwrap_or_default();
                    let webhook = self
                        .host
                        .inner
                        .bot
                        .scheduled_tasks()
                        .memory_is_webhook_input(&self.id, &run.digest_capture.system_inputs);
                    let digest = crate::memory::TurnDigest {
                        source_kind: run.digest_capture.digest_origin(webhook),
                        thread_id: self.id.as_str().to_owned(),
                        run_id: run.run_id.as_str().to_owned(),
                        project_key: card.project_id.as_ref().map(|p| p.as_str().to_owned()),
                        bot_id: bot_profile.as_ref().map(|b| b.bot_id.as_str().to_owned()),
                        exclude_shared_memory:
                            !crate::bot::capabilities::effective_thread_capabilities(
                                &self.host, &self.id,
                            )
                            .personal_memory,
                        is_incognito: false,
                        access_ceiling: ceiling,
                        user_messages: run.digest_capture.user_messages.clone(),
                        final_assistant_answer: Some(final_answer).filter(|answer| {
                            !private_output
                                && run.digest_capture.allow_assistant_answer(webhook)
                                && !answer.trim().is_empty()
                        }),
                        explicit_decisions: Vec::new(),
                        // A saved attachment or document can carry its private title as a file name.
                        touched_paths: if private_output {
                            Vec::new()
                        } else {
                            run.digest_capture.touched_paths.clone()
                        },
                        observed_at: chrono::Utc::now(),
                        session_model: Some(card.engine.model_selection.clone()),
                        session_context_tokens: run.usage.as_deref().map(|u| {
                            u.last_used_tokens
                                .or(u.last_input_tokens)
                                .unwrap_or(u.used_tokens)
                        }),
                    };
                    // Memory reaches later chats on any provider and names no source. Nobody asked for
                    // this copy, so a marked chat is left out in full access too: a chat in another
                    // mode would read its words without a mark.
                    if memory_enabled && !self.host.may_hold_workspace_data(&self.id) {
                        memory.on_session_run_completed(digest);
                    }
                }
            } else {
                self.host
                    .inner
                    .forge
                    .project_scripts()
                    .clear_in_flight(&self.id, &run.run_id);
            }
        }
        let promise_answer = self.host.runtime_of(&self.id).and_then(|rt| {
            let kind = rt.kind?;
            let is_bot = kind == ThreadKind::Bot;
            crate::bot::run_finished(
                &self.host,
                kind,
                &self.id,
                &run.run_id,
                &outcome,
                &rt.last_answer,
            );
            (is_bot && outcome == RunOutcome::Completed).then_some(rt.last_answer)
        });
        drop(fenced);
        if let Some(answer) = promise_answer {
            // A Pool quorum check or a busy fence must not hold this actor indefinitely.
            if Box::pin(tokio::time::timeout(
                std::time::Duration::from_secs(5),
                crate::bot::guards::check_promise(&self.host, &self.id, &run.run_id, &answer),
            ))
            .await
            .is_err()
            {
                tracing::warn!(thread = %self.id, "promise guard timed out");
            }
        }
        crate::bot::guards::schedule_finished(&self.host, &run.run_id);
        let goes_on = goes_on && self.taken_over();
        if run.no_cascade || goes_on {
            // Interrupted on its own: the waits on its children end with it, the children run on.
            self.host.drop_waiters_of(&run.run_id);
        } else if matches!(
            outcome,
            RunOutcome::Interrupted | RunOutcome::Failed | RunOutcome::KnownUnknown
        ) {
            self.stop_wait_children_with_hold(&run.run_id, run.cascade_hold);
        }
        self.host.forget_wait_mode(&run.run_id);
        let run_id = run.run_id.clone();
        let steers = (*run.steers).clone();
        drop(run);
        let status = match outcome {
            RunOutcome::Completed => ChildResultStatus::Completed,
            RunOutcome::Failed => ChildResultStatus::Failed,
            RunOutcome::Interrupted => ChildResultStatus::Interrupted,
            RunOutcome::KnownUnknown | RunOutcome::Unknown(_) => ChildResultStatus::KnownUnknown,
        };
        self.settle_after_run_ended(&run_id, &outcome, &steers);
        self.last_run_end = Some((run_id.clone(), outcome.clone(), steers));
        self.tell_end(goes_on, run_id, status, reason_for_report)
            .await;
        self.apply_deferred_bot_switch().await;
        if let Some(card) = self.card()
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.cwd != crate::worktree::wiring::engine_in_workspace(&card).cwd)
        {
            self.stop_session("workspace changed").await;
        }
        self.arm_idle();
        if start_next {
            self.maybe_start();
            self.try_settle_after().await;
        }
    }
}
