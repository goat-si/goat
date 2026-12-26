//! handoff.create and handoff.withdraw: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl McpSurface {
    /// The [McpHost::handoff_create] effect.
    pub(super) async fn mcp_handoff_create(
        &self,
        caller: &Caller,
        args: RequestSecretInput,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .personal_vaults
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot access personal vaults.",
            );
        }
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
                    approval: None,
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
            if let Some(open) = self.store().fold(&caller.thread_id).and_then(|f| {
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
                        .finish_secret_handoff(caller, &request_id, delivery, &outcome)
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
                        .finish_secret_handoff(caller, &request_id, delivery, &resolved.outcome)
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
                if expected_secret.kind == SecretRequestKind::Login
                    && let Some(origin_str) = expected_secret.site_origin.as_deref()
                {
                    let has_saved = self
                        .data_dir()
                        .and_then(|dir| {
                            crate::secrets::ManagedSecretsVault::open(
                                dir.join("secrets"),
                                crate::secrets::system_clock(),
                            )
                            .ok()
                        })
                        .is_some_and(|vault| {
                            crate::screen::login_handoff_guard::vault_has_matching_saved_login(
                                &vault, origin_str,
                            )
                        });
                    if has_saved {
                        let has_recent_fill =
                            crate::screen::login_handoff_guard::has_recent_fill_login_attempt(
                                caller.thread_id.as_str(),
                                origin_str,
                            );
                        if let Err(refused) =
                            crate::screen::login_handoff_guard::evaluate_login_handoff_guard(
                                &crate::screen::login_handoff_guard::LoginHandoffGuardInput {
                                    origin: origin_str,
                                    has_matching_saved_login: true,
                                    has_recent_fill_login_attempt: has_recent_fill,
                                    reason: Some(expected_secret.reason.as_str()),
                                },
                            )
                        {
                            return err(ErrorCode::InvalidRequest, refused.code, &refused.message);
                        }
                    }
                }
                let expires_at = chrono::DateTime::from_timestamp_millis(
                    self.secret_now_ms() + timeout_ms as i64,
                )
                .unwrap_or_else(chrono::Utc::now)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let opened = RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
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
        self.finish_secret_handoff(caller, &request_id, delivery, &outcome)
            .await
    }

    /// The [McpHost::handoff_withdraw] effect.
    pub(super) async fn mcp_handoff_withdraw(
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
            // Owner ruling I-8: absent origin means engine. Only agent-opened thread-level
            // requests are withdrawable; `request.ask { kind: "question", questions: [...] }`
            // attaches a timeline `item_id` while staying `origin: Agent` and `run_id: None`.
            let is_agent_origin = crate::bot::asks::is_agent_ask(req);
            let allowed_item_id = req.item_id.is_none() || req.kind == RequestKind::Question;
            if !allowed_kind
                || !is_agent_origin
                || req.run_id.is_some()
                || !allowed_item_id
                || req.item.is_some()
                || req.resumed_after_restart == Some(true)
                || req.response_mode == Some(goat2_contracts::RequestResponseMode::Message)
            {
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

        // Bounded CAS loop against `card_cursor` so a concurrent user resolution via
        // `actor::resolve_inner` (which does not take `fence_lock`) can never be overwritten
        // by a duplicate `RequestResolved(Withdrawn)`.
        const MAX_WITHDRAW_CAS_ATTEMPTS: usize = 8;
        let mut cas_exhausted = false;
        for _ in 0..MAX_WITHDRAW_CAS_ATTEMPTS {
            let Some(card) = self.store().card(&caller.thread_id) else {
                cas_exhausted = false;
                break;
            };
            let cursor = goat2_host_core::store::card_cursor(&card);
            let fold = match self.store().fold_checked(&caller.thread_id) {
                Ok(Some(fold)) => fold,
                Ok(None) => {
                    cas_exhausted = false;
                    break;
                }
                Err(e) => return internal(e),
            };
            let Some(open) = fold
                .open_requests
                .into_iter()
                .find(|r| r.request_id == request_id)
            else {
                cas_exhausted = false;
                break;
            };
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
            match self.append_if(
                &caller.thread_id,
                &cursor,
                vec![LogEvent::RequestResolved(resolved)],
            ) {
                Ok(Some(_)) => {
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
                Ok(None) => {
                    cas_exhausted = true;
                    continue;
                }
                Err(e) => return internal(e),
            }
        }
        if cas_exhausted {
            return SurfaceResult::err(
                ErrorCode::Conflict,
                "conflict",
                "The thread updated concurrently; retry withdrawing the handoff.",
                true,
            );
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

#[cfg(test)]
#[path = "handoff_saved_login_tests.rs"]
mod saved_login_tests;
