//! MCP `handoff.*` handlers (`read`, `create`, `withdraw`) and secret-handoff settlement helpers.

use goat2_contracts::limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    LogEvent, REQUEST_SECRET_DEFAULT_TIMEOUT_MS, RequestId, RequestKind, RequestOpened,
    RequestOrigin, RequestOutcome, RequestResolved, RequestSecret, RequestSecretDelivery,
    RequestSecretInput, SecretDelivery, SecretRequestKind, SecretRequestKindKnown, ThreadId,
};
use serde_json::json;

use super::helpers::{CloseSecretOnDrop, err, internal};
use crate::api::{
    Caller, ErrorCode, Handoff, HandoffObservation, HandoffWithdrawArgs, NextCall, SurfaceError,
    SurfaceResult,
};
use crate::core::Host;
use crate::util::new_id;

impl Host {
    async fn resolved_secret_outcome(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<RequestOutcome>, Box<SurfaceResult>> {
        if self.inner.store.fold(thread_id).is_some_and(|f| {
            f.open_requests
                .iter()
                .any(|r| r.request_id == *request_id && r.kind == RequestKind::Secret)
        }) {
            return Ok(None);
        }
        let lines = self.whole_log(thread_id).await?;
        Ok(lines.iter().rev().find_map(|l| match &l.event {
            LogEvent::RequestResolved(r) if r.request_id == *request_id => Some(r.outcome.clone()),
            _ => None,
        }))
    }

    async fn wait_for_secret_answer_confirm(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
        secret_rx: &mut tokio::sync::broadcast::Receiver<Option<ThreadId>>,
    ) {
        while self.has_in_flight_secret_answer(thread_id, request_id) {
            match secret_rx.recv().await {
                Ok(Some(_)) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Ok(None) | Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    }

    async fn finish_secret_handoff(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
        delivery: Option<SecretDelivery>,
        outcome: &RequestOutcome,
    ) -> SurfaceResult {
        match outcome {
            RequestOutcome::Saved => {
                let Some(secrets) = self.secret_requests() else {
                    return err(
                        ErrorCode::Internal,
                        "orchestration_error",
                        "The user saved the secret, but the secret store is not available.",
                    );
                };
                if delivery == Some(SecretDelivery::File) {
                    return match secrets.save_to_file(thread_id, request_id).await {
                        Ok(path) => SurfaceResult::ok(json!({
                            "status": "saved",
                            "requestId": request_id,
                            "file": path.to_string_lossy(),
                        })),
                        Err(e) => err(ErrorCode::Internal, "orchestration_error", e.to_string()),
                    };
                }
                match secrets.saved_ref(thread_id, request_id) {
                    Some(secret_ref) => SurfaceResult::ok(json!({
                        "status": "saved",
                        "requestId": request_id,
                        "secretRef": secret_ref.as_str(),
                    })),
                    None => err(
                        ErrorCode::Internal,
                        "orchestration_error",
                        "The user saved the secret, but it could not be read. Ask again with a new clientRequestId.",
                    ),
                }
            }
            RequestOutcome::Decline => SurfaceResult::ok(json!({
                "status": "declined",
                "note": "The user declined. Do not ask in chat or another way; explain what is blocked and continue without it.",
            })),
            RequestOutcome::Expired => SurfaceResult::ok(json!({
                "status": "timed_out",
                "note": "No answer in time. Do not ask in chat; ask again with a new clientRequestId only if the secret is still needed.",
            })),
            _ => SurfaceResult::ok(json!({
                "status": "cancelled",
                "note": "The card closed. Ask again with a new clientRequestId only if the secret is still needed.",
            })),
        }
    }

    pub(super) async fn op_handoff_read(
        &self,
        thread: &ThreadId,
        handoff_id: &str,
    ) -> Result<HandoffObservation, SurfaceError> {
        let store = self.inner.store.clone();
        let thread = thread.clone();
        let request_id = RequestId::new(handoff_id.to_owned());
        tokio::task::spawn_blocking(move || -> Result<_, Box<SurfaceError>> {
            if store.fold(&thread).is_some_and(|fold| {
                fold.open_requests
                    .iter()
                    .any(|request| request.request_id == request_id)
            }) {
                return Ok(HandoffObservation::Pending);
            }
            // No request-id history index exists. Search backwards only after the fold says it is
            // closed or missing; never ask the actor, which may be busy or have no active run.
            let mut before = store.last_seq(&thread).unwrap_or(0).saturating_add(1);
            let mut outcome = None;
            while before > 1 {
                let page = store.read_page_cursor(&thread, before, 256).map_err(|_| {
                    Box::new(SurfaceError::new(
                        ErrorCode::Unavailable,
                        "log_unreadable",
                        "Cannot read the handoff",
                        true,
                    ))
                })?;
                let (lines, has_more, first_seq) = page;
                let first = first_seq.filter(|first| *first < before);
                for line in lines.into_iter().rev() {
                    match line.event {
                        LogEvent::RequestResolved(resolved)
                            if resolved.request_id == request_id && outcome.is_none() =>
                        {
                            outcome = Some(resolved.outcome)
                        }
                        LogEvent::RequestOpened(opened) if opened.request_id == request_id => {
                            return Ok(match outcome {
                                None => HandoffObservation::Pending,
                                Some(
                                    goat2_contracts::RequestOutcome::Decline
                                    | goat2_contracts::RequestOutcome::Cancel
                                    | goat2_contracts::RequestOutcome::Expired
                                    | goat2_contracts::RequestOutcome::Withdrawn,
                                ) => HandoffObservation::Cancelled,
                                Some(_) => HandoffObservation::Unknown,
                            });
                        }
                        _ => {}
                    }
                }
                match first {
                    Some(first) if has_more => before = first,
                    _ => break,
                }
            }
            Err(Box::new(SurfaceError::new(
                ErrorCode::NotFound,
                "not_found",
                "This thread has no handoff with that id",
                false,
            )))
        })
        .await
        .map_err(|_| {
            SurfaceError::new(
                ErrorCode::Unavailable,
                "log_unreadable",
                "Cannot read the handoff",
                true,
            )
        })?
        .map_err(|error| *error)
    }

    /// `handoff.create` / `request_secret` (`goat_handoff_create`): opens a value-free secret
    /// request card (`RequestOpened` kind `secret`) in the caller's thread, or reports the
    /// status of an existing card named by `clientRequestId`. No secret value is ever stored in
    /// the log or returned here.
    pub(super) async fn op_handoff_create(
        &self,
        caller: &Caller,
        args: RequestSecretInput,
    ) -> SurfaceResult {
        // Cross-field checks from GOAT v1 `SecretRequestTool.ts:56-73`.
        if args.wait == Some(false) && args.client_request_id.is_none() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Pass clientRequestId with wait:false; call again with the same id to collect the answer.",
            );
        }
        let origin = match args.origin.as_deref() {
            None => None,
            Some(raw) => match crate::secrets::normalize_secret_origin(raw) {
                Some(normalized) => Some(normalized),
                None => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "origin must be an http(s) URL or origin.",
                    );
                }
            },
        };
        if matches!(
            args.kind,
            Some(SecretRequestKindKnown::Login | SecretRequestKindKnown::Card)
        ) && origin.is_none()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "A login or card request requires an http(s) origin.",
            );
        }
        if origin.is_some() && args.delivery == Some(RequestSecretDelivery::File) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "A sign-in secret goes to the browser page, not a file. Drop origin or delivery.",
            );
        }

        let mut secret_rx = self.subscribe_secret_events();
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };

        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "sec_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "handoff.create", key])
            )),
            None => RequestId::new(new_id("sec")),
        };
        let summary = clamp_chars(&args.label, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let context = clamp_chars(&args.reason, REQUEST_CONTEXT_MAX_CHARS);
        let secret_kind = match args.kind {
            Some(SecretRequestKindKnown::Login) => SecretRequestKind::Login,
            Some(SecretRequestKindKnown::Card) => SecretRequestKind::Card,
            Some(SecretRequestKindKnown::Code) => SecretRequestKind::Code,
            Some(SecretRequestKindKnown::Secret) | None => SecretRequestKind::Secret,
        };
        let delivery = match args.delivery {
            Some(RequestSecretDelivery::File) => Some(SecretDelivery::File),
            Some(RequestSecretDelivery::SecretRef) | None => None,
        };
        let expected_secret = RequestSecret {
            kind: secret_kind,
            label: args.label,
            reason: args.reason,
            placeholder: args.placeholder,
            delivery: delivery.clone(),
            site_origin: origin,
        };
        let handoff =
            |id: &RequestId, title: String, expires_at: Option<String>| SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    kind: "secret".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "handoff.create".to_owned(),
                },
                next: Some(NextCall {
                    after: "input".to_owned(),
                    path: "handoff.create".to_owned(),
                    args: None,
                }),
                cell_abort: None,
            };

        let mut owns_card = false;
        let mut opened_card: Option<RequestOpened> = None;
        if args.client_request_id.is_some() {
            if let Some(open) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
                f.open_requests
                    .into_iter()
                    .find(|r| r.request_id == request_id)
            }) {
                if open.secret.as_ref() != Some(&expected_secret) {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_mismatch",
                        "Key already used with different arguments",
                    );
                }
                if crate::core::secret_ledger::is_expired_at(&open, self.secret_now_ms()) {
                    drop(fenced);
                    crate::core::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                    let outcome = match self
                        .resolved_secret_outcome(&caller.thread_id, &request_id)
                        .await
                    {
                        Ok(Some(RequestOutcome::Saved)) => {
                            self.wait_for_secret_answer_confirm(
                                &caller.thread_id,
                                &request_id,
                                &mut secret_rx,
                            )
                            .await;
                            RequestOutcome::Saved
                        }
                        Ok(Some(outcome)) => outcome,
                        Ok(None) => RequestOutcome::Expired,
                        Err(e) => return *e,
                    };
                    return self
                        .finish_secret_handoff(&caller.thread_id, &request_id, delivery, &outcome)
                        .await;
                }
                if args.wait == Some(false) {
                    return handoff(&open.request_id, open.summary, open.expires_at);
                }
                opened_card = Some(open);
            } else {
                let lines = match self.whole_log(&caller.thread_id).await {
                    Ok(lines) => lines,
                    Err(e) => return *e,
                };
                let original = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
                    _ => None,
                });
                if let Some(opened) = original
                    && opened.secret.as_ref() != Some(&expected_secret)
                {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_mismatch",
                        "Key already used with different arguments",
                    );
                }
                if let Some(resolved) = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RequestResolved(r) if r.request_id == request_id => Some(r),
                    _ => None,
                }) {
                    if original.is_none() {
                        return err(
                            ErrorCode::Conflict,
                            "idempotency_mismatch",
                            "Key already used with different arguments",
                        );
                    }
                    drop(fenced);
                    if resolved.outcome == RequestOutcome::Saved {
                        self.wait_for_secret_answer_confirm(
                            &caller.thread_id,
                            &request_id,
                            &mut secret_rx,
                        )
                        .await;
                    }
                    return self
                        .finish_secret_handoff(
                            &caller.thread_id,
                            &request_id,
                            delivery,
                            &resolved.outcome,
                        )
                        .await;
                }
            }
        }

        let timeout_ms = args
            .timeout_ms
            .unwrap_or(REQUEST_SECRET_DEFAULT_TIMEOUT_MS)
            .min(goat2_contracts::REQUEST_SECRET_MAX_TIMEOUT_MS);
        let opened = match opened_card {
            Some(existing) => existing,
            None => {
                let expires_at = chrono::DateTime::from_timestamp_millis(
                    self.secret_now_ms() + timeout_ms as i64,
                )
                .unwrap_or_else(chrono::Utc::now)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let opened = RequestOpened {
                    computer_use_app: None,
                    opened_at: None,
                    request_id: request_id.clone(),
                    // Agent-initiated request: thread-level (`runId` null), like `request.ask`, so
                    // it does not mark `active_run_reached_engine` on a racing MCP call.
                    run_id: None,
                    item_id: None,
                    kind: RequestKind::Secret,
                    summary: summary.clone(),
                    context: Some(context),
                    options: None,
                    recommended: None,
                    item: None,
                    origin: Some(RequestOrigin::Agent),
                    expires_at: Some(expires_at),
                    secret: Some(expected_secret),
                    handoff: None,
                    code_cell_approval: None,
                };
                if let Err(e) = self.append(
                    &caller.thread_id,
                    vec![LogEvent::RequestOpened(opened.clone())],
                ) {
                    return internal(e);
                }
                owns_card = true;
                opened
            }
        };
        drop(fenced);

        if args.wait == Some(false) {
            return handoff(&opened.request_id, opened.summary, opened.expires_at);
        }

        // Wait event-driven for the person's answer, withdrawal, expiry, or run end (v1
        // `SecretRequestTool.ts:194-230`), with zero polling or sleeps.
        let _parked = self.park_caller(caller);
        let mut close_on_drop = CloseSecretOnDrop {
            host: self,
            thread_id: &caller.thread_id,
            request_id: &request_id,
            armed: owns_card,
        };
        let wait_ms = match crate::core::secret_ledger::remaining_until_expiry_ms(
            &opened,
            self.secret_now_ms(),
        ) {
            Some(remaining) => timeout_ms.min(remaining),
            None => timeout_ms,
        };
        let wait_result = tokio::time::timeout(std::time::Duration::from_millis(wait_ms), async {
            loop {
                if let Some(outcome) = self
                    .resolved_secret_outcome(&caller.thread_id, &request_id)
                    .await?
                {
                    if outcome == RequestOutcome::Saved
                        && self.has_in_flight_secret_answer(&caller.thread_id, &request_id)
                    {
                        // Wait for `SecretRequests::answer` to clear `unconfirmed` and drop its
                        // in-flight guard before handing out `saved_ref` / `save_to_file`.
                    } else {
                        return Ok::<RequestOutcome, Box<SurfaceResult>>(outcome);
                    }
                } else if self.is_shutting_down() || !self.is_caller_run_active(caller) {
                    crate::core::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Cancel,
                    );
                    return Ok(RequestOutcome::Cancel);
                } else if crate::core::secret_ledger::is_expired_at(&opened, self.secret_now_ms()) {
                    crate::core::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                    return Ok(RequestOutcome::Expired);
                }
                match secret_rx.recv().await {
                    Ok(Some(tid)) if tid == caller.thread_id => {}
                    Ok(Some(_)) => {}
                    Ok(None) | Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        crate::core::secret_ledger::close_secret_request_if_open(
                            self,
                            &caller.thread_id,
                            &request_id,
                            RequestOutcome::Cancel,
                        );
                        return Ok(RequestOutcome::Cancel);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
        })
        .await;

        let outcome = match wait_result {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(e)) => {
                close_on_drop.armed = false;
                return *e;
            }
            Err(_elapsed) => {
                if owns_card
                    || crate::core::secret_ledger::is_expired_at(&opened, self.secret_now_ms())
                {
                    crate::core::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                }
                match self
                    .resolved_secret_outcome(&caller.thread_id, &request_id)
                    .await
                {
                    Ok(Some(RequestOutcome::Saved)) => {
                        self.wait_for_secret_answer_confirm(
                            &caller.thread_id,
                            &request_id,
                            &mut secret_rx,
                        )
                        .await;
                        RequestOutcome::Saved
                    }
                    Ok(Some(outcome)) => outcome,
                    _ => RequestOutcome::Expired,
                }
            }
        };
        close_on_drop.armed = false;
        self.finish_secret_handoff(&caller.thread_id, &request_id, delivery, &outcome)
            .await
    }

    /// `handoff.withdraw` / `goat_handoff_withdraw` (v1 `Handoffs.withdraw`,
    /// `openHandoffEnds.ts:22-27`): withdraws an open request this thread asked for, leaving
    /// browser/computer-use handoffs and already-resolved requests untouched.
    pub(super) async fn op_handoff_withdraw(
        &self,
        caller: &Caller,
        args: HandoffWithdrawArgs,
    ) -> SurfaceResult {
        let handoff_id = args.handoff_id.trim();
        if handoff_id.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "handoffId is blank",
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let request_id = RequestId::new(handoff_id);
        let check_withdrawable = |req: &RequestOpened| -> Result<&'static str, Box<SurfaceResult>> {
            if req.kind == RequestKind::Handoff {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Computer use and browser tab requests keep their own flows and cannot be withdrawn here.",
                )));
            }
            let allowed_kind = matches!(
                req.kind,
                RequestKind::Secret
                    | RequestKind::Approval
                    | RequestKind::Question
                    | RequestKind::Decision
            );
            let allowed_origin = req.origin.is_none() || req.origin == Some(RequestOrigin::Agent);
            if !allowed_kind || !allowed_origin || req.run_id.is_some() || req.item_id.is_some() {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Only an open request this thread asked for can be withdrawn here.",
                )));
            }
            Ok(match req.kind {
                RequestKind::Secret => "handoff.create",
                _ => "request.ask",
            })
        };

        if let Some(open) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
            f.open_requests
                .into_iter()
                .find(|r| r.request_id == request_id)
        }) {
            let target_path = match check_withdrawable(&open) {
                Ok(path) => path,
                Err(refused) => return *refused,
            };
            let resolved = RequestResolved {
                request_id: open.request_id.clone(),
                outcome: RequestOutcome::Withdrawn,
                option_id: None,
                text: Some("Withdrawn by the agent.".to_owned()),
                answers: None,
            };
            if let Err(e) =
                self.append(&caller.thread_id, vec![LogEvent::RequestResolved(resolved)])
            {
                return internal(e);
            }
            return SurfaceResult::ok(json!({
                "handoff": {
                    "handoffId": open.request_id,
                    "kind": open.kind.as_str(),
                    "title": open.summary,
                    "state": "cancelled",
                    "targetPath": target_path,
                }
            }));
        }

        let lines = match self.whole_log(&caller.thread_id).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        if let Some(opened) = lines.iter().rev().find_map(|l| match &l.event {
            LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
            _ => None,
        }) {
            if let Err(refused) = check_withdrawable(opened) {
                return *refused;
            }
            return err(
                ErrorCode::Conflict,
                "conflict",
                "This handoff was already resolved and cannot be withdrawn.",
            );
        }

        err(
            ErrorCode::NotFound,
            "not_found",
            "No handoff with that handoffId exists in this thread.",
        )
    }
}
