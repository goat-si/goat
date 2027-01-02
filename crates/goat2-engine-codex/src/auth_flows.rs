use super::*;

/// A sign-in URL GOAT shows: the contract's SignInUrl rule and a WHATWG http(s) URL.
fn sign_in_url(url: String) -> Option<String> {
    goat2_contracts::serde_util::sign_in_url::check(&url).ok()?;
    let parsed = url::Url::parse(&url).ok()?;
    matches!(parsed.scheme(), "http" | "https").then_some(url)
}

/// The browser or device-code interaction from Codex's login answer; None when it does not
/// match the pinned LoginAccountResponse or its URL is not a usable sign-in URL.
fn interaction(
    flow_id: &str,
    method: &str,
    answer: &Value,
    allow_loopback_callback: bool,
) -> Option<(String, ProviderAuthInteraction)> {
    let text = |key: &str| answer.get(key)?.as_str().map(str::to_string);
    let login_id = text("loginId").filter(|id| !id.is_empty())?;
    match (method, answer.get("type")?.as_str()?) {
        (METHOD_CHATGPT, "chatgpt") => Some((
            login_id,
            ProviderAuthInteraction::Browser {
                id: flow_id.into(),
                requires_consent: false,
                // Codex's own login server finishes the login; advertise manual/relayed callback
                // completion ONLY when socket-ownership verification is supported (or explicitly
                // disabled in an in-process mock-server test).
                accepts_callback: allow_loopback_callback
                    .then(|| crate::auth_callback::loopback_callback(&text("authUrl")?))
                    .flatten()
                    .map(|_| true),
                url: sign_in_url(text("authUrl")?)?,
            },
        )),
        (METHOD_DEVICE_CODE, "chatgptDeviceCode") => Some((
            login_id,
            ProviderAuthInteraction::DeviceCode {
                id: flow_id.into(),
                url: sign_in_url(text("verificationUrl")?)?,
                user_code: text("userCode").filter(|c| !c.is_empty())?,
            },
        )),
        _ => None,
    }
}

/// An unguessable flow id (v1 uses a random UUID v4).
fn flow_id() -> String {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    let filled = {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .is_ok()
    };
    #[cfg(not(unix))]
    let filled = false;
    if !filled {
        // Windows is Part 2: a time and address mix, unique within the process.
        use std::hash::{BuildHasher, Hasher};
        for chunk in bytes.chunks_mut(8) {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0),
            );
            chunk.copy_from_slice(&h.finish().to_le_bytes()[..chunk.len()]);
        }
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

impl AuthFlows {
    /// Credential rejection tracker shared with sessions for this factory.
    pub fn rejections(&self) -> &Arc<Rejections> {
        &self.rejected
    }

    /// Grant coordinator tracking pending gateway logins and revocation epochs.
    pub fn grants(&self) -> &Arc<crate::auth_hygiene::GrantCoordinator> {
        &self.grants
    }

    /// Read gateway OAuth policy and readiness (`account/gatewayOAuth/read`).
    pub async fn gateway_oauth_read(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        params: Option<crate::protocol::client::GatewayOAuthReadParams>,
    ) -> Result<crate::protocol::client::GatewayOAuthReadResponse, EngineError> {
        let codex = Codex::open(options, target)
            .await
            .map_err(EngineError::Unavailable)?;
        let wire = match params {
            Some(p) => serde_json::to_value(p).unwrap_or(Value::Null),
            None => Value::Null,
        };
        let res = codex
            .call_result(methods::ACCOUNT_GATEWAY_OAUTH_READ, wire)
            .await;
        codex.close().await;
        let value = res.map_err(|_| EngineError::Unavailable(FAILED.into()))?;
        serde_json::from_value(value).map_err(|e| EngineError::Transport(e.to_string()))
    }

