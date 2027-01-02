//! The ACP `initialize`/`session/new` handshake and the sign-in step.

use std::sync::{MutexGuard, PoisonError};

use super::*;

/// Locks one of the reasons an agent ended (its exit status, stderr tail or transport failure).
/// Each is replaced as a whole, so a panic elsewhere never leaves half of one.
fn locked<T>(reason: &Mutex<T>) -> MutexGuard<'_, T> {
    reason.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether an agent could not read a version 2 `initialize`: invalid params (-32602) that name the
/// `info` or `protocolVersion` field.
fn refuses_offered_version(error: &agent_client_protocol::Error) -> bool {
    const INVALID_PARAMS: i32 = -32602;
    let names_version_field = |text: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| matches!(word, "info" | "protocolVersion"))
    };
    i32::from(error.code) == INVALID_PARAMS
        && (names_version_field(&error.message)
            || error
                .data
                .as_ref()
                .is_some_and(|data| names_version_field(&data.to_string())))
}

/// Whether this session's agent knows its additional workspace folders: ACP's
/// `sessionCapabilities.additionalDirectories` (then each session setup lists them), or the `agy` CLI,
/// which was started with them (`--add-dir`).
fn takes_additional_directories(
    flavor: &dyn AcpFlavor,
    init: &InitializeInfo,
    program: &std::path::Path,
) -> bool {
    advertises_additional_directories(init)
        || (flavor.engine_driver() == goat2_contracts::EngineDriver::Antigravity
            && crate::agents::antigravity::AntigravityInstallation::external(program.to_owned())
                .harness_path
                .is_none())
}

fn advertises_additional_directories(init: &InitializeInfo) -> bool {
    init.raw
        .pointer("/agentCapabilities/sessionCapabilities/additionalDirectories")
        .is_some_and(|value| !value.is_null())
}

