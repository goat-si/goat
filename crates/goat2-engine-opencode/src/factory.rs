//! [OpencodeFactory]: the [EngineFactory] for `opencode`, answering every method as the helper
//! driver did for OpenCode (`crates/goat2-engine-sdk/src/helper/factory.rs`, `helper.rs`) and
//! dispatching to a generation as the helper's `apps/engine-helper/src/engines/opencode/index.ts`
//! `opencodeEngine` did.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    EngineDriver, EngineRef, ProviderCapabilities, ProviderInstanceId, ProviderInteractionMode,
    ProviderProbeResult, ProviderSetup, ServerProviderAuthStatus, ServerProviderState,
};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, LaunchSpec, NativeForkSpec, ProbeOptions,
    ProbeOutcome, ProbeUsageUpdate, ProviderTarget, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate,
    SessionSpec, TerminalLaunch, TextGenerationRequest, WorkspaceProbeResult,
};
use goat2_engine_sdk::attachments::AttachmentResolver;
use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
use goat2_engine_sdk::event_redaction::EngineRedaction;
use goat2_engine_sdk::process::Launch;
use serde_json::Value;

use crate::account_files;
use crate::runtime::http::{Http, safe_origin};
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
/// The host waits 20 seconds for a fork that goes back to an earlier turn and 30 for others. What is left of them is for
/// OpenCode's copy, because only before it is asked can the host safely fork in another way.
const READY_TIMEOUT: Duration = Duration::from_secs(12);
const NOT_READY: &str = "OpenCode was not ready in time";
const SELECT_FAILED: &str = "OpenCode runtime generation could not be selected";
/// What every OpenCode message id starts with. The turns of GOAT's own sessions are called `<session>:attempt:<uuid>`.
const MESSAGE_ID: &str = "msg_";
/// For a terminal on an external server that GOAT has not reached yet.
const SERVER_UNCHECKED: &str = "GOAT has not reached this OpenCode server yet, so it does not know how to attach a terminal to it. Check the provider in Settings, then try again.";
/// The address of a server is an argument of its terminal, which other programs of this computer can see.
const URL_NOT_PLAIN: &str = "The OpenCode server URL holds a user name, a password or a query, which a terminal would show. Use the plain address and the server password setting.";

/// The native OpenCode driver.
#[derive(Clone, Default)]
pub struct OpencodeFactory {
    attachments: Option<AttachmentResolver>,
    /// Capabilities of the last successful probe (OpenCode 2 reports its own); None = static v1.
    probed_capabilities: Arc<Mutex<Option<ProviderCapabilities>>>,
    /// The generation of each external server that answered, by its address.
    external_generations: Arc<Mutex<BTreeMap<String, Generation>>>,
}

/// One native fork, for either generation.
pub(crate) struct ForkParams {
    /// The session to copy.
    pub source: String,
    /// The last message to keep, with everything up to the next user message. None = the whole session.
    pub last_message: Option<String>,
    pub cwd: PathBuf,
    pub launch: Option<select::Cli>,
    pub external: Option<ExternalServer>,
    /// When everything before the fork itself has to be done.
    pub ready_by: tokio::time::Instant,
}

impl ForkParams {
    fn new(spec: &NativeForkSpec) -> Result<Self, EngineError> {
        let is_own = |driver: &EngineDriver, id: &str| {
            *driver == EngineDriver::Opencode && !id.trim().is_empty()
        };
        if !is_own(&spec.source.driver, &spec.source.id) {
            return Err(nothing_forked("the source is not an OpenCode session"));
        }
        let last_message = match &spec.source_turn {
            Some(turn)
                if is_own(&turn.driver, &turn.id)
                    && turn.id.len() > MESSAGE_ID.len()
                    && turn.id.starts_with(MESSAGE_ID) =>
            {
                Some(turn.id.clone())
            }
            // A fork of the whole session would show the turns after this one.
            Some(_) => {
                return Err(nothing_forked(
                    "the source turn does not name an OpenCode message",
                ));
            }
            None => None,
        };
        Ok(Self {
            source: spec.source.id.clone(),
            last_message,
            cwd: PathBuf::from(&spec.target_engine.cwd),
            launch: spec.target_instance.launch.clone().map(Into::into),
            external: external(&spec.target_instance),
            ready_by: tokio::time::Instant::now() + READY_TIMEOUT,
        })
    }
}