    /// Start gateway OAuth login (`account/gatewayOAuth/login`) and keep the process alive while pending.
    pub async fn gateway_oauth_login(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        params: Option<crate::protocol::client::GatewayOAuthLoginParams>,
    ) -> Result<crate::protocol::client::GatewayOAuthLoginResponse, EngineError> {
        let codex = Codex::open(options, target)
            .await
            .map_err(EngineError::Unavailable)?;
        let wire = match params {
            Some(p) => serde_json::to_value(p).unwrap_or(Value::Null),
            None => Value::Null,
        };
        let res = codex
            .call_result(methods::ACCOUNT_GATEWAY_OAUTH_LOGIN, wire)
            .await;
        let value = match res {
            Ok(v) => v,
            Err(_) => {
                codex.close().await;
                return Err(EngineError::Unavailable(FAILED.into()));
            }
        };
        let parsed: crate::protocol::client::GatewayOAuthLoginResponse =
            match serde_json::from_value(value) {
                Ok(p) => p,
                Err(e) => {
                    codex.close().await;
                    return Err(EngineError::Transport(e.to_string()));
                }
            };
        if let Some(prompt) = &parsed.prompt {
            self.grants
                .register_gateway_login(target.instance_id.as_str(), prompt.login_id.clone());
            let prev = self
                .gateway_sessions
                .lock()
                .await
                .insert(target.instance_id.as_str().to_owned(), codex);
            if let Some(old) = prev {
                old.close().await;
            }
        } else {
            codex.close().await;
        }
        Ok(parsed)
    }

    /// Cancel an active gateway OAuth login (`account/gatewayOAuth/cancel`) on its live process.
    pub async fn gateway_oauth_cancel(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
    ) -> Result<crate::protocol::client::GatewayOAuthCancelResponse, EngineError> {
        let existing = self
            .gateway_sessions
            .lock()
            .await
            .remove(target.instance_id.as_str());
        self.grants
            .finish_gateway_login(target.instance_id.as_str(), None);
        let codex = match existing {
            Some(c) => c,
            None => Codex::open(options, target)
                .await
                .map_err(EngineError::Unavailable)?,
        };
        let res = codex
            .call_result(methods::ACCOUNT_GATEWAY_OAUTH_CANCEL, Value::Null)
            .await;
        codex.close().await;
        let _ = res.map_err(|_| EngineError::Unavailable(FAILED.into()))?;
        Ok(crate::protocol::client::GatewayOAuthCancelResponse {})
    }

    fn slot(&self, instance: &ProviderInstanceId) -> Arc<Slot> {
        Arc::clone(
            lock(&self.slots)
                .entry(instance.as_str().to_string())
                .or_default(),
        )
    }

    /// The methods, naming the instance's ChatGPT account when Codex can read it.
    pub async fn methods(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
    ) -> Vec<ProviderAuthMethod> {
        let email = match Codex::open(options, target).await {
            Ok(codex) => {
                let email = codex.account_email().await;
                codex.close().await;
                email
            }
            Err(_) => None,
        };
        let redact = redactor(options, target);
        methods(email.map(|e| redact.apply(&e)))
    }

