//! [OpencodeFactory]: the [EngineFactory] for `opencode`, answering every method as the helper
//! driver did for OpenCode (`crates/goat2-engine-sdk/src/helper/factory.rs`, `helper.rs`) and
//! dispatching to a generation as the helper's `apps/engine-helper/src/engines/opencode/index.ts`
//! `opencodeEngine` did.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    EngineDriver, EngineRef, ProviderCapabilities, ProviderInstanceId, ProviderInteractionMode,
    ProviderProbeResult, ProviderSetup, ServerProviderAuthStatus, ServerProviderState,
};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, LaunchSpec, ProbeOptions, ProbeOutcome,
    ProbeUsageUpdate, ProviderTarget, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec,
    TextGenerationRequest,
};
use goat2_engine_sdk::attachments::AttachmentResolver;
use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
use goat2_engine_sdk::event_redaction::EngineRedaction;
use serde_json::Value;

use crate::seam::{
    ExternalServer, ProbeParams, ProbeReport, Settings, StartParams, TextParams, UsageReport,
};
use crate::select::{self, Generation, Probed};
use crate::session::{NativeSession, safe_runtime_mode};
use crate::sink::{EventSink, instance_of, iso_now};

/// Starting a session includes starting its server (the helper's `INITIALIZE_TIMEOUT`).
const START_TIMEOUT: Duration = Duration::from_secs(90);
/// One probe (the helper's `PROBE_TIMEOUT`).
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const SELECT_FAILED: &str = "OpenCode runtime generation could not be selected";

/// The native OpenCode driver.
#[derive(Clone, Default)]
pub struct OpencodeFactory {
    attachments: Option<AttachmentResolver>,
    /// Capabilities of the last successful probe (OpenCode 2 reports its own); None = static v1.
    probed_capabilities: Arc<Mutex<Option<ProviderCapabilities>>>,
}

impl std::fmt::Debug for OpencodeFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpencodeFactory")
            .field("attachments", &self.attachments.is_some())
            .finish_non_exhaustive()
    }
}

