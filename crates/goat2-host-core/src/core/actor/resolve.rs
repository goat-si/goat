//! Actor methods: Resolving requests, organize, promote and queue edits.

use super::*;

impl Actor {
    /// The decisions a person gave late (a computer use card answered after its run ended, see
    /// [Actor::resolve_inner]) for the inputs that start `run`, recorded for `run` itself in the
    /// same append as `run.started` so every reader of the run's approvals (the desk,
    /// `computer_use.request`) sees them: a foreground answer as Allow once or Decline (a Decline
    /// wins over any Approve for the same run), and an app answer only when it is a Decline (it
    /// also blocks `@App` mention admission in that run). An app approval never carries: a revoke
    /// may have come after the late answer, so the agent asks again in its new run.
    pub(super) fn carry_cua_answers(&mut self, run: &RunId, inputs: &[InputId]) -> Vec<LogEvent> {
        let thread = self.id.clone();
        let foreground = crate::cua::desk::foreground_request_id(&thread, run);
        // Per request id for `run`, in answer order: the card and the carried outcome.
        let mut carried: Vec<(RequestId, RequestOpened, RequestOutcome)> = Vec::new();
        self.carried_cua_answers.retain(|(input, card, outcome)| {
            if !inputs.contains(input) {
                return true;
            }
            let Some(base) = crate::cua::desk::person_card_base_for(&thread, card, run) else {
                return false;
            };
            let outcome = match outcome {
                RequestOutcome::Decline => RequestOutcome::Decline,
                _ if base == foreground => RequestOutcome::Accept,
                _ => return false,
            };
            match carried.iter_mut().find(|(id, _, _)| *id == base) {
                Some(kept) if kept.2 == RequestOutcome::Decline => {}
                Some(kept) => *kept = (base, card.clone(), outcome),
                None => carried.push((base, card.clone(), outcome)),
            }
            false
        });
        let mut events = Vec::new();
        for (base, card, outcome) in carried {
            let mut opened = card.clone();
            opened.request_id = base.clone();
            opened.run_id = Some(run.clone());
            opened.item = None;
            opened.item_id = None;
            opened.opened_at = None;
            opened.expires_at = None;
            events.push(LogEvent::RequestOpened(opened));
            events.push(LogEvent::RequestResolved(RequestResolved {
                request_id: base,
                outcome,
                option_id: None,
                text: Some(format!("the person's answer to {}", card.request_id)),
                answers: None,
            }));
        }
        events
    }

    /// The person's Stop: a late approval not yet carried into a run is dropped (the run its
    /// answer starts after the Stop gets nothing from it); a late Decline still carries.
    pub(super) fn drop_carried_approvals(&mut self) {
        self.carried_cua_answers
            .retain(|(_, _, outcome)| *outcome == RequestOutcome::Decline);
    }

    /// The person's Stop closes every person computer use card still open on the thread, from
    /// any run (one left by an ended run included), except those of `active`, which close when
    /// that interrupted run ends (finish.rs).
    pub(super) fn close_person_cards(&mut self, active: Option<&RunId>) {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let events: Vec<LogEvent> = fold
            .open_requests
            .iter()
            .filter(|r| {
                crate::cua::desk::is_person_cua_card(&self.id, r) && r.run_id.as_ref() != active
            })
            .map(|r| {
                LogEvent::RequestResolved(RequestResolved {
                    request_id: r.request_id.clone(),
                    outcome: RequestOutcome::Cancel,
                    option_id: None,
                    text: Some("stopped".to_owned()),
                    answers: None,
                })
            })
            .collect();
        if !events.is_empty() {
            self.append(events);
        }
    }

