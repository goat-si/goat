//! [EngineFactory] for the fake engine: process starts, probes, forks, sign-in and install.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{EngineDriver, EngineRef};
use tokio::sync::mpsc;

use crate::engine::{
    EngineError, EngineFactory, EngineHandle, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec,
};
use crate::util::new_id;

use super::{FakeCall, FakeEngine, FakeSession, wait_for_release};

#[async_trait]
impl EngineFactory for FakeEngine {
    async fn remove_session(
        &self,
        removal: crate::engine::SessionRemoval,
    ) -> Result<crate::engine::SessionRemoved, EngineError> {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .removed_sessions
            .push(removal);
        Ok(crate::engine::SessionRemoved::Removed {
            databases: Vec::new(),
        })
    }
    fn vault_fence_support(
        &self,
        target: &crate::engine::ProviderTarget,
    ) -> goat2_engine_api::vault_fence::VaultFenceSupport {
        let state = self.fence_state();
        if (state.never_fenced.iter()).any(|id| id == target.instance_id.as_str()) {
            return goat2_engine_api::vault_fence::VaultFenceSupport::Unsupported;
        }
        state.vault_fence_support
    }
    fn account_files(
        &self,
        _: &crate::engine::ProviderTarget,
    ) -> Result<goat2_engine_api::vault_fence::AccountFiles, String> {
        use goat2_engine_api::vault_fence::{AccountFiles, FILES_UNKNOWN, VaultFenceSupport};
        match self.fence_state().vault_fence_support {
            VaultFenceSupport::Supported => Ok(AccountFiles::default()),
            _ => Err(FILES_UNKNOWN.into()),
        }
    }
    fn supports_cache_keepwarm(&self) -> bool {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cache_keepwarm
    }
    async fn cache_keepwarm_ping(
        &self,
        _engine_ref: &goat2_contracts::EngineRef,
    ) -> Result<crate::engine::CacheKeepwarmUsage, EngineError> {
        let mut shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !shared.cache_keepwarm {
            return Err(EngineError::Unsupported("cache keepwarm ping".into()));
        }
        shared.cache_requests.0 += 1;
        Ok(crate::engine::CacheKeepwarmUsage {
            cache_read_tokens: 100_000,
            ..Default::default()
        })
    }
    async fn cache_expiry_compact(
        &self,
        _engine_ref: &goat2_contracts::EngineRef,
    ) -> Result<(), EngineError> {
        let mut shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !shared.cache_keepwarm {
            return Err(EngineError::Unsupported("cache expiry compaction".into()));
        }
        shared.cache_requests.1 += 1;
        Ok(())
    }
    fn supports_plan_mode(&self, _: &str, _: &goat2_contracts::ProviderProbeResult) -> bool {
        self.lock_shared().supports_plan_mode
    }
    async fn generate_text(
        &self,
        _target: &crate::engine::ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        let (answer, delay, hold, panic) = {
            let mut shared = self.lock_shared();
            shared.calls.push(FakeCall::GenerateText {
                thread_id: request.thread_id.clone(),
                model: request.model.clone(),
                reasoning_effort: request.reasoning_effort.clone(),
                prompt: request.prompt.clone(),
            });
            (
                shared.text_answer.clone(),
                shared.text_delay,
                shared.text_hold.clone(),
                shared.text_panic,
            )
        };
        assert!(!panic, "fake generate_text panic");
        if let Some(hold) = hold {
            let _ = hold.acquire().await;
        }
        tokio::time::sleep(delay).await;
        match answer {
            None => Err(EngineError::Unsupported("generate_text".into())),
            Some(Ok(value)) => Ok(value),
            Some(Err(error)) => Err(error),
        }
    }

    async fn auth_logout(
        &self,
        target: &crate::engine::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let hold = {
            let mut shared = self.lock_shared();
            shared.logouts += 1;
            if shared.logout_succeeds {
                return serde_json::from_value(serde_json::json!({
                    "instanceId": target.instance_id, "phase": "idle", "flowId": null,
                    "authorizationUrl": null, "expiresAt": null, "message": null,
                }))
                .map_err(|error| EngineError::Transport(error.to_string()));
            }
            shared.logout_hold.clone()
        };
        let Some(hold) = hold else {
            return Err(EngineError::Unsupported("auth_logout".into()));
        };
        wait_for_release(Some(hold)).await;
        Err(EngineError::Transport("the agent's sign-out failed".into()))
    }

