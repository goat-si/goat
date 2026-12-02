use std::time::Instant;

use goat2_contracts::{
    AssistantMessagePhase, DeliveredAs, DeliveryOutcome, InputDelivered, InputId, InputMode,
    InputSource, ItemCompleted, LogEvent, RequestId, RequestKind, RequestOpened, RequestOutcome,
    RequestResolved, RunOutcome, TurnItemBody,
};

use super::Actor;
use super::msg::NewInput;
use super::phase::{
    ActorPhase, CONTINUATION_PREFIX, LiveSubagent, SESSION_REQUEST_ITEM_PREFIX, SIGNIN_SUMMARY,
    TURN_RUNS_KEPT, is_terminal,
};
use super::redact::redact_approval_item;
use crate::engine::{EngineEvent, RequestAnswer, TurnOutcome};
use crate::util::new_id;

impl Actor {
    /// `SessionRequestOpened`: a request the engine raised outside any GOAT turn, filed with no
    /// run. It counts in openAsks and the inbox like any open request, and is answered through
    /// the session. One request per key; each key is settled at most once per session.
    pub(super) async fn on_session_request(
        &mut self,
        key: String,
        kind: RequestKind,
        summary: String,
        item: Option<Box<goat2_contracts::TurnItem>>,
    ) {
        if self.session.settled_session_keys.contains(&key)
            || self.session.session_requests.iter().any(|(k, _)| *k == key)
        {
            tracing::debug!(thread = %self.id, "a runless request for a key already seen: ignored");
            return;
        }
        let request_id = RequestId::new(new_id("req"));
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
        let summary = if kind == RequestKind::Approval {
            self.host.inner.approval_values.redact(&summary)
        } else {
            summary
        };
        let mut opened = RequestOpened {
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            run_id: None,
            item_id: Some(item_id),
            kind,
            summary: goat2_contracts::text::clamp_chars(
                &summary,
                goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
            ),
            context: None,
            options: None,
            recommended: None,
            item,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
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
        let recorded = self.append(vec![LogEvent::RequestOpened(opened)]);
        if recorded.is_none() {
            // Nobody can see or answer an unrecorded request: decline it now so the engine does
            // not wait forever. The engine's error text can name the key: not logged.
            self.session.settled_session_keys.insert(key.clone());
            if let Some(s) = &self.session.live {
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
        self.session.session_requests.push((key, request_id));
    }

    /// `ContinuationRequested`: recorded like a child wake, as a quiet system input that runs
    /// through the normal queue and starts with start_continuation. A later offer replaces a
    /// pending one (cancelled while still queued).
    pub(super) async fn on_continuation(&mut self, key: String, text: String) {
        let replaced: Vec<InputId> = self
            .queue
            .continuations
            .drain(..)
            .map(|(id, _)| id)
            .collect();
        self.cancel_queued(&replaced);
        match self
            .accept_with(
                NewInput {
                    caller_run: None,
                    from: InputSource::System,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text,
                    attachments: Vec::new(),
                    mode: Some(InputMode::Followup),
                    client_request_id: format!("{CONTINUATION_PREFIX}{key}"),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                },
                Vec::new(),
                true,
            )
            .await
        {
            Ok(ack) => self.queue.continuations.push((ack.input_id, key)),
            Err(refusal) => {
                tracing::warn!(thread = %self.id, code = ?refusal.code, "an engine continuation was not recorded");
            }
        }
    }

    // ------------------------------------------------------------------ engine events

    pub(super) async fn on_engine(&mut self, event: EngineEvent) {
        match event {
            EngineEvent::TextDelta {
                turn_id,
                item_id,
                text,
            } => {
                // Live text only for the running turn; a late item arrives whole.
                if self.phase.matches_turn(&turn_id) {
                    self.host.stream_text(
                        &self.id,
                        &item_id,
                        goat2_contracts::ContentStreamKind::AssistantText,
                        &text,
                    );
                }
            }
            EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            } => {
                if self.phase.matches_turn(&turn_id) {
                    self.host
                        .stream_text(&self.id, &item_id, stream_kind, &text);
                }
            }
            EngineEvent::ItemStarted { turn_id, mut item } => {
                if let Some(run) = self.phase.active_run()
                    && run.turn_id.as_deref() == Some(turn_id.as_str())
                {
                    item.run_id = Some(run.run_id.clone());
                    item.thread_id = self.id.clone();
                    item.redact_screen_tool();
                    redact_approval_item(&self.host, &mut item);
                    self.host.item_started(&self.id, item);
                }
            }
            EngineEvent::ItemCompleted {
                turn_id,
                item,
                locator,
            } => {
                // A subagent's finished item ends its hold on its turn and on the engine, also
                // when the item itself cannot be filed.
                if let TurnItemBody::Subagent { subagent_id, .. } = &item.body
                    && is_terminal(item.status.clone())
                    && self.session.live_subagents.remove(subagent_id).is_some()
                    && self.phase.is_idle()
                    // The others (if any) only wait for their items: the idle check runs again.
                    && self
                        .session
                        .live_subagents
                        .values()
                        .all(|s| s.ended.is_some())
                {
                    self.arm_idle();
                }
                if self.session.cut_items.contains_key(&item.id) {
                    tracing::debug!(thread = %self.id, item = %item.id, "late item already stored as cut off: dropped");
                    return;
                }
                // The run of the item's turn: the active run, or the earlier run of this session
                // a late item (a background subagent finishing after its turn) belongs to. It is
                // appended after that run's run.finished; the run is not reopened.
                let active = self.phase.matches_turn(&turn_id);
                let run_id = if active {
                    self.active_run_id()
                } else {
                    self.session
                        .turn_runs
                        .iter()
                        .rev()
                        .find(|(t, _)| *t == turn_id)
                        .map(|(_, r)| r.clone())
                };
                let Some(run_id) = run_id else {
                    tracing::warn!(thread = %self.id, "item for a turn this session did not start: dropped");
                    return;
                };
                let mut item = *item;
                item.run_id = Some(run_id.clone());
                item.thread_id = self.id.clone();
                item.redact_screen_tool();
                redact_approval_item(&self.host, &mut item);
                let item_id = item.id.clone();
                // An html.render row whose engine lost the page (Antigravity's summary results)
                // gets it back from the host's own record of this run (html_render/recover.rs).
                self.host
                    .inner
                    .html_renders
                    .recover(&self.id, &run_id, &mut item);
                if active
                    && let TurnItemBody::AssistantMessage { phase, text, .. } = &item.body
                    && !matches!(phase, Some(AssistantMessagePhase::Commentary))
                {
                    let text = text.clone();
                    self.host
                        .runtime_update(&self.id, |rt| rt.last_answer = text);
                }
                // The stream leaves the live set before its item.completed is appended: a
                // subscriber never sends its text after that line (core/mod.rs StreamingText).
                self.host.stream_done(&self.id, &item_id);
                self.append(vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id,
                    item,
                    engine_locator: locator,
                    blob: None,
                }))]);
            }
            EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id,
                kind,
                summary,
                item,
            } => {
                let summary = if kind == RequestKind::Approval {
                    self.host.inner.approval_values.redact(&summary)
                } else {
                    summary
                };
                let mut item = item;
                if kind == RequestKind::Approval
                    && let Some(item) = &mut item
                {
                    redact_approval_item(&self.host, item);
                }
                // An in-turn request belongs to the turn it names. One for a turn that is not
                // running (late, or none runs) is declined so the engine does not wait on a
                // request nobody can see; runless requests come as SessionRequestOpened.
                let Some(run) = self.phase.active_run_mut() else {
                    self.decline_engine_request(&key, "no turn is running")
                        .await;
                    return;
                };
                if run.turn_id.as_deref() != Some(turn_id.as_str()) {
                    self.decline_engine_request(
                        &key,
                        "the request names a turn that is not running",
                    )
                    .await;
                    return;
                }
                let request_id = RequestId::new(new_id("req"));
                run.engine_requests.push((key, request_id.clone()));
                let run_id = run.run_id.clone();
                let item_id = item
                    .as_ref()
                    .map(|i| i.id.clone())
                    .or(item_id)
                    .unwrap_or_else(|| goat2_contracts::ItemId::new(new_id("engine-request")));
                // The waiting item (approval_request / user_input_request) goes into the timeline
                // first, so the UI renders the choices; the request points at it.
                let mut events = Vec::new();
                if let Some(item) = item {
                    let mut item = *item;
                    item.run_id = Some(run_id.clone());
                    item.thread_id = self.id.clone();
                    events.push(LogEvent::ItemCompleted(Box::new(ItemCompleted {
                        run_id: run_id.clone(),
                        item,
                        engine_locator: None,
                        blob: None,
                    })));
                }
                let opened = RequestOpened {
                    computer_use_app: None,
                    opened_at: None,
                    request_id,
                    run_id: Some(run_id),
                    item_id: Some(item_id),
                    kind,
                    summary: goat2_contracts::text::clamp_chars(
                        &summary,
                        goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
                    ),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: None,
                    expires_at: None,
                    secret: None,
                    handoff: None,
                    code_cell_approval: None,
                };
                events.push(LogEvent::RequestOpened(opened.clone()));
                self.append(events);
                // A worker's question goes to the thread that started it first (O-1).
                if self.parent.is_some() {
                    tokio::spawn(crate::bot::routing::opened(
                        self.host.clone(),
                        self.id.clone(),
                        opened,
                    ));
                }
            }
            EngineEvent::RequestClosed { key } => {
                let mut request = self.phase.active_run_mut().and_then(|run| {
                    let found = run.engine_requests.iter().position(|(k, _)| *k == key);
                    found.map(|i| run.engine_requests.remove(i).1)
                });
                // A runless request of this session the engine closed itself.
                if request.is_none()
                    && let Some(index) = self
                        .session
                        .session_requests
                        .iter()
                        .position(|(k, _)| *k == key)
                {
                    let (_, request_id) = self.session.session_requests.remove(index);
                    self.session.settled_session_keys.insert(key.clone());
                    request = Some(request_id);
                }
                // The engine closed a keyed sign-in itself (e.g. an interrupt cancelled the
                // agent's request): close the person's sign-in too, and treat the key as
                // answered so nothing answers it later.
                if request.is_none()
                    && let Some(index) =
                        self.session.signin_keys.iter().position(|(_, k)| *k == key)
                {
                    let (request_id, _) = self.session.signin_keys.remove(index);
                    self.session.undeclined_signin_keys.retain(|k| *k != key);
                    self.session.settled_signin_keys.insert(key.clone());
                    self.host.forget_signin_link(&request_id);
                    request = Some(request_id);
                } else if request.is_none() && self.session.undeclined_signin_keys.contains(&key) {
                    // A replaced key whose decline failed: the engine closed it, so no retry.
                    self.session.undeclined_signin_keys.retain(|k| *k != key);
                    self.session.settled_signin_keys.insert(key.clone());
                }
                // If this write fails, the request stays listed under its run or session and is
                // closed when that ends; its key is already settled, so nothing answers the
                // engine for it, and a person resolving it first reaches no engine either.
                if let Some(request_id) = request
                    && self.is_open(&request_id)
                {
                    self.append(vec![LogEvent::RequestResolved(RequestResolved {
                        request_id,
                        outcome: RequestOutcome::Cancel,
                        option_id: None,
                        text: Some("closed by the engine".to_owned()),
                        answers: None,
                    })]);
                }
            }
            EngineEvent::TurnFinished { turn_id, outcome } => {
                if self.phase.matches_turn(&turn_id) {
                    // A turn that finishes before it ever ran (no TurnStarted) refuses calls
                    // still waiting for it.
                    if let Some(run_id) = self.active_run_id() {
                        self.host.refuse_start_gate(&self.id, &run_id);
                    }
                    let (outcome, reason) = match outcome {
                        TurnOutcome::Done => (RunOutcome::Completed, None),
                        TurnOutcome::Failed { reason } => (RunOutcome::Failed, Some(reason)),
                        TurnOutcome::Interrupted => (RunOutcome::Interrupted, None),
                    };
                    self.finish_run(outcome, reason).await;
                }
            }
            // Bound by the event-forwarding task as soon as it arrives (it can precede the
            // start_turn answer, while this actor still awaits it); see Host::bind_start_gate.
            EngineEvent::TurnStarted { .. } => {}
            EngineEvent::TokenUsage { turn_id, usage } => {
                if let Some(run) = self.phase.active_run_mut()
                    && turn_id
                        .as_ref()
                        .is_none_or(|id| run.turn_id.as_deref() == Some(id.as_str()))
                {
                    run.usage = Some(Box::new(usage.clone()));
                    self.host.usage_update(&self.id, usage);
                }
            }
            // Session-level: kept whether or not a run is going (never gated by TurnStarted).
            EngineEvent::ProviderUsage { usage } => {
                let Some((epoch, pgen)) =
                    self.session.live.as_ref().map(|s| (s.usage_epoch, s.pgen))
                else {
                    return;
                };
                let instance = self
                    .host
                    .inner
                    .store
                    .card(&self.id)
                    .map(|card| card.engine.provider_instance_id);
                self.host.inner.providers.record_usage(
                    &self.host,
                    instance.as_ref(),
                    epoch,
                    crate::providers::UsageProducer::new(self.id.clone(), pgen),
                    usage,
                );
            }
            EngineEvent::AuthRequired {
                key,
                turn_id,
                url,
                message,
            } => self.on_auth_required(turn_id, key, url, message).await,
            EngineEvent::SubagentUpdate {
                turn_id,
                subagent_id,
                status,
                ..
            } => {
                // Progress of an unfinished native subagent: not stored (PRD storage.md: no
                // progress updates in the log). The finished subagent arrives as an item. There
                // is no live wire frame for it yet (docs/structure/30_wire.md). A running one keeps
                // the engine from being idle-stopped.
                tracing::debug!(thread = %self.id, %subagent_id, "subagent progress (not stored)");
                let running = self.phase.screen_turn_id().map(str::to_owned);
                if is_terminal(status) {
                    // Ended, but its finished item comes separately: keep its origin and the
                    // idle protection until that item is recorded, or until the grace runs out.
                    // A subagent first heard of at its end gets the same hold.
                    let live = self
                        .session
                        .live_subagents
                        .entry(subagent_id)
                        .or_insert_with(|| LiveSubagent {
                            origin: turn_id.or(running),
                            ended: None,
                        });
                    live.ended.get_or_insert_with(Instant::now);
                    if self.phase.is_idle()
                        && self
                            .session
                            .live_subagents
                            .values()
                            .all(|s| s.ended.is_some())
                    {
                        self.arm_idle();
                    }
                } else {
                    // The subagent's origin turn: the one an update names; for a first update
                    // without one, the turn running now (drivers report a subagent during the
                    // turn that started it); with no turn running it stays unknown, which
                    // stops all eviction while it lives. A later named turn replaces it.
                    match self.session.live_subagents.entry(subagent_id) {
                        std::collections::hash_map::Entry::Occupied(mut known) => {
                            let known = known.get_mut();
                            known.ended = None;
                            if turn_id.is_some() {
                                known.origin = turn_id;
                            }
                        }
                        std::collections::hash_map::Entry::Vacant(new) => {
                            new.insert(LiveSubagent {
                                origin: turn_id.or(running),
                                ended: None,
                            });
                        }
                    }
                }
            }
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status,
            } => match status {
                crate::engine::SteerStatus::Completed => {
                    // The engine read these steers: a later cancel for them is not honoured.
                    if let Some(run) = self.phase.active_run_mut()
                        && run.turn_id.as_deref() == Some(turn_id.as_str())
                    {
                        let read: Vec<InputId> = input_ids
                            .iter()
                            .filter(|i| run.steered.contains(i))
                            .cloned()
                            .collect();
                        run.steers.read.extend(read);
                        run.steered.retain(|s| !input_ids.contains(s));
                    }
                }
                crate::engine::SteerStatus::Cancelled { reason } => {
                    self.requeue_cancelled_steer(&turn_id, input_ids, &reason);
                }
            },
            // Engine work outside a GOAT-started turn (Muse, Pi, OpenCode background turns).
            EngineEvent::SessionRequestOpened {
                key,
                kind,
                summary,
                item,
                ..
            } => {
                self.on_session_request(key, kind, summary, item).await;
            }
            EngineEvent::ContinuationRequested { key, text } => {
                self.on_continuation(key, text).await;
            }
            EngineEvent::ContinuationWithdrawn { key } => {
                let withdrawn: Vec<InputId> = self
                    .queue
                    .continuations
                    .iter()
                    .filter(|(_, k)| *k == key)
                    .map(|(id, _)| id.clone())
                    .collect();
                self.queue.continuations.retain(|(_, k)| *k != key);
                // Still queued: cancelled. Once its run started this changes nothing.
                self.cancel_queued(&withdrawn);
            }
            EngineEvent::Exited { reason } => {
                self.drop_session();
                if matches!(
                    self.phase,
                    ActorPhase::StartingTurn(_) | ActorPhase::Running(_) | ActorPhase::Stopping(_)
                ) {
                    self.finish_run(RunOutcome::Failed, Some(format!("engine exited: {reason}")))
                        .await;
                }
            }
            EngineEvent::NativeCodeModeDetected {
                has_native_code_mode,
                source,
            } => {
                self.host.inner.code_mode_probes.record_engine_probe(
                    &self.id,
                    self.session.pgen,
                    has_native_code_mode,
                    source,
                );
            }
        }
    }

    /// Make room in `session.turn_runs` before a new turn is recorded: below [TURN_RUNS_KEPT],
    /// dropping the oldest turns without a live subagent. Turns with live subagents stay even
    /// past the cap. While a live subagent's origin is unknown nothing is dropped, since any
    /// turn could be its origin; the record shrinks back once it ends.
    pub(super) fn forget_settled_turn(&mut self) {
        self.prune_ended_subagents();
        if self
            .session
            .live_subagents
            .values()
            .any(|s| s.origin.is_none())
        {
            return;
        }
        while self.session.turn_runs.len() >= TURN_RUNS_KEPT {
            let live_subagents = &self.session.live_subagents;
            let Some(pos) = self.session.turn_runs.iter().position(|(t, _)| {
                !live_subagents
                    .values()
                    .any(|s| s.origin.as_deref() == Some(t))
            }) else {
                return;
            };
            self.session.turn_runs.remove(pos);
            let turns = &self.session.turn_runs;
            self.session
                .cut_items
                .retain(|_, turn| turns.iter().any(|(t, _)| t == turn));
        }
    }

    /// Forget subagents that reported their end longer than the grace ago and whose item never
    /// came (a driver that sends none): they no longer hold a turn or the engine.
    pub(super) fn prune_ended_subagents(&mut self) {
        let grace = self.host.inner.opts.subagent_item_grace;
        let now = Instant::now();
        self.session
            .live_subagents
            .retain(|_, s| s.ended.is_none_or(|t| now.duration_since(t) < grace));
    }

    /// An accepted steer the engine later cancelled (owner 2026-11-29, a deliberate difference
    /// from v1, which marks it cancelled): its inputs go back to the queue as followups with the
    /// same input ids, like [SteerResult::Declined]. The log gets a second `input.delivered`
    /// (steer, declined) per input; the fold puts the input back. No new message is written.
    pub(super) fn requeue_cancelled_steer(
        &mut self,
        turn_id: &str,
        input_ids: Vec<InputId>,
        reason: &str,
    ) {
        // Drivers report a turn's steers before its TurnFinished (engine-api contract); one
        // after it would be refused by the store once the next run started, so it is ignored.
        let Some(run) = self.phase.active_run_mut() else {
            tracing::warn!(thread = %self.id, "steer settled after its turn ended: ignored");
            return;
        };
        if run.turn_id.as_deref() != Some(turn_id) {
            tracing::warn!(thread = %self.id, "steer settled after its turn ended: ignored");
            return;
        }
        let run_id = run.run_id.clone();
        // Only inputs this turn accepted as steers, each once.
        let mut requeue = Vec::new();
        for id in input_ids {
            match run.steered.iter().position(|s| *s == id) {
                Some(pos) => requeue.push(run.steered.remove(pos)),
                None => {
                    tracing::warn!(thread = %self.id, input = %id, "cancelled steer for an input this turn did not accept as a steer: skipped")
                }
            }
        }
        let events: Vec<LogEvent> = requeue
            .iter()
            .cloned()
            .map(|input_id| {
                LogEvent::InputDelivered(InputDelivered {
                    input_id,
                    run_id: run_id.clone(),
                    delivered_as: DeliveredAs::Steer,
                    outcome: DeliveryOutcome::Declined,
                })
            })
            .collect();
        if events.is_empty() {
            return;
        }
        tracing::info!(thread = %self.id, reason, "steer cancelled by the engine: requeued as followup");
        if self.append(events).is_none() {
            // Not recorded: the inputs stay accepted steers of this run, so a later cancel for
            // them can still requeue them.
            if let Some(run) = self.phase.active_run_mut() {
                run.steered.extend(requeue);
            }
            return;
        }
        // Queued again for the next run: their guards go on there.
        crate::bot::inputs_unbound(&self.host, &run_id, &requeue);
        self.sync_runtime();
        self.maybe_start();
    }

    /// The engine needs the person to sign in: a `signin` request, answered by the person. A
    /// sign-in naming a turn belongs to that run and only while it runs; one naming a turn that
    /// is no longer running is dropped (the next turn asks again). One without a turn belongs to
    /// the engine session. Each scope keeps at most one open sign-in; a repeat refreshes its link.
    pub(super) async fn on_auth_required(
        &mut self,
        turn_id: Option<String>,
        key: Option<String>,
        url: Option<String>,
        message: String,
    ) {
        // Each engine key is answered at most once per session (keys are unique per engine
        // request): a later event naming a settled key is ignored, with no request and no answer.
        if let Some(key) = &key
            && self.session.settled_signin_keys.contains(key)
        {
            tracing::debug!(thread = %self.id, "sign-in for a key already answered: ignored");
            return;
        }
        // The engine says this provider's credentials do not work (e.g. Codex rejected a saved
        // key): its provider row is checked again now, not at the next manual refresh.
        self.reprobe_provider();
        let run_id = match (&turn_id, self.phase.active_run()) {
            (Some(turn), Some(run)) if run.turn_id.as_deref() == Some(turn.as_str()) => {
                Some(Some(run.run_id.clone()))
            }
            (Some(_), _) => None,
            (None, _) => Some(None),
        };
        let Some(run_id) = run_id else {
            tracing::debug!(thread = %self.id, "sign-in for a turn that is not running: dropped");
            // The engine still waits for an answer to a keyed request: decline it.
            if let Some(key) = key {
                self.decline_signin_key(&key, "the sign-in named a turn that is not running")
                    .await;
            }
            return;
        };
        // One engine key has at most one sign-in request: a key an open sign-in already holds
        // refreshes that request, so every answer, decline and close stays one-to-one.
        if let Some(key) = &key
            && let Some(existing) = self
                .session
                .signin_keys
                .iter()
                .find(|(id, held)| held == key && self.is_open(id))
                .map(|(id, _)| id.clone())
        {
            match url.filter(|u| !u.trim().is_empty()) {
                Some(url) => self.host.set_signin_link(crate::core::SigninLink {
                    thread_id: self.id.clone(),
                    request_id: existing,
                    url,
                    message,
                }),
                None => self.host.forget_signin_link(&existing),
            }
            return;
        }
        let scope: &[RequestId] = match (&run_id, self.phase.active_run()) {
            (Some(_), Some(run)) => &run.signins,
            _ => &self.session.session_signins,
        };
        let open = scope.iter().find(|id| self.is_open(id)).cloned();
        let request_id = match open {
            Some(request_id) => request_id,
            None => {
                // Close any preserved sign-in from an earlier failed turn when a newer sign-in
                // request replaces it so the thread never accumulates duplicate sign-in prompts.
                let replaced = std::mem::take(&mut self.session.preserved_signins);
                for old_id in &replaced {
                    if let Some(index) = self
                        .session
                        .signin_keys
                        .iter()
                        .position(|(id, _)| id == old_id)
                    {
                        let (_, old_key) = self.session.signin_keys.remove(index);
                        if self.is_open(old_id) {
                            self.decline_signin_key(
                                &old_key,
                                "a newer sign-in request replaced it",
                            )
                            .await;
                        }
                    }
                }
                let mut open_events =
                    self.close_signins(&replaced, "a newer sign-in request replaced it");
                let request_id = RequestId::new(new_id("req"));
                open_events.push(LogEvent::RequestOpened(RequestOpened {
                    computer_use_app: None,
                    opened_at: None,
                    request_id: request_id.clone(),
                    run_id: run_id.clone(),
                    item_id: Some(goat2_contracts::ItemId::new(format!("signin:{request_id}"))),
                    kind: RequestKind::Signin,
                    summary: SIGNIN_SUMMARY.to_owned(),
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
                let recorded = self.append(open_events);
                if recorded.is_none() {
                    // Nobody can see or answer an unrecorded request: decline the engine's
                    // request now instead of holding its key.
                    if let Some(key) = &key {
                        self.decline_signin_key(key, "the sign-in request could not be recorded")
                            .await;
                    }
                    return;
                }
                match (&run_id, self.phase.active_run_mut()) {
                    (Some(_), Some(run)) => run.signins.push(request_id.clone()),
                    _ => self.session.session_signins.push(request_id.clone()),
                }
                request_id
            }
        };
        if let Some(key) = key {
            // A repeat with a new key replaces the earlier engine request: decline that one so it
            // does not wait forever.
            if let Some(index) = self
                .session
                .signin_keys
                .iter()
                .position(|(id, _)| id == &request_id)
            {
                let (_, old) = self.session.signin_keys.remove(index);
                if old != key {
                    self.decline_signin_key(&old, "a newer sign-in request replaced it")
                        .await;
                }
            }
            // A key that is live again is no longer waiting for a retried decline.
            self.session.undeclined_signin_keys.retain(|k| k != &key);
            self.session.signin_keys.push((request_id.clone(), key));
        }
        match url.filter(|u| !u.trim().is_empty()) {
            Some(url) => self.host.set_signin_link(crate::core::SigninLink {
                thread_id: self.id.clone(),
                request_id,
                url,
                message,
            }),
            None => self.host.forget_signin_link(&request_id),
        }
    }
}
