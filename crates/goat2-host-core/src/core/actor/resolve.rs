//! Actor methods: Resolving requests, organize, detach and queue edits.

use super::*;

impl Actor {
    /// Non-mutating counterpart to [Self::carry_cua_answers] used when `run.started` is offloaded
    /// to `spawn_blocking` and may still requeue under pressure/purge gates. Pair with
    /// [Self::commit_cua_answers] once `run.started` is committed.
    pub(super) fn peek_cua_answers(
        &self,
        run: &RunId,
        inputs: &[InputId],
    ) -> crate::cua::desk::LateCarry {
        let answers: Vec<_> = self
            .carried_cua_answers
            .iter()
            .filter(|(input, _, _)| inputs.contains(input))
            .map(|(_, card, o)| (card.clone(), o.clone()))
            .collect();
        crate::cua::desk::carry_late_answers(&self.id, run, &answers)
    }

    /// Drain carried computer-use answers whose inputs were committed into `run.started`.
    pub(super) fn commit_cua_answers(&mut self, inputs: &[InputId]) {
        self.carried_cua_answers
            .retain(|(input, _, _)| !inputs.contains(input));
    }

    /// Late app Always allows carry into `run` as Allow once in their own append, decided on the
    /// log read at the card cursor it is written at: a revoke (written at its own cursor) that
    /// lands in between makes it read again, so the approval never follows a revoke it did not
    /// see. A store error or five conflicts in a row carry nothing (the agent asks again).
    pub(super) fn carry_always_allows(
        &self,
        run: &RunId,
        always_allows: &[(RequestOpened, RequestId)],
    ) {
        if always_allows.is_empty() {
            return;
        }
        let store = &self.host.inner.store;
        for _ in 0..5 {
            let Some(card) = store.card(&self.id) else {
                return;
            };
            let cursor = crate::store::card_cursor(&card);
            let Ok(lines) = store.read_after(&self.id, 0) else {
                return;
            };
            let events: Vec<&LogEvent> = lines.iter().map(|l| &l.event).collect();
            let records =
                crate::cua::desk::carry_app_always_allows(&events, &self.id, run, always_allows);
            if records.is_empty() {
                return;
            }
            match self.host.append_if(&self.id, &cursor, records) {
                Ok(None) => continue,
                Ok(Some(_)) | Err(_) => return,
            }
        }
    }

    /// The person's Stop: person computer use cards of any run but `active` close (that run's close
    /// when it ends interrupted), and late approvals not carried yet are dropped (Declines stay).
    pub(super) fn stop_person_cards(&mut self, active: Option<&RunId>) {
        self.carried_cua_answers
            .retain(|(_, _, outcome)| *outcome == RequestOutcome::Decline);
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let events = crate::cua::desk::close_person_cards(&self.id, &fold.open_requests, active);
        if !events.is_empty() {
            self.append(events);
        }
    }

    /// W2-B12: answers the one open approval a typed word is bound to (checks in host-ports).
    pub(super) async fn chat_approve(
        &mut self,
        cmd: goat2_host_ports::core::chat_approval::ChatApprovalCommand,
    ) -> Result<RequestOutcome, Refusal> {
        let fold = self.host.inner.store.fold(&self.id);
        let open = fold.map(|f| f.open_requests).unwrap_or_default();
        let id = self.id.clone();
        // An earlier Decline in the request's run, or an unreadable log, leaves the card for a tap.
        let lines = self.host.inner.store.read_after(&self.id, 0).ok();
        let declined = |r: &RequestOpened| {
            lines.as_ref().is_none_or(|lines| {
                goat2_host_ports::core::chat_approval::declined_earlier_in_run(
                    lines.iter().map(|l| &l.event),
                    r,
                )
            })
        };
        let host_only = |r: &RequestOpened| {
            crate::cua::desk::is_person_cua_card(&id, r)
                || crate::bot::escalation::is_request(&r.request_id)
                || declined(r)
        };
        let (request_id, outcome) = goat2_host_ports::core::chat_approval::authorize(
            &open,
            &cmd,
            goat2_engine_api::time::now_ms(),
            host_only,
        )?;
        let (option_id, text, answers, answered_by) = (None, None, None, None);
        let r = Resolution {
            request_id,
            outcome: outcome.clone(),
            option_id,
            text,
            answers,
            answered_by,
        };
        self.resolve(r).await.map(|()| outcome)
    }

