//! The [EngineFactory] side of [HelperFactory]: probes, sessions and provider sign-in.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    EngineDriver, EngineRef, ProviderAuthMethod, ProviderAuthPhase, ProviderAuthState,
    ProviderCapabilities, ProviderInstanceId, ProviderProbeResult, ProviderSetup,
    ProviderUsageSnapshot, ServerProviderState,
};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, LaunchSpec, ProbeOptions, ProbeOutcome,
    ProbeUsageUpdate, ProviderTarget, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::auth::{
    AuthFlow, KillOnDrop, auth_error, is_terminal_auth_phase, next_auth_flow_id, reported_sign_in,
    scrub_auth_state, start_error, terminal_auth_state, watch_helper_auth,
};
use super::session::{HelperSession, SteerLedger};
use super::{
    HelperEngine, HelperFactory, INITIALIZE_TIMEOUT, PROBE_TIMEOUT, SHUTDOWN_TIMEOUT,
    UNREADABLE_CATALOG, sanitize_probe_result,
};
use crate::catalog::ProbeCatalogUpdate;
use crate::event_redaction::{EngineEventRedactor, EngineRedaction};
use crate::helper::translator::Translator;
use crate::jsonl::{CallError, RemoteError};

#[async_trait]
impl EngineFactory for HelperFactory {
    fn supports_plan_mode(&self, probe: &goat2_contracts::ProviderProbeResult) -> bool {
        match self.engine {
            HelperEngine::Cursor => true,
            HelperEngine::Opencode => probe
                .version
                .as_deref()
                .and_then(|v| v.trim().trim_start_matches('v').split('.').next())
                .and_then(|v| v.parse::<u64>().ok())
                .is_some_and(|major| major >= 2),
            _ => false,
        }
    }
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    /// P0-01.8: every helper engine is gated. OpenCode joined once the host could withdraw the
    /// memory a live session keeps outside the gated writes ([HelperSession::withdraw_memory](goat2_engine_api::EngineSession::withdraw_memory)):
    /// OpenCode 2 keeps the session's instructions in the server's `goat` instructions entry, which
    /// the server's own background work reads between a memory pause and the session restart.
    fn send_gate_support(&self) -> bool {
        true
    }