/// Trimmed, non-empty strings only (helper driver `sanitize_probe_result`).
fn sanitize(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn sanitize_probe(
    mut probe: ProviderProbeResult,
    redaction: &EngineRedaction,
) -> ProviderProbeResult {
    probe.version = sanitize(probe.version);
    probe.installed_version = probe.installed_version.map(sanitize);
    probe.binary_path = sanitize(probe.binary_path);
    probe.message = sanitize(probe.message);
    probe.auth.auth_type = sanitize(probe.auth.auth_type);
    probe.auth.label = sanitize(probe.auth.label);
    probe.auth.email = sanitize(probe.auth.email);
    probe.auth.profile_id = sanitize(probe.auth.profile_id);
    probe.auth.workspace_id = sanitize(probe.auth.workspace_id);
    probe.auth.endpoint = sanitize(probe.auth.endpoint);
    redaction.scrub_opt_string(&mut probe.message);
    redaction.scrub_opt_string(&mut probe.auth.endpoint);
    redaction.scrub_opt_string(&mut probe.auth.label);
    probe
}

/// The configured external server of a target: a trimmed URL, and its password only with it.
fn external(server_url: Option<&str>, server_password: Option<&str>) -> Option<ExternalServer> {
    let url = server_url.map(str::trim).filter(|url| !url.is_empty())?;
    Some(ExternalServer {
        url: url.to_owned(),
        password: server_password.unwrap_or_default().to_owned(),
    })
}

/// The instance launch with the allowlisted skill env merged under it (helper driver
/// `launch_json_with_skills`: an explicit instance env entry wins).
fn launch_with_skills(
    launch: Option<&LaunchSpec>,
    skills: &goat2_engine_api::SessionSkills,
) -> Option<LaunchSpec> {
    let safe = skills.safe_env();
    if safe.is_empty() {
        return launch.cloned();
    }
    let mut merged = launch.cloned().unwrap_or_default();
    let mut env: std::collections::BTreeMap<String, String> = safe.into_iter().collect();
    env.extend(merged.env);
    merged.env = env;
    Some(merged)
}

/// A probe result with status error, built field by field (no decode step that could fail).
pub(crate) fn error_probe(
    installed: bool,
    version: Option<String>,
    auth: ServerProviderAuthStatus,
    message: &str,
    cli: Option<goat2_contracts::ServerProviderCli>,
) -> ProviderProbeResult {
    ProviderProbeResult {
        installed,
        version,
        installed_version: None,
        cli,
        binary_path: None,
        status: ServerProviderState::Error,
        auth: goat2_contracts::ServerProviderAuth {
            status: auth,
            auth_type: None,
            label: None,
            email: None,
            action: None,
            can_logout: None,
            subscription_sharing: None,
            profile_id: None,
            workspace_id: None,
            endpoint: None,
            login_state: None,
            source: None,
            plan_tier: None,
            plan_required: None,
            expired: None,
            uses_gemini_api: None,
            uses_stored_gemini_key: None,
        },
        models: Vec::new(),
        slash_commands: None,
        skills: None,
        checked_at: iso_now(),
        catalog_freshness: None,
        catalog_fetched_at: None,
        message: Some(message.to_owned()),
    }
}

/// The helper's `externalProbeFailure` (index.ts:24-52): fixed texts, never the server's.
pub(crate) fn external_probe_failure(detail: &str, version: Option<String>) -> ProviderProbeResult {
    let lower = detail.to_lowercase();
    let auth = [
        "401",
        "unauthorized",
        "rejected authentication",
        "rejected the password",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    if auth {
        return error_probe(
            true,
            version,
            ServerProviderAuthStatus::Unauthenticated,
            "OpenCode server rejected authentication. Check the server URL and password.",
            None,
        );
    }
    let kept = [
        "The OpenCode server URL is not a valid http:// or https:// URL.",
        "The server did not identify itself as OpenCode.",
        "OpenCode 1.x server version could not be verified",
    ]
    .contains(&detail);
    let message = if kept {
        detail
    } else {
        "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct."
    };
    error_probe(
        true,
        version,
        ServerProviderAuthStatus::Unknown,
        message,
        None,
    )
}

fn external_failure_report(detail: &str) -> ProbeReport {
    ProbeReport {
        probe: external_probe_failure(detail, None),
        capabilities: None,
        usage: UsageReport::Unchanged,
        catalog: ProbeCatalogUpdate::Unchanged,
    }
}

impl OpencodeFactory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolve attachment files so each input carries the absolute path of its saved file.
    pub fn with_attachment_resolver(mut self, resolver: AttachmentResolver) -> Self {
        self.attachments = Some(resolver);
        self
    }

    fn start_params(&self, spec: &SessionSpec) -> StartParams {
        let instance = spec.instance.as_ref();
        StartParams {
            thread_id: spec.thread_id.clone(),
            cwd: PathBuf::from(&spec.engine.cwd),
            resume: spec
                .resume
                .as_ref()
                .filter(|reference| reference.driver == EngineDriver::Opencode)
                .map(|reference| reference.id.clone()),
            settings: Settings {
                model_selection: spec.engine.model_selection.clone(),
                runtime_mode: safe_runtime_mode(&spec.engine.runtime_mode),
                interaction_mode: spec
                    .engine
                    .interaction_mode
                    .clone()
                    .unwrap_or(ProviderInteractionMode::Default),
            },
            mcp: spec.mcp.clone(),
            instructions: spec.instructions.clone(),
            launch: launch_with_skills(spec.launch(), &spec.skills).map(Into::into),
            external_mcp_servers: spec
                .external_mcp_servers
                .iter()
                .filter(|server| !server.is_reserved_goat_name())
                .cloned()
                .collect(),
            native_subagent_limit: spec.native_subagent_limit,
            skills: spec.skills.clone(),
            instance_id: instance_of(spec).as_str().to_owned(),
            external: instance.and_then(|target| {
                external(
                    target.server_url.as_deref(),
                    target.server_password.as_deref(),
                )
            }),
        }
    }

    /// The generation to run: the external server's own answer, else the installed CLI's.
    async fn generation(
        launch: &mut Option<select::Cli>,
        cwd: Option<&Path>,
        external: Option<&ExternalServer>,
    ) -> Result<Probed, select::Failure> {
        match external {
            Some(server) => select::external(server)
                .await
                .map_err(|_| select::Failure::Rejected),
            None => select::local(launch, cwd).await,
        }
    }

    /// Charge version selection to the probe budget and keep the pinned launch for both generations.
    async fn probe_report(mut params: ProbeParams) -> Result<ProbeReport, EngineError> {
        // index.ts:191: the probe budget counts the selection too.
        let started = tokio::time::Instant::now();
        let selected = if let Some(server) = &params.external {
            match select::external(server).await {
                Ok(found) => found,
                Err(detail) => return Ok(external_failure_report(detail)),
            }
        } else {
            match select::local(&mut params.launch, params.cwd.as_deref()).await {
                Ok(found) => found,
                Err(failure) => return Ok(crate::v1::version_failure(failure)),
            }
        };
        match selected.generation {
            Generation::V2 => crate::v2::probe(params, selected, started).await,
            Generation::V1 => crate::v1::probe(params).await,
        }
    }

    /// [EngineFactory::probe_instance_full] plus the engine's skills and slash commands (with
    /// `cwd` None the machine lists, else that folder's).
    pub async fn probe_instance_with_catalog(
        &self,
        target: &ProviderTarget,
        cwd: Option<&Path>,
    ) -> Result<(ProbeOutcome, ProbeCatalogUpdate), EngineError> {
        self.probe_full(
            target.instance_id.as_str(),
            target.home.as_deref(),
            target.launch.as_ref(),
            external(
                target.server_url.as_deref(),
                target.server_password.as_deref(),
            ),
            cwd,
        )
        .await
    }

    async fn probe_full(
        &self,
        instance_id: &str,
        home: Option<&Path>,
        launch: Option<&LaunchSpec>,
        external: Option<ExternalServer>,
        cwd: Option<&Path>,
    ) -> Result<(ProbeOutcome, ProbeCatalogUpdate), EngineError> {
        let redaction = EngineRedaction::from_server_password(
            external.as_ref().map(|server| server.password.as_str()),
            home,
        );
        let is_external = external.is_some();
        let params = ProbeParams {
            instance_id: instance_id.to_owned(),
            cwd: cwd.map(Path::to_path_buf),
            launch: launch.cloned().map(Into::into),
            external,
        };
        let report = match tokio::time::timeout(PROBE_TIMEOUT, Self::probe_report(params)).await {
            Ok(result) => result.map_err(|error| scrub_error(error, &redaction))?,
            Err(_) if is_external => external_failure_report("OpenCode probe timed out"),
            Err(_) => return Err(EngineError::Transport("OpenCode probe timed out".into())),
        };
        let mut probe = sanitize_probe(report.probe, &redaction);
        // Only a successful probe changes what the factory reports (v1 OpenCode driver.ts).
        if matches!(
            probe.status,
            ServerProviderState::Ready | ServerProviderState::Warning
        ) {
            *self
                .probed_capabilities
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = report.capabilities;
        } else if is_external
            && probe.status == ServerProviderState::Error
            && probe.auth.status == ServerProviderAuthStatus::Unknown
        {
            // The UI offers CLI repair on error. A configured server needs no local CLI.
            probe.status = ServerProviderState::Warning;
            // Preserve the connection failure in the manifest instead of inferring a logout.
            probe.auth.login_state = Some(goat2_contracts::ProviderLoginState::Error);
        }
        let usage = match report.usage {
            UsageReport::Unchanged => ProbeUsageUpdate::Unchanged,
            UsageReport::Clear => ProbeUsageUpdate::Clear,
            UsageReport::Snapshot(mut snapshot) => {
                if snapshot.provider_instance_id.as_str().is_empty() {
                    snapshot.provider_instance_id = ProviderInstanceId::from(instance_id);
                }
                ProbeUsageUpdate::Snapshot(snapshot)
            }
        };
        Ok((ProbeOutcome { probe, usage }, report.catalog))
    }

    async fn text(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        let external = external(
            target.server_url.as_deref(),
            target.server_password.as_deref(),
        );
        let redaction = EngineRedaction::from_server_password(
            external.as_ref().map(|server| server.password.as_str()),
            target.home.as_deref(),
        );
        let mut launch = target.launch.clone().map(Into::into);
        let selected = Self::generation(&mut launch, Some(&request.cwd), external.as_ref())
            .await
            .map_err(|error| {
                EngineError::StartFailed(error.message(&format!("{SELECT_FAILED}.")))
            })?;
        let params = TextParams {
            model: request.model,
            reasoning_effort: request.reasoning_effort,
            prompt: request.prompt,
            timeout: request.timeout,
            launch,
            instance_id: target.instance_id.as_str().to_owned(),
            external,
        };
        let answer = match selected.generation {
            Generation::V2 => crate::v2::generate_text(params).await,
            Generation::V1 => crate::v1::generate_text(params).await,
        };
        answer.map_err(|error| scrub_error(error, &redaction))
    }
}

fn scrub_error(error: EngineError, redaction: &EngineRedaction) -> EngineError {
    match error {
        EngineError::Unavailable(m) => EngineError::Unavailable(redaction.scrub_text(&m)),
        EngineError::StartFailed(m) => EngineError::StartFailed(redaction.scrub_text(&m)),
        EngineError::Transport(m) => EngineError::Transport(redaction.scrub_text(&m)),
        EngineError::Unsupported(m) => EngineError::Unsupported(redaction.scrub_text(&m)),
        EngineError::NotAllowed(m) => EngineError::NotAllowed(redaction.scrub_text(&m)),
        EngineError::Refused { reason, message } => EngineError::Refused {
            reason,
            message: redaction.scrub_text(&message),
        },
        EngineError::SchemaEnforcement { message } => EngineError::SchemaEnforcement {
            message: redaction.scrub_text(&message),
        },
        other => other,
    }
}

#[async_trait]
impl EngineFactory for OpencodeFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    /// P0-01.8: the session's instructions reach the server only through the backend's start and
    /// its later prompts; both go out under the gate.
    fn send_gate_support(&self) -> bool {
        true
    }

    /// A gate that already refuses starts nothing; the backend's start (server launch, session
    /// create or resume, instructions written) runs under one permit; refused, nothing starts.
    /// The session keeps the gate for its turn starts and steers.
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let refused = || EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into());
        if let Some(gate) = &gate {
            drop(gate.acquire().await.map_err(|_| refused())?);
        }
        let redaction = EngineRedaction::from_spec(&spec);
        let (sink, events) = EventSink::new(spec.thread_id.clone(), redaction.clone());
        let mut params = self.start_params(&spec);
        let selected = Self::generation(
            &mut params.launch,
            Some(params.cwd.as_path()),
            params.external.as_ref(),
        )
        .await
        .map_err(|error| EngineError::StartFailed(error.message(SELECT_FAILED)))?;
        let permit = match &gate {
            Some(gate) => Some(gate.acquire().await.map_err(|_| refused())?),
            None => None,
        };
        let dyn_sink: Arc<dyn crate::seam::Sink> = sink.clone();
        let started = match selected.generation {
            Generation::V2 => {
                tokio::time::timeout(START_TIMEOUT, crate::v2::start(params, dyn_sink)).await
            }
            Generation::V1 => {
                tokio::time::timeout(START_TIMEOUT, crate::v1::start(params, dyn_sink)).await
            }
        };
        drop(permit);
        let backend: Arc<dyn crate::seam::Backend> = Arc::from(
            started
                .map_err(|_| EngineError::StartFailed("OpenCode did not start in time".into()))?
                .map_err(|error| scrub_error(error, &redaction))?,
        );
        let engine_ref = backend.engine_ref();
        if engine_ref.is_empty() {
            backend.shutdown().await;
            return Err(EngineError::StartFailed(
                "OpenCode started without a session id".into(),
            ));
        }
        sink.set_engine_ref(&engine_ref);
        if backend.unread_steers_cancelled_on_exit() {
            sink.track_unread_steers();
        }
        let session = NativeSession::new(
            backend,
            sink,
            spec.thread_id.clone(),
            self.attachments.clone(),
            gate,
        );
        Ok(EngineHandle {
            session: Box::new(session),
            events,
            engine_ref: EngineRef {
                driver: EngineDriver::Opencode,
                id: engine_ref,
            },
        })
    }

    /// OpenCode's CLI resume of a session GOAT's server created could not be checked (helper).
    fn terminal_resume(
        &self,
        _target: &ProviderTarget,
        _session: &EngineRef,
        _engine: &goat2_contracts::EngineConfig,
    ) -> Result<goat2_engine_api::TerminalLaunch, EngineError> {
        Err(EngineError::Unsupported("terminal_resume".into()))
    }

    fn capabilities(&self) -> ProviderCapabilities {
        if let Some(probed) = self
            .probed_capabilities
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return probed;
        }
        goat2_engine_sdk::capabilities::opencode()
    }

    /// Plan mode needs OpenCode 2 (helper factory).
    fn supports_plan_mode(&self, probe: &ProviderProbeResult) -> bool {
        probe
            .version
            .as_deref()
            .and_then(|v| v.trim().trim_start_matches('v').split('.').next())
            .and_then(|major| major.parse::<u64>().ok())
            .is_some_and(|major| major >= 2)
    }

    fn screen_approval_identity(&self) -> bool {
        true
    }

    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        self.probe_full(EngineDriver::Opencode.driver_kind(), None, None, None, None)
            .await
            .map(|(outcome, _)| outcome.probe)
    }

    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        self.probe_instance_with_catalog(target, None)
            .await
            .map(|(outcome, _)| outcome.probe)
    }

    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        self.probe_instance_with_catalog(target, None)
            .await
            .map(|(outcome, _)| outcome)
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        let timeout = request.timeout;
        tokio::time::timeout(timeout, self.text(target, request))
            .await
            .unwrap_or_else(|_| {
                Err(EngineError::Transport(
                    "opencode text generation timed out.".into(),
                ))
            })
    }

    fn setup(&self) -> ProviderSetup {
        ProviderSetup {
            can_authenticate: false,
            can_install: false,
            documentation_url: Some("https://opencode.ai/docs/providers/".into()),
        }
    }
}

#[cfg(test)]
#[path = "factory_tests.rs"]
mod tests;