    #[inline(never)]
    pub(super) fn resolve(&mut self, r: Resolution) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.resolve_inner(r))
    }

    pub(super) async fn resolve_inner(&mut self, r: Resolution) -> Result<(), Refusal> {
        if crate::bot::escalation::is_request(&r.request_id) && r.answered_by.is_some() {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "this approval requires a person in the local app",
            ));
        }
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
        let message_mode = request.kind == RequestKind::Question
            && request.response_mode == Some(goat2_contracts::RequestResponseMode::Message)
            && request.resumed_after_restart == Some(true);
        let active_run = match &self.phase {
            Phase::Running(run) => Some(run.run_id.clone()),
            _ => None,
        };
        // A person's computer use card left by an ended run takes no answer once its time passed
        // (GOAT 1: approval expiry counts from the request): it closes as expired now, then the
        // answer is refused, whether or not the expiry sweep reached it yet.
        if r.outcome != RequestOutcome::Expired
            && crate::cua::desk::person_card_due(
                &self.id,
                &request,
                active_run.as_ref(),
                chrono::Utc::now(),
            )
        {
            let expire = Resolution {
                request_id: r.request_id.clone(),
                outcome: RequestOutcome::Expired,
                option_id: None,
                text: Some("expired unanswered".to_owned()),
                answers: None,
                answered_by: None,
            };
            Box::pin(self.resolve(expire)).await?;
            return Err(Refusal::new(
                Reason::NotAllowed,
                "this computer use request expired before it was answered",
            ));
        }
        // An agent's own ask past its expiresAt takes no answer (v1 DecisionInbox answers only
        // "expires_at > now"): it closes as expired now, then the answer is refused.
        if r.outcome != RequestOutcome::Expired
            && (crate::bot::asks::is_agent_ask(&request)
                || crate::bot::escalation::is_request(&request.request_id))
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
            && (((crate::bot::asks::is_agent_ask(&request)
                || crate::bot::escalation::is_request(&request.request_id))
                && crate::bot::asks::expired(&request))
                || crate::cua::desk::person_card_due(
                    &self.id,
                    &request,
                    active_run.as_ref(),
                    chrono::Utc::now(),
                ));
        // A person answered their computer use card after its run ended (it stays open past a
        // normal run end: finish.rs). The answer reaches the agent as a host System follow-up
        // (never person-authored: it must not make the next run person-started, which would
        // admit every app on a FullAccess thread), and the run it starts carries exactly the
        // foreground decision (begin_run.rs, [Actor::carry_cua_answers]).
        let late_card_answer = crate::cua::desk::is_person_cua_card(&self.id, &request)
            && request.run_id.as_ref() != active_run.as_ref()
            && matches!(
                r.outcome,
                RequestOutcome::Accept | RequestOutcome::AcceptForSession | RequestOutcome::Decline
            );
        let allowed = expiring
            || match &request.kind {
                RequestKind::Resend => {
                    matches!(r.outcome, RequestOutcome::Resend | RequestOutcome::Dropped)
                }
                RequestKind::Decision => {
                    // `answered`: the answer in the answerer's own words (lane
                    // goat2_decision_free_text), checked below.
                    matches!(
                        r.outcome,
                        RequestOutcome::Decided | RequestOutcome::Answered | RequestOutcome::Cancel
                    )
                }
                RequestKind::Approval => {
                    if request.code_cell_approval.is_some() {
                        matches!(
                            r.outcome,
                            RequestOutcome::Accept
                                | RequestOutcome::Decline
                                | RequestOutcome::Cancel
                        )
                    } else {
                        matches!(
                            r.outcome,
                            RequestOutcome::Accept
                                | RequestOutcome::AcceptForSession
                                | RequestOutcome::Decline
                                | RequestOutcome::Cancel
                        )
                    }
                }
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
        // A typed answer to a decision: words in `text` (trimmed, 1 to DECISION_ANSWER_MAX_CHARS
        // characters, as `decision.answer`'s `text`), never with an option or structured answers,
        // so the log and the asking thread read one answer.
        let mut r = r;
        if request.kind == RequestKind::Decision && r.outcome == RequestOutcome::Answered {
            let words = r
                .text
                .as_deref()
                .map(|t| t.trim_matches(goat2_contracts::serde_util::is_ecmascript_whitespace))
                .unwrap_or_default();
            let max = goat2_contracts::limits::DECISION_ANSWER_MAX_CHARS;
            if r.option_id.is_some()
                || r.answers.is_some()
                || words.is_empty()
                || words.chars().nth(max).is_some()
            {
                return Err(Refusal::new(
                    Reason::InvalidRequest,
                    format!(
                        "a typed answer to a decision is text of 1 to {max} characters, without optionId or answers"
                    ),
                ));
            }
            r.text = Some(words.to_owned());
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
        let resolved = RequestResolved {
            request_id: r.request_id.clone(),
            outcome: r.outcome.clone(),
            option_id: r.option_id.clone(),
            text: r.text.clone(),
            answers: r.answers.clone(),
        };
        // The log takes no line over its limit, and after the engine has the answer a refused
        // line would fence the thread: an answer too large to record is refused before the engine
        // sees it.
        if serde_json::to_vec(&LogEvent::RequestResolved(resolved.clone())).map_or(true, |line| {
            line.len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES
        }) {
            return Err(Refusal::new(
                Reason::PayloadTooLarge,
                "the answer is larger than 64 KB",
            ));
        }
        if request.kind == RequestKind::Signin
            && let Some(index) = self
                .signin_keys
                .iter()
                .position(|(id, _)| id == &r.request_id)
        {
            let key = self.signin_keys[index].1.clone();
            let session = self
                .session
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
            self.signin_keys.remove(index);
            self.undeclined_signin_keys.retain(|k| k != &key);
            self.settled_signin_keys.insert(key);
        }
        // Engine request of the running turn, or a runless request of this session: answer the
        // engine first.
        let engine_key = match &self.phase {
            Phase::Running(run) => run
                .engine_requests
                .iter()
                .find(|(_, id)| id == &r.request_id)
                .map(|(k, _)| k.clone()),
            _ => None,
        }
        .or_else(|| {
            self.session_requests
                .iter()
                .find(|(_, id)| id == &r.request_id)
                .map(|(k, _)| k.clone())
        });
        if let (Some(key), Some(session)) = (&engine_key, &self.session) {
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
            if let Phase::Running(run) = &mut self.phase {
                run.engine_requests.retain(|(k, _)| k != key);
            }
            if self.session_requests.iter().any(|(k, _)| k == key) {
                self.session_requests.retain(|(k, _)| k != key);
                self.settled_session_keys.insert(key.clone());
            }
        } else if !message_mode
            && request.item_id.is_some()
            && !matches!(request.kind, RequestKind::Resend | RequestKind::Signin)
            && !crate::bot::asks::is_agent_ask(&request)
            && r.outcome != RequestOutcome::Cancel
        {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "the engine that asked has stopped; the request can only be cancelled",
            ));
        }
        // An agent's own ask (MCP request.ask / decision.request): the answer, or that it was
        // withdrawn or expired, comes back as an input in v1's delivery format, written in the
        // same append as the resolution (one write; lane A's tail repair can still keep a
        // complete prefix of a torn append, so all-or-nothing is lane A's store contract).
        let answer_input = if message_mode && r.outcome == RequestOutcome::Answered {
            let questions = request.restart_questions.clone().unwrap_or_else(|| {
                request
                    .item
                    .as_ref()
                    .and_then(|item| match &item.body {
                        TurnItemBody::UserInputRequest { questions, .. } => Some(questions.clone()),
                        _ => None,
                    })
                    .or_else(|| {
                        request
                            .item_id
                            .as_ref()
                            .map(|id| crate::bot::asks::questions_of(&self.host, &self.id, id))
                    })
                    .unwrap_or_default()
            });
            let text = crate::core::restart_recovery_helpers::message_answer(
                &questions,
                r.answers.as_ref(),
                r.text.as_deref(),
            )
            .ok_or_else(|| {
                Refusal::new(Reason::InvalidRequest, "the question or answer is missing")
            })?;
            Some(NewInput {
                caller_run: None,
                from: InputSource::User,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text,
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: Some(InputMode::Followup),
                client_request_id: format!("answer:{}", r.request_id),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
            })
        } else if crate::bot::asks::is_agent_ask(&request)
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
                context_records: Vec::new(),
                mode: Some(InputMode::Followup),
                client_request_id: format!("answer:{}", r.request_id),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
            })
        } else if late_card_answer {
            let decision = match r.outcome {
                RequestOutcome::Decline => "declined it",
                _ if request.computer_use_app.is_none() => {
                    "approved foreground control for the run this message starts"
                }
                RequestOutcome::AcceptForSession => {
                    "allowed the app for this conversation; ask with computer_use.request again in this run"
                }
                _ => {
                    "approved it, for the run that asked only; ask with computer_use.request again in this run"
                }
            };
            Some(NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: format!(
                    "[GOAT: after your run ended, the person answered your computer use request \"{}\": they {decision}.]",
                    request.summary
                ),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: Some(InputMode::Followup),
                client_request_id: format!("answer:{}", r.request_id),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
            })
        } else {
            None
        };
        if let Some(input) = answer_input {
            let ack = self
                .accept_with(input, vec![LogEvent::RequestResolved(resolved)], false)
                .await?;
            if late_card_answer {
                self.carried_cua_answers
                    .push((ack.input_id, request.clone(), r.outcome.clone()));
            }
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
            self.preserved_signins.retain(|id| id != &r.request_id);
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
    #[inline(never)]
    pub(super) fn organize(
        &mut self,
        op: crate::thread_actions::OrganizeOp,
    ) -> BoxFuture<'_, Result<goat2_contracts::ThreadCard, Refusal>> {
        self.organize_with_ceiling(op, None)
    }

    #[inline(never)]
    pub(super) fn organize_with_ceiling(
        &mut self,
        op: crate::thread_actions::OrganizeOp,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> BoxFuture<'_, Result<goat2_contracts::ThreadCard, Refusal>> {
        Box::pin(self.organize_with_ceiling_inner(op, runtime_mode_ceiling))
    }

    pub(super) async fn organize_with_ceiling_inner(
        &mut self,
        op: crate::thread_actions::OrganizeOp,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> Result<goat2_contracts::ThreadCard, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let store = self.host.inner.store.clone();
        let id = self.id.clone();
        let running = !matches!(self.phase, Phase::Idle);
        let automatic: Vec<InputId> = self.continuations.iter().map(|(i, _)| i.clone()).collect();
        let engine_requests: Vec<RequestId> = self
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
            if let Some(ref ceiling) = runtime_mode_ceiling
                && crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
            {
                outcome = Some(Err(Refusal::new(
                    Reason::RuntimeModeEscalationDenied,
                    format!(
                        "Thread {} runs in {} mode, above caller ceiling {}.",
                        self.id,
                        card.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                )));
                return Vec::new();
            }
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
                            let is_usage_limit = fold.open_requests.iter().any(|r| {
                                &r.request_id == request_id && r.kind == RequestKind::UsageLimit
                            });
                            LogEvent::RequestResolved(RequestResolved {
                                request_id: request_id.clone(),
                                outcome: if is_usage_limit {
                                    RequestOutcome::Withdrawn
                                } else {
                                    RequestOutcome::Cancel
                                },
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
        self.continuations
            .retain(|(input, _)| !plan.cancel_inputs.contains(input));
        // Any explicit user organization affecting snooze/settlement revokes actor-owned snooze
        // provenance so manual snoozes are never cleared as usage-limit snoozes.
        if matches!(
            op,
            crate::thread_actions::OrganizeOp::Snooze { .. }
                | crate::thread_actions::OrganizeOp::Unsnooze
                | crate::thread_actions::OrganizeOp::Settle { .. }
        ) {
            self.usage_limit_snooze = None;
            if matches!(op, crate::thread_actions::OrganizeOp::Settle { .. }) {
                self.usage_limit_snooze_attempted_until = None;
            }
        }
        // v1 detaches the provider sessions on `thread.settle` (Orchestrator.ts:2884-2888;
        // owner parity decision 2026-11-29): the engine stops now, not at the idle timeout. A
        // settle is admitted only on an idle thread with no engine request open.
        if matches!(op, crate::thread_actions::OrganizeOp::Settle { .. }) {
            if matches!(self.phase, Phase::Idle) && self.session.is_some() {
                self.stop_session("settled").await;
            }
            if appended.is_some() {
                crate::projects::scripts::on_thread_settled(&self.host, self.id.clone());
            }
        }
        match appended {
            Some(appended) => Ok(appended.card),
            None => self
                .host
                .inner
                .store
                .card(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found")),
        }
    }

    /// Promotes a child thread by detaching it from its parent into a top-level thread.
    pub(super) async fn promote(&mut self) -> Result<goat2_contracts::ThreadCard, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let running = !matches!(self.phase, Phase::Idle) || self.preparing;
        let active_run = self
            .host
            .runtime_of(&self.id)
            .and_then(|rt| rt.active_run)
            .is_some();
        let mut outcome: Option<Result<Option<ThreadKind>, Refusal>> = None;
        let written = self.host.append_decided(&self.id, |card| {
            if card.archived_at.is_some() {
                outcome = Some(Err(Refusal::new(
                    Reason::NotAllowed,
                    format!("Thread {} is archived.", card.id),
                )));
                return Vec::new();
            }
            if card.parent.is_none() {
                outcome = Some(Err(Refusal::new(
                    Reason::NotAllowed,
                    format!("Thread {} is already a top-level thread.", card.id),
                )));
                return Vec::new();
            }
            if running || active_run || card.status == goat2_contracts::ThreadStatus::Running {
                outcome = Some(Err(Refusal::new(
                    Reason::NotAllowed,
                    format!(
                        "Thread {} is still running. Stop it before promoting.",
                        card.id
                    ),
                )));
                return Vec::new();
            }
            let next_kind = (card.kind == ThreadKind::Worker).then_some(ThreadKind::User);
            let change = goat2_contracts::ThreadChanged {
                parent: Some(None),
                kind: next_kind.clone(),
                ..goat2_contracts::ThreadChanged::default()
            };
            outcome = Some(Ok(next_kind));
            vec![LogEvent::ThreadChanged(Box::new(change))]
        });
        let appended = match written {
            Ok(appended) => appended,
            Err(err) => {
                tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
                self.trip_fence();
                return Err(fenced_refusal());
            }
        };
        let next_kind = match outcome {
            Some(Ok(kind)) => kind,
            Some(Err(refusal)) => return Err(refusal),
            None => return Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
        };
        self.parent = None;
        self.host.runtime_update(&self.id, |rt| {
            rt.parent = None;
            if let Some(kind) = next_kind {
                rt.kind = Some(kind);
            }
        });
        self.host.detach_child_waiters(&self.id);
        if matches!(self.phase, Phase::Idle) && self.session.is_some() {
            self.stop_session("promoted").await;
        }
        match appended {
            Some(appended) => Ok(appended.card),
            None => self
                .host
                .inner
                .store
                .card(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found")),
        }
    }

    /// The thread's latest run: the active one, else the last `run.started` in the log (read
    /// backwards a page at a time; only for a settle that names its expected run).
    /// A failed read is an internal refusal, never a `stale_run` the run did not earn.
    pub(super) fn latest_run_id(&self) -> Result<Option<RunId>, Refusal> {
        if let Phase::Running(run) = &self.phase {
            return Ok(Some(run.run_id.clone()));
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

    #[inline(never)]
    pub(super) fn edit_queue(&mut self, edit: QueueEdit) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.edit_queue_inner(edit))
    }

    pub(super) async fn edit_queue_inner(&mut self, edit: QueueEdit) -> Result<(), Refusal> {
        let pending = self.pending();
        let is_queued = |id: &InputId| pending.iter().any(|q| &q.input_id == id);
        let not_queued = || Refusal::new(Reason::NotQueued, "the input is no longer queued");
        // An engine continuation resumes the turn the engine holds: its text is never a prompt
        // (no steer) and is the engine's own (no edit). Cancel and reorder apply as usual.
        let continuation = |id: &InputId| self.continuations.iter().any(|(c, _)| c == id);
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
                let q = pending
                    .iter()
                    .find(|q| q.input_id == input_id)
                    .ok_or_else(not_queued)?;
                crate::core::queue_policy::editable(q, Some(&text))?;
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
                let q = pending
                    .iter()
                    .find(|q| q.input_id == input_id)
                    .ok_or_else(not_queued)?;
                crate::core::queue_policy::editable(q, None)?;
                let events = vec![LogEvent::InputChanged(InputChanged {
                    cancelled: Some(true),
                    ..change(input_id.clone())
                })];
                self.write_command(events)?;
                // A cancelled continuation is gone: its key is never started.
                self.continuations.retain(|(id, _)| *id != input_id);
                // Discarding the last held queued input clears the Stop hold so future wakes
                // are not silently stuck behind an empty queue.
                if self.held && self.pending().is_empty() {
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
                let moved: Vec<_> = starting.into_iter().chain(input_ids).collect();
                crate::core::queue_policy::reorder(&pending, &moved)?;
                moved
                    .into_iter()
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
                let run = match &self.phase {
                    Phase::Running(run) => Some(run),
                    _ => None,
                };
                let steerable = self.session.is_some()
                    && self
                        .host
                        .inner
                        .store
                        .card(&self.id)
                        .is_some_and(|card| self.engine_steers_now(&card));
                let q = pending.iter().find(|q| q.input_id == input_id);
                if q.is_some_and(|q| q.model_override.is_some()) {
                    return Err(Refusal::new(
                        Reason::InvalidRequest,
                        "This message runs on its own model for one reply, so it cannot be steered into the running turn.",
                    ));
                }
                crate::core::queue_policy::promote(
                    q,
                    crate::core::queue_policy::PromoteState {
                        continuation: continuation(&input_id),
                        running: run.is_some(),
                        stopping: run.is_some_and(|run| run.stopping),
                        resend_blocked: self.resend_blocked(),
                        steerable,
                        turn_ready: run.is_some_and(|run| !run.turn_id.is_empty()),
                    },
                )?;
                // InputSteering persists the send boundary. A decline restores the original
                // input and mode, while an accepted steer is removed by InputDelivered.
                self.steer_now(q.expect("promote checked queued input"), false)
                    .await?;
                return Ok(());
            }
        };
        self.write_command(events)?;
        Ok(())
    }

    // ------------------------------------------------------------------ session lifetime
}