impl AcpEngineFactory {
    pub(super) async fn handshake(
        &self,
        shared: &Arc<Shared>,
        spec: &SessionSpec,
        deadline: tokio::time::Instant,
    ) -> Result<EngineRef, HandshakeFailure> {
        let flavor = &self.flavor;
        // A failed handshake usually means the agent exited: its stderr and reaped exit status are
        // collected first (bounded) so the error carries its last words and exit status, sanitized
        // (v1 AcpProcessExitedError + T3Code #48917).
        let exit_diagnostic = || async {
            if shared.stopping.load(Ordering::SeqCst) {
                let _ = tokio::time::timeout(Duration::from_secs(2), shared.wait_teardown()).await;
            }
            let (tail, exit_status) = {
                let mut child = shared.child.lock().await;
                match child.as_mut() {
                    Some(child) => {
                        child.wait_stderr_closed(Duration::from_secs(2)).await;
                        let exit_status = child.try_exit_status().map(|s| s.to_string());
                        if let Some(status) = &exit_status {
                            let mut recorded = locked(&shared.last_exit);
                            if recorded.is_none() {
                                *recorded = Some(status.clone());
                            }
                        }
                        (
                            child.stderr_tail(),
                            exit_status.or_else(|| locked(&shared.last_exit).clone()),
                        )
                    }
                    // The exit task already took the process; it kept both stderr tail and exit.
                    None => (
                        locked(&shared.last_stderr).clone(),
                        locked(&shared.last_exit).clone(),
                    ),
                }
            };
            // The flavor's reason for ending the connection goes last, so it is never cut off.
            let stderr = match locked(&shared.transport_failure).clone() {
                Some(failure) if tail.is_empty() => failure,
                Some(failure) => format!("{tail}\n{failure}"),
                None => tail,
            };
            (stderr, exit_status)
        };
        // initialize (v1 AcpSessionRuntime.ts:995-1009, :1427-1442).
        let caps = if self.strict_mcp_only_tools.is_some() {
            crate::flavor::ClientCaps::default()
        } else {
            flavor.client_capabilities()
        };
        let client_caps = ClientCapabilities::new()
            .fs(FileSystemCapabilities::new()
                .read_text_file(caps.read_text_file)
                .write_text_file(caps.write_text_file))
            .terminal(caps.terminal || shared.terminals.is_some());
        let offered_version = flavor.offered_protocol_version();
        let mut init_params = {
            let mut request = InitializeRequest::new(ProtocolVersion::V1).client_info(
                Implementation::new("goat", self.client_version.clone()).title("GOAT".to_owned()),
            );
            if let Some(meta) = meta_of(flavor.initialize_meta()) {
                request = request.meta(meta);
            }
            request = request.client_capabilities(client_caps);
            let mut params = json_or_null(&request);
            // v1 AcpSessionRuntime.ts:1427 offers ACP v2; the agent answers the version it speaks
            // (1 or 2) and [InitializeInfo::protocol_version] keeps that answer. The crate's
            // `ProtocolVersion::V2` needs its preview feature, so the number is written here.
            params["protocolVersion"] = json!(offered_version);
            params
        };
        // v1 clientCapabilitiesMeta (adapter.ts:1018): agent-specific opt-ins (Devin, Copilot).
        if let Some(meta) = flavor.client_capabilities_meta()
            && let Some(caps) = init_params
                .get_mut("clientCapabilities")
                .and_then(Value::as_object_mut)
        {
            caps.insert("_meta".into(), Value::Object(meta));
        }
        // ACP v1 agents send notices only to clients that advertise them; GOAT answers form and
        // url elicitations (v1 clientCapabilities.elicitation).
        if let Some(caps) = init_params
            .get_mut("clientCapabilities")
            .and_then(Value::as_object_mut)
        {
            let session = caps.entry("session").or_insert_with(|| json!({}));
            if let Some(session) = session.as_object_mut() {
                session.insert("notices".into(), json!({}));
                if offered_version >= 2 {
                    session.insert("rewind".into(), json!({}));
                }
            }
            caps.insert("elicitation".into(), json!({"form": {}, "url": {}}));
            let advertise_terminal_auth = self.probe
                || self.sign_in.as_deref().is_some_and(|run| {
                    matches!(run.action(), crate::sign_in::SignInAction::Discover)
                });
            if advertise_terminal_auth {
                // Advertise terminal auth during probe / method discovery on platforms with PTY/ConPTY.
                caps.insert("auth".into(), json!({"terminal": cfg!(any(unix, windows))}));
            }
        }
        let time_left = || deadline.saturating_duration_since(tokio::time::Instant::now());
        let mut answer = shared
            .request("initialize", init_params.clone(), time_left())
            .await;
        if offered_version > 1 && answer.as_ref().is_err_and(refuses_offered_version) {
            init_params["protocolVersion"] = json!(1);
            answer = shared.request("initialize", init_params, time_left()).await;
        }
        let init_value = match answer {
            Ok(value) => value,
            Err(error) => {
                if let Some(run) = &self.sign_in {
                    return Err(HandshakeFailure::permanent(run.agent_failure(
                        run.initialize_failure(),
                        &error.message,
                        error.data.as_ref(),
                    )));
                }
                if let Some(failure) = shared.gateway_handshake_failure(&error) {
                    return Err(failure);
                }
                let (tail, exit_status) = exit_diagnostic().await;
                let auth_required = is_auth_required(&error);
                let has_protocol_failure = locked(&shared.transport_failure).is_some();
                let err = handshake_error_with_exit(
                    "initialize",
                    error,
                    &tail,
                    exit_status.as_deref(),
                    &shared.extra_secrets,
                );
                return Err(if has_protocol_failure || auth_required {
                    HandshakeFailure::permanent(err)
                } else {
                    HandshakeFailure::transient(err)
                });
            }
        };
        let init = InitializeInfo::from_value(&init_value);
        let _ = shared.init.set(init.clone());
        if let Some(message) = unsupported_protocol_version(&init) {
            return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                message,
            )));
        }
        if let Some(message) = flavor.initialize_refusal(&init) {
            return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                message,
            )));
        }
        let mut additional_directories: Vec<PathBuf> = spec
            .engine
            .additional_workspace_roots
            .iter()
            .flatten()
            .map(PathBuf::from)
            .collect();
        // Never a session that silently lacks folders the person gave the chat.
        if !additional_directories.is_empty()
            && !takes_additional_directories(flavor.as_ref(), &init, &shared.program)
        {
            return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                "This agent does not support additional workspace folders. Start a chat without them or pick another provider."
                    .into(),
            )));
        }
        if !advertises_additional_directories(&init) {
            additional_directories.clear();
        }
        let fork_backed = crate::capabilities::native_fork_backed(&init);
        if fork_backed {
            self.fork_advertised.store(true, Ordering::SeqCst);
            if flavor.forks_at_message(&init) {
                self.turn_fork_advertised.store(true, Ordering::SeqCst);
            }
        }
        if self.fork.is_some() && !fork_backed {
            return Err(HandshakeFailure::permanent(EngineError::Unsupported(
                "fork: this agent does not advertise a session fork it can reopen".into(),
            )));
        }
        // Layer-1 capability probe (`D-2026-12-01-R` §9.5 #4): always emit after `initialize`
        // so the host's 2-second probe waiter resolves immediately even when the flag is absent.
        let (has_native_code_mode, source) = match init.native_code_mode {
            Some(flag) => (flag, "acp_initialize_meta"),
            None => (false, "acp_initialize_absent"),
        };
        emit(
            shared,
            EngineEvent::NativeCodeModeDetected {
                has_native_code_mode,
                source: source.into(),
            },
        );
        if let Some(run) = &self.sign_in {
            let _ = run.program.set(shared.program.clone());
            self.sign_in_step(shared, &init, run).await?;
        }

        // A probe never signs in, eagerly or on demand (v1 probe.ts:418-432; review 1 finding 3).
        if let (false, AuthPolicy::Eager { method_id }) = (self.probe, flavor.auth_policy_for(spec))
        {
            let request = AuthenticateRequest::new(method_id.clone());
            if let Err(error) = shared
                .request(
                    "authenticate",
                    json_or_null(&request),
                    self.timeouts.request,
                )
                .await
            {
                if let Some(failure) = shared.gateway_handshake_failure(&error) {
                    return Err(failure);
                }
                match flavor.auth_failure(i32::from(error.code), &error.message) {
                    AuthFailure::Default => {
                        let detail = crate::stderr::redact_extra_secrets(
                            &format!("Sign-in with {method_id} failed: {error}"),
                            &shared.extra_secrets,
                        );
                        shared.auth_required(None, Some(detail));
                        return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                            crate::stderr::redact_extra_secrets(
                                &format!("authenticate: {error}"),
                                &shared.extra_secrets,
                            ),
                        )));
                    }
                    AuthFailure::SignIn(message) => {
                        shared.auth_required(None, Some(message.clone()));
                        return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                            message,
                        )));
                    }
                    AuthFailure::Plain => {
                        let (tail, exit_status) = exit_diagnostic().await;
                        let has_protocol_failure = locked(&shared.transport_failure).is_some();
                        let err = handshake_error_with_exit(
                            "authenticate",
                            error,
                            &tail,
                            exit_status.as_deref(),
                            &shared.extra_secrets,
                        );
                        return Err(if has_protocol_failure {
                            HandshakeFailure::permanent(err)
                        } else {
                            HandshakeFailure::transient(err)
                        });
                    }
                }
            }
        }

        // Instructions: the ACP system prompt when the agent takes one, the flavor's own channel,
        // otherwise in front of the first prompt (with the preamble).
        let instructions = spec.instructions.clone().unwrap_or_default();
        let has_bridge_call = self
            .mcp_bridge
            .as_ref()
            .is_some_and(|bridge| bridge.args.is_empty());
        let (append, first_message_preamble) = with_acp_tool_fallback_for_driver(
            flavor.driver(),
            instructions
                .append_system_prompt
                .clone()
                .filter(|s| !s.trim().is_empty()),
            instructions
                .first_message_preamble
                .clone()
                .filter(|s| !s.trim().is_empty()),
            !self.probe
                && !self.text_generation
                && self.strict_mcp_only_tools.is_none()
                && !spec.mcp.url.is_empty(),
            flavor.tool_search(),
            has_bridge_call,
        );
        let via_meta = append.is_some() && flavor.instructions_in_session_meta(&init);
        let via_system_prompt = append.is_some() && !via_meta && init.system_prompt;
        let mut preamble_parts = Vec::new();
        if let Some(text) = &append
            && !via_meta
            && !via_system_prompt
        {
            preamble_parts.push(text.clone());
        }
        if let Some(text) = first_message_preamble {
            preamble_parts.push(text);
        }
        let mut session_meta = flavor.session_meta(&init, append.as_deref());
        if self.strict_mcp_only_tools.is_some() || self.text_generation {
            let disabled = flavor.strict_mcp_disabled_tools();
            if !disabled.is_empty() {
                let meta_map = session_meta.get_or_insert_with(Map::new);
                let agy = meta_map
                    .entry("antigravity")
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(agy_obj) = agy.as_object_mut() {
                    let existing = agy_obj
                        .entry("disabledTools")
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Some(arr) = existing.as_array_mut() {
                        for tool in disabled {
                            if !arr.iter().any(|v| v.as_str() == Some(*tool)) {
                                arr.push(Value::String((*tool).to_owned()));
                            }
                        }
                    }
                }
            }
        }
        let meta = meta_of(session_meta);
        let system_prompt = via_system_prompt.then(|| {
            SystemPrompt::new(vec![ContentBlock::Text(TextContent::new(
                append.clone().unwrap_or_default(),
            ))])
        });
        let mut mcp_servers =
            crate::mcp::mcp_servers_for(&init, spec, flavor.as_ref(), self.mcp_bridge.as_ref())?;
        if mcp_servers
            .iter()
            .any(|s| matches!(s, agent_client_protocol::v1::schema::McpServer::Acp(_)))
        {
            let _ = shared
                .mcp_over_acp
                .set(Arc::new(crate::mcp_over_acp::McpOverAcp::new(
                    spec.mcp.url.clone(),
                    crate::mcp::authorization(spec),
                )));
        }
        if let Some(run) = &self.fork {
            return self.fork_session(run, shared, spec, &mcp_servers).await;
        }
        // Before the first setup: every setup of this process must send the same servers.
        let mcp_ready =
            (flavor.may_open_without_mcp_tools() && !self.probe && self.sign_in.is_none())
                .then(|| mcp_ready::McpReady::arm(&mut mcp_servers))
                .flatten();

        // P0-01.8: the session/new, load or resume that carries the instructions (a system prompt
        // or the flavor's session meta) is written only under a permit of the session's gate,
        // each retry below too; otherwise they go in front of the first prompt (its gate).
        let setup_gate = (via_meta || via_system_prompt)
            .then(|| shared.session_gate.clone())
            .flatten();
        let mut resume_id = spec
            .resume
            .as_ref()
            // An empty id is no session (a start that never opened one, [SigninPending]), and a
            // retired session id (e.g. corrupted thinking signature) must open a fresh session.
            .filter(|r| {
                r.driver == flavor.engine_driver()
                    && !r.id.is_empty()
                    && !flavor.is_session_retired(&r.id)
            })
            .map(|r| r.id.clone());
        let requested_resume_id = resume_id.clone();
        let setup_once_with =
            |resume_target: Option<String>,
             servers: Vec<agent_client_protocol::v1::schema::McpServer>| {
                let additional_directories = additional_directories.clone();
                let system_prompt = system_prompt.clone();
                let meta = meta.clone();
                let cwd = spec.engine.cwd.clone();
                let init = init.clone();
                let timeouts = self.timeouts.clone();
                let shared = Arc::clone(shared);
                let flavor = Arc::clone(flavor);
                let gate = setup_gate.clone();
                async move {
                    if let Some(session_id) = resume_target {
                        let method = match flavor.resume_method() {
                            Some(ResumeMethod::Resume) if init.session_resume => "session/resume",
                            Some(ResumeMethod::Load) if init.load_session => "session/load",
                            _ if init.load_session => "session/load",
                            _ if init.session_resume => "session/resume",
                            _ => {
                                return Err(agent_client_protocol::Error::new(
                                    agent_client_protocol::ErrorCode::METHOD_NOT_FOUND,
                                    "ACP agent does not advertise session/load or session/resume support",
                                ));
                            }
                        };
                        let params = if method == "session/load" {
                            let mut request = LoadSessionRequest::new(session_id.clone(), cwd)
                                .additional_directories(additional_directories)
                                .mcp_servers(servers);
                            if let Some(prompt) = system_prompt {
                                request = request.system_prompt(prompt);
                            }
                            if let Some(meta) = meta {
                                request = request.meta(meta);
                            }
                            json_or_null(&request)
                        } else {
                            let mut request = ResumeSessionRequest::new(session_id.clone(), cwd)
                                .additional_directories(additional_directories)
                                .mcp_servers(servers);
                            if let Some(prompt) = system_prompt {
                                request = request.system_prompt(prompt);
                            }
                            if let Some(meta) = meta {
                                request = request.meta(meta);
                            }
                            json_or_null(&request)
                        };
                        let timeout = if method == "session/load" {
                            timeouts.session_load
                        } else {
                            timeouts.request
                        };
                        let _load_guard = (method == "session/load")
                            .then(|| LoadingSessionGuard::enter(&shared.loading_session));
                        let track_v2 = method == "session/resume" && init.protocol_version >= 2;
                        let value = shared
                            .request_session_resume(
                                method,
                                params,
                                timeout,
                                gate.as_ref(),
                                track_v2,
                                &session_id,
                            )
                            .await?;
                        Ok(SessionSetup::from_value(&value, Some(&session_id)).unwrap_or_default())
                    } else {
                        let mut request = NewSessionRequest::new(cwd)
                            .additional_directories(additional_directories)
                            .mcp_servers(servers);
                        if let Some(prompt) = system_prompt {
                            request = request.system_prompt(prompt);
                        }
                        if let Some(meta) = meta {
                            request = request.meta(meta);
                        }
                        let value = shared
                            .request_gated(
                                "session/new",
                                json_or_null(&request),
                                timeouts.request,
                                gate.as_ref(),
                            )
                            .await?;
                        shared.state().v2_resume.mark_activated();
                        SessionSetup::from_value(&value, None).ok_or_else(|| {
                            agent_client_protocol::Error::new(
                                agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                                "session/new returned no sessionId",
                            )
                        })
                    }
                }
            };
        let setup_once = |resume_target: Option<String>| {
            let servers = mcp_servers.clone();
            async move {
                match setup_once_with(resume_target.clone(), servers.clone()).await {
                    Ok(setup) => Ok(setup),
                    Err(err)
                        if rewind::is_mcp_command_path_refusal(&err)
                            && let Some(resolved) =
                                rewind::resolve_bare_mcp_server_commands(&servers) =>
                    {
                        setup_once_with(resume_target, resolved).await
                    }
                    Err(err) => Err(err),
                }
            }
        };
        // A refusal wrote nothing: the start is NotAllowed(SEND_REFUSED), never retried or
        // signed in again.
        let was_refused = || shared.send_refused.load(Ordering::SeqCst);
        let setup = match setup_once(resume_id.clone()).await {
            Ok(setup) => setup,
            Err(_) if was_refused() => return Err(HandshakeFailure::permanent(refused())),
            // v1 auth.ts:294-304,320-326: the session check after sign-in.
            Err(error) if let Some(run) = &self.sign_in => {
                return Err(HandshakeFailure::permanent(run.agent_failure(
                    run.verify_failure(),
                    &error.message,
                    error.data.as_ref(),
                )));
            }
            Err(error) if is_auth_required(&error) && self.probe => {
                return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                    format!("{AUTH_REQUIRED_PREFIX}: {error}"),
                )));
            }
            Err(error) if let Some(failure) = shared.gateway_handshake_failure(&error) => {
                return Err(failure);
            }
            Err(error) if is_auth_required(&error) => {
                // v1 authenticateAfterRequired (AcpSessionRuntime.ts:1505-1555).
                // v1 uses the configured `authMethodId` whether or not it authenticated eagerly.
                let configured = match flavor.auth_policy_for(spec) {
                    AuthPolicy::OnRequired { method_id } => method_id,
                    AuthPolicy::Eager { method_id } => Some(method_id),
                };
                let method = match &configured {
                    Some(id) => init.auth_methods.iter().find(|m| &m.id == id).cloned(),
                    None => init
                        .auth_methods
                        .iter()
                        .find(|m| m.kind.is_none() || m.kind.as_deref() == Some("agent"))
                        .cloned(),
                };
                // v1 AcpSessionRuntime.ts:1514-1527: when the agent lists its sign-in methods, a
                // configured method it does not name is refused before any authenticate; only an
                // agent without a list gets the configured id as is (final review finding 11).
                if let Some(id) = &configured
                    && method.is_none()
                    && init.raw.get("authMethods").is_some_and(Value::is_array)
                {
                    return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                        format!(
                            "authenticate {id}: ACP agent did not advertise configured authentication method \"{id}\""
                        ),
                    )));
                }
                let method_id = method.as_ref().map(|m| m.id.clone()).or(configured);
                let Some(method_id) = method_id else {
                    shared.auth_required(
                        None,
                        Some(format!("{} needs you to sign in: {error}", flavor.driver())),
                    );
                    return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                        format!("authentication required: {error}"),
                    )));
                };
                if let Some(kind) = method.as_ref().and_then(|m| m.kind.clone())
                    && kind != "agent"
                {
                    shared.auth_required(None, Some(format!(
                        "ACP authentication method \"{method_id}\" requires {kind} authentication, which cannot run inside a headless provider session"
                    )));
                    return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                        format!("authentication method {method_id} needs {kind}"),
                    )));
                }
                let request = AuthenticateRequest::new(method_id.clone());
                if let Err(auth_error) = shared
                    .request(
                        "authenticate",
                        json_or_null(&request),
                        self.timeouts.request,
                    )
                    .await
                {
                    if let AuthFailure::SignIn(message) =
                        flavor.auth_failure(i32::from(auth_error.code), &auth_error.message)
                    {
                        shared.auth_required(None, Some(message.clone()));
                        return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                            message,
                        )));
                    }
                    shared.auth_required(
                        None,
                        Some(format!("Sign in to {}: {auth_error}", flavor.driver())),
                    );
                    return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                        format!("authenticate {method_id}: {auth_error}"),
                    )));
                }
                match setup_once(resume_id.clone()).await {
                    Ok(setup) => setup,
                    Err(_) if was_refused() => {
                        return Err(HandshakeFailure::permanent(refused()));
                    }
                    Err(e) => {
                        // v1 `requiresSignIn` (adapter.ts:8419): still unsigned after sign-in.
                        if let AuthFailure::SignIn(message) =
                            flavor.auth_failure(i32::from(e.code), &e.message)
                        {
                            shared.auth_required(None, Some(message.clone()));
                            return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                                message,
                            )));
                        }
                        return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                            crate::stderr::redact_extra_secrets(
                                &format!("session setup after sign-in: {e}"),
                                &shared.extra_secrets,
                            ),
                        )));
                    }
                }
            }
            Err(error)
                if !self.probe
                    && resume_id.is_some()
                    && flavor.transient_open_retries() > 0
                    && (is_stale_session_error(&error)
                        || flavor.retire_session_after_prompt_error(&PromptError {
                            code: i32::from(error.code),
                            message: error.message.clone(),
                            data: error.data.clone(),
                        })) =>
            {
                // Stale/missing or corrupted resumed session (e.g. after hard process kill,
                // account re-login, or corrupted thinking signature after host restart): retire
                // and fall back cleanly to a fresh session so the thread is never trapped.
                if let Some(poisoned) = resume_id.take() {
                    shared
                        .idle_reclaimed
                        .remove(&shared.provider_instance_key, &poisoned);
                    flavor.retire_session(&poisoned);
                }
                match setup_once(None).await {
                    Ok(setup) => setup,
                    Err(_) if was_refused() => {
                        return Err(HandshakeFailure::permanent(refused()));
                    }
                    Err(e) => {
                        let (tail, exit_status) = exit_diagnostic().await;
                        return Err(HandshakeFailure::transient(handshake_error_with_exit(
                            "session setup",
                            e,
                            &tail,
                            exit_status.as_deref(),
                            &shared.extra_secrets,
                        )));
                    }
                }
            }
            Err(error) => {
                let is_unsupported_resume = error.code
                    == agent_client_protocol::ErrorCode::METHOD_NOT_FOUND
                    && resume_id.is_some();
                let has_protocol_failure = locked(&shared.transport_failure).is_some();
                let (tail, exit_status) = exit_diagnostic().await;
                let err = handshake_error_with_exit(
                    "session setup",
                    error,
                    &tail,
                    exit_status.as_deref(),
                    &shared.extra_secrets,
                );
                return Err(if is_unsupported_resume || has_protocol_failure {
                    HandshakeFailure::permanent(err)
                } else {
                    HandshakeFailure::transient(err)
                });
            }
        };
        let session_id = setup.session_id.clone();
        // Before the session id is recorded: a refused repeat then leaves the idle-reclaim marker for the
        // start that follows, as a refused first setup does.
        let goat_tools = match &mcp_ready {
            Some(ready) => {
                let repeat = (init.session_resume && !session_id.is_empty())
                    .then_some(|| setup_once(Some(session_id.clone())));
                ready.load(shared, repeat).await
            }
            None => mcp_ready::ToolsLoad::Loaded,
        };
        if goat_tools == mcp_ready::ToolsLoad::Refused {
            return Err(HandshakeFailure::permanent(refused()));
        }
        let _ = shared.session_id.set(session_id.clone());
        *shared.setup_mcp_servers.lock().expect("setup mcp servers") = mcp_servers.clone();
        *shared
            .setup_additional_directories
            .lock()
            .expect("setup additional directories") = additional_directories.clone();
        if let Some(owner) = self.disposable.clone().filter(|_| resume_id.is_none()) {
            let (flavor, session) = (Arc::clone(flavor), session_id.clone());
            let _ = tokio::task::spawn_blocking(move || {
                flavor.disposable_session_opened(&session, &owner);
            })
            .await;
        }
        let eligible_for_idle_resume_clarification = resume_id.as_deref()
            == Some(session_id.as_str())
            && flavor.engine_driver() == goat2_contracts::EngineDriver::Antigravity
            && !self.probe
            && !self.text_generation
            && self.sign_in.is_none()
            && self.strict_mcp_only_tools.is_none();
        let arm_idle_resume_clarification = eligible_for_idle_resume_clarification
            && requested_resume_id.as_deref().is_some_and(|rid| {
                shared
                    .idle_reclaimed
                    .take(&shared.provider_instance_key, rid)
            });
        let opened = {
            let mut state = shared.state();
            state.subagents.set_session(&session_id);
            state.modes = setup.modes.clone().or_else(|| parse_modes(&setup.raw));
            if !state.config_options_from_update {
                state.config_options = setup.config_options.clone();
            }
            let opened = SessionSetup {
                config_options: state.config_options.clone(),
                ..setup.clone()
            };
            state.setup = setup;
            state.goat_tools_missing = goat_tools == mcp_ready::ToolsLoad::Missing;
            // A resumed session already holds what its first prompt carried.
            state.preamble = (resume_id.is_none() && !preamble_parts.is_empty())
                .then(|| preamble_parts.join("\n\n"));
            if arm_idle_resume_clarification {
                state.idle_reclaim_clarification =
                    Some(idle_resume::ANTIGRAVITY_IDLE_RESUME_CLARIFICATION.to_owned());
                state.pending_suppress_false_restart_notice = true;
            }
            opened
        };
        if shared.probe || shared.suppress_instance_notifications {
            flavor.session_started_with_init(&opened, resume_id.is_some(), &init);
        } else {
            flavor.session_started_for_instance_with_init(
                &shared.provider_instance_key,
                &opened,
                resume_id.is_some(),
                &init,
            );
        }
        // Commands can arrive before session/new completes. Publish again after the account
        // becomes visible to probes so an early refresh cannot lose the advertisement.
        let commands = shared.state().available_commands.clone();
        if let Some(commands) = commands {
            flavor.available_commands_updated(&shared.provider_instance_key, &commands);
        }
        let settings = TurnSettings {
            interaction_mode: spec
                .engine
                .interaction_mode
                .clone()
                .unwrap_or(goat2_contracts::ProviderInteractionMode::Default),
            run_id: None,
            model_selection: spec.engine.model_selection.clone(),
            runtime_mode: spec.engine.runtime_mode.clone(),
        };
        shared
            .apply_settings(&settings)
            .await
            .map_err(|reason| HandshakeFailure::permanent(EngineError::StartFailed(reason)))?;
        if resume_id.as_deref() == Some(session_id.as_str()) && self.sign_in.is_none() {
            shared.restore_held_requests().await;
        }
        Ok(EngineRef {
            driver: flavor.engine_driver(),
            id: session_id,
        })
    }

    /// v1 provider-acp-registry auth.ts on this process, right after `initialize`: method
    /// discovery (:135-180), sign-in (:277-327) or sign-out (:336-353). A sign-in goes on to the
    /// session check (v1 `runtime.start()`); discovery and sign-out stop here.
    pub(super) async fn sign_in_step(
        &self,
        shared: &Arc<Shared>,
        init: &InitializeInfo,
        run: &crate::sign_in::SignInRun,
    ) -> Result<(), EngineError> {
        use crate::sign_in::{SignInAction, SignInOutcome};
        match run.action() {
            SignInAction::Discover => Err(run.finish(SignInOutcome::Discovered(init.raw.clone()))),
            SignInAction::Logout => {
                // v1 AcpSessionRuntime.ts:1970-1979: only an agent that advertises logout is
                // asked; one that does not is reported as such (GOAT still forgets the sign-in).
                let advertised = init
                    .raw
                    .pointer("/agentCapabilities/auth/logout")
                    .is_some_and(|v| !v.is_null());
                if !advertised {
                    return Err(run.finish(SignInOutcome::LogoutUnsupported));
                }
                let failed = shared
                    .request("logout", json!({}), self.timeouts.request)
                    .await
                    .err();
                Err(match failed {
                    None => run.finish(SignInOutcome::SignedOut),
                    Some(error) => run.agent_failure(
                        "This ACP agent could not sign out. It may not advertise logout support.",
                        &error.message,
                        error.data.as_ref(),
                    ),
                })
            }
            SignInAction::VerifySession => {
                run.verifying();
                Ok(())
            }
            SignInAction::ListSessions { cwd, cursor } => {
                // ACP sessionCapabilities.list: omitted or null means the agent does not list
                // sessions (v1 probe.ts:359), so it is not asked.
                let advertised = init
                    .raw
                    .pointer("/agentCapabilities/sessionCapabilities/list")
                    .is_some_and(|v| !v.is_null());
                if !advertised {
                    return Err(run.finish(SignInOutcome::SessionListUnsupported));
                }
                let mut params = json!({ "cwd": cwd });
                if let Some(cursor) = cursor {
                    params["cursor"] = json!(cursor);
                }
                Err(
                    match shared
                        .request("session/list", params, self.timeouts.request)
                        .await
                    {
                        Ok(page) => run.finish(SignInOutcome::SessionsListed {
                            initialize: init.raw.clone(),
                            page,
                        }),
                        Err(error) => run.agent_failure(
                            "Could not list the ACP agent's sessions.",
                            &error.message,
                            error.data.as_ref(),
                        ),
                    },
                )
            }
            SignInAction::Authenticate { method_id } => {
                let Some(method) = init.auth_methods.iter().find(|m| &m.id == method_id) else {
                    return Err(
                        run.fail("The agent no longer advertises this sign-in method.".into())
                    );
                };
                match method.kind.as_deref() {
                    None | Some("agent") => {
                        let request = AuthenticateRequest::new(method_id.clone());
                        // GOAT 2 addition: a sign-in link the agent prints on stderr meanwhile
                        // reaches the flow (Cline's device-code login). v1 waits for the agent
                        // here without a request timeout of its own, within the flow's five
                        // minutes (auth.ts:308-315, providerAuthFlow.ts:80): a person may take
                        // longer than a minute to finish the sign-in in the browser.
                        run.authenticating(true);
                        let answered = shared
                            .request(
                                "authenticate",
                                json_or_null(&request),
                                crate::sign_in::SIGN_IN_TIMEOUT,
                            )
                            .await;
                        run.authenticating(false);
                        if let Err(error) = answered {
                            return Err(run.agent_failure(
                                "The ACP agent could not complete sign-in.",
                                &error.message,
                                error.data.as_ref(),
                            ));
                        }
                    }
                    // v1 auth.ts:210-214 without a PTY (GOAT 2 has no login terminal).
                    Some("terminal") => {
                        return Err(run.fail(
                            "Interactive provider login is unavailable on this environment.".into(),
                        ));
                    }
                    // v1 auth.ts:317-318: env_var methods use the instance environment; their
                    // ID never goes to authenticate.
                    Some(_) => {}
                }
                run.verifying();
                Ok(())
            }
        }
    }
}