    /// v1 `providerAuthFlow.start`: the starting state now, then waiting, verifying and the end
    /// on `updates`; the sender is dropped after the end. One deadline, set here, bounds the whole
    /// flow (v1 times out the scoped flow).
    pub async fn start(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        let instance = target.instance_id.clone();
        let method = method_id.unwrap_or_else(|| METHOD_CHATGPT.into());
        if ![METHOD_CHATGPT, METHOD_DEVICE_CODE, METHOD_API_KEY].contains(&method.as_str()) {
            return Ok(state(
                &instance,
                ProviderAuthPhase::Failed,
                None,
                None,
                UNKNOWN_METHOD,
                None,
            ));
        }
        let slot = self.slot(&instance);
        let _op = slot.op.lock().await;
        let id = flow_id();
        if slot.writer_lingers() {
            return Err(EngineError::Unavailable(STILL_ENDING.into()));
        }
        // v1 providerAuthFlow timeoutMs (300 s by default).
        let deadline = Instant::now() + options.auth_timeout;
        let expires_at =
            format_rfc3339_ms(goat2_engine_api::now_ms() + options.auth_timeout.as_millis() as i64);
        let (stop, mut stopped) = oneshot::channel();
        let group = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (key, key_rx) = if method == METHOD_API_KEY {
            let (tx, rx) = oneshot::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        {
            let mut flow = lock(&slot.flow);
            if flow.is_some() {
                return Err(EngineError::Unavailable(IN_PROGRESS.into()));
            }
            *flow = Some(Flow {
                id: id.clone(),
                updates,
                stop: Some(stop),
                task: None,
                key,
                group: Arc::clone(&group),
                callback: None,
                completing: false,
            });
        }
        let task = {
            let slot = Arc::clone(&slot);
            let group = Arc::clone(&group);
            let rejected = Arc::clone(&self.rejected);
            let options = options.clone();
            let target = target.clone();
            let id = id.clone();
            let expires_at = expires_at.clone();
            tokio::spawn(async move {
                let instance = target.instance_id.clone();
                let expired = || {
                    state(
                        &instance,
                        ProviderAuthPhase::Failed,
                        Some(&id),
                        None,
                        EXPIRED,
                        None,
                    )
                };
                let failed = |message: &str| {
                    state(
                        &instance,
                        ProviderAuthPhase::Failed,
                        Some(&id),
                        None,
                        message,
                        None,
                    )
                };
                // Reap the process group before releasing the flow on every exit. A canceller
                // already sent the terminal state and waits here. For API keys, start Codex only
                // after receiving the key.
                let key = match key_rx {
                    None => None,
                    Some(key_rx) => {
                        slot.publish(
                            &id,
                            state(
                                &instance,
                                ProviderAuthPhase::Waiting,
                                Some(&id),
                                Some(&expires_at),
                                WAITING,
                                Some(ProviderAuthInteraction::Credentials {
                                    id: id.clone(),
                                    fields: vec![ProviderCredentialField {
                                        name: API_KEY_FIELD.into(),
                                        label: "API key".into(),
                                        secret: true,
                                    }],
                                }),
                            ),
                        );
                        tokio::select! {
                            biased;
                            _ = &mut stopped => return,
                            _ = tokio::time::sleep_until(deadline) => return slot.finish(&id, expired()),
                            key = key_rx => match key {
                                Ok(key) => Some(key),
                                // The flow was ended without a key.
                                Err(_) => return,
                            },
                        }
                    }
                };
                let mut change = rejected.begin_change(instance.as_str());
                let mut codex = match Codex::open_watching(
                    &options,
                    &target,
                    Some(deadline),
                    Some(&mut stopped),
                    |pgid| {
                        group.store(pgid, std::sync::atomic::Ordering::SeqCst);
                        change.watch(pgid);
                    },
                )
                .await
                {
                    Ok(codex) => codex,
                    Err(message) if message == CANCELLED => return,
                    Err(message) if message == EXPIRED => return slot.finish(&id, expired()),
                    Err(message) => return slot.finish(&id, failed(&message)),
                };
                let end = tokio::select! {
                    biased;
                    _ = &mut stopped => None,
                    _ = tokio::time::sleep_until(deadline) => Some(expired()),
                    end = async {
                        match key {
                            Some(key) => run_api_key(&mut codex, &target, &id, key).await,
                            None => {
                                let allow_cb = !options.verify_callback_owner
                                    || goat2_engine_api::loopback_callback::owner_verification_supported();
                                run(&mut codex, &target, &id, &method, &expires_at, &slot, allow_cb)
                                    .await
                            }
                        }
                    } => Some(end),
                };
                // The process group has ended before the flow is released, so no old login can
                // still write credentials once a new flow or a logout may run.
                codex.close().await;
                change.finish(
                    end.as_ref()
                        .is_some_and(|e| e.phase == ProviderAuthPhase::Succeeded),
                );
                if let Some(end) = end {
                    slot.finish(&id, end);
                }
            })
        };
        if let Some(flow) = lock(&slot.flow).as_mut()
            && flow.id == id
        {
            flow.task = Some(task);
        }
        Ok(state(
            &instance,
            ProviderAuthPhase::Starting,
            Some(&id),
            Some(&expires_at),
            STARTING,
            None,
        ))
    }

    /// v1 `providerAuthFlow.cancel`: the flow ends (its Codex with it, which ends Codex's login);
    /// the cancelled state is the answer and also the stream's last state before it closes.
    pub async fn cancel(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let instance = target.instance_id.clone();
        let slot = self.slot(&instance);
        let _op = slot.op.lock().await;
        let cancelled = state(
            &instance,
            ProviderAuthPhase::Cancelled,
            Some(flow_id),
            None,
            CANCELLED,
            None,
        );
        // On the stream too, after anything already queued, so the stream always ends with the
        // terminal phase (engine API stream rule; v1 publishes the cancellation).
        slot.end(
            Some(flow_id),
            Some(cancelled.clone()),
            options.kill_grace + STOP_MARGIN,
        )
        .await
        .map_err(|_| EngineError::Unavailable(NOT_ACTIVE.into()))?;
        Ok(cancelled)
    }

    /// Send a nonempty key only to the matching flow and interaction. Invalid replies leave it
    /// waiting. Never include the key in state, errors or logs.
    pub async fn respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        let refuse = |message: &str| Err(EngineError::Unavailable(message.into()));
        let instance = target.instance_id.clone();
        let slot = self.slot(&instance);
        let _op = slot.op.lock().await;
        let mut flow = lock(&slot.flow);
        let Some(active) = flow.as_mut().filter(|f| f.id == flow_id) else {
            return refuse(NOT_ACTIVE);
        };
        if interaction_id != flow_id {
            return refuse(INTERACTION_GONE);
        }
        let ProviderAuthResponse::Credentials { values } = response else {
            return refuse(ENTER_KEY);
        };
        let key = values
            .get(API_KEY_FIELD)
            .map(|k| k.trim().to_string())
            .unwrap_or_default();
        // v1 ProviderAuthResponse bound (16384 UTF-16 units), kept here too for callers that
        // do not come through the wire decoder.
        if key.is_empty() || key.encode_utf16().count() > 16384 {
            return refuse(ENTER_KEY);
        }
        let Some(sender) = active.key.take() else {
            return refuse(RESPONSE_IN_PROGRESS);
        };
        if sender.send(key).is_err() {
            return refuse(NOT_ACTIVE);
        }
        let verifying = state(
            &instance,
            ProviderAuthPhase::Verifying,
            Some(flow_id),
            None,
            VERIFYING,
            None,
        );
        let _ = active.updates.send(verifying.clone());
        Ok(verifying)
    }