    /// P0-01.8: the session's instructions reach the helper only in `initialize` (launch
    /// arguments and environment carry none of them). A gate that already refuses starts no
    /// helper; `initialize` is written under a permit of the gate, taken in the writer right
    /// before the write; refused there, the helper is stopped. Both answer
    /// `NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN)` and nothing is retried. The session keeps
    /// the gate for its turn starts ([HelperSession::gate]).
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        if let Some(gate) = &gate {
            // Checked once before anything starts; the permit goes at once (spawning writes no
            // memory).
            drop(
                gate.acquire()
                    .await
                    .map_err(|goat2_engine_api::SendRefused| {
                        EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into())
                    })?,
            );
        }
        let redaction = Arc::new(EngineRedaction::from_spec(&spec));
        let (mut process, client, mut inbound) = self.spawn(
            Some(PathBuf::from(&spec.engine.cwd)),
            goat2_engine_api::agent_memory_limit::MemoryLimit::Own,
        )?;
        let pgid = process.pid();
        let params = self.initialize_params(&spec);
        let mut steers = None;
        let initialized = client
            .call_maybe_gated("initialize", params, gate.clone(), INITIALIZE_TIMEOUT)
            .await;
        let engine_ref = match initialized {
            Ok(result) => match result.get("engineRef").and_then(Value::as_str) {
                Some(id) if !id.is_empty() => {
                    if result
                        .get("unreadSteersCancelledOnExit")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        steers = Some(Arc::new(Mutex::new(SteerLedger::default())));
                    }
                    id.to_string()
                }
                _ => {
                    process.shutdown().await;
                    return Err(EngineError::StartFailed(
                        "engine helper answered initialize without engineRef".into(),
                    ));
                }
            },
            Err(error) => {
                let sign_in = reported_sign_in(&mut inbound, &redaction);
                process.shutdown().await;
                return Err(match (sign_in, start_error(error, &redaction)) {
                    (
                        Some(message),
                        EngineError::StartFailed(reason) | EngineError::Unavailable(reason),
                    ) => EngineError::StartFailed(format!("{message}: {reason}")),
                    (_, error) => error,
                });
            }
        };
        let (events_tx, events) = mpsc::unbounded_channel();
        let logs = Arc::new(Mutex::new(VecDeque::new()));
        let instance_id = spec
            .instance
            .as_ref()
            .map(|target| target.instance_id.clone())
            .unwrap_or_else(|| spec.engine.provider_instance_id.clone());
        let translator = Translator {
            thread_id: spec.thread_id.clone(),
            instance_id,
            engine_ref: engine_ref.clone(),
            ordinal: AtomicU32::new(0),
            logs: Arc::clone(&logs),
            steers: steers.clone(),
            redactor: EngineEventRedactor::new(Arc::clone(&redaction)),
        };
        tokio::spawn(translator.run(inbound, events_tx));
        let session = HelperSession {
            thread_id: spec.thread_id.clone(),
            attachments: self.attachments.clone(),
            client,
            process: tokio::sync::Mutex::new(process),
            pgid,
            logs,
            steers,
            redaction,
            gate,
            send_gate_support: self.send_gate_support(),
        };
        Ok(EngineHandle {
            session: Box::new(session),
            events,
            engine_ref: EngineRef {
                driver: self.driver.clone(),
                id: engine_ref,
            },
        })
    }

    /// `muse resume <uuid>` for Muse (crate::terminal). Cursor and OpenCode refuse: their CLIs'
    /// resume of a session the SDK created could not be checked.
    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<goat2_engine_api::TerminalLaunch, EngineError> {
        match self.engine {
            HelperEngine::Muse => crate::terminal::muse_launch(target, session, engine),
            _ => Err(EngineError::Unsupported("terminal_resume".into())),
        }
    }

    fn capabilities(&self) -> ProviderCapabilities {
        if let Some(probed) = self
            .probed_capabilities
            .lock()
            .ok()
            .and_then(|probed| probed.clone())
        {
            return probed;
        }
        crate::capabilities::for_driver(&self.driver)
            .or_else(|| crate::capabilities::for_driver(&EngineDriver::Cursor))
            .expect("cursor capabilities exist")
    }

    fn screen_approval_identity(&self) -> bool {
        matches!(
            self.driver,
            EngineDriver::Cursor | EngineDriver::Opencode | EngineDriver::Muse
        )
    }

    /// One short-lived helper answers `probe` (the engine's own install, version, sign-in and
    /// model checks) and exits. A `capabilities` field next to the probe result replaces the
    /// static capabilities until the next successful probe says otherwise.
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        self.probe_full_with(
            Some(self.driver.driver_kind()),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .map(|(outcome, _)| outcome.probe)
    }

    /// Probe one provider instance with its launch settings (binary, args, env) and private home,
    /// so a non-default instance's install and sign-in are what it reports (the host probes every
    /// instance this way).
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        self.probe_full_with(
            Some(target.instance_id.as_str()),
            target.home.as_deref(),
            target.launch.as_ref(),
            target.server_url.as_deref(),
            target.server_password.as_deref(),
            None,
        )
        .await
        .map(|(outcome, _)| outcome.probe)
    }

    /// Probe one provider instance and return both the probe result and any optional usage-limits
    /// update (`usage` -> `Snapshot`, `usageClear: true` -> `Clear`, else `Unchanged`).
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        self.probe_full_with(
            Some(target.instance_id.as_str()),
            target.home.as_deref(),
            target.launch.as_ref(),
            target.server_url.as_deref(),
            target.server_password.as_deref(),
            None,
        )
        .await
        .map(|(outcome, _)| outcome)
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        let timeout = request.timeout;
        tokio::time::timeout(timeout, self.generate_text_inner(target, request))
            .await
            .unwrap_or_else(|_| {
                Err(EngineError::Transport(format!(
                    "{} text generation timed out.",
                    self.engine.wire_name()
                )))
            })
    }

    fn setup(&self) -> ProviderSetup {
        ProviderSetup {
            can_authenticate: matches!(self.engine, HelperEngine::Cursor),
            can_install: false,
            documentation_url: None,
        }
    }

    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<ProviderAuthMethod>, EngineError> {
        if !matches!(self.engine, HelperEngine::Cursor) {
            return Err(EngineError::Unsupported("auth_methods".into()));
        }
        let (mut process, client, _inbound) = self.spawn(None, Default::default())?;
        let params = self.auth_target_params(target);
        let answer = client.call("auth.methods", params, PROBE_TIMEOUT).await;
        let _ = client.call("shutdown", json!({}), SHUTDOWN_TIMEOUT).await;
        client.connection.close_input().await;
        process.shutdown().await;
        let value = answer.map_err(auth_error)?;
        let methods = value
            .get("methods")
            .cloned()
            .ok_or_else(|| EngineError::Transport("invalid auth.methods result".into()))?;
        serde_json::from_value(methods)
            .map_err(|error| EngineError::Transport(format!("invalid auth methods: {error}")))
    }

    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        if !matches!(self.engine, HelperEngine::Cursor) {
            return Err(EngineError::Unsupported("auth_start".into()));
        }
        // Stop any existing flow for this instance before spawning its replacement.
        if let Some(previous) = self.auth_flows.take_instance(target.instance_id.as_str()) {
            previous.cancel_and_shutdown(target).await;
        }
        let flow_id = next_auth_flow_id();
        let (mut process, client, inbound) = self.spawn(None, Default::default())?;
        let mut params = self.auth_target_params(target);
        if let Value::Object(map) = &mut params {
            map.insert("flowId".into(), json!(flow_id));
            if let Some(method_id) = method_id {
                map.insert("methodId".into(), json!(method_id));
            }
        }
        let answer = client.call("auth.start", params, PROBE_TIMEOUT).await;
        let value = match answer {
            Ok(value) => value,
            Err(error) => {
                let _ = client.call("shutdown", json!({}), SHUTDOWN_TIMEOUT).await;
                client.connection.close_input().await;
                process.shutdown().await;
                return Err(auth_error(error));
            }
        };
        let mut initial: ProviderAuthState = match serde_json::from_value(value) {
            Ok(state) => state,
            Err(error) => {
                let _ = client.call("shutdown", json!({}), SHUTDOWN_TIMEOUT).await;
                client.connection.close_input().await;
                process.shutdown().await;
                return Err(EngineError::Transport(format!(
                    "invalid auth.start result: {error}"
                )));
            }
        };
        scrub_auth_state(&mut initial);

        if is_terminal_auth_phase(&initial.phase) {
            let _ = client.call("shutdown", json!({}), SHUTDOWN_TIMEOUT).await;
            client.connection.close_input().await;
            process.shutdown().await;
            return Ok(initial);
        }

        let flow = Arc::new(AuthFlow {
            id: flow_id.clone(),
            instance_id: target.instance_id.clone(),
            client: Arc::new(client),
            process: Arc::new(tokio::sync::Mutex::new(Some(process))),
            updates: Mutex::new(Some(updates)),
        });

        // No `.await` between inserting `flow` and spawning `watch_helper_auth`.
        if let Some(raced) = self
            .auth_flows
            .replace(target.instance_id.as_str(), Arc::clone(&flow))
        {
            raced.kill_sync();
        }
        let flows = Arc::downgrade(&self.auth_flows);
        let watch_flow = Arc::clone(&flow);
        tokio::spawn(async move {
            watch_helper_auth(flows, watch_flow, inbound).await;
        });

        Ok(initial)
    }

    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        if !matches!(self.engine, HelperEngine::Cursor) {
            return Err(EngineError::Unsupported("auth_cancel".into()));
        }
        let Some(flow) = self
            .auth_flows
            .take_matching(target.instance_id.as_str(), flow_id)
        else {
            return Err(EngineError::Unavailable(
                "This sign-in is no longer active in this client.".into(),
            ));
        };
        let mut kill_guard = KillOnDrop::new(Arc::clone(&flow));
        if flow.ended() {
            flow.shutdown_process().await;
            kill_guard.disarm();
            return Err(EngineError::Unavailable(
                "This sign-in is no longer active in this client.".into(),
            ));
        }
        let mut params = self.auth_target_params(target);
        if let Value::Object(map) = &mut params {
            map.insert("flowId".into(), json!(flow_id));
        }
        let rpc_state = flow
            .client
            .call("auth.cancel", params, SHUTDOWN_TIMEOUT)
            .await
            .ok()
            .and_then(|value| serde_json::from_value::<ProviderAuthState>(value).ok())
            .map(|mut state| {
                scrub_auth_state(&mut state);
                state
            });
        let cancelled = rpc_state.unwrap_or_else(|| {
            terminal_auth_state(
                &target.instance_id,
                Some(flow_id.to_owned()),
                ProviderAuthPhase::Cancelled,
                "Cursor sign-in was cancelled.",
            )
        });
        flow.publish(cancelled.clone());
        flow.shutdown_process().await;
        kill_guard.disarm();
        Ok(cancelled)
    }

    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        if !matches!(self.engine, HelperEngine::Cursor) {
            return Err(EngineError::Unsupported("auth_logout".into()));
        }
        if let Some(active) = self.auth_flows.take_instance(target.instance_id.as_str()) {
            active.cancel_and_shutdown(target).await;
        }
        let (mut process, client, _inbound) = self.spawn(None, Default::default())?;
        let params = self.auth_target_params(target);
        let answer = client.call("auth.logout", params, PROBE_TIMEOUT).await;
        let _ = client.call("shutdown", json!({}), SHUTDOWN_TIMEOUT).await;
        client.connection.close_input().await;
        process.shutdown().await;
        let value = answer.map_err(auth_error)?;
        let mut state: ProviderAuthState = serde_json::from_value(value).map_err(|error| {
            EngineError::Transport(format!("invalid auth.logout result: {error}"))
        })?;
        scrub_auth_state(&mut state);
        Ok(state)
    }
}