/// Something that comes before the fork itself, as long as there is time for it.
pub(crate) async fn before_fork<T, E: std::fmt::Display>(
    ready_by: tokio::time::Instant,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, EngineError> {
    match tokio::time::timeout_at(ready_by, work).await {
        Ok(result) => result.map_err(nothing_forked),
        Err(_) => Err(nothing_forked(NOT_READY)),
    }
}

/// The first message that the person took back in this session, which both generations would copy otherwise.
pub(crate) fn first_undone(source: &Value) -> Result<Option<String>, &'static str> {
    let Some(undone) = source.get("revert").filter(|undone| undone.is_object()) else {
        return Ok(None);
    };
    let has_part = undone.get("partID").is_some_and(|part| !part.is_null());
    let message = undone.get("messageID").and_then(Value::as_str);
    match (message, has_part) {
        (Some(message), false) => Ok(Some(message.to_owned())),
        _ => Err("a part of a message was undone, and a fork cannot leave that out"),
    }
}

/// An error that lets the host fork in another way, because no native session was made ([EngineFactory::fork]).
pub(crate) fn nothing_forked(reason: impl std::fmt::Display) -> EngineError {
    EngineError::Unsupported(format!("fork: {reason}"))
}

/// An error after which a new session may exist.
pub(crate) fn outcome_unknown(reason: impl std::fmt::Display) -> EngineError {
    EngineError::Transport(format!("fork: {reason}"))
}