    /// Relay the matching browser callback to Codex once and return the verifying state. Other
    /// sign-ins leave the flow waiting. Never log the address because it contains the sign-in code.
    pub async fn complete(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let refuse = |message: &str| Err(EngineError::Unavailable(message.into()));
        let instance = target.instance_id.clone();
        let slot = self.slot(&instance);
        let (callback, request, owner) = {
            let _op = slot.op.lock().await;
            let mut flow = lock(&slot.flow);
            let Some(active) = flow.as_mut().filter(|f| f.id == flow_id) else {
                return refuse(NOT_ACTIVE);
            };
            let Some(callback) = active.callback.clone() else {
                return refuse(NO_CALLBACK);
            };
            if active.completing {
                return refuse(RESPONSE_IN_PROGRESS);
            }
            let Some(request) = crate::auth_callback::checked_target(callback_url, &callback)
            else {
                return refuse(WRONG_CALLBACK);
            };
            let owner = if options.verify_callback_owner {
                let pgid = active.group.load(std::sync::atomic::Ordering::SeqCst);
                if pgid == 0 {
                    return refuse(CALLBACK_FAILED);
                }
                Some(crate::auth_callback::ListenerOwner {
                    pid: pgid,
                    pgid: Some(pgid),
                })
            } else {
                None
            };
            active.completing = true;
            (callback, request, owner)
        };
        if crate::auth_callback::deliver(&callback, &request, owner)
            .await
            .is_err()
        {
            if let Some(active) = lock(&slot.flow).as_mut().filter(|f| f.id == flow_id) {
                active.completing = false;
            }
            return refuse(CALLBACK_FAILED);
        }
        let verifying = state(
            &instance,
            ProviderAuthPhase::Verifying,
            Some(flow_id),
            None,
            VERIFYING,
            None,
        );
        // Only while the flow is still the active one: a flow that ended during the delivery
        // already sent its terminal state, and nothing may follow it on its stream.
        slot.publish(flow_id, verifying.clone());
        Ok(verifying)
    }

