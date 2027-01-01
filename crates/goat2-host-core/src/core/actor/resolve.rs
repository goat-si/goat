//! Actor methods: Resolving requests, organize, detach and queue edits.

use super::*;
use crate::screen::handoff_lease::is_captcha;

#[path = "resolve/organize.rs"]
mod organize;

pub(super) use organize::{check_runtime_mode_ceiling, runtime_mode_ceiling_refusal};

pub(in crate::core::actor) fn err_refusal<T>(
    code: Reason,
    msg: impl Into<String>,
) -> Result<T, Refusal> {
    Err(Refusal::new(code, msg))
}

pub(super) fn event_exceeds_blob_limit(event: &LogEvent) -> bool {
    serde_json::to_vec(event).map_or(true, |line| {
        line.len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES
    })
}

fn simple_resolution(
    request_id: RequestId,
    outcome: RequestOutcome,
    text: Option<String>,
) -> Resolution {
    Resolution {
        request_id,
        outcome,
        option_id: None,
        text,
        answers: None,
        answered_by: None,
    }
}

impl Actor {
    pub(in crate::core::actor) fn card(&self) -> Option<ThreadCard> {
        self.host.inner.store.card(&self.id)
    }

    pub(in crate::core::actor) fn fold(&self) -> Option<goat2_contracts::Fold> {
        self.host.inner.store.fold(&self.id)
    }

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
        let Some(fold) = self.fold() else {
            return;
        };
        let mut events =
            crate::cua::desk::close_person_cards(&self.id, &fold.open_requests, active);
        self.cancel_captchas(&fold.open_requests, &mut events);
        if !events.is_empty()
            && let Some(written) = self.append(events)
        {
            self.release_cancelled(&written);
        }
    }

    /// W2-B12: answers the one open approval a typed word is bound to (checks in host-ports).
    pub(super) async fn chat_approve(
        &mut self,
        cmd: goat2_host_ports::core::chat_approval::ChatApprovalCommand,
    ) -> Result<RequestOutcome, Refusal> {
        let open = self.fold().unwrap_or_default().open_requests;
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
        let r = simple_resolution(request_id, outcome.clone(), None);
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

    async fn answer_engine_request(
        &self,
        session: &Session,
        key: &str,
        answer: RequestAnswer,
        err_msg: &'static str,
    ) -> Result<(), Refusal> {
        // The engine's error text can name the key; neither the reply nor the log carries it.
        session
            .session
            .answer_request(key, answer)
            .await
            .map_err(|_| {
                tracing::warn!(thread = %self.id, "{err_msg}");
                Refusal::new(Reason::Internal, err_msg)
            })
    }

    fn outcome_allowed(&self, request: &RequestOpened, outcome: &RequestOutcome) -> bool {
        use RequestOutcome::{
            Accept, AcceptAlways, AcceptForSession, Answered, Cancel, Decided, Decline, Dropped,
            Resend,
        };
        match &request.kind {
            RequestKind::Resend => matches!(outcome, Resend | Dropped),
            RequestKind::Decision => matches!(outcome, Decided | Answered | Cancel),
            RequestKind::Approval => self.approval_outcome_allowed(request, outcome),
            RequestKind::Signin => matches!(
                outcome,
                Accept | AcceptForSession | AcceptAlways | Answered | Cancel | Decline
            ),
            RequestKind::Unknown(_) | RequestKind::UsageLimit => *outcome == Cancel,
            RequestKind::Handoff => matches!(outcome, Accept | Cancel),
            RequestKind::Secret => false,
            RequestKind::Question => matches!(outcome, Answered | Cancel | Decline),
        }
    }

    #[inline(never)]
    pub(super) fn resolve(&mut self, r: Resolution) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.resolve_inner(r))
    }

    pub(super) async fn resolve_inner(&mut self, r: Resolution) -> Result<(), Refusal> {
        if crate::bot::escalation::is_request(&r.request_id) && r.answered_by.is_some() {
            return err_refusal(
                Reason::NotAllowed,
                "this approval requires a person in the local app",
            );
        }
        let fold = self
            .fold()
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let request = fold
            .open_requests
            .into_iter()
            .find(|q| q.request_id == r.request_id)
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
            let expire = simple_resolution(
                r.request_id.clone(),
                RequestOutcome::Expired,
                card.then(|| "expired unanswered".to_owned()),
            );
            Box::pin(self.resolve(expire)).await?;
            return err_refusal(
                Reason::NotAllowed,
                if card {
                    "this computer use request expired before it was answered"
                } else {
                    "this ask expired before it was answered"
                },
            );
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
        if !expiring && !self.outcome_allowed(&request, &r.outcome) {
            return err_refusal(
                Reason::InvalidRequest,
                format!(
                    "outcome {:?} does not fit a {:?} request",
                    r.outcome, request.kind
                ),
            );
        }
        let words = crate::cua::desk_log::answer_words(&r.request_id);
        let screen = self.host.screen_state();
        screen.note_owner_words(&self.id, words, r.answered_by.is_none());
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
        let mut r = r;
        let captcha = is_captcha(&request);
        let screen = &self.host.inner.screen;
        let router = screen.engine_router().clone();
        let wake = if captcha && r.outcome == RequestOutcome::Accept {
            let source = router
                .checked(
                    &self.id,
                    &request,
                    r.answered_by.take().as_deref(),
                    screen.screen_relay(),
                    screen.browser_preview_frames(),
                )
                .map_err(|why| Refusal::new(Reason::NotAllowed, why))?;
            Some(source)
        } else {
            None
        };
        // A typed answer to a decision: words in `text` (trimmed, 1 to DECISION_ANSWER_MAX_CHARS
        // characters, as `decision.answer`'s `text`), never with an option or structured answers,
        // so the log and the asking thread read one answer.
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
                return err_refusal(
                    Reason::InvalidRequest,
                    format!(
                        "a typed answer to a decision is text of 1 to {max} characters, without optionId or answers"
                    ),
                );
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
        if event_exceeds_blob_limit(&LogEvent::RequestResolved(resolved.clone())) {
            return err_refusal(Reason::PayloadTooLarge, "the answer is larger than 64 KB");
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
            self.answer_engine_request(
                session,
                &key,
                RequestAnswer {
                    outcome,
                    text: None,
                    answers: None,
                },
                "the engine did not take the sign-in answer",
            )
            .await?;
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
            self.answer_engine_request(
                session,
                key,
                RequestAnswer {
                    outcome: r.outcome.clone(),
                    text: r.text.clone(),
                    answers: r.answers.clone(),
                },
                "the engine did not take the answer",
            )
            .await?;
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
            return err_refusal(
                Reason::NotAllowed,
                "the engine that asked has stopped; the request can only be cancelled",
            );
        }
        // An agent's own ask (MCP request.ask / decision.request): the answer, or that it was
        // withdrawn or expired, comes back as an input in v1's delivery format, written in the
        // same append as the resolution (one write; lane A's tail repair can still keep a
        // complete prefix of a torn append, so all-or-nothing is lane A's store contract).
        let item_questions = || {
            request
                .item_id
                .as_ref()
                .map(|id| crate::bot::asks::questions_of(&self.host, &self.id, id))
                .unwrap_or_default()
        };
        let followup = |text| NewInput::system(text, format!("answer:{}", r.request_id));
        let answer_input = if let Some(from) = wake {
            Some(NewInput {
                from,
                mode: Some(InputMode::Followup),
                ..followup(crate::screen::handoff_lease::WAKE.into())
            })
        } else if message_mode && r.outcome == RequestOutcome::Answered {
            let questions = request.restart_questions.clone().unwrap_or_else(|| {
                request
                    .item
                    .as_ref()
                    .and_then(|item| match &item.body {
                        TurnItemBody::UserInputRequest { questions, .. } => Some(questions.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(item_questions)
            });
            let text = crate::core::restart_recovery_helpers::message_answer(
                &questions,
                r.answers.as_ref(),
                r.text.as_deref(),
            )
            .ok_or_else(|| {
                Refusal::new(Reason::InvalidRequest, "the question or answer is missing")
            })?;
            let mut input = followup(text);
            if r.answered_by.is_some() {
                input.created_by = Some(goat2_contracts::Actor::Agent);
                input.creation_source = Some(goat2_contracts::CreationSource::Mcp);
            } else {
                input.from = InputSource::User;
            }
            input.mode = Some(InputMode::Followup);
            Some(input)
        } else if late_card_answer
            || (!captcha
                && crate::bot::asks::is_agent_ask(&request)
                && !matches!(request.kind, RequestKind::Resend | RequestKind::Signin))
        {
            let questions = item_questions();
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
                ..followup(text)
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
            use std::sync::atomic::{AtomicBool, Ordering};
            let refused_request_closed = Arc::new(AtomicBool::new(false));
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
                    refused_flag.store(true, Ordering::Release);
                    return Vec::new();
                }
                let mut events = Vec::new();
                if answered_engine_question && card.snoozed_until.is_some() {
                    events.push(LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            snoozed_until: Some(None),
                            snoozed_at: card.snoozed_at.as_ref().map(|_| None),
                            ..Default::default()
                        },
                    )));
                }
                events.push(LogEvent::RequestResolved(resolved_owned.clone()));
                events
            })
            .await
            .map_err(|err| {
                if refused_request_closed.load(Ordering::Acquire) {
                    Refusal::new(Reason::RequestNotFound, "request is not open")
                } else {
                    err
                }
            })?;
        }
        if captcha {
            router.handoffs.resolved(&self.id, &r.request_id);
        }
        if request.kind == RequestKind::Signin {
            self.preserved_signins.retain(|id| id != &r.request_id);
            self.host.forget_signin_link(&r.request_id);
        }
        Ok(())
    }
}
