use std::time::Instant;

use goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES;
use goat2_contracts::text::clamp_bytes;
use goat2_contracts::{
    ChildReported, ChildResultStatus, ContentStreamKind, DeliveredAs, DeliveryOutcome,
    InputDelivered, InputId, ItemCompleted, LogEvent, MessageId, PlanId, RequestKind,
    RequestOpened, RequestOutcome, RequestResolved, RunFinished, RunId, RunOutcome, ThreadCursor,
    ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};

use super::Actor;
use super::msg::Msg;
use super::phase::{
    ActorPhase, InterruptedBy, RunSteers, RunningState, StoppingTransition, wake_input,
};
use crate::api::ReportOutcome;
use crate::core::ChildOutcome;

impl Actor {
    /// Interrupt the running turn; if the engine cannot, stop its process so the old turn
    /// cannot keep running, and end the run.
    pub(super) async fn interrupt_or_fence(&mut self, turn_id: &str) {
        self.host.running_items_clear(&self.id);
        let ok = match &self.session.live {
            Some(s) => s.session.interrupt(turn_id).await.is_ok(),
            None => false,
        };
        if !ok {
            self.stop_session("interrupt failed").await;
            self.finish_run(
                RunOutcome::Interrupted,
                Some("interrupt failed; engine stopped".to_owned()),
            )
            .await;
        }
    }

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
            if let Some(gate) = rt.start_gate.take_if(|g| g.run_id == *run_id) {
                gate.state.send_if_modified(crate::core::refuse);
            }
        });
        self.host.inner.screen.cancel(self.id.as_str());
        let fence = self.host.fence_lock(&self.id);
        let fenced = fence.lock_owned().await;
        self.host.inner.screen.cancel(self.id.as_str());
        // Transition out of `StartingTurn` -> `Idle` now, dropping `workspace_hold` immediately
        // while keeping `permit` held across the append and child stop (H4).
        let permit = if matches!(self.phase, ActorPhase::StartingTurn(_)) {
            let ActorPhase::StartingTurn(starting) =
                std::mem::replace(&mut self.phase, ActorPhase::Idle)
            else {
                unreachable!("matched StartingTurn");
            };
            drop(starting.workspace_hold);
            Some(starting.permit)
        } else {
            None
        };
        self.host.runtime_update(&self.id, |rt| {
            if rt.active_run.as_ref() == Some(run_id) {
                rt.active_run = None;
                rt.stopping = false;
                rt.run_slot = None;
                rt.screen_turn_id = None;
            }
            // A late TurnStarted must not republish the ended run.
            if let Some(gate) = rt.start_gate.take_if(|g| g.run_id == *run_id) {
                gate.state.send_if_modified(crate::core::refuse);
            }
        });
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
        self.host.running_items_clear(&self.id);
        self.append(combined);
        drop(fenced);
        self.stop_wait_children(run_id);
        self.host.forget_wait_mode(run_id);
        drop(permit);
    }

    /// End the active run: `run.finished`, engine requests closed, checkpoint, child report.
    pub(super) async fn finish_run(&mut self, outcome: RunOutcome, reason: Option<String>) {
        self.finish_run_inner(outcome, reason, true).await;
    }

    pub(super) async fn finish_run_inner(
        &mut self,
        outcome: RunOutcome,
        reason: Option<String>,
        start_next: bool,
    ) {
        if !matches!(
            self.phase,
            ActorPhase::StartingTurn(_) | ActorPhase::Running(_) | ActorPhase::Stopping(_)
        ) {
            return;
        }
        // MCP writes for this run commit under the same fence: one in progress finishes first,
        // later ones see the run ended and write nothing. Refuse any waiting start gate before
        // awaiting the fence lock (E-RACE).
        self.host.runtime_update(&self.id, |rt| {
            rt.stopping = true;
            if let Some(gate) = rt.start_gate.take() {
                gate.state.send_if_modified(crate::core::refuse);
            }
        });
        self.host.inner.screen.cancel(self.id.as_str());
        let fence = self.host.fence_lock(&self.id);
        let fenced = fence.lock_owned().await;
        self.host.inner.screen.cancel(self.id.as_str());
        let (run, no_cascade, interrupted_by) =
            match std::mem::replace(&mut self.phase, ActorPhase::Idle) {
                ActorPhase::StartingTurn(starting) => (
                    RunningState {
                        run_id: starting.run_id,
                        turn_id: None,
                        permit: starting.permit,
                        workspace_hold: starting.workspace_hold,
                        engine_requests: Vec::new(),
                        steered: Vec::new(),
                        steers: RunSteers::default(),
                        signins: Vec::new(),
                        usage: None,
                    },
                    false,
                    None,
                ),
                ActorPhase::Running(run) => (run, false, None),
                ActorPhase::Stopping(stopping) => {
                    (stopping.run, stopping.no_cascade, stopping.interrupted_by)
                }
                other => {
                    self.phase = other;
                    return;
                }
            };
        let RunningState {
            run_id,
            turn_id,
            permit,
            workspace_hold,
            engine_requests,
            steered: _,
            steers,
            signins,
            usage,
        } = run;
        // Release the workspace hold alongside the phase transition to Idle (H4).
        drop(workspace_hold);
        // Publish the end alongside the phase change, before any async cleanup.
        self.host.runtime_update(&self.id, |rt| {
            rt.active_run = None;
            rt.stopping = false;
            rt.run_slot = None;
            rt.screen_turn_id = None;
            if let Some(gate) = rt.start_gate.take() {
                gate.state.send_if_modified(crate::core::refuse);
            }
        });
        let mut events = Vec::new();
        // A start whose answer was lost (its turn was never accepted): the inputs still queued
        // are held as maybe delivered. Without this, an agent's request in the start window
        // (which counts as reaching the engine) would let run.finished take them off the queue
        // with nothing held.
        if outcome == RunOutcome::KnownUnknown && turn_id.is_none() {
            events.extend(self.unknown_deliveries(&run_id));
        }
        for (_, request_id) in &engine_requests {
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
        let preserve_run_signins = outcome == RunOutcome::Failed && self.session.live.is_some();
        if preserve_run_signins {
            for request_id in &signins {
                if self.is_open(request_id) && !self.session.preserved_signins.contains(request_id)
                {
                    self.session.preserved_signins.push(request_id.clone());
                }
            }
            self.retry_undeclined_signin_keys().await;
        } else {
            let mut to_close = std::mem::take(&mut self.session.preserved_signins);
            to_close.extend(signins.iter().cloned());
            for request_id in &to_close {
                if let Some(index) = self
                    .session
                    .signin_keys
                    .iter()
                    .position(|(id, _)| id == request_id)
                {
                    let (_, key) = self.session.signin_keys.remove(index);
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
                interrupted_by.as_ref().and_then(|i| i.reason.clone())
            }
            (_, reason) => reason,
        };
        let reason_for_report = reason.clone();
        // stoppedBy only on an interrupted end (the store refuses it on any other outcome).
        let stopped_by = match outcome {
            RunOutcome::Interrupted => interrupted_by.as_ref().and_then(|i| i.stopped_by.clone()),
            _ => None,
        };
        // Text the run streamed for an item that never completed (Stop, failure, engine exit) is
        // kept in the run as an interrupted item, as v1 keeps the cut-off text in the interrupted
        // turn; otherwise it would vanish on reload (deltas are never stored).
        let now = crate::util::now_rfc3339();
        let cut: Vec<ItemCompleted> = self
            .host
            .unfinished_streams(&self.id)
            .into_iter()
            .filter_map(|stream| cut_off_item(&self.id, &run_id, turn_id.as_deref(), stream, &now))
            .collect();
        if !cut.is_empty() && outcome == RunOutcome::Completed {
            // A driver that completes a run without completing every item it streamed: the
            // text is still kept (as interrupted: the item never completed), and the gap shows.
            tracing::warn!(thread = %self.id, run = %run_id, items = cut.len(), "a completed run left streamed items without item.completed");
        }
        // Only while the run's turn is still tracked (the rule of `session.cut_items`): an engine
        // that exited took its turns with it (drop_session emptied turn_runs before this finish),
        // so none of its late items can come, and its next session may reuse the ids (an ACP
        // agent relaunched on its resumed session numbers its turns from 1 again). A kept entry
        // would drop that later run's own item as "already stored".
        if let Some(turn_id) = &turn_id
            && self
                .session
                .turn_runs
                .iter()
                .any(|(turn, _)| turn == turn_id)
        {
            self.session
                .cut_items
                .extend(cut.iter().map(|c| (c.item.id.clone(), turn_id.clone())));
        }
        // A bot run stopped mid-answer reports the cut answer, not the previous one (the run's
        // report reads last_answer below): the last cut assistant message, as a completed one
        // would have set it.
        if let Some(text) = cut.iter().rev().find_map(|c| match &c.item.body {
            TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
            _ => None,
        }) {
            self.host
                .runtime_update(&self.id, |rt| rt.last_answer = text);
        }
        events.extend(
            cut.into_iter()
                .map(|c| LogEvent::ItemCompleted(Box::new(c))),
        );
        // Lane P3-U (cua::desk) and Blocker S6 (RequestKind::Secret): read `fold.open_requests`
        // AFTER all sign-in `.await`s, under `fenced` and right before `self.append(events)`, so
        // no concurrent `HostSecretLedger::record` can interleave and have its `Saved` overwritten.
        if let Some(fold) = self.host.inner.store.fold(&self.id) {
            for request in &fold.open_requests {
                let close_desk = request.run_id.as_ref() == Some(&run_id)
                    && (crate::cua::desk::is_desk_request(&request.request_id)
                        || crate::grants::is_grant_request(&request.request_id));
                let close_secret = request.kind == RequestKind::Secret
                    && (request.run_id.is_none() || request.run_id.as_ref() == Some(&run_id));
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
        }
        events.push(LogEvent::RunFinished(RunFinished {
            stopped_by,
            run_id: run_id.clone(),
            outcome: outcome.clone(),
            reason,
            token_usage: usage,
        }));
        if outcome == RunOutcome::KnownUnknown {
            events.push(LogEvent::RequestOpened(RequestOpened {
                computer_use_app: None,
                opened_at: None,
                request_id: crate::store::resend_request_id(&run_id),
                run_id: Some(run_id.clone()),
                item_id: None,
                kind: RequestKind::Resend,
                summary: "Not sure the last message reached the agent. Resend or drop it?"
                    .to_owned(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: None,
                expires_at: None,
                secret: None,
                handoff: None,
                code_cell_approval: None,
            }));
        }
        // The folder as this turn's checkpoint (lane P3-D, v1 CheckpointCaptureService.ts), queued before
        // run.finished is written so a list read never sees the run ended with no capture pending. The
        // capture is queued on its own task; the next run's baseline waits for it within its budget.
        if let Some(card) = self.host.inner.store.card(&self.id) {
            self.host
                .inner
                .checkpoints
                .after_run(&self.id, &card.engine.cwd, &run_id);
        }
        // Mark observed check in-flight BEFORE run.finished is appended (same rule as checkpoints
        // above), so a consumer woken by run.finished never sees a premature `pending: false`.
        if outcome == RunOutcome::Completed {
            self.host
                .inner
                .project_scripts
                .mark_in_flight(&self.id, &run_id);
        }
        // Every stream of the run leaves the live set before its cut items and run.finished are
        // appended (core/mod.rs StreamingText); the run's phase is already Idle, so no delta of
        // it starts a stream again (on_engine's turn check). Nothing is awaited from here to the
        // append.
        self.host.stream_clear(&self.id);
        let appended = self.append(events);
        if outcome == RunOutcome::Completed {
            if appended.is_some() {
                crate::projects::scripts::on_run_completed(
                    &self.host,
                    self.id.clone(),
                    run_id.clone(),
                );
            } else {
                self.host
                    .inner
                    .project_scripts
                    .clear_in_flight(&self.id, &run_id);
            }
        }
        if let Some(rt) = self.host.runtime_of(&self.id)
            && let Some(kind) = rt.kind
        {
            crate::bot::run_finished(
                &self.host,
                kind,
                &self.id,
                &run_id,
                &outcome,
                &rt.last_answer,
            );
        }
        drop(fenced);
        if no_cascade {
            // Interrupted on its own: the waits on its children end with it, the children run on.
            self.host.drop_waiters_of(&run_id);
        } else if matches!(
            outcome,
            RunOutcome::Interrupted | RunOutcome::Failed | RunOutcome::KnownUnknown
        ) {
            self.stop_wait_children(&run_id);
        }
        self.host.forget_wait_mode(&run_id);
        drop(permit);
        let status = match outcome {
            RunOutcome::Completed => ChildResultStatus::Completed,
            RunOutcome::Failed => ChildResultStatus::Failed,
            RunOutcome::Interrupted => ChildResultStatus::Interrupted,
            RunOutcome::KnownUnknown | RunOutcome::Unknown(_) => ChildResultStatus::KnownUnknown,
        };
        self.settle_after_run_ended(&run_id, &outcome, &steers);
        self.settle.last_run_end = Some((run_id.clone(), outcome.clone(), steers));
        self.after_run(Some(run_id), status, reason_for_report.as_deref())
            .await;
        self.apply_deferred_bot_switch().await;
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
        let Some(armed) = &mut self.settle.after else {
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
            self.settle.after = None;
        }
    }

    /// Settle now if an armed end-of-turn settle's run is done and nothing but held automatic
    /// wakes is left (v1 ThreadSettlementAfterRun.ts:37-93). Automatic wakes still to run make
    /// it wait for their runs; a queued message of a person or a parent leaves the thread
    /// active.
    pub(super) async fn try_settle_after(&mut self) {
        if !self.settle.after.as_ref().is_some_and(|s| s.run_done) {
            return;
        }
        if !self.phase.is_idle() {
            return;
        }
        let continuations: Vec<InputId> = self
            .queue
            .continuations
            .iter()
            .map(|(i, _)| i.clone())
            .collect();
        let pending = self.pending();
        if pending
            .iter()
            .any(|q| !crate::thread_actions::rules::is_automatic(q, &continuations))
        {
            self.settle.after = None;
            return;
        }
        if !pending.is_empty() && !self.queue.held {
            return;
        }
        let armed = self.settle.after.take();
        let op = crate::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        };
        if let Err(refusal) = self.organize(op).await {
            // v1 keeps waiting after a refused settle (:86-92 answer false, so the stream waits
            // for the next run update): it is tried again at the next run end.
            tracing::debug!(thread = %self.id, reason = %refusal.message, "end-of-turn settle refused; kept");
            self.settle.after = armed;
        }
    }

    /// After a run of a worker: report to the parent (waiters first, then the parent's log).
    pub(super) async fn after_run(
        &mut self,
        run_id: Option<RunId>,
        mut status: ChildResultStatus,
        reason: Option<&str>,
    ) {
        let mut last_answer = String::new();
        let mut report = None;
        self.host.runtime_update(&self.id, |rt| {
            report = rt.report.take();
            last_answer = std::mem::take(&mut rt.last_answer);
            rt.notified.clear();
        });
        let parent = self.parent.clone();
        if parent.is_none() && !self.host.has_live_waiter(&self.id) {
            if let Some(run_id) = run_id.as_ref() {
                self.host
                    .inner
                    .remote_dispatch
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
                    delivered_in_wait: false,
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
                    .remote_dispatch
                    .record_local_run_wait_delivered(&self.id, run_id, delivered);
            }
        }
    }

    /// Parent side: record `child.reported` first, then wake with an input (PRD runtime.md).
    pub(super) async fn child_result(&mut self, outcome: ChildOutcome, _delivered_in_wait: bool) {
        let child_title = self
            .host
            .inner
            .store
            .card(&outcome.child_thread_id)
            .map(|c| c.title)
            .unwrap_or_default();
        let reported = ChildReported {
            child_thread_id: outcome.child_thread_id.clone(),
            child_run_id: outcome.child_run_id.clone(),
            status: outcome.status.clone(),
            summary: outcome.summary.clone(),
            child_cursor: outcome.cursor.clone(),
        };
        // A wait still blocked on this child gets the result in its tool call, so no extra wake
        // input (owner 2026-11-28). Record first, then release the waiter.
        if self.host.has_live_waiter(&outcome.child_thread_id) {
            if self
                .append(vec![LogEvent::ChildReported(reported.clone())])
                .is_some()
                && self.host.deliver_to_waiters(&outcome)
            {
                return;
            }
            // The waiter went away in between: fall through to a normal wake.
            let _ = self
                .accept_with(wake_input(&outcome, &child_title), Vec::new(), false)
                .await;
            return;
        }
        let _ = self
            .accept_with(
                wake_input(&outcome, &child_title),
                vec![LogEvent::ChildReported(reported)],
                false,
            )
            .await;
    }

    // ------------------------------------------------------------------ stop / requests / queue

    pub(super) fn stop_wait_children(&self, run_id: &RunId) {
        for child in self.host.wait_mode_children(run_id) {
            self.host.send(
                &child,
                Msg::Stop {
                    hold: false,
                    reply: None,
                },
            );
        }
        self.host.drop_waiters_of(run_id);
    }

    pub(super) async fn stop_screen(&self) {
        let fence = self.host.fence_lock(&self.id);
        let _guard = fence.lock_owned().await;
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        self.host.inner.screen.cancel(self.id.as_str());
    }

    /// [Host::interrupt_thread] in the actor, one message, so the fence and the interrupt are
    /// atomic against a new run starting. Only a running (or already-stopping) run can match.
    pub(super) async fn interrupt(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    ) -> crate::api::InterruptOutcome {
        use crate::api::{InterruptOutcome, InterruptStatus};
        let active = self.phase.active_run().map(|run| run.run_id.clone());
        let matches = match (&run_id, &active) {
            (Some(wanted), Some(active)) => wanted == active,
            (None, Some(_)) => true,
            _ => false,
        };
        if !matches {
            return InterruptOutcome {
                status: if run_id.is_some() {
                    InterruptStatus::AlreadyFinished
                } else {
                    InterruptStatus::NothingToInterrupt
                },
                // Not held, not stopped: the caller sees the replacement run, if any.
                run_id: active,
                stop_cascade: false,
                children_stopped: Vec::new(),
            };
        }
        // Transition `Running` -> `Stopping` (or preserve existing `Stopping` and its first
        // `interrupted_by`) synchronously before any `.await` so `rt.stopping` is set and any
        // waiting `rt.start_gate` is refused immediately (H7 / E-RACE).
        let transition = self.transition_to_stopping(
            true,
            Some(InterruptedBy {
                reason: reason.clone(),
                stopped_by,
            }),
            true,
        );
        self.stop_screen().await;
        if hold {
            self.set_held(true);
        }
        let interrupted_run_id = match transition {
            StoppingTransition::NewlyStopping { run_id, turn_id } => {
                match turn_id {
                    Some(turn) => self.interrupt_or_fence(&turn).await,
                    None => self.finish_run(RunOutcome::Interrupted, reason).await,
                }
                run_id
            }
            // A run a Stop or an earlier interrupt already reached is not interrupted again: a
            // second engine interrupt that fails would stop the whole session (H7).
            StoppingTransition::AlreadyStopping { run_id, .. } => run_id,
            StoppingTransition::NotRunning => unreachable!("matched an active run"),
        };
        InterruptOutcome {
            status: InterruptStatus::Interrupted,
            run_id: Some(interrupted_run_id),
            stop_cascade: false,
            children_stopped: Vec::new(),
        }
    }

    pub(super) async fn stop(&mut self, hold: bool) -> Option<RunId> {
        // A queued start not begun yet does not happen: its input stays queued.
        self.queue.start_only = None;
        if hold {
            self.set_held(true);
        }
        match self.phase {
            // Preparing a workspace is work that has not started yet either (v1 ChildNeedsStop
            // counts preparing): hold, so the input waits once the preparation ends instead of
            // starting; the preparation itself finishes and records its outcome.
            ActorPhase::Preparing => {
                self.set_held(true);
                None
            }
            ActorPhase::Idle | ActorPhase::Fenced(_) | ActorPhase::Deleted { .. } => None,
            // Not running yet: do not start (v1 ChildNeedsStop.ts:10 counts queued, preparing and
            // starting work). Inputs stay queued under a hold; a late permit or process start is
            // ignored (phase/pgen fence).
            ActorPhase::WaitingPermit(_) | ActorPhase::StartingProcess(_) => {
                self.set_held(true);
                match std::mem::replace(&mut self.phase, ActorPhase::Idle) {
                    ActorPhase::WaitingPermit(waiting) => {
                        drop(waiting);
                        self.host.inner.sched.withdraw(&self.id);
                    }
                    ActorPhase::StartingProcess(starting) => {
                        drop(starting);
                        self.session.pgen += 1;
                        self.host.revoke_tokens(&self.id);
                    }
                    _ => unreachable!("matched WaitingPermit or StartingProcess"),
                }
                // The start does not happen: its inputs stay queued under the hold.
                self.withdraw_starts();
                None
            }
            ActorPhase::StartingTurn(_) => {
                let run_id = self.active_run_id();
                self.stop_screen().await;
                if let Some(ref run_id) = run_id {
                    self.stop_wait_children(run_id);
                }
                self.finish_run(RunOutcome::Interrupted, Some("stopped".to_owned()))
                    .await;
                run_id
            }
            ActorPhase::Running(_) | ActorPhase::Stopping(_) => {
                // `hold` is the person's Stop button (stop_thread); a parent's thread.stop and
                // the cascade to wait children stop without it and are not marked. The first
                // stopper wins: a Stop pressed while an earlier, unmarked stop is still ending
                // the turn does not mark it, nor does it replace an interrupt's InterruptedBy.
                let by = hold.then_some(InterruptedBy {
                    reason: None,
                    stopped_by: Some(goat2_contracts::StoppedBy::Person),
                });
                let transition = self.transition_to_stopping(false, by, false);
                self.stop_screen().await;
                match transition {
                    // A person's Stop while an earlier stop is still ending retries the engine
                    // interrupt (intended), while keeping the first stopper's `interrupted_by`.
                    StoppingTransition::NewlyStopping { run_id, turn_id }
                    | StoppingTransition::AlreadyStopping { run_id, turn_id } => {
                        self.stop_wait_children(&run_id);
                        match turn_id {
                            Some(turn) => self.interrupt_or_fence(&turn).await,
                            None => {
                                self.finish_run(
                                    RunOutcome::Interrupted,
                                    Some("stopped".to_owned()),
                                )
                                .await;
                            }
                        }
                        Some(run_id)
                    }
                    StoppingTransition::NotRunning => unreachable!("matched Running or Stopping"),
                }
            }
        }
    }
}

/// The item a stream the ending run cut off becomes: the streamed item's id, the text streamed so
/// far, status interrupted. Assistant text, reasoning and plan streams only: command and
/// file-change output belong to their tool's item, and an unknown kind has no body to fill. Ids
/// follow the drivers (Codex and ACP use the item id as message and plan id). The engine's ordinal
/// is unknown here: the item's place is its log line, just before the run's run.finished. Text over
/// the line limit moves to a blob in the store, as for any item.
fn cut_off_item(
    thread: &ThreadId,
    run_id: &RunId,
    turn_id: Option<&str>,
    stream: crate::core::StreamingText,
    now: &str,
) -> Option<ItemCompleted> {
    if stream.text.trim().is_empty() {
        return None;
    }
    let id = stream.item_id;
    let body = match stream.kind {
        ContentStreamKind::AssistantText => TurnItemBody::AssistantMessage {
            phase: None,
            delivery: None,
            message_id: MessageId::new(id.as_str()),
            text: stream.text,
            attachments: None,
            streaming: false,
        },
        ContentStreamKind::ReasoningText | ContentStreamKind::ReasoningSummaryText => {
            TurnItemBody::Reasoning {
                text: stream.text,
                streaming: false,
            }
        }
        ContentStreamKind::PlanText => TurnItemBody::ProposedPlan {
            plan_id: PlanId::new(id.as_str()),
            markdown: stream.text,
            streaming: false,
        },
        ContentStreamKind::CommandOutput
        | ContentStreamKind::FileChangeOutput
        | ContentStreamKind::Unknown => return None,
    };
    Some(ItemCompleted {
        run_id: run_id.clone(),
        item: TurnItem {
            id,
            thread_id: thread.clone(),
            run_id: Some(run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: turn_id.map(str::to_owned),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Interrupted,
            title: None,
            started_at: (!stream.at.is_empty()).then_some(stream.at),
            completed_at: Some(now.to_owned()),
            updated_at: now.to_owned(),
            body,
        },
        engine_locator: None,
        blob: None,
    })
}