/// The id in OpenCode's answer to a fork of `source`.
pub(crate) fn new_session(answer: &Value, source: &str) -> Result<String, EngineError> {
    let id = answer.get("id").and_then(Value::as_str);
    id.filter(|id| !id.trim().is_empty() && *id != source)
        .map(str::to_owned)
        .ok_or_else(|| outcome_unknown("OpenCode answered without a new session"))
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
pub(crate) fn external(target: &ProviderTarget) -> Option<ExternalServer> {
    let url = target.server_url.as_deref().map(str::trim);
    Some(ExternalServer {
        url: url.filter(|url| !url.is_empty())?.to_owned(),
        password: target.server_password.clone().unwrap_or_default(),
    })
}

/// Sign-ins of other providers that GOAT can have been started with. A server that GOAT starts does not get them either
/// ([crate::runtime::server]). The settings of the account can still set them.
const OTHER_PROVIDERS: [&str; 8] = [
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CURSOR_API_KEY",
    "CURSOR_AUTH_TOKEN",
    "MUSE_API_KEY",
    "META_API_KEY",
];

/// The environment of a terminal: what GOAT was started with and what `launch` sets, without the names it removes.
fn terminal_env(
    launch: &Launch,
    inherited: impl Iterator<Item = (OsString, OsString)>,
) -> BTreeMap<OsString, OsString> {
    use goat2_engine_api::process::{
        env_name_matches, env_prefix_matches, is_host_identity_env_key, is_mcp_auth_env_key,
    };
    let is_removed = |name: &OsString| {
        let name = name.to_string_lossy();
        let mut names = launch.env_remove.iter().filter_map(|name| name.to_str());
        let mut prefixes = launch.env_remove_prefixes.iter();
        names.any(|removed| env_name_matches(&name, removed))
            || prefixes.any(|prefix| env_prefix_matches(&name, prefix))
            || is_host_identity_env_key(&name)
            || is_mcp_auth_env_key(&name)
    };
    let is_other = |name: &OsString| {
        let name = name.to_string_lossy();
        (OTHER_PROVIDERS.iter()).any(|other| env_name_matches(&name, other))
    };
    inherited
        .filter(|(name, _)| !is_other(name))
        .chain(launch.env_set.iter().cloned())
        .filter(|(name, _)| !is_removed(name))
        .collect()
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
        provider_sources: None,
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
            external: instance.and_then(external),
            additional_workspace_roots: (spec.engine.additional_workspace_roots.iter().flatten())
                .map(PathBuf::from)
                .collect(),
        }
    }

    /// Keep what an external server is, for a terminal on it.
    fn remember(&self, server: &ExternalServer, generation: &Generation) {
        (self.external_generations.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .insert(server.url.clone(), generation.clone());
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
            params.launch.get_or_insert_default().is_check = true;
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
            external(target),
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
        let server = external.clone();
        let is_external = server.is_some();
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
        let found = probe.version.as_deref().and_then(select::classify_cli);
        if let (Some(server), Some(found)) = (&server, found) {
            self.remember(server, &found.generation);
        }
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
        let external = external(target);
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
        if let Some(server) = &params.external {
            self.remember(server, &selected.generation);
        }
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

    /// A copy of the session, up to the turn that the host names, made by a server that lives as long as this call (or by the
    /// configured external one).
    ///
    /// The turns of GOAT's own sessions have names that OpenCode does not know, so a fork from one of those is refused before
    /// anything starts, and the host makes it from its own history.
    async fn fork(&self, spec: NativeForkSpec) -> Result<EngineRef, EngineError> {
        let mut params = ForkParams::new(&spec)?;
        let password = params.external.as_ref().map(|server| &*server.password);
        let redaction =
            EngineRedaction::from_server_password(password, spec.target_instance.home.as_deref());
        let selected = async {
            let (launch, server) = (&mut params.launch, params.external.as_ref());
            let selected = Self::generation(launch, Some(&params.cwd), server).await;
            selected.map_err(|error| error.message(SELECT_FAILED))
        };
        let selected = before_fork(params.ready_by, selected)
            .await
            .map_err(|error| scrub_error(error, &redaction))?;
        let forked = match selected.generation {
            Generation::V2 => crate::v2::fork(params).await,
            Generation::V1 => crate::v1::fork(params).await,
        };
        let id = forked.map_err(|error| scrub_error(error, &redaction))?;
        Ok(EngineRef {
            driver: EngineDriver::Opencode,
            id,
        })
    }

    /// OpenCode's own terminal on the session. It keeps the access rules of the last turn, because both generations store
    /// those with the session. A mode that the person chose after it counts from the next turn on.
    ///
    /// The host shows the text of a [EngineError::NotAllowed] to the person, and of no other error.
    ///
    /// 1.x attaches to a server with `attach <url>` and 2.x with `--server <url>`, and neither knows the form of the other.
    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        _engine: &goat2_contracts::EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        if session.driver != EngineDriver::Opencode || session.id.trim().is_empty() {
            return Err(EngineError::Unsupported("terminal_resume".into()));
        }
        let own = target.launch.clone().unwrap_or_default();
        let program = own.binary.filter(|binary| !binary.as_os_str().is_empty());
        let mut launch =
            Launch::new(program.unwrap_or_else(|| "opencode".into())).without_host_identity();
        launch.args.extend(own.args.into_iter().map(Into::into));
        let env = own.env.into_iter();
        (launch.env_set).extend(env.map(|(name, value)| (name.into(), value.into())));
        let mut credentials: &[&str] = &[];
        let server = external(target);
        if let Some(server) = &server {
            Http::new(&server.url, Some(&server.password))
                .map_err(|error| EngineError::NotAllowed(error.to_string()))?;
            let is_plain = url::Url::parse(&server.url).is_ok_and(|url| {
                url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            });
            if !is_plain {
                return Err(EngineError::NotAllowed(URL_NOT_PLAIN.into()));
            }
            let generation = (self.external_generations.lock())
                .unwrap_or_else(PoisonError::into_inner)
                .get(&server.url)
                .cloned()
                .ok_or_else(|| EngineError::NotAllowed(SERVER_UNCHECKED.into()))?;
            let (attach, names): (&str, &[&str]) = match generation {
                Generation::V1 => ("attach", &["OPENCODE_SERVER_PASSWORD"]),
                Generation::V2 => (
                    "--server",
                    &["OPENCODE_PASSWORD", "OPENCODE_SERVER_PASSWORD"],
                ),
            };
            credentials = names;
            launch.args.extend([attach.into(), (&server.url).into()]);
            // Those of another server, and proxies, which GOAT does not use for this one either: they would read the password
            // of an http address.
            launch.env_remove.extend(
                [
                    "OPENCODE_PASSWORD",
                    "OPENCODE_SERVER_PASSWORD",
                    "OPENCODE_SERVER_USERNAME",
                    "HTTP_PROXY",
                    "http_proxy",
                    "HTTPS_PROXY",
                    "https_proxy",
                    "ALL_PROXY",
                    "all_proxy",
                ]
                .map(Into::into),
            );
        }
        launch
            .args
            .extend(["--session".into(), (&session.id).into()]);
        let mut env = terminal_env(&launch, std::env::vars_os());
        if let Some(server) = server.filter(|server| !server.password.is_empty()) {
            let given = credentials.iter().map(|name| name.into());
            env.extend(given.map(|name| (name, server.password.clone().into())));
        }
        Ok(TerminalLaunch {
            program: launch.program,
            args: launch.args,
            env,
            display_args: vec!["--session".into(), session.id.clone()],
        })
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

    /// Both generations have a plan agent. A version that could not be read counts as neither.
    fn supports_plan_mode(&self, _instance_id: &str, probe: &ProviderProbeResult) -> bool {
        probe
            .version
            .as_deref()
            .and_then(|v| v.trim().trim_start_matches('v').split('.').next())
            .and_then(|major| major.parse::<u64>().ok())
            .is_some_and(|major| major >= 1)
    }

    /// Not even for a server that GOAT starts: that goes through [goat2_engine_sdk::process::ChildProcess], which knows no
    /// fence and starts nothing while one holds agents back. With another answer the host would take the session for a
    /// fenced one.
    fn vault_fence_support(
        &self,
        _target: &ProviderTarget,
    ) -> goat2_engine_api::vault_fence::VaultFenceSupport {
        goat2_engine_api::vault_fence::VaultFenceSupport::Unsupported
    }

    fn account_files(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_engine_api::vault_fence::AccountFiles, String> {
        account_files::account_files(target)
    }

    fn credential_home(&self, target: &ProviderTarget) -> Option<PathBuf> {
        account_files::credential_home(target)
    }

    /// The external server, through which every model of the account is reached. Without the parts of its address that can
    /// hold a credential.
    fn model_route(&self, target: &ProviderTarget) -> Option<String> {
        external(target).map(|server| safe_origin(&server.url))
    }

    fn screen_approval_identity(&self) -> bool {
        true
    }

    async fn checked_program(&self, target: &ProviderTarget) -> Option<PathBuf> {
        if external(target).is_some() {
            return None;
        }
        select::Cli::from(target.launch.clone().unwrap_or_default()).first_program()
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

    /// The skills and commands of one folder. An error keeps what the host showed for it before.
    async fn probe_workspace(
        &self,
        target: &ProviderTarget,
        cwd: &str,
    ) -> Result<WorkspaceProbeResult, EngineError> {
        let (outcome, catalog) = self
            .probe_instance_with_catalog(target, Some(Path::new(cwd)))
            .await?;
        // The reason in a failed catalog names the folder.
        let ProbeCatalogUpdate::Listed(catalog) = catalog else {
            return Err(EngineError::Transport(
                "OpenCode could not list the skills and commands of this folder".into(),
            ));
        };
        let skills = catalog.skills.into_iter();
        let skills = skills.map(|skill| goat2_contracts::ServerProviderSkill {
            name: skill.name,
            description: skill.description,
            path: skill.path,
            scope: skill.scope,
            enabled: skill.enabled,
            display_name: skill.display_name,
            short_description: skill.short_description,
            user_invocation_only: skill.user_invocation_only,
            user_invocable: skill.user_invocable,
            ..Default::default()
        });
        Ok(WorkspaceProbeResult {
            slash_commands: Some(catalog.slash_commands),
            slash_commands_pending: false,
            skills: Some(skills.collect()),
            checked_at: outcome.probe.checked_at,
        })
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
