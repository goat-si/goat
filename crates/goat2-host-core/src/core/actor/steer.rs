//! Actor methods: Steering the running turn, stale session cleanup, queue cancels and engine session requests.

use super::*;

impl Actor {
    pub(super) fn is_codex_compact(
        &self,
        text: &str,
        no_attachments: bool,
        no_context: bool,
    ) -> bool {
        no_attachments
            && no_context
            && goat2_engine_api::codex_compact_arguments(text).is_some()
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.driver == goat2_contracts::EngineDriver::Codex)
    }

    /// Steer a queued input into the running turn. `Ok(Some(run))` = joined that run;
    /// `Ok(None)` = stays queued for the next turn (not running, or declined after admission,
    /// v1 `EffectWorker.ts:310-360`); `Err` = refused, fails closed (v1
    /// `CodexTurnStartGuard.ts:113-172`).
    pub(super) async fn steer_now(
        &mut self,
        q: &QueuedInput,
        requeue_at_tail: bool,
    ) -> Result<Option<RunId>, Refusal> {
        let Phase::Running(run) = &self.phase else {
            return Ok(None); // Not running: it starts the next turn.
        };
        if goat2_host_ports::core::persistence::is_resume(&q.input_id) {
            return Err(Refusal::new(
                Reason::SteerRefused,
                "Resume must start its own turn.",
            ));
        }
        if self.is_codex_compact(
            &q.text,
            q.attachments.is_empty(),
            q.context_records.is_empty(),
        ) {
            return Err(Refusal::new(
                Reason::SteerRefused,
                "Context compaction must run as a separate turn. Queue it or wait for the active turn to finish.",
            ));
        }
        // A Stop reached this turn, or a switch's handoff waits (deferred /compact): next run.
        let card = self.host.inner.store.card(&self.id);
        let waits = card.as_ref().is_some_and(|c| c.handoff_pending.is_some());
        if run.stopping || self.resend_blocked() || run.turn_id.is_empty() || waits {
            return Ok(None);
        }
        if !(self.host.bot_runtime()).may_join(&self.host, &run.run_id, &q.input_id) {
            return Ok(None);
        }
        if let Some(c) = &card
            && let Err(v) = self
                .host
                .inner
                .providers
                .check_model_provider_allowed(c.engine.provider_instance_id.as_str())
        {
            return Err(Refusal::new(Reason::SteerRefused, v.to_string()));
        }
        let (run_id, turn_id) = (run.run_id.clone(), run.turn_id.clone());
        let Some(session) = self.session.as_ref().map(|s| s.session.clone()) else {
            return Ok(None);
        };
        let delivered = |outcome: DeliveryOutcome| {
            LogEvent::InputDelivered(InputDelivered {
                input_id: q.input_id.clone(),
                run_id: run_id.clone(),
                delivered_as: DeliveredAs::Steer,
                outcome,
            })
        };
        // The steer's send boundary, on disk before anything goes to the engine: if this write
        // fails nothing is sent (the thread fences); if the host dies after the engine may have
        // taken the steer, the store holds it for resend or drop when the run settles, so it is
        // never delivered a second time by itself.
        self.host.note_run_inputs(std::slice::from_ref(q));
        // An answer from before the steer is stored before it.
        self.release_held_reply(&turn_id).await;
        self.write_durable_async(vec![LogEvent::InputSteering(InputSteering {
            input_id: q.input_id.clone(),
            run_id: run_id.clone(),
        })])
        .await?;
        let store = &self.host.inner.store;
        let parent = card.as_ref().and_then(|c| c.side_chat_of.clone());
        let cwd = card
            .as_ref()
            .map(|c| crate::worktree::wiring::engine_in_workspace(c).cwd)
            .unwrap_or_default();
        let host = &self.host;
        let mut inputs = engine_inputs(store, parent.as_ref(), std::slice::from_ref(q), |parent| {
            live_answers(host, parent)
        })
        .await;
        if let Some(session) = &self.session {
            classify_engine_inputs(&session.driver, std::slice::from_ref(q), &mut inputs);
        }
        let skills_injected = self
            .apply_turn_skills_and_sender(&cwd, std::slice::from_ref(q), &mut inputs)
            .await;
        if let Some(svc) = self.host.inner.mcp.connectors() {
            svc.provenance.record_steer(
                self.id.as_str(),
                run_id.as_str(),
                is_person_queued(q),
                skills_injected,
            );
        }
        if q.source.is_human() {
            crate::bot::frame_steer(&self.host, &self.id, &mut inputs);
        }
        // Bound before the engine can answer for it (the steer window).
        let one = std::slice::from_ref(&q.input_id);
        crate::bot::inputs_bound(&self.host, &run_id, one);
        // Merge trusted steer hints before calling `session.steer` so the engine cannot observe
        // a race where `screen.tab({ mentionId })` arrives before `SteerResult::Accepted` returns.
        if super::ContextRecordGate::of(&self.host, &self.id).delivers(q)
            && !q.context_records.is_empty()
        {
            let steer_hints = super::turn_prep::hints_of(q);
            if !steer_hints.is_empty() {
                self.host.runtime_update(&self.id, |rt| {
                    if rt.active_run.as_ref() == Some(&run_id) {
                        rt.screen_binding_hints.merge(steer_hints);
                    }
                });
            }
        }
        // The running turn keeps its own model, whatever the card says now.
        let running = self
            .host
            .runtime_of(&self.id)
            .and_then(|rt| rt.transfer_receiver)
            .map(|receiver| receiver.selection)
            .or_else(|| card.as_ref().map(|c| c.engine.model_selection.clone()));
        let refused =
            running.and_then(|selection| self.host.thread_transfer_refusal(&self.id, &selection));
        let result = if let Some(refusal) = refused {
            SteerResult::Declined {
                reason: refusal.message(),
            }
        } else {
            match session.steer(&turn_id, inputs).await {
                SteerResult::RefusedUnowned { reason } if self.steering_watch_wake => {
                    SteerResult::Declined { reason }
                }
                result => result,
            }
        };
        match result {
            SteerResult::Accepted => {
                // If an early `SteerUpdated(Completed)` already recorded this input as read while
                // the steer call was in flight, append `input.steer_read` in the same validated
                // and published store batch as `input.delivered(accepted)`. On disk,
                // `append_locked` writes newline-delimited records and tail recovery truncates an
                // incomplete trailing line (`log.rs:263-325`), so a torn trailing
                // `input.steer_read` conservatively leaves the steer accepted-but-unread to be
                // held rather than lost.
                let already_read = matches!(
                    &self.phase,
                    Phase::Running(run) if run.run_id == run_id && run.steers.read.contains(&q.input_id)
                );
                let mut accepted_events = vec![delivered(DeliveryOutcome::Accepted)];
                if already_read {
                    accepted_events.push(LogEvent::InputSteerRead(InputSteerRead {
                        input_id: q.input_id.clone(),
                        run_id: run_id.clone(),
                    }));
                }
                // Persisted before the input is acknowledged as steered.
                self.write_durable_async(accepted_events).await?;
                if let Phase::Running(run) = &mut self.phase
                    && run.run_id == run_id
                {
                    if !already_read {
                        run.steered.push(q.input_id.clone());
                    }
                    run.steers.accepted += 1;
                    run.digest_capture.capture_input(q);
                    if q.source.is_human() {
                        self.host.runtime_update(&self.id, |rt| {
                            rt.latest_run_background_wake = false;
                            rt.run_has_person = true;
                        });
                    }
                }
                Ok(Some(run_id))
            }
            SteerResult::Declined { .. } => {
                // Queued again: its guard goes on as queued.
                crate::bot::inputs_unbound(&self.host, &run_id, one);
                // Back in the queue only once that is on disk. A fresh `send_input(Steer)` returns
                // to the tail as `Followup` so multiple declined steers stay in FIFO order and
                // avoid ghost steering UI; `PromoteToSteer` keeps front-of-queue / original mode.
                let mut events = vec![delivered(DeliveryOutcome::Declined)];
                if requeue_at_tail {
                    let tail = self
                        .host
                        .inner
                        .store
                        .fold(&self.id)
                        .map_or(0, |f| f.queued_inputs.len()) as u32;
                    events.push(LogEvent::InputChanged(InputChanged {
                        input_id: q.input_id.clone(),
                        text: None,
                        mode: Some(InputMode::Followup),
                        cancelled: None,
                        position: Some(tail),
                        starts_run: None,
                    }));
                }
                self.write_durable_async(events).await?;
                Ok(None)
            }
            SteerResult::RefusedUnowned { reason } => {
                crate::bot::inputs_dropped(&self.host, &run_id, one);
                // Fails closed: the input leaves the queue and is never retried.
                self.append_async(vec![delivered(DeliveryOutcome::Refused)])
                    .await;
                Err(Refusal::new(Reason::SteerRefused, reason))
            }
            SteerResult::Unknown { .. } => {
                // Maybe delivered: held for a person to resend or drop, never re-sent by itself.
                let request_id = crate::store::resend_request_id(&run_id);
                let mut events = vec![delivered(DeliveryOutcome::KnownUnknown)];
                if !self.is_open(&request_id) {
                    events.push(LogEvent::RequestOpened(RequestOpened::new(
                        request_id,
                        Some(run_id.clone()),
                        RequestKind::Resend,
                        "Not sure a message reached the agent. Resend or drop it?".to_owned(),
                    )));
                }
                self.append_async(events).await;
                Ok(None)
            }
        }
    }

    /// Interrupt the running turn; if the engine cannot, stop its process so the old turn
    /// cannot keep running, and end the run.
    pub(super) async fn interrupt_or_fence(&mut self, turn_id: &str) {
        self.host
            .running_items_end(&self.id, &self.outlived_items());
        let ok = match &self.session {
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

    // ------------------------------------------------------------------ scheduling

    pub(super) fn arm_tick(&self) {
        if let Some(at) = self.not_before {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(at.into()).await;
                let _ = tx.send(Msg::Tick);
            });
        }
    }

    pub(super) fn is_fenced(&self) -> bool {
        self.fenced.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether the MCP caller's run may still write: for this thread, its running run, not
    /// stopping, same process generation, not fenced; for another thread, the published active
    /// run (which can end right after this read).
    pub(super) fn caller_live(&self, caller: &crate::core::commands::CallerRun) -> bool {
        let runtime = self.host.runtime_of(&caller.thread_id);
        if caller.thread_id == self.id {
            !self.is_fenced()
                && matches!(&self.phase, Phase::Running(run) if run.run_id == caller.run_id && !run.stopping)
                && runtime.is_some_and(|rt| {
                    rt.process_generation == caller.process_generation && rt.fenced.is_none()
                })
        } else {
            caller.published_live(runtime.as_ref())
        }
    }

    /// Re-probe this thread's provider instance in a task, at most once per
    /// [AUTH_REPROBE_EVERY]: a probe can start the provider's CLI, and an engine may repeat
    /// AuthRequired.
    pub(super) fn reprobe_provider(&mut self) {
        if self
            .auth_reprobed_at
            .is_some_and(|at| at.elapsed() < AUTH_REPROBE_EVERY)
        {
            return;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        self.auth_reprobed_at = Some(Instant::now());
        let instance = card.engine.provider_instance_id.to_string();
        let host = self.host.clone();
        let task = tokio::spawn(async move {
            let _ = host.inner.providers.refresh(&host, Some(&instance)).await;
        });
        self.host.track(&task);
    }

    /// Sign-ins left open by an engine session that no longer exists (a host restart, or a fenced
    /// write): the engine that asked is gone, so they close (both runless session sign-ins and
    /// preserved failed-turn sign-ins).
    pub(super) fn close_stale_session_signins(&self) {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let stale: Vec<RequestId> = fold
            .open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Signin)
            .map(|r| r.request_id.clone())
            .collect();
        let events = self.close_signins(&stale, "the engine that asked has stopped");
        if !events.is_empty() {
            self.append(events);
        }
    }

    /// Runless engine requests and queued continuations left by an engine session that no
    /// longer exists (a host restart): the engine that held them is gone. Requests close; the
    /// continuations are dropped, never sent as a fresh prompt.
    #[inline(never)]
    pub(super) fn close_stale_session_work(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.close_stale_session_work_inner())
    }

    pub(super) async fn close_stale_session_work_inner(&mut self) {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let stale: Vec<RequestId> = fold
            .open_requests
            .iter()
            .filter(|r| {
                r.run_id.is_none()
                    && r.item_id
                        .as_ref()
                        .is_some_and(|i| i.as_str().starts_with(SESSION_REQUEST_ITEM_PREFIX))
            })
            .map(|r| r.request_id.clone())
            .collect();
        let events = self.close_signins(&stale, "the engine that asked has stopped");
        if !events.is_empty() {
            self.append_async(events).await;
        }
        // System inputs still queued, or held behind a resend request (a continuation run cut
        // off between run.started and the engine's answer): a continuation among them must
        // never run, since a resend or a start would send it as a fresh prompt.
        let system: Vec<InputId> = fold
            .queued_inputs
            .iter()
            .chain(fold.held_inputs.iter().flat_map(|h| h.inputs.iter()))
            .filter(|q| q.source == InputSource::System)
            .map(|q| q.input_id.clone())
            .collect();
        if system.is_empty() {
            return;
        }
        // Queued inputs do not keep their clientRequestId: read it from the log once.
        let store = self.host.inner.store.clone();
        let id = self.id.clone();
        let read = tokio::task::spawn_blocking(move || store.read_after(&id, 0)).await;
        let Ok(Ok(lines)) = read else {
            // Unknown which system inputs are continuations: hold the queue so none runs as a
            // prompt; the person's next message releases it.
            tracing::error!(thread = %self.id, "could not read the log to find stale continuations: queue held");
            self.set_held(true);
            return;
        };
        let continuations: Vec<InputId> = lines
            .iter()
            .filter_map(|l| match &l.event {
                LogEvent::InputAccepted(a)
                    if a.client_request_id.starts_with(CONTINUATION_PREFIX)
                        && system.contains(&a.input_id) =>
                {
                    Some(a.input_id.clone())
                }
                _ => None,
            })
            .collect();
        for held in &fold.held_inputs {
            if !held.inputs.is_empty()
                && held
                    .inputs
                    .iter()
                    .all(|q| continuations.contains(&q.input_id))
            {
                self.drop_resend(&held.run_id, "an engine continuation is never resent");
            }
        }
        self.cancel_queued(&continuations);
    }

    /// Resolve an unknown run's resend request as dropped: its held inputs are discarded.
    pub(super) fn drop_resend(&self, run_id: &RunId, why: &str) {
        let request_id = crate::store::resend_request_id(run_id);
        if self.is_open(&request_id) {
            self.append(vec![LogEvent::RequestResolved(RequestResolved {
                request_id,
                outcome: RequestOutcome::Dropped,
                option_id: None,
                text: Some(why.to_owned()),
                answers: None,
            })]);
        }
    }

    /// Decline an in-turn engine request the host will not file. The engine's error text can
    /// name the key: not logged.
    pub(super) async fn decline_engine_request(&self, key: &str, why: &str) {
        tracing::debug!(thread = %self.id, why, "an engine request was declined");
        if let Some(s) = &self.session {
            let answer = RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            };
            if s.session.answer_request(key, answer).await.is_err() {
                tracing::warn!(thread = %self.id, "failed to decline an engine request");
            }
        }
    }

    /// Cancel the inputs among `ids` that are still queued (not carried by a run).
    pub(super) fn cancel_queued(&self, ids: &[InputId]) {
        if ids.is_empty() {
            return;
        }
        let pending = self.pending();
        let events: Vec<LogEvent> = ids
            .iter()
            .filter(|id| pending.iter().any(|q| &q.input_id == *id))
            .map(|id| {
                LogEvent::InputChanged(InputChanged {
                    input_id: id.clone(),
                    text: None,
                    mode: None,
                    cancelled: Some(true),
                    position: None,
                    starts_run: None,
                })
            })
            .collect();
        if !events.is_empty() {
            self.append(events);
        }
    }

    /// Cancels this thread's queued pull request watch wakes (all of them, or the named ones) and
    /// the named scheduled task firings (`schedule.delete` purges a deleted task's wakes).
    pub(super) fn cancel_watch_wakes(&self, wake_ids: Option<&[String]>) -> Result<(), Refusal> {
        if wake_ids.is_some_and(|ids| ids.is_empty()) {
            return Ok(());
        }
        let lines = self
            .host
            .store()
            .read_after(&self.id, 0)
            .map_err(|_| Refusal::new(Reason::Internal, "could not read pull request wakes"))?;
        let pending = self.pending();
        let events: Vec<_> = lines
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::InputAccepted(input)
                    if (input.client_request_id.starts_with("pr-watch:")
                        || (wake_ids.is_some()
                            && input.from == InputSource::System
                            && crate::scheduled_tasks::is_scheduled_wake_id(
                                &input.client_request_id,
                            )))
                        && wake_ids.is_none_or(|ids| ids.contains(&input.client_request_id))
                        && pending.iter().any(|q| q.input_id == input.input_id) =>
                {
                    Some(LogEvent::InputChanged(InputChanged {
                        input_id: input.input_id,
                        text: None,
                        mode: None,
                        cancelled: Some(true),
                        position: None,
                        starts_run: None,
                    }))
                }
                _ => None,
            })
            .collect();
        if !events.is_empty() {
            self.write_durable(events)?;
        }
        Ok(())
    }

    /// Cancels those of `inputs` that still wait.
    pub(super) fn withdraw(&self, inputs: &[InputId]) -> Result<(), Refusal> {
        let events: Vec<_> = (self.pending().into_iter())
            .filter(|q| inputs.contains(&q.input_id))
            .map(|q| {
                LogEvent::InputChanged(InputChanged {
                    input_id: q.input_id,
                    text: None,
                    mode: None,
                    cancelled: Some(true),
                    position: None,
                    starts_run: None,
                })
            })
            .collect();
        if !events.is_empty() {
            self.write_durable(events)?;
        }
        Ok(())
    }

    pub(super) fn superseded_message_questions(&self) -> Vec<LogEvent> {
        let open = self
            .host
            .inner
            .store
            .fold(&self.id)
            .map(|fold| fold.open_requests)
            .unwrap_or_default();
        crate::core::restart_recovery_helpers::supersede_message_questions(&open)
    }

    /// `SessionRequestOpened`: a request the engine raised outside any GOAT turn, filed with no
    /// run. It counts in openAsks and the inbox like any open request, and is answered through
    /// the session. One request per key; each key is settled at most once per session.
    pub(super) async fn on_session_request(
        &mut self,
        key: String,
        named_item: Option<goat2_contracts::ItemId>,
        kind: RequestKind,
        summary: String,
        item: Option<Box<goat2_contracts::TurnItem>>,
    ) {
        if self.settled_session_keys.contains(&key)
            || self.session_requests.iter().any(|(k, _)| *k == key)
        {
            tracing::debug!(thread = %self.id, "a runless request for a key already seen: ignored");
            return;
        }
        let request_id = RequestId::new(new_id("req"));
        let cardless = item.is_none() && named_item.is_none();
        // The synthetic item id marks the request as a runless engine request across a restart.
        let item_id =
            goat2_contracts::ItemId::new(format!("{SESSION_REQUEST_ITEM_PREFIX}{request_id}"));
        // A runless request carries its waiting card (approval, question with its choices)
        // inline: there is no run for an item.completed.
        let item = item.map(|mut item| {
            item.thread_id = self.id.clone();
            item.run_id = None;
            if kind == RequestKind::Approval {
                redact_approval_item(&self.host, &mut item);
            }
            item
        });
        let restart_questions = crate::core::restart_recovery_helpers::restart_questions(
            item.as_ref().map(Box::as_ref),
        );
        let summary = if kind == RequestKind::Approval {
            self.host.inner.secrets.approval_values().redact(&summary)
        } else {
            summary
        };
        let mut opened = RequestOpened {
            restart_questions,
            item_id: Some(item_id),
            item,
            ..RequestOpened::new(
                request_id.clone(),
                None,
                kind,
                goat2_contracts::text::clamp_chars(
                    &summary,
                    goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
                ),
            )
        };
        // The store refuses a request.opened over the line limit, and a refused write fences
        // the thread: a card that large is left out and the summary alone is filed.
        let too_large = |o: &RequestOpened| {
            serde_json::to_vec(&LogEvent::RequestOpened(o.clone())).map_or(true, |b| {
                b.len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES
            })
        };
        if opened.item.is_some() && too_large(&opened) {
            tracing::warn!(thread = %self.id, "a runless request card is too large to store: filed with its summary only");
            opened.item = None;
        }
        let mut events = if opened.kind == RequestKind::Question {
            self.superseded_message_questions()
        } else {
            Vec::new()
        };
        events.push(LogEvent::RequestOpened(opened));
        let recorded = self.append_async(events).await;
        if recorded.is_none() {
            // Nobody can see or answer an unrecorded request: decline it now so the engine does
            // not wait forever. The engine's error text can name the key: not logged.
            self.settled_session_keys.insert(key.clone());
            if let Some(s) = &self.session {
                let answer = RequestAnswer {
                    outcome: RequestOutcome::Decline,
                    text: None,
                    answers: None,
                };
                if s.session.answer_request(&key, answer).await.is_err() {
                    tracing::warn!(thread = %self.id, "failed to decline an unrecorded runless request");
                }
            }
            return;
        }
        if cardless {
            self.cardless_session_requests.insert(request_id.clone());
        }
        self.session_requests.push((key, request_id));
    }

    /// `ContinuationRequested`: recorded like a child wake, as a quiet system input that runs
    /// through the normal queue and starts with start_continuation. A later offer replaces a
    /// pending one (cancelled while still queued).
    pub(super) async fn on_continuation(
        &mut self,
        key: String,
        text: String,
        mut trigger: Option<Box<goat2_contracts::ContinuationTrigger>>,
    ) {
        if let Some(trigger) = &mut trigger {
            trigger.clean(|text| self.host.clean_live_text(text));
        }
        let replaced: Vec<InputId> = self.continuations.drain(..).map(|(id, _)| id).collect();
        self.cancel_queued(&replaced);
        match self
            .accept_with(
                NewInput {
                    mode: Some(InputMode::Followup),
                    trigger,
                    ..NewInput::system(text, format!("{CONTINUATION_PREFIX}{key}"))
                },
                Vec::new(),
                true,
            )
            .await
        {
            Ok(ack) => self.continuations.push((ack.input_id, key)),
            Err(refusal) => {
                tracing::warn!(thread = %self.id, code = ?refusal.code, "an engine continuation was not recorded");
            }
        }
    }
}