impl Drop for HelperFactory {
    fn drop(&mut self) {
        self.auth_flows.kill_all();
    }
}

impl HelperFactory {
    /// [EngineFactory::probe_instance_full] plus the engine's skills and slash commands
    /// ([crate::catalog]): with `cwd` None the machine lists, with a folder that folder's (v1
    /// `snapshotForCwd`, e.g. provider-cursor/src/server/driver.ts:451-470 @916b5ccc1b2).
    pub async fn probe_instance_with_catalog(
        &self,
        target: &ProviderTarget,
        cwd: Option<&Path>,
    ) -> Result<(ProbeOutcome, ProbeCatalogUpdate), EngineError> {
        self.probe_full_with(
            Some(target.instance_id.as_str()),
            target.home.as_deref(),
            target.launch.as_ref(),
            target.server_url.as_deref(),
            target.server_password.as_deref(),
            cwd,
        )
        .await
    }

    async fn probe_full_with(
        &self,
        instance_id: Option<&str>,
        home: Option<&Path>,
        launch: Option<&LaunchSpec>,
        server_url: Option<&str>,
        server_password: Option<&str>,
        cwd: Option<&Path>,
    ) -> Result<(ProbeOutcome, ProbeCatalogUpdate), EngineError> {
        let redaction = EngineRedaction::from_server_password(server_password, home);
        let (mut process, client, _inbound) = self.spawn(None, Default::default())?;
        let mut params = self.probe_params(instance_id, home, launch, server_url, server_password);
        if let Some(cwd) = cwd {
            params["cwd"] = Value::String(cwd.to_string_lossy().into_owned());
        }
        let answer = client.call("probe", params, PROBE_TIMEOUT).await;
        let _ = client.call("shutdown", json!({}), SHUTDOWN_TIMEOUT).await;
        client.connection.close_input().await;
        process.shutdown().await;
        match answer {
            Ok(mut value) => {
                let (reported, raw_usage, usage_clear, catalog) = match value.as_object_mut() {
                    Some(map) => (
                        map.remove("capabilities")
                            .filter(|capabilities| !capabilities.is_null()),
                        map.remove("usage").filter(|usage| !usage.is_null()),
                        map.remove("usageClear")
                            .and_then(|clear| clear.as_bool())
                            .unwrap_or(false),
                        // Lists GOAT cannot read never hide the models: the probe stands, and the
                        // lists count as a failed read (keep what is shown), with a fixed text.
                        ProbeCatalogUpdate::take_from(map).unwrap_or_else(|_| {
                            ProbeCatalogUpdate::Failed(UNREADABLE_CATALOG.to_owned())
                        }),
                    ),
                    None => (None, None, false, ProbeCatalogUpdate::Unchanged),
                };
                let result: ProviderProbeResult =
                    serde_json::from_value(value).map_err(|error| {
                        EngineError::Transport(format!("invalid probe result: {error}"))
                    })?;
                let mut result = sanitize_probe_result(result);
                redaction.scrub_opt_string(&mut result.message);
                redaction.scrub_opt_string(&mut result.auth.endpoint);
                redaction.scrub_opt_string(&mut result.auth.label);
                let reported = match reported {
                    Some(raw) => Some(
                        serde_json::from_value::<ProviderCapabilities>(raw).map_err(|error| {
                            EngineError::Transport(format!("invalid probe capabilities: {error}"))
                        })?,
                    ),
                    None => None,
                };
                let usage = match raw_usage {
                    Some(raw) => match serde_json::from_value::<ProviderUsageSnapshot>(raw) {
                        Ok(mut snap) => {
                            if snap.provider_instance_id.as_str().is_empty() {
                                snap.provider_instance_id = ProviderInstanceId::from(
                                    instance_id.unwrap_or(self.driver.driver_kind()),
                                );
                            }
                            ProbeUsageUpdate::Snapshot(snap)
                        }
                        Err(_) => {
                            if usage_clear {
                                ProbeUsageUpdate::Clear
                            } else {
                                ProbeUsageUpdate::Unchanged
                            }
                        }
                    },
                    None if usage_clear => ProbeUsageUpdate::Clear,
                    None => ProbeUsageUpdate::Unchanged,
                };
                // Only a successful probe (ready or warning) changes what the factory reports; an
                // error or disabled answer keeps the last successful one (v1 OpenCode driver.ts).
                let succeeded = matches!(
                    result.status,
                    ServerProviderState::Ready | ServerProviderState::Warning
                );
                if succeeded && let Ok(mut probed) = self.probed_capabilities.lock() {
                    *probed = reported;
                }
                Ok((
                    ProbeOutcome {
                        probe: result,
                        usage,
                    },
                    catalog,
                ))
            }
            Err(CallError::Remote(RemoteError { code, message }))
                if code.as_deref() == Some("unavailable") =>
            {
                Err(EngineError::Unavailable(redaction.scrub_text(&message)))
            }
            Err(error) => Err(start_error(error, &redaction)),
        }
    }