    /// Validates an approval resolution outcome against the stored approval card's offered
    /// options (inline `request.item` or linked `ItemCompleted` by `request.item_id`) and
    /// enforces `Accept`-only (no `AcceptForSession`) on code-cell, escalation, and sensitive
    /// CUA approvals. Fails closed on unreadable logs, missing non-synthetic items, or unoffered
    /// decisions before forwarding anything to the engine.
    fn approval_outcome_allowed(&self, request: &RequestOpened, outcome: &RequestOutcome) -> bool {
        if *outcome == RequestOutcome::Cancel {
            return true;
        }
        let wanted = match outcome {
            RequestOutcome::Accept => goat2_contracts::ApprovalDecision::Accept,
            RequestOutcome::AcceptForSession => goat2_contracts::ApprovalDecision::AcceptForSession,
            RequestOutcome::Decline => goat2_contracts::ApprovalDecision::Decline,
            _ => return false,
        };
        let is_grant = matches!(
            outcome,
            RequestOutcome::Accept | RequestOutcome::AcceptForSession
        );
        let is_session = *outcome == RequestOutcome::AcceptForSession;
        if is_session
            && (request.code_cell_approval.is_some()
                || crate::bot::escalation::is_request(&request.request_id)
                || (crate::cua::desk::is_desk_request(&request.request_id)
                    && !self.is_session_eligible_per_app_cua_card(request)))
        {
            return false;
        }
        let linked_item = if let Some(inline) = request.item.as_deref() {
            Some(inline.clone())
        } else if let Some(item_id) = request.item_id.as_ref() {
            let cardless = self.cardless_session_requests.contains(&request.request_id);
            if item_id.as_str().starts_with(SESSION_REQUEST_ITEM_PREFIX) && !cardless {
                // A runless request whose card the host left out (>64 KB), or whose card the engine
                // named but did not send: what it offered is not known.
                return !is_grant;
            }
            let is_synthetic_engine_item =
                cardless || item_id.as_str().starts_with("engine-request_");
            let Ok(lines) = self.host.inner.store.read_after(&self.id, 0) else {
                return !is_grant;
            };
            match goat2_host_ports::bot::decisions::request_item(&lines, request) {
                Some(done) => Some(done.item.clone()),
                None if is_synthetic_engine_item => None,
                None => return !is_grant,
            }
        } else {
            None
        };
        match linked_item {
            Some(item) => match item.body {
                TurnItemBody::ApprovalRequest {
                    options: Some(options),
                    ..
                } => options.iter().any(|opt| opt.decision == wanted),
                TurnItemBody::ApprovalRequest { options: None, .. } => {
                    // Per contract, engine-native approvals (`origin: None`) omit `options` to
                    // denote the standard option set (including `AcceptForSession`); host-origin
                    // approvals (`origin: Some(...)`) fail closed on `AcceptForSession` unless
                    // explicitly offered.
                    !is_session || request.origin.is_none()
                }
                _ => !is_grant,
            },
            None => !is_session || self.is_session_eligible_per_app_cua_card(request),
        }
    }