    /// v1 `providerAuthFlow.logout`: a running flow ends first (its stream gets the cancelled state
    /// and closes, its Codex has ended), then Codex signs the instance out, within a bound so the
    /// host always gets an answer.
    pub async fn logout(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
    ) -> Result<ProviderAuthState, EngineError> {
        let instance = target.instance_id.clone();
        let slot = self.slot(&instance);
        let _op = slot.op.lock().await;
        let active_id = lock(&slot.flow).as_ref().map(|f| f.id.clone());
        if let Some(id) = active_id {
            let last = state(
                &instance,
                ProviderAuthPhase::Cancelled,
                Some(&id),
                None,
                CANCELLED,
                None,
            );
            let _ = slot
                .end(Some(&id), Some(last), options.kill_grace + STOP_MARGIN)
                .await;
        }
        if slot.writer_lingers() {
            return Ok(state(
                &instance,
                ProviderAuthPhase::Failed,
                None,
                None,
                STILL_ENDING,
                None,
            ));
        }
        // Cancel any pending gateway OAuth logins on their live process and revoke grant-bound sessions.
        let revocation = self.grants.on_logout(instance.as_str());
        if let Some(live_gw) = self.gateway_sessions.lock().await.remove(instance.as_str()) {
            let cancel_until = Instant::now() + LOGOUT_TIMEOUT;
            let _ = timeout_at(
                cancel_until,
                live_gw.call(methods::ACCOUNT_GATEWAY_OAUTH_CANCEL, Value::Null),
            )
            .await;
            live_gw.close().await;
        }
        // Codex may remove the credentials: turns overlapping this count for nothing. Its Codex
        // is always ended and reaped, also after a timeout, before the change closes.
        let mut change = self.rejected.begin_change(instance.as_str());
        let deadline = Instant::now() + LOGOUT_TIMEOUT;
        let signed_out = match Codex::open_watching(options, target, Some(deadline), None, |pgid| {
            change.watch(pgid)
        })
        .await
        {
            Err(_) => false,
            Ok(codex) => {
                if !revocation.cancelled_gateway_logins.is_empty() {
                    let _ = timeout_at(
                        deadline,
                        codex.call(methods::ACCOUNT_GATEWAY_OAUTH_CANCEL, Value::Null),
                    )
                    .await;
                }
                let done = matches!(
                    timeout_at(deadline, codex.call(methods::ACCOUNT_LOGOUT, json!({}))).await,
                    Ok(Some(_))
                );
                codex.close().await;
                done
            }
        };
        change.finish(signed_out);
        let (phase, message) = if signed_out {
            (ProviderAuthPhase::Idle, SIGNED_OUT)
        } else {
            (ProviderAuthPhase::Failed, SIGN_OUT_FAILED)
        };
        Ok(state(&instance, phase, None, None, message, None))
    }

    /// Ask Codex to refresh via `account/read { refreshToken: true }` so it retains sole ownership
    /// of tokens and `auth.json`. Serialize with sign-in and logout in this home under
    /// [Rejections::begin_change].
    pub async fn refresh_account(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
    ) -> Result<RefreshOutcome, (RefreshErrorKind, String)> {
        self.refresh_account_with(options, target, None).await
    }

    /// Confirm a refused sign-in via [Self::refresh_account].
    /// [CredentialChange::finish_confirmed_since] gives newer turns and credential changes priority.
    /// Return whether the instance is clear.
    pub async fn confirm_sign_in(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
    ) -> bool {
        let since = self.rejected.ticket();
        let refreshed = matches!(
            self.refresh_account_with(options, target, Some(since))
                .await,
            Ok(RefreshOutcome::Refreshed { .. })
        );
        refreshed && !self.rejected.contains(target.instance_id.as_str())
    }