    /// The fake stands in for Codex, so it reports v1's Codex capabilities.
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        let shared = self.lock_shared();
        shared
            .fork_capabilities
            .clone()
            .or_else(|| shared.capabilities.clone())
            .unwrap_or_else(crate::engine::codex::codex_capabilities)
    }

    fn screen_approval_identity(&self) -> bool {
        self.lock_shared().screen_approval_identity.unwrap_or(true)
    }

    async fn fork(&self, spec: crate::engine::NativeForkSpec) -> Result<EngineRef, EngineError> {
        let (result, hold) = {
            let mut shared = self.lock_shared();
            shared.fork_specs.push(spec);
            (shared.fork_result.clone(), shared.fork_hold.clone())
        };
        wait_for_release(hold).await;
        result.unwrap_or_else(|| Err(EngineError::Unsupported("fork".into())))
    }

    async fn probe(&self) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        let (probe, delay, hold) = {
            let mut shared = self.lock_shared();
            shared.probes += 1;
            (
                shared.probe.clone(),
                shared.probe_delay,
                shared.probe_hold.clone(),
            )
        };
        tokio::time::sleep(delay).await;
        wait_for_release(hold).await;
        probe.unwrap_or_else(|| Err(EngineError::Unsupported("probe".into())))
    }

    async fn checked_program(
        &self,
        _: &crate::engine::ProviderTarget,
    ) -> Option<std::path::PathBuf> {
        self.lock_shared().checked_program.clone()
    }

    async fn probe_instance(
        &self,
        target: &crate::engine::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        let own = {
            let mut shared = self.lock_shared();
            shared.probe_targets.push(target.clone());
            shared
                .probe_for
                .get(&target.instance_id.to_string())
                .cloned()
                .map(|probe| (probe, shared.probe_delay, shared.probe_hold.clone()))
        };
        match own {
            Some((probe, delay, hold)) => {
                tokio::time::sleep(delay).await;
                wait_for_release(hold).await;
                probe
            }
            None => self.probe().await,
        }
    }

    async fn probe_instance_with(
        &self,
        target: &crate::engine::ProviderTarget,
        options: &crate::engine::ProbeOptions,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        self.lock_shared()
            .probe_options
            .push((target.instance_id.to_string(), options.clone()));
        self.probe_instance(target).await
    }

    fn setup(&self) -> goat2_contracts::ProviderSetup {
        self.lock_shared()
            .setup
            .clone()
            .unwrap_or(goat2_contracts::ProviderSetup {
                can_authenticate: false,
                can_install: false,
                documentation_url: None,
            })
    }

    async fn auth_methods(
        &self,
        _target: &crate::engine::ProviderTarget,
    ) -> Result<Vec<goat2_contracts::ProviderAuthMethod>, EngineError> {
        let shared = self.lock_shared();
        shared
            .auth
            .as_ref()
            .map(|(methods, _)| methods.clone())
            .ok_or_else(|| EngineError::Unsupported("auth_methods".into()))
    }

    async fn auth_start(
        &self,
        _target: &crate::engine::ProviderTarget,
        _method_id: Option<String>,
        updates: mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let (start, hold) = {
            let mut shared = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some((_, start)) = shared.auth.clone() else {
                return Err(EngineError::Unsupported("auth_start".into()));
            };
            shared.auth_starts += 1;
            (start, shared.auth_start_hold.clone())
        };
        wait_for_release(hold).await;
        let mut shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        shared.auth_updates = Some(updates);
        Ok(start)
    }

    async fn auth_cancel(
        &self,
        target: &crate::engine::ProviderTarget,
        flow_id: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let shared = self.lock_shared();
        let Some((_, start)) = shared.auth.clone() else {
            return Err(EngineError::Unsupported("auth_cancel".into()));
        };
        Ok(goat2_contracts::ProviderAuthState {
            instance_id: target.instance_id.clone(),
            phase: goat2_contracts::ProviderAuthPhase::Cancelled,
            flow_id: Some(flow_id.to_owned()),
            authorization_url: None,
            ..start
        })
    }

    /// Records only the field names of a credentials answer (never the values) and answers the
    /// flow as verifying.
    async fn auth_respond(
        &self,
        target: &crate::engine::ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let mut shared = self.lock_shared();
        let Some((_, start)) = shared.auth.clone() else {
            return Err(EngineError::Unsupported("auth_respond".into()));
        };
        let goat2_contracts::ProviderAuthResponse::Credentials { values } = response else {
            return Err(EngineError::Unsupported("auth_respond".into()));
        };
        shared.auth_responses.push((
            flow_id.to_owned(),
            interaction_id.to_owned(),
            values.into_keys().collect(),
        ));
        let (flow_id, phase) = shared.auth_respond_answer.clone().unwrap_or((
            Some(flow_id.to_owned()),
            goat2_contracts::ProviderAuthPhase::Verifying,
        ));
        Ok(goat2_contracts::ProviderAuthState {
            instance_id: target.instance_id.clone(),
            phase,
            flow_id,
            authorization_url: None,
            ..start
        })
    }

    async fn install_start(
        &self,
        _launch: Option<&crate::engine::LaunchSpec>,
        updates: mpsc::UnboundedSender<goat2_contracts::ProviderInstallState>,
    ) -> Result<goat2_contracts::ProviderInstallState, EngineError> {
        let mut shared = self.lock_shared();
        let Some(start) = shared.install.clone() else {
            return Err(EngineError::Unsupported("install_start".into()));
        };
        shared.install_updates = Some(updates);
        Ok(start)
    }

    /// Records only the flow a pasted sign-in address finished and answers it as verifying.
    async fn auth_complete(
        &self,
        target: &crate::engine::ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let _ = callback_url;
        let mut shared = self.lock_shared();
        let Some((_, start)) = shared.auth.clone() else {
            return Err(EngineError::Unsupported("auth_complete".into()));
        };
        shared.auth_completions.push(flow_id.to_owned());
        Ok(goat2_contracts::ProviderAuthState {
            instance_id: target.instance_id.clone(),
            phase: goat2_contracts::ProviderAuthPhase::Verifying,
            flow_id: Some(flow_id.to_owned()),
            authorization_url: None,
            ..start
        })
    }

    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    fn supports_bot_api_confinement(&self) -> bool {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .bot_api_confinement
    }

    /// Records what the host handed the confined launch, then starts like any fake session.
    async fn start_bot_api_confined(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        {
            let mut shared = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !shared.bot_api_confinement {
                return Err(EngineError::Unsupported("bot_api_confined".into()));
            }
            shared.confined_starts.push(super::FakeConfinedStart {
                thread_id: spec.thread_id.clone(),
                runtime_mode: spec.engine.runtime_mode.clone(),
                cwd: spec.engine.cwd.clone(),
                external_mcp_servers: spec.external_mcp_servers.len(),
                skills_empty: spec.skills == crate::engine::SessionSkills::default(),
                native_subagent_limit: spec.native_subagent_limit,
                instructions: spec
                    .instructions
                    .as_ref()
                    .and_then(|i| i.append_system_prompt.clone()),
                resume: spec.resume.is_some(),
            });
        }
        self.start_gated(spec, None).await
    }

    fn send_gate_support(&self) -> bool {
        true
    }

    fn enforces_skill_scope(&self) -> bool {
        self.shared
            .lock()
            .is_ok_and(|shared| shared.enforces_skill_scope)
    }

    /// Like a real driver: the gate is passed right before the session's instructions are
    /// "written" (recorded), after the start holds; a refusal records nothing.
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let now = self.starting.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_starting.fetch_max(now, Ordering::SeqCst);
        loop {
            let released = self.start_gate.notified();
            if !self.lock_shared().hold_starts {
                break;
            }
            released.await;
        }
        let script = self.lock_shared().script.clone();
        if script.start_ms > 0 {
            tokio::time::sleep(Duration::from_millis(script.start_ms)).await;
        }
        self.starting.fetch_sub(1, Ordering::SeqCst);
        if let Some(reason) = script.fail_start {
            return Err(EngineError::StartFailed(reason));
        }
        let session_gate = gate.clone();
        let _permit = match gate {
            Some(gate) => match gate.acquire().await {
                Ok(permit) => Some(permit),
                Err(_) => {
                    self.lock_shared().refused_sends += 1;
                    return Err(EngineError::NotAllowed(
                        SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                    ));
                }
            },
            None => None,
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let engine_id = spec
            .resume
            .as_ref()
            .map(|r| r.id.clone())
            .unwrap_or_else(|| new_id("fakethread"));
        {
            let mut shared = self.lock_shared();
            shared.start_targets.push(spec.instance.clone());
            let is_fenced = spec.vault_fence.is_some();
            shared
                .start_fences
                .push((spec.thread_id.clone(), is_fenced));
            shared.start_instructions.push(spec.instructions.clone());
            shared.start_skills.push(spec.skills.clone());
            shared
                .start_external_mcp_servers
                .push(spec.external_mcp_servers.clone());
            shared.start_cwds.push((
                spec.thread_id.clone(),
                spec.engine.cwd.clone(),
                spec.resume.as_ref().map(|r| r.id.clone()),
            ));
            if let Some(url) = (spec.skills.runtime_env).get(goat2_engine_api::HOST_MCP_URL_ENV) {
                (shared.host_mcp_urls).insert(spec.thread_id.clone(), url.clone());
            }
            shared.calls.push(FakeCall::Start {
                thread_id: spec.thread_id.clone(),
                resume: spec.resume.as_ref().map(|r| r.id.clone()),
                process_generation: spec.process_generation,
                mcp_token: spec.mcp.bearer_token.clone(),
            });
            shared.senders.insert(spec.thread_id.clone(), tx.clone());
            shared.program_status.remove(&spec.thread_id);
            shared.exited_sessions.remove(&spec.thread_id);
            shared.running_program.remove(&spec.thread_id);
        }
        Ok(EngineHandle {
            session: Box::new(FakeSession {
                thread_id: spec.thread_id,
                engine: self.clone(),
                tx,
                session_gate,
                empty_interrupts: Arc::new(AtomicUsize::new(0)),
            }),
            events: rx,
            engine_ref: EngineRef {
                driver: self
                    .lock_shared()
                    .driver
                    .clone()
                    .unwrap_or(EngineDriver::Codex),
                id: engine_id,
            },
        })
    }
}
