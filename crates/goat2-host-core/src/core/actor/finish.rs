//! Actor methods: Ending runs, settling after a run and child results.

use super::*;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

impl Actor {
    /// input.delivered {turn, unknown} for the active run's inputs that are still queued: the
    /// store holds each behind resend:<runId> (maybe delivered, never re-sent by itself).
    pub(super) fn unknown_deliveries(&self, run_id: &RunId) -> Vec<LogEvent> {
        let fold = self.host.inner.store.fold(&self.id).unwrap_or_default();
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
        self.host.inner.screen.supervisor().cancel(self.id.as_str());
        let fence = self.host.fence_lock(&self.id);
        let fenced = fence.lock_owned().await;
        self.host.inner.screen.supervisor().cancel(self.id.as_str());
        self.host.finish_cursor_run(run_id.as_str());
        self.host.runtime_update(&self.id, |rt| {
            if rt.active_run.as_ref() == Some(run_id) {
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
            if let Some(gate) = rt.start_gate.take_if(|g| g.run_id == *run_id) {
                rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
                gate.state.send_if_modified(crate::core::refuse);
            }
        });
        self.forget_from_other_vaults();
        // Built under the fence: MCP writes for the run in the start window are all in by now.
        let mut combined = Vec::new();
        if let Some(fold) = self.host.inner.store.fold(&self.id) {
            for request in &fold.open_requests {
                if request.run_id.as_ref() == Some(run_id)
                    && (crate::cua::desk::is_desk_request(&request.request_id)
                        || crate::grants::is_grant_request(&request.request_id))
                {
                    combined.push(LogEvent::RequestResolved(RequestResolved {
                        request_id: request.request_id.clone(),
                        outcome: RequestOutcome::Cancel,
                        option_id: None,
                        text: Some("the run ended".to_owned()),
                        answers: None,
                    }));
                }
            }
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
        self.host.inner.screen.supervisor().cancel(self.id.as_str());
        let fence = self.host.fence_lock(&self.id);
        let fenced = fence.lock_owned().await;
        self.host.inner.screen.supervisor().cancel(self.id.as_str());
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
        self.host.runtime_update(&self.id, |rt| {
            rt.active_run = None;
            rt.stopping = false;
            rt.start_hold = None;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            rt.run_stop = None;
            rt.run_slot = None;
            rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
            if let Some(gate) = rt.start_gate.take() {
                gate.state.send_if_modified(crate::core::refuse);
            }
        });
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
                events.push(LogEvent::RequestResolved(RequestResolved {
                    request_id: request_id.clone(),
                    outcome: RequestOutcome::Cancel,
                    option_id: None,
                    text: Some("the run ended".to_owned()),
                    answers: None,
                }));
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
        if let Some(fold) = self.host.inner.store.fold(&self.id) {
            for request in &fold.open_requests {
                // A person's computer use card (computer_use.request foreground or app approval)
                // outlives the normal end of its run: the agent ends its turn so the person can
                // answer, and a report waking the thread right after must not dismiss it (owner
                // 2026-12-10). It closes on the person's answer, the person's Stop (an
                // interrupted run, closed here) or its expiry (bot::expiry); a late answer wakes
                // the thread and carries to the run it starts (resolve.rs, begin_run.rs).
                let keeps_person_card = outcome != RunOutcome::Interrupted
                    && crate::cua::desk::is_person_cua_card(&self.id, request);
                let close_desk = request.run_id.as_ref() == Some(&run.run_id)
                    && !keeps_person_card
                    && (crate::cua::desk::is_desk_request(&request.request_id)
                        || crate::grants::is_grant_request(&request.request_id));
                let close_secret = request.kind == RequestKind::Secret
                    && (request.run_id.is_none() || request.run_id.as_ref() == Some(&run.run_id));
                if close_desk || close_secret {
                    events.push(LogEvent::RequestResolved(RequestResolved {
                        request_id: request.request_id.clone(),
                        outcome: RequestOutcome::Cancel,
                        option_id: None,
                        text: Some("the run ended".to_owned()),
                        answers: None,
                    }));
                }
            }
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
            (None, Some(end)) if outcome == RunOutcome::Completed => Some((
                end.episode,
                end.failure.clone(),
                end.retry.clone(),
                end.since_ms,
                TurnItemStatus::Completed,
            )),
            (None, Some(end)) => Some((
                end.episode,
                run.wait.given_up().unwrap_or_else(|| end.failure.clone()),
                end.retry.clone(),
                end.since_ms,
                TurnItemStatus::Failed,
            )),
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
        if keep_usage_limit {
            // Keep open RequestKind::UsageLimit across a failed usage-limited run. If this run
            // owns an active usage-limit snooze, refresh snoozedAt in this commit so
            // `lastRunCompletedAt` never appears newer than `snoozedAt`.
            if let Some((owned_until, owned_at)) = self.usage_limit_snooze.clone()
                && let Some(card) = self.host.inner.store.card(&self.id)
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
        if let Some(card) = self.host.inner.store.card(&self.id) {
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
            && let Some(card) = self.host.inner.store.card(&self.id)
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
        self.host.inner.secrets.memory().end_turn_receipt(&self.id);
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
        if outcome == RunOutcome::Completed {
            if appended.is_some() {
                crate::projects::scripts::on_run_completed(
                    &self.host,
                    self.id.clone(),
                    run.run_id.clone(),
                );
                if let Some(card) = self.host.inner.store.card(&self.id) {
                    let settings = self.host.inner.settings.get();
                    let memory_enabled = settings.memory_enabled
                        && crate::bot::capabilities::personal_memory_access(&self.host, &self.id);
                    let ceiling = self
                        .host
                        .inner
                        .secrets
                        .memory()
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
                        self.host
                            .inner
                            .secrets
                            .memory()
                            .on_session_run_completed(digest);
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
            (rt.kind == Some(ThreadKind::Bot) && outcome == RunOutcome::Completed)
                .then_some(rt.last_answer)
        });
        if let Some(rt) = self.host.runtime_of(&self.id)
            && let Some(kind) = rt.kind
        {
            crate::bot::run_finished(
                &self.host,
                kind,
                &self.id,
                &run.run_id,
                &outcome,
                &rt.last_answer,
            );
        }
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
        if let Some(card) = self.host.inner.store.card(&self.id)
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

    /// A run ended while an end-of-turn settle is armed (v1 ThreadSettlementAfterRun.ts
    /// `make` :115-135 for the asked run, `settleAfterRun` :66-73 for its follow-ups).
    pub(super) fn settle_after_run_ended(
        &mut self,
        run_id: &RunId,
        outcome: &RunOutcome,
        steers: &RunSteers,
    ) {
        let Some(armed) = &mut self.settle_after else {
            return;
        };
        let keep = if Instant::now() > armed.deadline {
            false
        } else if armed.run_id == *run_id {
            // Only a completed run settles, and not when a steer joined it after the request or
            // the engine read an earlier one after it.
            armed.run_done = true;
            *outcome == RunOutcome::Completed
                && steers.accepted <= armed.steers
                && !steers.read.iter().any(|r| armed.unread.contains(r))
        } else {
            // An automatic follow-up that did not complete leaves the thread active.
            !armed.run_done || *outcome == RunOutcome::Completed
        };
        if !keep {
            self.settle_after = None;
        }
    }

    /// Settle now if an armed end-of-turn settle's run is done and nothing but held automatic
    /// wakes is left (v1 ThreadSettlementAfterRun.ts:37-93). Automatic wakes still to run make
    /// it wait for their runs; a queued message of a person or a parent leaves the thread
    /// active.
    pub(super) async fn try_settle_after(&mut self) {
        if !self.settle_after.as_ref().is_some_and(|s| s.run_done) {
            return;
        }
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        let continuations: Vec<InputId> =
            self.continuations.iter().map(|(i, _)| i.clone()).collect();
        let pending = self.pending();
        if pending
            .iter()
            .any(|q| !crate::thread_actions::rules::is_automatic(q, &continuations))
        {
            self.settle_after = None;
            return;
        }
        if !pending.is_empty() && !self.held {
            return;
        }
        let armed = self.settle_after.take();
        let op = crate::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        };
        if let Err(refusal) = self.organize(op).await {
            // v1 keeps waiting after a refused settle (:86-92 answer false, so the stream waits
            // for the next run update): it is tried again at the next run end.
            tracing::debug!(thread = %self.id, reason = %refusal.message, "end-of-turn settle refused; kept");
            self.settle_after = armed;
        }
    }

    /// After a run of a worker: report to the parent (waiters first, then the parent's log).
    pub(super) async fn after_run(
        &mut self,
        run_id: Option<RunId>,
        mut status: ChildResultStatus,
        reason: Option<&str>,
    ) {
        self.untold_end = None;
        let mut last_answer = String::new();
        let mut report = None;
        self.host.runtime_update(&self.id, |rt| {
            report = rt.report.take();
            last_answer = std::mem::take(&mut rt.last_answer);
            rt.notified.clear();
        });
        if let Some(saved) = self.host.inner.store.fold(&self.id).and_then(|f| f.report)
            && run_id.as_ref() == Some(&saved.run_id)
        {
            report = match saved.outcome {
                goat2_contracts::ThreadReportOutcome::Succeeded => {
                    Some((ReportOutcome::Succeeded, saved.summary))
                }
                goat2_contracts::ThreadReportOutcome::Failed => {
                    Some((ReportOutcome::Failed, saved.summary))
                }
                goat2_contracts::ThreadReportOutcome::Blocked => {
                    Some((ReportOutcome::Blocked, saved.summary))
                }
                goat2_contracts::ThreadReportOutcome::Cancelled => {
                    Some((ReportOutcome::Cancelled, saved.summary))
                }
                goat2_contracts::ThreadReportOutcome::Unknown(_) => None,
            };
        }
        let parent = self.parent.clone();
        if parent.is_none() && !self.host.has_live_waiter(&self.id) {
            if let Some(run_id) = run_id.as_ref() {
                self.host
                    .inner
                    .mesh
                    .remote_dispatch()
                    .record_local_run_wait_delivered(&self.id, run_id, false);
            }
            return;
        }
        let mut summary = last_answer;
        if let Some((outcome, text)) = report {
            summary = match outcome {
                ReportOutcome::Succeeded => text,
                ReportOutcome::Failed => text,
                ReportOutcome::Blocked => format!("blocked: {text}"),
                ReportOutcome::Cancelled => format!("cancelled: {text}"),
            };
            status = match outcome {
                ReportOutcome::Succeeded => ChildResultStatus::Completed,
                ReportOutcome::Failed | ReportOutcome::Blocked => ChildResultStatus::Failed,
                ReportOutcome::Cancelled => ChildResultStatus::Interrupted,
            };
        } else if let Some(reason) = reason.map(str::trim).filter(|r| !r.is_empty()) {
            if summary.is_empty() {
                summary = reason.to_owned();
            } else if matches!(
                status,
                ChildResultStatus::Failed | ChildResultStatus::KnownUnknown
            ) && !summary.contains(reason)
            {
                summary = format!("{summary}\n\n{reason}");
            }
        }
        let store = &self.host.inner.store;
        let cursor = ThreadCursor {
            epoch: store
                .thread_epoch(&self.id)
                .unwrap_or_else(|| goat2_contracts::Epoch::new("")),
            seq: store.last_seq(&self.id).unwrap_or(0),
        };
        let outcome = ChildOutcome {
            child_thread_id: self.id.clone(),
            child_run_id: run_id,
            status,
            summary: clamp_bytes(&summary, CHILD_SUMMARY_MAX_BYTES),
            cursor,
        };
        if let Some(parent) = parent {
            // The parent records the result first, then releases waiters (child_result).
            self.host.send(
                &parent,
                Msg::ChildResult {
                    outcome,
                    only_if_running: false,
                },
            );
        } else {
            // Launched top-level thread (`parent: None`): wake live `thread.wait` callers directly
            // and record whether a waiter received the outcome so the local completion watcher does
            // not emit a duplicate wake input (owner rule 2026-11-28).
            let delivered = self.host.deliver_to_waiters(&outcome);
            if let Some(run_id) = outcome.child_run_id.as_ref() {
                self.host
                    .inner
                    .mesh
                    .remote_dispatch()
                    .record_local_run_wait_delivered(&self.id, run_id, delivered);
            }
        }
    }

    /// Parent side: record `child.reported` first, then wake with an input (PRD runtime.md).
    #[inline(never)]
    pub(super) fn child_result(
        &mut self,
        outcome: ChildOutcome,
        only_if_running: bool,
    ) -> BoxFuture<'_, ()> {
        Box::pin(self.child_result_inner(outcome, only_if_running))
    }

    pub(super) async fn child_result_inner(
        &mut self,
        mut outcome: ChildOutcome,
        only_if_running: bool,
    ) {
        if only_if_running
            && !(self.host.inner.store.fold(&self.id))
                .is_some_and(|f| f.running_child_ids.contains(&outcome.child_thread_id))
        {
            return;
        }
        self.strip_purged_child(&mut outcome);
        let child = self.host.inner.store.card(&outcome.child_thread_id);
        // A child detached since it finished (#7242) wakes its old parent no more.
        let ours = (child.as_ref())
            .is_none_or(|c| (c.parent.as_ref()).is_some_and(|p| p.thread_id == self.id));
        let as_sent = outcome.clone();
        let admitted = self.host.admit_child_outcome(&self.id, &mut outcome);
        // A channel conversation (a Slack thread) wakes the model only for an escalation.
        let wakes = goat2_contracts::child_result_wakes_parent(
            &outcome.child_thread_id,
            child.as_ref().and_then(|c| c.parent.as_ref()),
            &outcome.status,
        );
        // P0-01: a routine result goes to the parent's board, if it takes it (fenced: on recovery).
        let wakes = ours
            && (self.is_fenced()
                || !super::board_wake::route_child(&self.host, &self.id, &outcome, false).await)
            && wakes;
        let title = child_title(child.filter(|_| admitted));
        let reported = ChildReported {
            child_thread_id: outcome.child_thread_id.clone(),
            child_run_id: outcome.child_run_id.clone(),
            status: outcome.status.clone(),
            summary: outcome.summary.clone(),
            child_cursor: outcome.cursor.clone(),
        };
        // A wait still blocked on this child gets the result in its tool call, so no extra wake
        // input (owner 2026-11-28). Record first, then release the waiter.
        if self
            .host
            .has_live_child_waiter(&outcome.child_thread_id, &self.id)
        {
            let recorded = self
                .append_async(vec![LogEvent::ChildReported(reported.clone())])
                .await
                .is_some();
            if recorded && self.host.deliver_to_parent_waiters(&outcome, &self.id) {
                return;
            }
            // The waiter went away in between: the result wakes as it would have without a wait.
            if !wakes {
                if !recorded {
                    let _ = self
                        .append_async(vec![LogEvent::ChildReported(reported)])
                        .await;
                }
                return;
            }
            let _ = self
                .accept_with_ceiling(
                    self.host.child_wake(&self.id, &outcome, &title, admitted),
                    Vec::new(),
                    false,
                    None,
                    Some((&outcome, &title)),
                    None,
                )
                .await;
            return;
        }
        // Other callers can wait on it too. What each may read is checked where its result leaves.
        self.host.deliver_to_waiters(&as_sent);
        if let Some(expected_run) = self.stopped_wait_children.remove(&outcome.child_thread_id) {
            let matches_stopped_run =
                expected_run.is_none() || expected_run == outcome.child_run_id;
            if matches_stopped_run && outcome.status == ChildResultStatus::Interrupted {
                let _ = self
                    .append_async(vec![LogEvent::ChildReported(reported)])
                    .await;
                return;
            }
        }
        if !wakes {
            let _ = self
                .append_async(vec![LogEvent::ChildReported(reported)])
                .await;
            return;
        }
        let _ = self
            .accept_with_ceiling(
                self.host.child_wake(&self.id, &outcome, &title, admitted),
                vec![LogEvent::ChildReported(reported)],
                false,
                None,
                Some((&outcome, &title)),
                None,
            )
            .await;
    }

    // ------------------------------------------------------------------ stop / requests / queue

    pub(super) fn stop_wait_children(&mut self, run_id: &RunId) {
        self.stop_wait_children_with_hold(run_id, false);
    }

    pub(super) fn stop_wait_children_with_hold(
        &mut self,
        run_id: &RunId,
        hold: bool,
    ) -> Vec<ThreadId> {
        let mut children = self.host.wait_mode_children(run_id);
        // Waits a person's follow-up promoted to the background are still this run's work: Stop
        // them too while they still run, and record their interrupted report without a wake, as
        // a cancelled wait's. One that already finished reported normally and is left alone.
        for child in self.host.take_promoted_waits(run_id) {
            let Some(rt) = self.host.runtime_of(&child).filter(|rt| rt.busy) else {
                continue;
            };
            if !children.contains(&child) {
                let active_run = rt.active_run;
                self.stopped_wait_children.insert(child.clone(), active_run);
                children.push(child);
            }
        }
        for child in &children {
            if self.host.has_live_waiter(child) {
                let active_run = self.host.runtime_of(child).and_then(|rt| rt.active_run);
                self.stopped_wait_children.insert(child.clone(), active_run);
            }
            let msg = if hold {
                Msg::StopCascade { hold: true }
            } else {
                Msg::Stop {
                    hold: false,
                    fence: None,
                    reply: None,
                }
            };
            self.host.send(child, msg);
        }
        self.host.drop_waiters_of(run_id);
        self.host.forget_wait_mode_children(run_id, &children);
        children
    }
}