    /// `confirm_since`: None for a proactive refresh (a confirmed refresh clears the mark at
    /// once), Some(ticket) for [Self::confirm_sign_in].
    async fn refresh_account_with(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        confirm_since: Option<u64>,
    ) -> Result<RefreshOutcome, (RefreshErrorKind, String)> {
        let instance = target.instance_id.clone();
        let slot = self.slot(&instance);
        let _op = slot.op.lock().await;
        if slot.writer_lingers() {
            return Err((RefreshErrorKind::Transient, STILL_ENDING.into()));
        }
        // A running sign-in's Codex may write the instance's credentials at any moment: a second
        // Codex on the same home must not refresh them underneath it.
        if lock(&slot.flow).is_some() {
            return Err((RefreshErrorKind::Transient, IN_PROGRESS.into()));
        }
        let redact = redactor(options, target);
        let scrub = |raw: &str| goat2_secret_redaction::redact_text(&redact.apply(raw));
        let mut change = self.rejected.begin_change(instance.as_str());
        let codex = match Codex::open_watching(options, target, None, None, |pgid| {
            change.watch(pgid)
        })
        .await
        {
            Ok(codex) => codex,
            Err(message) => {
                change.finish(false);
                return Err((RefreshErrorKind::Transient, scrub(&message)));
            }
        };
        let result = match codex
            .call_result(methods::ACCOUNT_READ, json!({"refreshToken": true}))
            .await
        {
            Ok(answer) => match answer.get("account") {
                Some(account) if account.is_object() => {
                    if account.get("type").and_then(Value::as_str) == Some("chatgpt") {
                        let email = account
                            .get("email")
                            .and_then(Value::as_str)
                            .filter(|e| !e.is_empty())
                            .map(|e| redact.apply(e));
                        let grant_id = account
                            .get("accountId")
                            .and_then(Value::as_str)
                            .or_else(|| account.get("email").and_then(Value::as_str));
                        self.grants.on_token_refresh(instance.as_str(), grant_id);
                        Ok(RefreshOutcome::Refreshed { email })
                    } else {
                        Ok(RefreshOutcome::NotChatGpt)
                    }
                }
                _ => Err((RefreshErrorKind::Permanent, REFRESH_FAILED.into())),
            },
            Err(CallFailure::Timeout) => {
                Err((RefreshErrorKind::Transient, "refresh timeout".into()))
            }
            Err(CallFailure::Transport(msg)) => Err((RefreshErrorKind::Transient, scrub(&msg))),
            Err(CallFailure::Rpc { code, message }) => {
                let kind = classify_refresh_error(Some(code), &message);
                Err((kind, REFRESH_FAILED.into()))
            }
        };
        codex.close().await;
        let confirmed = matches!(result, Ok(RefreshOutcome::Refreshed { .. }));
        match confirm_since {
            Some(since) if confirmed => change.finish_confirmed_since(since),
            Some(_) => change.finish(false),
            None => change.finish(confirmed),
        }
        result
    }

    /// Call [Self::refresh_account] only inside the skew window. Retry transient failures at the
    /// next [TOKEN_REFRESH_INTERVAL] while the session remains valid. Fail closed on expiry or
    /// permanent errors.
    pub async fn ensure_fresh_account<F>(
        &self,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        schedule: TokenRefreshSchedule,
        mut now_ms_fn: F,
    ) -> Result<RefreshOutcome, EngineError>
    where
        F: FnMut() -> i64,
    {
        match schedule.decision(now_ms_fn()) {
            RefreshDecision::Fresh => Ok(RefreshOutcome::Fresh),
            RefreshDecision::CooldownExpired => {
                Err(EngineError::Unavailable(REFRESH_COOLDOWN.into()))
            }
            RefreshDecision::ProactiveRefresh | RefreshDecision::ExpiredRefreshRequired => {
                match self.refresh_account(options, target).await {
                    Ok(outcome) => Ok(outcome),
                    Err((RefreshErrorKind::Transient, reason))
                        if !schedule.is_expired(now_ms_fn()) =>
                    {
                        Ok(RefreshOutcome::StillValidAfterTransientError { reason })
                    }
                    Err(_) => Err(EngineError::Unavailable(REFRESH_FAILED.into())),
                }
            }
        }
    }
}

