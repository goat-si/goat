use goat2_contracts::{
    InputChanged, InputId, InputMode, InputSource, LogEvent, QueuedInput, RequestId, RequestKind,
    RequestOutcome, RequestResolved, RunId,
};

use super::Actor;
use super::msg::{NewInput, QueueEdit, Refusal, Resolution};
use super::phase::fenced_refusal;
use crate::api::Reason;
use crate::engine::RequestAnswer;

impl Actor {
    /// Resolve an unknown run's resend request as dropped: its held inputs are discarded.
    pub(super) fn drop_resend(&mut self, run_id: &RunId, why: &str) {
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
        if let Some(s) = &self.session.live {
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

    pub(super) fn is_open(&self, request_id: &RequestId) -> bool {
        self.host
            .inner
            .store
            .fold(&self.id)
            .is_some_and(|f| f.open_requests.iter().any(|r| &r.request_id == request_id))
    }

    /// Close the still open sign-ins among `ids` with `why`; their links are dropped.
    pub(super) fn close_signins(&self, ids: &[RequestId], why: &str) -> Vec<LogEvent> {
        let mut events = Vec::new();
        for request_id in ids {
            self.host.forget_signin_link(request_id);
            if self.is_open(request_id) {
                events.push(LogEvent::RequestResolved(RequestResolved {
                    request_id: request_id.clone(),
                    outcome: RequestOutcome::Cancel,
                    option_id: None,
                    text: Some(why.to_owned()),
                    answers: None,
                }));
            }
        }
        events
    }

    pub(super) async fn resolve(&mut self, r: Resolution) -> Result<(), Refusal> {
        let fold = self
            .host
            .inner
            .store
            .fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let request = fold
            .open_requests
            .iter()
            .find(|q| q.request_id == r.request_id)
            .cloned()
            .ok_or_else(|| Refusal::new(Reason::RequestNotFound, "request is not open"))?;
        // An agent's own ask past its expiresAt takes no answer (v1 DecisionInbox answers only
        // "expires_at > now"): it closes as expired now, then the answer is refused.
        if r.outcome != RequestOutcome::Expired
            && crate::bot::asks::is_agent_ask(&request)
            && crate::bot::asks::expired(&request)
        {
            let expire = Resolution {
                request_id: r.request_id.clone(),
                outcome: RequestOutcome::Expired,
                option_id: None,
                text: None,
                answers: None,
                answered_by: None,
            };
            Box::pin(self.resolve(expire)).await?;
            return Err(Refusal::new(
                Reason::NotAllowed,
                "this ask expired before it was answered",
            ));
        }
        // An agent's own ask closes `expired` only once its expiresAt passed (the host's
        // expiry timer, v1 DecisionInbox.expire); nobody answers it that way early.
        let expiring = r.outcome == RequestOutcome::Expired
            && crate::bot::asks::is_agent_ask(&request)
            && crate::bot::asks::expired(&request);
        let allowed = expiring
            || match &request.kind {
                RequestKind::Resend => {
                    matches!(r.outcome, RequestOutcome::Resend | RequestOutcome::Dropped)
                }
                RequestKind::Decision => {
                    matches!(r.outcome, RequestOutcome::Decided | RequestOutcome::Cancel)
                }
                RequestKind::Approval => matches!(
                    r.outcome,
                    RequestOutcome::Accept
                        | RequestOutcome::AcceptForSession
                        | RequestOutcome::Decline
                        | RequestOutcome::Cancel
                ),
                RequestKind::Signin => matches!(
                    r.outcome,
                    RequestOutcome::Accept
                        | RequestOutcome::AcceptForSession
                        | RequestOutcome::AcceptAlways
                        | RequestOutcome::Answered
                        | RequestOutcome::Cancel
                        | RequestOutcome::Decline
                ),
                RequestKind::Unknown(_) => matches!(r.outcome, RequestOutcome::Cancel),
                // A person hands the screen back (accept) or dismisses the ask (cancel); a Stop, the
                // deadline and the asking turn ending are the host's own closes (lane P3-V stage 0).
                RequestKind::Handoff => {
                    matches!(r.outcome, RequestOutcome::Accept | RequestOutcome::Cancel)
                }
                // A secret is answered through answer_secret_request, and a usage limit is closed by
                // the host when it clears (step 3h-2); resolve_request takes neither.
                RequestKind::Secret | RequestKind::UsageLimit => false,
                RequestKind::Question => {
                    matches!(
                        r.outcome,
                        RequestOutcome::Answered | RequestOutcome::Cancel | RequestOutcome::Decline
                    )
                }
            };
        if !allowed {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                format!(
                    "outcome {:?} does not fit a {:?} request",
                    r.outcome, request.kind
                ),
            ));
        }
        let chosen =
            if request.kind == RequestKind::Decision && r.outcome == RequestOutcome::Decided {
                let options = request.options.clone().unwrap_or_default();
                let id = r.option_id.clone().unwrap_or_default();
                Some(options.into_iter().find(|o| o.id == id).ok_or_else(|| {
                    Refusal::new(Reason::InvalidRequest, "optionId is not one of the options")
                })?)
            } else {
                None
            };
        if request.kind == RequestKind::Signin
            && let Some(index) = self
                .session
                .signin_keys
                .iter()
                .position(|(id, _)| id == &r.request_id)
        {
            let key = self.session.signin_keys[index].1.clone();
            let session = self
                .session
                .live
                .as_ref()
                .ok_or_else(|| Refusal::new(Reason::NotAllowed, "the engine has stopped"))?;
            let outcome = if matches!(r.outcome, RequestOutcome::Decline | RequestOutcome::Cancel) {
                RequestOutcome::Decline
            } else {
                RequestOutcome::Accept
            };
            session
                .session
                .answer_request(
                    &key,
                    RequestAnswer {
                        outcome,
                        text: None,
                        answers: None,
                    },
                )
                .await
                // The engine's error text can name the key; neither the reply nor the log carries it.
                .map_err(|_| {
                    tracing::warn!(thread = %self.id, "the engine did not take the sign-in answer");
                    Refusal::new(
                        Reason::Internal,
                        "the engine did not take the sign-in answer",
                    )
                })?;
            self.session.signin_keys.remove(index);
            self.session.undeclined_signin_keys.retain(|k| k != &key);
            self.session.settled_signin_keys.insert(key);
        }
        // Engine request of the active turn, or a runless request of this session: answer the
        // engine first.
        let engine_key = self
            .phase
            .active_run()
            .and_then(|run| {
                run.engine_requests
                    .iter()
                    .find(|(_, id)| id == &r.request_id)
                    .map(|(k, _)| k.clone())
            })
            .or_else(|| {
                self.session
                    .session_requests
                    .iter()
                    .find(|(_, id)| id == &r.request_id)
                    .map(|(k, _)| k.clone())
            });
        if let (Some(key), Some(session)) = (&engine_key, &self.session.live) {
            session
                .session
                .answer_request(
                    key,
                    RequestAnswer {
                        outcome: r.outcome.clone(),
                        text: r.text.clone(),
                        answers: r.answers.clone(),
                    },
                )
                .await
                .map_err(|_| {
                    // The engine's error can name the request key: a fixed message only.
                    tracing::warn!(thread = %self.id, "the engine did not take the answer");
                    Refusal::new(Reason::Internal, "the engine did not take the answer")
                })?;
            if let Some(run) = self.phase.active_run_mut() {
                run.engine_requests.retain(|(k, _)| k != key);
            }
            if self.session.session_requests.iter().any(|(k, _)| k == key) {
                self.session.session_requests.retain(|(k, _)| k != key);
                self.session.settled_session_keys.insert(key.clone());
            }
        } else if request.item_id.is_some()
            && !matches!(request.kind, RequestKind::Resend | RequestKind::Signin)
            && !crate::bot::asks::is_agent_ask(&request)
            && r.outcome != RequestOutcome::Cancel
        {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "the engine that asked has stopped; the request can only be cancelled",
            ));
        }
        let resolved = RequestResolved {
            request_id: r.request_id.clone(),
            outcome: r.outcome.clone(),
            option_id: r.option_id.clone(),
            text: r.text.clone(),
            answers: r.answers.clone(),
        };
        // An agent's own ask (MCP request.ask / decision.request): the answer, or that it was
        // withdrawn or expired, comes back as an input in v1's delivery format, written in the
        // same append as the resolution (one write; lane A's tail repair can still keep a
        // complete prefix of a torn append, so all-or-nothing is lane A's store contract).
        let answer_input = if crate::bot::asks::is_agent_ask(&request)
            && !matches!(request.kind, RequestKind::Resend | RequestKind::Signin)
        {
            let questions = match &request.item_id {
                Some(item) => crate::bot::asks::questions_of(&self.host, &self.id, item),
                None => Vec::new(),
            };
            let answer = (!matches!(r.outcome, RequestOutcome::Cancel | RequestOutcome::Expired))
                .then(|| match (&chosen, &r.answers, &r.text) {
                    (Some(option), _, _) => option.label.clone(),
                    (None, Some(answers), _) if !questions.is_empty() => {
                        crate::bot::asks::answers_text(&questions, answers, r.text.as_deref())
                    }
                    (None, _, Some(text)) => text.clone(),
                    (None, _, None) => format!("{:?}", r.outcome).to_lowercase(),
                });
            let text = crate::bot::asks::delivery_text(
                &request,
                &self.id,
                answer.as_deref(),
                r.answered_by.as_deref(),
                expiring,
            );
            Some(NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text,
                attachments: Vec::new(),
                mode: Some(InputMode::Followup),
                client_request_id: format!("answer:{}", r.request_id),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
            })
        } else {
            None
        };
        if let Some(input) = answer_input {
            self.accept_with(input, vec![LogEvent::RequestResolved(resolved)], false)
                .await?;
        } else {
            // v1 Orchestrator.ts:8333-8347: answering an engine's question ends a snooze (a
            // cancelled or declined question leaves it), decided on the card the batch commits
            // on and never lost to another writer.
            let answered_engine_question = engine_key.is_some()
                && request.kind == RequestKind::Question
                && r.outcome == RequestOutcome::Answered;
            self.write_on_card(|card| {
                let mut events = Vec::new();
                if answered_engine_question && card.snoozed_until.is_some() {
                    events.push(LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            snoozed_until: Some(None),
                            snoozed_at: card.snoozed_at.as_ref().map(|_| None),
                            ..goat2_contracts::ThreadChanged::default()
                        },
                    )));
                }
                events.push(LogEvent::RequestResolved(resolved.clone()));
                events
            })?;
        }
        if request.kind == RequestKind::Signin {
            self.session
                .preserved_signins
                .retain(|id| id != &r.request_id);
            self.host.forget_signin_link(&r.request_id);
        }
        Ok(())
    }

    /// A thread action, decided once on the card and fold read under the thread's write lock
    /// (writers outside this actor, such as a pin, an archive, an agent's request.ask or the
    /// auto-settle sweep, either land before that read and are seen, or after the commit). One
    /// append carries everything it does: withdrawn questions (`request.resolved` cancel),
    /// dropped automatic inputs (`input.changed` cancelled) and its `thread.changed`. Telling the
    /// engine about a withdrawn question comes after the commit; a failure there is logged and
    /// changes nothing in the log (the question is closed either way, and settling leaves the
    /// session to its idle stop).
    pub(super) async fn organize(
        &mut self,
        op: crate::thread_actions::OrganizeOp,
    ) -> Result<goat2_contracts::ThreadCard, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let store = self.host.inner.store.clone();
        let id = self.id.clone();
        let running = !self.phase.is_idle();
        let automatic: Vec<InputId> = self
            .queue
            .continuations
            .iter()
            .map(|(i, _)| i.clone())
            .collect();
        let engine_requests: Vec<RequestId> = self
            .session
            .session_requests
            .iter()
            .map(|(_, r)| r.clone())
            .collect();
        // Only a settle that names the run it expects needs the latest run (a log read on an
        // idle thread, never in a sweep).
        let latest_run_id = match &op {
            crate::thread_actions::OrganizeOp::Settle {
                expected_latest_run_id: Some(_),
                ..
            } => self.latest_run_id()?,
            _ => None,
        };
        let mut outcome: Option<Result<crate::thread_actions::Plan, Refusal>> = None;
        let written = self.host.append_decided(&self.id, |card| {
            let Some(fold) = store.fold(&id) else {
                outcome = Some(Err(Refusal::new(
                    Reason::ThreadNotFound,
                    "thread not found",
                )));
                return Vec::new();
            };
            let pending: Vec<QueuedInput> = fold
                .queued_inputs
                .iter()
                .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
                .cloned()
                .collect();
            let facts = crate::thread_actions::ActorFacts {
                running,
                pending,
                automatic: automatic.clone(),
                latest_run_id: latest_run_id.clone(),
                engine_requests: engine_requests.clone(),
            };
            match crate::thread_actions::decide(
                &op,
                card,
                &fold,
                &facts,
                crate::thread_actions::now_ms(),
            ) {
                Err(refusal) => {
                    outcome = Some(Err(refusal));
                    Vec::new()
                }
                Ok(plan) => {
                    let mut events: Vec<LogEvent> = plan
                        .cancel_requests
                        .iter()
                        .map(|request_id| {
                            LogEvent::RequestResolved(RequestResolved {
                                request_id: request_id.clone(),
                                outcome: RequestOutcome::Cancel,
                                option_id: None,
                                text: None,
                                answers: None,
                            })
                        })
                        .collect();
                    events.extend(plan.cancel_inputs.iter().map(|input_id| {
                        LogEvent::InputChanged(InputChanged {
                            input_id: input_id.clone(),
                            text: None,
                            mode: None,
                            cancelled: Some(true),
                            position: None,
                            starts_run: None,
                        })
                    }));
                    if let Some(change) = &plan.change {
                        events.push(LogEvent::ThreadChanged(Box::new(change.clone())));
                    }
                    outcome = Some(Ok(plan));
                    events
                }
            }
        });
        let appended = match written {
            Ok(appended) => appended,
            Err(err) => {
                tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
                self.trip_fence();
                return Err(fenced_refusal());
            }
        };
        let plan = match outcome {
            Some(Ok(plan)) => plan,
            Some(Err(refusal)) => return Err(refusal),
            None => return Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
        };
        // After the commit, dropped continuations are forgotten. Withdrawn questions are only
        // the agent's own (MCP request.ask): a request the engine has open refuses the settle,
        // so the engine is never told about a withdrawal.
        self.queue
            .continuations
            .retain(|(input, _)| !plan.cancel_inputs.contains(input));
        // v1 detaches the provider sessions on `thread.settle` (Orchestrator.ts:2884-2888;
        // owner parity decision 2026-11-29): the engine stops now, not at the idle timeout. A
        // settle is admitted only on an idle thread with no engine request open.
        if matches!(op, crate::thread_actions::OrganizeOp::Settle { .. }) {
            if self.phase.is_idle() && self.session.live.is_some() {
                self.stop_session("settled").await;
            }
            if appended.is_some() {
                crate::projects::scripts::on_thread_settled(&self.host, self.id.clone());
            }
        }
        match appended {
            Some(appended) => Ok(appended.card),
            None => store
                .card(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found")),
        }
    }

    /// The thread's latest run: the active one, else the last `run.started` in the log (read
    /// backwards a page at a time; only for a settle that names its expected run).
    /// A failed read is an internal refusal, never a `stale_run` the run did not earn.
    pub(super) fn latest_run_id(&self) -> Result<Option<RunId>, Refusal> {
        if let Some(run_id) = self.phase.active_run_id() {
            return Ok(Some(run_id));
        }
        self.host
            .inner
            .store
            .latest_run_started(&self.id)
            .map_err(|err| {
                tracing::warn!(thread = %self.id, %err, "could not read the latest run");
                Refusal::new(Reason::Internal, "could not read the thread's latest run")
            })
    }

    pub(super) async fn edit_queue(&mut self, edit: QueueEdit) -> Result<(), Refusal> {
        let pending = self.pending();
        let is_queued = |id: &InputId| pending.iter().any(|q| &q.input_id == id);
        let not_queued = || Refusal::new(Reason::NotQueued, "the input is no longer queued");
        // An engine continuation resumes the turn the engine holds: its text is never a prompt
        // (no steer) and is the engine's own (no edit). Cancel and reorder apply as usual.
        let continuation = |id: &InputId| self.queue.continuations.iter().any(|(c, _)| c == id);
        let change = |input_id: InputId| InputChanged {
            input_id,
            text: None,
            mode: None,
            cancelled: None,
            position: None,
            starts_run: None,
        };
        let events = match edit {
            QueueEdit::Edit { input_id, text } => {
                if !is_queued(&input_id) {
                    return Err(not_queued());
                }
                if continuation(&input_id) {
                    return Err(Refusal::new(
                        Reason::NotAllowed,
                        "an engine continuation cannot be edited",
                    ));
                }
                vec![LogEvent::InputChanged(InputChanged {
                    text: Some(text),
                    ..change(input_id)
                })]
            }
            QueueEdit::Cancel { input_id } => {
                if !is_queued(&input_id) {
                    return Err(not_queued());
                }
                let events = vec![LogEvent::InputChanged(InputChanged {
                    cancelled: Some(true),
                    ..change(input_id.clone())
                })];
                self.write(events)?;
                // A cancelled continuation is gone: its key is never started.
                self.queue.continuations.retain(|(id, _)| *id != input_id);
                // Discarding the last held queued input clears the Stop hold so future wakes
                // are not silently stuck behind an empty queue.
                if self.queue.held && self.pending().is_empty() {
                    self.set_held(false);
                }
                return Ok(());
            }
            QueueEdit::Reorder { input_ids } => {
                if input_ids.iter().any(|id| !is_queued(id)) {
                    return Err(not_queued());
                }
                let fold = self.host.inner.store.fold(&self.id).unwrap_or_default();
                // Positions are indexes in the whole queue (including the active run's inputs).
                let offset = fold.queued_inputs.len() - pending.len();
                // A screen lists only waiting inputs: inputs starting the next run keep their
                // place at the front unless the reorder names them.
                let starting: Vec<InputId> = pending
                    .iter()
                    .map(|q| q.input_id.clone())
                    .filter(|id| fold.starting_input_ids.contains(id) && !input_ids.contains(id))
                    .collect();
                starting
                    .into_iter()
                    .chain(input_ids)
                    .enumerate()
                    .map(|(i, id)| {
                        LogEvent::InputChanged(InputChanged {
                            position: Some((offset + i) as u32),
                            ..change(id)
                        })
                    })
                    .collect()
            }
            QueueEdit::PromoteToSteer { input_id } => {
                let Some(q) = pending.iter().find(|q| q.input_id == input_id).cloned() else {
                    return Err(not_queued());
                };
                if continuation(&input_id) {
                    return Err(Refusal::new(
                        Reason::SteerRefused,
                        "an engine continuation runs only as its own turn",
                    ));
                }
                // `accepting_run()` matches ONLY `ActorPhase::Running` (H7).
                if self.phase.accepting_run().is_none() {
                    return Err(Refusal::new(Reason::SteerRefused, "no run to steer into"));
                }
                self.write(vec![LogEvent::InputChanged(InputChanged {
                    mode: Some(InputMode::Steer),
                    ..change(input_id)
                })])?;
                self.steer_now(&QueuedInput {
                    mode: InputMode::Steer,
                    ..q
                })
                .await?;
                return Ok(());
            }
        };
        self.write(events)?;
        Ok(())
    }
}