    async fn generate_text_inner(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        let redaction = EngineRedaction::from_server_password(
            target.server_password.as_deref(),
            target.home.as_deref(),
        );
        let (mut process, client, _inbound) = self.spawn(None, Default::default())?;
        let params = self.generate_text_params(target, &request);
        let answer = client.call("generate_text", params, request.timeout).await;
        let _ = client.call("shutdown", json!({}), SHUTDOWN_TIMEOUT).await;
        client.connection.close_input().await;
        process.shutdown().await;
        match answer {
            Ok(mut value) => value
                .as_object_mut()
                .and_then(|map| map.remove("value"))
                .filter(|v| !v.is_null())
                .ok_or_else(|| {
                    EngineError::Transport(format!(
                        "{} returned invalid structured output.",
                        self.engine.wire_name()
                    ))
                }),
            Err(CallError::Remote(RemoteError { code, message })) => {
                let message = redaction.scrub_text(&message);
                match code.as_deref() {
                    Some("unsupported") => Err(EngineError::Unsupported(message)),
                    Some("unavailable") => Err(EngineError::Unavailable(message)),
                    Some("start_failed") => Err(EngineError::StartFailed(message)),
                    Some("refused") => {
                        let lower = message.to_ascii_lowercase();
                        let reason = if lower.contains("quota")
                            || lower.contains("usage")
                            || lower.contains("rate limit")
                        {
                            goat2_engine_api::RefusalReason::Quota
                        } else if lower.contains("permission") || lower.contains("forbidden") {
                            goat2_engine_api::RefusalReason::Permission
                        } else {
                            goat2_engine_api::RefusalReason::Auth
                        };
                        Err(EngineError::Refused { reason, message })
                    }
                    _ => Err(EngineError::Transport(message)),
                }
            }
            Err(CallError::Timeout(_)) => Err(EngineError::Transport(format!(
                "{} text generation timed out.",
                self.engine.wire_name()
            ))),
            Err(CallError::Transport(_)) => Err(EngineError::Transport(format!(
                "{} engine helper exited before answering.",
                self.engine.wire_name()
            ))),
            Err(other @ (CallError::SendRefused | CallError::NotSent(_))) => Err(
                EngineError::Transport(redaction.scrub_text(&other.to_string())),
            ),
        }
    }
}