fn redactor(options: &CodexEngineOptions, target: &ProviderTarget) -> Redactor {
    Redactor::for_layout(instance_layout(options, Some(target)).as_ref())
}

/// One flow in an open Codex: its login, the person's sign-in, Codex's confirmation; returns
/// the end state. The caller ends the process.
async fn run(
    codex: &mut Codex,
    target: &ProviderTarget,
    flow_id: &str,
    method: &str,
    expires_at: &str,
    slot: &Slot,
    allow_loopback_callback: bool,
) -> ProviderAuthState {
    let instance = &target.instance_id;
    let end = |phase, message: &str| state(instance, phase, Some(flow_id), None, message, None);
    let params = if method == METHOD_DEVICE_CODE {
        json!({"type": "chatgptDeviceCode"})
    } else {
        json!({"type": "chatgpt"})
    };
    let answer = codex.call(methods::ACCOUNT_LOGIN_START, params).await;
    let Some((login_id, interaction)) = answer
        .as_ref()
        .and_then(|a| interaction(flow_id, method, a, allow_loopback_callback))
    else {
        return end(ProviderAuthPhase::Failed, FAILED);
    };
    if let ProviderAuthInteraction::Browser {
        url,
        accepts_callback: Some(true),
        ..
    } = &interaction
        && let Some(flow) = lock(&slot.flow).as_mut().filter(|f| f.id == flow_id)
    {
        flow.callback = crate::auth_callback::loopback_callback(url);
    }
    slot.publish(
        flow_id,
        state(
            instance,
            ProviderAuthPhase::Waiting,
            Some(flow_id),
            Some(expires_at),
            WAITING,
            Some(interaction),
        ),
    );
    let completed = loop {
        match codex.inbound.recv().await {
            Some(Inbound::Notification(Notification::AccountLoginCompleted {
                login_id: done,
                success,
                ..
            })) if done.as_deref().is_none_or(|d| d == login_id) => break success,
            Some(Inbound::Closed) | Some(Inbound::Retired { .. }) | None => {
                return end(ProviderAuthPhase::Failed, FAILED);
            }
            Some(_) => {}
        }
    };
    if !completed {
        return end(ProviderAuthPhase::Failed, NOT_COMPLETED);
    }
    slot.publish(
        flow_id,
        state(
            instance,
            ProviderAuthPhase::Verifying,
            Some(flow_id),
            Some(expires_at),
            VERIFYING,
            None,
        ),
    );
    if codex.signed_in().await {
        end(ProviderAuthPhase::Succeeded, SUCCEEDED)
    } else {
        end(ProviderAuthPhase::Failed, FAILED)
    }
}

/// The API-key flow in an open Codex: Codex saves the key in the instance's home
/// (`account/login/start {type: apiKey}`) and confirms an account. The key goes only to Codex's
/// stdin; no answer text from Codex is shown.
async fn run_api_key(
    codex: &mut Codex,
    target: &ProviderTarget,
    flow_id: &str,
    key: String,
) -> ProviderAuthState {
    let instance = &target.instance_id;
    let end = |phase, message: &str| state(instance, phase, Some(flow_id), None, message, None);
    let answer = codex
        .call(
            methods::ACCOUNT_LOGIN_START,
            json!({"type": "apiKey", "apiKey": key}),
        )
        .await;
    drop(key);
    let accepted = answer
        .as_ref()
        .and_then(|a| a.get("type"))
        .and_then(Value::as_str)
        == Some("apiKey");
    if accepted && codex.signed_in().await {
        end(ProviderAuthPhase::Succeeded, KEY_SAVED)
    } else {
        end(ProviderAuthPhase::Failed, KEY_REFUSED)
    }
}