    /// True only for a non-code-cell, non-ephemeral, non-excluded per-app CUA desk approval card
    /// opened without an inline `TurnItem` (which legitimately offers Always allow for that app).
    fn is_session_eligible_per_app_cua_card(&self, request: &RequestOpened) -> bool {
        request.origin == Some(goat2_contracts::RequestOrigin::Engine)
            && request.code_cell_approval.is_none()
            && request.item.is_none()
            && request.item_id.is_none()
            && crate::cua::desk_log::approval_app(request, &self.id)
                .is_some_and(|app| !crate::cua::approvals::is_ephemeral_pid_key(&app))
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
        // An agent's own ask past its expiresAt (v1 DecisionInbox answers only "expires_at > now"),
        // or a person's computer use card its ended run left past its time (GOAT 1: approval
        // expiry counts from the request), takes no answer: it closes as expired now, then the
        // answer is refused. Only the host's expiry timer closes it that way otherwise.
        let card = crate::cua::desk::is_person_cua_card(&self.id, &request);
        let past_time = ((crate::bot::asks::is_agent_ask(&request)
            || crate::bot::escalation::is_request(&request.request_id))
            && crate::bot::asks::expired(&request))
            || crate::cua::desk::person_card_due(
                &self.id,
                &request,
                active_run.as_ref(),
                goat2_engine_api::time::now_ms(),
            );
        if r.outcome != RequestOutcome::Expired && past_time {
            let expire = Resolution {
                request_id: r.request_id.clone(),
                outcome: RequestOutcome::Expired,
                option_id: None,
                text: card.then(|| "expired unanswered".to_owned()),
                answers: None,
                answered_by: None,
            };
            Box::pin(self.resolve(expire)).await?;
            return Err(Refusal::new(
                Reason::NotAllowed,
                if card {
                    "this computer use request expired before it was answered"
                } else {
                    "this ask expired before it was answered"
                },
            ));
        }
        let expiring = r.outcome == RequestOutcome::Expired && past_time;
        // A late answer to a person's computer use card wakes the thread as a host System
        // follow-up (never person-authored) and carries into the run it starts (begin_run.rs).
        let late_card_answer = crate::cua::desk::is_late_card_answer(
            &self.id,
            &request,
            active_run.as_ref(),
            &r.outcome,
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
                RequestKind::Approval => self.approval_outcome_allowed(&request, &r.outcome),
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
                RequestKind::Secret => false,
                RequestKind::UsageLimit => matches!(r.outcome, RequestOutcome::Cancel),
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
        if request.kind == RequestKind::UsageLimit {
            let mut events = self.withdraw_usage_limit_events("dismissed");
            for event in &mut events {
                if let LogEvent::RequestResolved(resolved) = event {
                    resolved.outcome = RequestOutcome::Cancel;
                }
            }
            self.write_durable_async(events).await?;
            self.publish_wait(None);
            self.maybe_start();
            return Ok(());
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
        // An agent's question that is only its summary has no question ids. Released phones answer
        // it under the request's id, without text. The words become the text here, once, so the
        // asking thread, the log and every client that reads it get them.
        if r.outcome == RequestOutcome::Answered
            && r.text.as_deref().is_none_or(|t| t.trim().is_empty())
            && crate::bot::asks::asks_without_questions(&request)
            && let Some(words) = r
                .answers
                .as_ref()
                .and_then(crate::bot::asks::words_without_questions)
        {
            r.text = Some(words);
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
            if r.answered_by.is_some()
                && let Phase::Running(run) = &self.phase
            {
                let tainted = run.run_id.clone();
                self.host
                    .runtime_update(&self.id, |rt| rt.agent_answered_run = Some(tainted));
            }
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
            let (from, created_by, creation_source) = if r.answered_by.is_some() {
                (
                    InputSource::System,
                    Some(goat2_contracts::Actor::Agent),
                    Some(goat2_contracts::CreationSource::Mcp),
                )
            } else {
                (InputSource::User, None, None)
            };
            Some(NewInput {
                caller_run: None,
                from,
                created_by,
                sender_thread_id: None,
                creation_source,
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
                quoted_message: None,
                trigger: None,
            })
        } else if late_card_answer
            || (crate::bot::asks::is_agent_ask(&request)
                && !matches!(request.kind, RequestKind::Resend | RequestKind::Signin))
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
            let text = if late_card_answer {
                crate::cua::desk::late_answer_text(&request, &r.outcome)
            } else {
                crate::bot::asks::delivery_text(
                    &request,
                    &self.id,
                    answer.as_deref(),
                    r.answered_by.as_deref(),
                    expiring,
                )
            };
            let deliver_mode = if !late_card_answer
                && request.response_mode == Some(goat2_contracts::RequestResponseMode::Async)
                && active_run.is_some()
            {
                InputMode::Steer
            } else {
                InputMode::Followup
            };
            Some(NewInput {
                mode: Some(deliver_mode),
                ..NewInput::system(text, format!("answer:{}", r.request_id))
            })
        } else {
            None
        };
        if let Some(input) = answer_input {
            let ack = self
                .accept_with(input, vec![LogEvent::RequestResolved(resolved)], false)
                .await?;
            if r.answered_by.is_none() && r.outcome != RequestOutcome::Expired {
                self.run_answer_while_archived(ack.input_id.clone());
            }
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
            let refused_request_closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let refused_flag = Arc::clone(&refused_request_closed);
            let store = self.host.inner.store.clone();
            let id = self.id.clone();
            let resolved_owned = resolved.clone();
            self.write_on_card_async(move |card| {
                let still_open = store.fold(&id).is_some_and(|fold| {
                    fold.open_requests
                        .iter()
                        .any(|q| q.request_id == resolved_owned.request_id)
                });
                if !still_open {
                    refused_flag.store(true, std::sync::atomic::Ordering::Release);
                    return Vec::new();
                }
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
                events.push(LogEvent::RequestResolved(resolved_owned.clone()));
                events
            })
            .await
            .map_err(|err| {
                if refused_request_closed.load(std::sync::atomic::Ordering::Acquire) {
                    Refusal::new(Reason::RequestNotFound, "request is not open")
                } else {
                    err
                }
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
            Err(err) => return Err(self.write_failed(&err, OnRefused::Refuse)),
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

    /// Cuts this thread off its parent or launcher ([detach::decide], [Host::detach_thread]).
    pub(super) async fn detach(
        &mut self,
        ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> Result<ThreadCard, Refusal> {
        use crate::thread_actions::detach;
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        if let Some(refused) = brain_refusal() {
            return Err(refused);
        }
        let missing = || Refusal::new(Reason::ThreadNotFound, "thread not found");
        let store = self.host.inner.store.clone();
        let card = store.card(&self.id).ok_or_else(missing)?;
        let running = !matches!(self.phase, Phase::Idle)
            || self.preparing
            || self.host.is_thread_running(&self.id);
        detach::decide(&card, running, ceiling.as_ref())?;
        let owner = detach::link_owner(&card).ok_or_else(missing)?;
        if crate::bot::capabilities::passes_limits_on(&self.host, &owner) {
            return Err(crate::thread_actions::refuse(detach::CARRIES_LIMITS.into()));
        }
        // Private connector content is followed over the link: keep the mark on both ends.
        self.host.carry_private_output(&owner, &self.id);
        let seq = store.last_seq(&owner).unwrap_or(0);
        let dispatch = self.host.inner.mesh.remote_dispatch();
        let card = dispatch.cut_local_launch(&self.id, seq, || {
            let mut refused = missing();
            let written = self.host.append_decided(&self.id, |card| {
                match detach::decide(card, running, ceiling.as_ref()) {
                    Ok(change) => return vec![LogEvent::ThreadChanged(Box::new(change))],
                    Err(refusal) => refused = refusal,
                }
                Vec::new()
            });
            match written {
                Ok(appended) => appended.map(|a| a.card).ok_or(refused),
                Err(err) => Err(self.write_failed(&err, OnRefused::Refuse)),
            }
        })?;
        self.parent = None;
        self.host.runtime_update(&self.id, |rt| {
            rt.parent = None;
            rt.kind = Some(card.kind.clone());
        });
        self.host.detach_child_waiters(&self.id);
        // An idle worker's engine session was briefed as a child: the next turn starts afresh.
        if matches!(self.phase, Phase::Idle) && self.session.is_some() {
            self.stop_session("detached").await;
        }
        Ok(card)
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

    pub(super) fn check_queue_cas(&self, expected: Option<u64>) -> Result<(), Refusal> {
        let current = self.host.queue_revision(&self.id);
        goat2_host_ports::core::queue_revision::check_queue_revision_cas(current, expected).map_err(
            |err| Refusal {
                code: Reason::QueueRevisionMismatch,
                message: err.message,
                passing: false,
                details: err.details,
            },
        )
    }

    pub(super) async fn edit_queue_inner(&mut self, edit: QueueEdit) -> Result<(), Refusal> {
        let expected_rev = match &edit {
            QueueEdit::Edit {
                expected_queue_revision,
                ..
            }
            | QueueEdit::Cancel {
                expected_queue_revision,
                ..
            }
            | QueueEdit::Reorder {
                expected_queue_revision,
                ..
            } => *expected_queue_revision,
            QueueEdit::PromoteToSteer { .. } => None,
        };
        self.check_queue_cas(expected_rev)?;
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
            QueueEdit::Edit { input_id, text, .. } => {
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
            QueueEdit::Cancel { input_id, .. } => {
                let q = pending
                    .iter()
                    .find(|q| q.input_id == input_id)
                    .ok_or_else(not_queued)?;
                crate::core::queue_policy::editable(q, None)?;
                let events = vec![LogEvent::InputChanged(InputChanged {
                    cancelled: Some(true),
                    ..change(input_id.clone())
                })];
                self.write_command_async(events).await?;
                // A cancelled continuation is gone: its key is never started.
                self.continuations.retain(|(id, _)| *id != input_id);
                // Discarding the last held queued input clears the Stop hold so future wakes
                // are not silently stuck behind an empty queue.
                if self.held && self.pending().is_empty() {
                    self.set_held(false);
                }
                return Ok(());
            }
            QueueEdit::Reorder { input_ids, .. } => {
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
        self.write_command_async(events).await?;
        Ok(())
    }

    // ------------------------------------------------------------------ session lifetime
}
