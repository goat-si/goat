//! The Codex driver behind `goat2-engine-api`: one `codex app-server` process per thread.
//!
//! Behaviour is ported from GOAT v1 (goat origin/dev 916b5ccc) with path:line references:
//! the turn-start guard (`CodexTurnStartGuard.ts`), late turn/start answers
//! (`CodexAdapterV2.ts:6611-6640`), request handlers and session allowance
//! (`CodexAdapterV2.ts:1150-1170, 4851-5339`), turn settings (`CodexTurnStartParams.ts`), launch
//! (`codexLaunchArgs.ts`, `CodexClientIdentity.ts`) and exit (`CodexAppServerExit.ts`). The host
//! writes every log event from the values returned here and from [EngineEvent]s.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession, LaunchSpec,
    ProviderTarget, RequestAnswer, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec,
    SteerResult, SteerStatus, TerminalLaunch, TurnOutcome, TurnSettings, TurnStartResult,
};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::approvals::{self, SessionAllowance, WaitingCtx};
use crate::attachments::{self, AttachmentResolver};
use crate::contract::{
    EngineDriver, EngineItemLocator, EngineRef, EngineTurnRef, InputId, ItemId,
    ProviderRequestKind, RequestId, RequestKind, RequestOutcome, RuntimeMode, ThreadId, TurnItem,
    TurnItemBody, TurnItemStatus,
};
use crate::home_layout::{self, HomeLayout, Redactor};
use crate::items::{self, ItemContext};
use crate::process::{ChildProcess, Launch, group_rss_bytes_of};
use crate::protocol::client::{
    CODEX_CLIENT_NAME, InitializeParams, ThreadOpenResponse, ThreadOptions, ThreadStatusWire,
    ThreadTurnsListParams, TurnInterruptParams, TurnStatusWire, TurnsListResponse, UserInput,
    turn_start_params, turn_steer_params,
};
use crate::protocol::server::{Notification, ServerRequest};
use crate::protocol::{INTERNAL_ERROR, RpcError, RpcId, methods};
use crate::runtime;
use crate::transport::{CallError, Connection, Inbound, Tap, TransportConfig};

/// The AuthRequired message when Codex refuses an instance's credentials on a turn.
const CREDENTIALS_REJECTED: &str = "Codex rejected this provider's credentials. Enter a new key or sign in again in provider settings.";
/// The failed-turn reason for refused credentials. Codex's own message is not passed on: an
/// upstream 401 can quote the key (OpenAI's "Incorrect API key provided: sk-..."), and the
/// reason is stored in the thread log.
const CREDENTIALS_REJECTED_REASON: &str =
    "Codex rejected this provider's credentials (unauthorized).";

/// A Codex diagnostic kept out of every reason (owner decision): Codex's raw stderr, with the
/// instance's private home and credentials scrubbed. goat.jsonl is append-only, so raw stderr
/// never goes there or to the UI; the host writes this to its local diagnostics log (never
/// synced) and the reason names it as "details: diag <id>".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexDiagnostic {
    /// Short id the reason names.
    pub id: String,
    /// The thread the diagnostic belongs to. Text generation without a thread
    /// (`TextGenerationRequest::thread_id` `None`) files under the provider instance id instead.
    pub thread_id: String,
    /// "start" or "exit".
    pub what: &'static str,
    pub text: String,
}

/// Where [CodexDiagnostic]s go (the host's diagnostics log); returns whether the record was
/// kept, and only a kept record is named in a reason.
pub type DiagnosticsSink = Arc<dyn Fn(CodexDiagnostic) -> bool + Send + Sync>;

/// Settings for every session a [CodexEngineFactory] starts.
#[derive(Clone)]
pub struct CodexEngineOptions {
    /// The codex binary (default `codex` on PATH).
    pub program: PathBuf,
    /// Extra launch arguments after v1's `app-server -c thread_unload_delay_secs=0`.
    pub extra_args: Vec<OsString>,
    /// Extra environment for the process (applied after v1's originator override).
    pub env_set: Vec<(OsString, OsString)>,
    /// Stop the process after this long without a run or pending request (PRD: 10 min).
    pub idle_timeout: Option<Duration>,
    /// v1 forces a kill 5 s after asking the process to stop.
    pub kill_grace: Duration,
    /// How long an explicit stop may take before the group is killed; also the wait for a
    /// stopped turn to end before a new start (v1 CodexTurnStartGuard.ts: 10 s).
    pub stop_grace: Duration,
    /// How long a steer waits for its turn's native start (v1 CodexTurnStartGuard.ts:207-219).
    pub steer_start_wait: Duration,
    /// Bound on the guard's thread/turns/list call (v1 CodexTurnStartGuard.ts:58-75: 5 s).
    pub guard_list_timeout: Duration,
    /// How long a run whose turn completed with the thread goal active stays open for the
    /// continuation turn Codex starts by itself (v1 CODEX_GOAL_CONTINUATION_GRACE,
    /// CodexAdapterV2.ts:360: 5 s).
    pub goal_continuation_grace: Duration,
    /// While a start waits for a turn Codex refused to take it into, Codex's thread status is read
    /// this often: a turn listed as running that no longer runs (a killed turn stays listed
    /// inProgress) must not hold the start forever.
    pub foreign_turn_recheck: Duration,
    /// Sees every frame (the session recorder uses it).
    pub tap: Option<Tap>,
    pub transport: TransportConfig,
    /// `clientInfo.version` sent in initialize.
    pub client_version: String,
    /// Finds an attachment's saved file (the host owns the thread folder). Without it every
    /// attachment is named unavailable in the text and an image declines the turn, as v1 does
    /// for an unresolvable attachment (CodexAdapterV2.ts:2639-2645).
    pub attachment_resolver: Option<AttachmentResolver>,
    /// How long a sign-in flow may take from start to end (v1 providerAuthFlow: 300 s).
    pub auth_timeout: Duration,
    /// Takes Codex's scrubbed stderr on an unexpected exit or a failed start. Without it the
    /// stderr is dropped (it never goes into a reason).
    pub diagnostics: Option<DiagnosticsSink>,
    /// SB-04: how often a running Codex background terminal is asked about again; the process
    /// counts as busy meanwhile.
    pub terminal_recheck: Duration,
}

impl Default for CodexEngineOptions {
    fn default() -> Self {
        Self {
            program: PathBuf::from("codex"),
            extra_args: Vec::new(),
            env_set: Vec::new(),
            idle_timeout: Some(Duration::from_secs(600)),
            kill_grace: Duration::from_secs(5),
            stop_grace: Duration::from_secs(10),
            steer_start_wait: Duration::from_secs(10),
            guard_list_timeout: Duration::from_secs(5),
            goal_continuation_grace: Duration::from_secs(5),
            foreign_turn_recheck: Duration::from_secs(10),
            tap: None,
            transport: TransportConfig::default(),
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            attachment_resolver: None,
            auth_timeout: Duration::from_secs(300),
            diagnostics: None,
            terminal_recheck: terminal_watch::RECHECK,
        }
    }
}

/// Starts one `codex app-server` per thread.
#[derive(Clone, Default)]
pub struct CodexEngineFactory {
    pub options: CodexEngineOptions,
    /// Sign-in flows by provider instance (src/auth.rs).
    auth: std::sync::Arc<crate::auth::AuthFlows>,
    /// The model endpoint each instance's last probe read when it leaves OpenAI
    /// ([goat2_engine_api::EngineFactory::model_route]).
    routes: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
}

impl CodexEngineFactory {
    pub fn new(options: CodexEngineOptions) -> Self {
        Self {
            options,
            auth: Default::default(),
            routes: Default::default(),
        }
    }

    /// Whether the instance's credentials still count as refused after this probe. A refused
    /// turn marks the instance (auth::Rejections); a ChatGPT sign-in the probe reads back is then
    /// confirmed by asking Codex to refresh it (`account/read {refreshToken: true}`, the sign-in's
    /// own check): a confirmed refresh clears the mark, so one refused turn (PC1 2026-12-07: a
    /// signed-in Codex showed "not signed in" until some later turn completed) does not hide a
    /// working sign-in. An API key is proven only by a turn, a new key or a sign-out.
    async fn still_rejected(
        &self,
        probe: &goat2_contracts::ProviderProbeResult,
        target: &goat2_engine_api::ProviderTarget,
    ) -> bool {
        let instance = target.instance_id.as_str();
        if !self.auth.rejected.contains(instance) {
            return false;
        }
        let chatgpt = probe.auth.status == goat2_contracts::ServerProviderAuthStatus::Authenticated
            && probe.auth.auth_type.as_deref() == Some("chatgpt");
        if !chatgpt {
            return true;
        }
        !self.auth.confirm_sign_in(&self.options, target).await
    }
}

#[async_trait]
impl EngineFactory for CodexEngineFactory {
    fn supports_plan_mode(&self, _: &goat2_contracts::ProviderProbeResult) -> bool {
        true
    }
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        start_session(self.options.clone(), spec, Arc::clone(&self.auth.rejected)).await
    }

    /// P0-01.8: Codex sessions take the host's send gate. Memory never goes out at the start:
    /// thread/start and thread/resume carry no developer instructions, and GOAT's instructions
    /// (with any frozen <goat_memory>) stay in the session and go out as turn/start
    /// additionalContext, which [CodexSession::start_turn_gated] gates on every turn.
    fn send_gate_support(&self) -> bool {
        true
    }

    /// The start writes no memory (see [Self::send_gate_support]), so the gate is not used here:
    /// the host passes the session's memory policy again with every gated turn.
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let _ = gate;
        self.start(spec).await
    }

    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        if session.driver != EngineDriver::Codex {
            return Err(EngineError::Unsupported("terminal_resume".into()));
        }
        let layout = instance_layout(&self.options, Some(target));
        if let Some(layout) = &layout {
            materialize(layout).map_err(EngineError::StartFailed)?;
        }
        let options = instance_options(&self.options, target.launch.as_ref());
        let launch = base_launch(&options, &options.program, PathBuf::new(), layout.as_ref());
        let env = std::env::vars_os()
            .chain(launch.env_set)
            .filter(|(key, _)| {
                !launch.env_remove.contains(key)
                    && !launch
                        .env_remove_prefixes
                        .iter()
                        .any(|prefix| key.as_encoded_bytes().starts_with(prefix.as_bytes()))
            })
            .collect();
        // The same configuration as GOAT's app-server: the overlay's marketplace override, then
        // the factory's and instance's config overrides, then the thread's runtime mode (sent
        // with every turn to the app-server), before the subcommand.
        let mut args: Vec<OsString> = layout
            .as_ref()
            .map(HomeLayout::launch_args)
            .unwrap_or_default();
        args.extend(config_overrides(&options.extra_args));
        args.extend(crate::runtime::terminal_overrides(
            engine.runtime_mode.clone(),
        ));
        args.extend(["resume".into(), session.id.clone().into()]);
        Ok(TerminalLaunch {
            program: launch.program,
            args,
            env,
            display_args: vec!["resume".into(), session.id.clone()],
        })
    }

    /// v1 `CodexProviderCapabilitiesV2` (src/capabilities.rs, compared whole by a test).
    fn capabilities(&self) -> crate::contract::ProviderCapabilities {
        crate::capabilities::codex_capabilities()
    }

    /// Codex MCP tool approvals carry verified server/tool identity and screen calls are redacted.
    fn screen_approval_identity(&self) -> bool {
        true
    }

    /// v1 `CodexTextGeneration` (src/text_generation.rs): one `codex exec` per call.
    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        crate::text_generation::generate(&self.options, target, request).await
    }

    /// v1 `checkCodexProviderStatus` (src/probe.rs): install, version, sign-in and Codex's own
    /// model catalog, from a short-lived app-server.
    async fn probe(&self) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        Ok(crate::probe::probe(&self.options).await)
    }

    /// [Self::probe] for one instance: its launch settings and its own Codex home (v1 probes each
    /// instance with its CODEX_HOME; a second account's sign-in differs from the first).
    async fn probe_instance(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        let mut result = crate::probe::probe_instance(&self.options, target).await;
        if self.still_rejected(&result, target).await {
            crate::probe::mark_rejected(&mut result);
        }
        Ok(result)
    }

    async fn probe_workspace(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        cwd: &str,
    ) -> Result<goat2_engine_api::WorkspaceProbeResult, EngineError> {
        crate::probe::probe_workspace(&self.options, target, cwd).await
    }

    async fn probe_instance_full(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        _options: &goat2_engine_api::ProbeOptions,
    ) -> Result<goat2_engine_api::ProbeOutcome, EngineError> {
        let (mut outcome, route) =
            crate::probe::probe_instance_full_route(&self.options, target).await;
        {
            let mut routes = self.routes.lock().unwrap_or_else(|p| p.into_inner());
            match route {
                Some(route) => routes.insert(target.instance_id.as_str().to_owned(), route),
                None => routes.remove(target.instance_id.as_str()),
            };
        }
        if self.still_rejected(&outcome.probe, target).await {
            crate::probe::mark_rejected(&mut outcome.probe);
            if outcome.probe.auth.status
                == goat2_contracts::ServerProviderAuthStatus::Unauthenticated
            {
                outcome.usage = goat2_engine_api::ProbeUsageUpdate::Clear;
            }
        }
        Ok(outcome)
    }

    fn model_route(&self, target: &goat2_engine_api::ProviderTarget) -> Option<String> {
        self.routes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(target.instance_id.as_str())
            .cloned()
    }

    /// GOAT signs in to Codex through Codex's own login (src/auth.rs); install comes later.
    fn setup(&self) -> goat2_contracts::ProviderSetup {
        goat2_contracts::ProviderSetup {
            can_authenticate: true,
            can_install: false,
            documentation_url: None,
        }
    }

    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<goat2_contracts::ProviderAuthMethod>, EngineError> {
        Ok(self.auth.methods(&self.options, target).await)
    }

    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth
            .start(&self.options, target, method_id, updates)
            .await
    }

    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.cancel(&self.options, target, flow_id).await
    }

    async fn auth_logout(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.logout(&self.options, target).await
    }

    /// v1 provider.auth.respond: the API key for the api-key method's Credentials interaction.
    /// Codex has no browser or terminal interaction to answer.
    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if !matches!(
            response,
            goat2_contracts::ProviderAuthResponse::Credentials { .. }
        ) {
            return Err(EngineError::Unsupported("auth_respond".into()));
        }
        self.auth
            .respond(target, flow_id, interaction_id, response)
            .await
    }

    /// v1 provider.auth.complete: the address the browser was sent back to after a ChatGPT browser
    /// sign-in, delivered to Codex's own login server on this machine.
    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.complete(target, flow_id, callback_url).await
    }
}

/// The configuration flags among launch arguments, which the interactive `codex` takes before a
/// subcommand as the app-server takes them after its own: `-c`/`--config` overrides (also
/// `--config=…` and `-ckey=…`) and `--enable`/`--disable` feature toggles. Everything else is
/// app-server or protocol specific and stays with GOAT's engine.
pub fn config_overrides(args: &[OsString]) -> Vec<OsString> {
    const WITH_VALUE: [&str; 4] = ["-c", "--config", "--enable", "--disable"];
    let mut out = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.to_string_lossy();
        if WITH_VALUE.contains(&text.as_ref()) {
            if let Some(value) = words.next() {
                out.extend([word.clone(), value.clone()]);
            }
        } else if WITH_VALUE[1..]
            .iter()
            .any(|flag| text.starts_with(&format!("{flag}=")))
            || (text.starts_with("-c") && !text.starts_with("--") && text.len() > 2)
        {
            out.push(word.clone());
        }
    }
    out
}

/// v1 `codexAppServerArgs(launchArgs, routeArgs, unloadImmediately = true)` with v1's client
/// identity: the factory's binary, arguments and environment.
/// With an instance home layout, v1 `codexHomeLaunchArgs` go before the launch arguments (so an
/// explicit source still wins) and its CODEX_HOME is set last.
pub(crate) fn base_launch(
    options: &CodexEngineOptions,
    program: &Path,
    cwd: PathBuf,
    layout: Option<&HomeLayout>,
) -> Launch {
    let mut launch = Launch::new(program).without_host_identity();
    for arg in ["app-server", "-c", "thread_unload_delay_secs=0"] {
        launch = launch.arg(arg);
    }
    if let Some(layout) = layout {
        launch.args.extend(layout.launch_args());
    }
    launch.args.extend(options.extra_args.iter().cloned());
    launch.cwd = Some(cwd);
    launch.kill_grace = options.kill_grace;
    // v1 codexAppServerEnvironment: the originator first, the supplied environment may override.
    launch.env_set.push((
        "CODEX_INTERNAL_ORIGINATOR_OVERRIDE".into(),
        CODEX_CLIENT_NAME.into(),
    ));
    launch.env_set.extend(options.env_set.iter().cloned());
    if let Some(home) = layout.and_then(HomeLayout::codex_home) {
        launch
            .env_set
            .push(("CODEX_HOME".into(), home.as_os_str().to_owned()));
    }
    launch
}

/// The factory's options for one provider instance: its binary, and its arguments and
/// environment after the factory's (v1 `codexAppServerArgs` puts the instance's launch arguments
/// after GOAT's own).
pub(crate) fn instance_options(
    options: &CodexEngineOptions,
    launch: Option<&LaunchSpec>,
) -> CodexEngineOptions {
    let mut out = options.clone();
    if let Some(launch) = launch {
        if let Some(binary) = &launch.binary {
            out.program = binary.clone();
        }
        out.extra_args
            .extend(launch.args.iter().map(OsString::from));
        out.env_set.extend(
            launch
                .env
                .iter()
                .map(|(k, v)| (OsString::from(k), OsString::from(v))),
        );
    }
    #[cfg(windows)]
    if launch.is_none_or(|spec| spec.binary.is_none()) {
        crate::windows_program::use_installed_fallback(
            &mut out,
            &goat2_engine_api::windows_installs::host_std_folders(),
            crate::windows_program::standalone_install,
            crate::windows_program::registered_desktop_root,
        );
    }
    out
}

/// v1 `resolveManagedCodexHomeLayout` for a provider instance (src/home_layout.rs). `None` when the
/// target names neither a private home nor a shared one: the default instance runs as today.
/// The shared home is the one the default instance uses: the target's `shared_home` (v1 `homePath`),
/// else the factory's or the host's CODEX_HOME, else `~/.codex`.
pub(crate) fn instance_layout(
    options: &CodexEngineOptions,
    target: Option<&ProviderTarget>,
) -> Option<HomeLayout> {
    let target = target?;
    if target.home.is_none() && target.shared_home.is_none() {
        return None;
    }
    let env = |name: &str| {
        options
            .env_set
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| PathBuf::from(v))
            .or_else(|| std::env::var_os(name).map(PathBuf::from))
            .filter(|p| !p.as_os_str().is_empty())
    };
    let shared = target.shared_home.clone().or_else(|| env("CODEX_HOME"));
    // Windows usually has no HOME (PC1's host runs without one): the profile folder, as Codex's
    // own home lookup uses there; empty would put `.codex` under the host's working folder.
    let user_home = env("HOME")
        .or_else(|| env("USERPROFILE"))
        .unwrap_or_default();
    Some(home_layout::resolve(
        shared.as_deref(),
        target.home.as_deref(),
        &user_home,
    ))
}

/// v1 materializes the instance's home before it starts or probes it (CodexAdapterV2.ts:598-608,
/// CodexDriver.ts:310); the message names no path (home paths are never shown or logged).
pub(crate) fn materialize(layout: &HomeLayout) -> Result<(), String> {
    layout
        .materialize()
        .map(|_| ())
        .map_err(|e| format!("Failed to materialize the Codex shadow home: {e}."))
}

/// The launch for one session: the instance's home ([instance_layout], from the factory's own
/// settings so an instance's environment cannot move the shared home) and options
/// ([instance_options]) through [base_launch], with the redactor for its private home.
fn launch_for(
    options: &CodexEngineOptions,
    spec: &SessionSpec,
) -> Result<(Launch, Redactor), EngineError> {
    let layout = instance_layout(options, spec.instance.as_ref());
    if let Some(layout) = &layout {
        materialize(layout).map_err(EngineError::StartFailed)?;
    }
    // After the layout, so the home exists and its canonical spelling is known too.
    // Attach redactable external MCP secrets before open_thread so diagnostic_ref, redact_error,
    // and redact_event scrub opaque MCP secrets from the very first RPC.
    let redact = Redactor::for_layout(layout.as_ref()).with_extra_secrets(
        spec.external_mcp_servers
            .iter()
            .flat_map(goat2_engine_api::ResolvedExternalMcpServer::redactable_secret_values)
            .map(str::to_owned),
    );
    let mut options = options.clone();
    options.env_set.extend(
        spec.skills
            .safe_env()
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );
    let options = instance_options(&options, spec.launch());
    let launch = base_launch(
        &options,
        &options.program,
        PathBuf::from(&spec.engine.cwd),
        layout.as_ref(),
    );
    Ok((launch, redact))
}

/// Map Codex's goal; objective redaction and bounding happen together before publication.
fn provider_goal(value: &Value) -> Option<Option<goat2_contracts::ProviderGoal>> {
    use goat2_contracts::{ProviderGoal, ProviderGoalStatus};
    if value.is_null() {
        return Some(None);
    }
    let objective = value.get("objective")?.as_str()?.trim();
    if objective.is_empty() {
        return Some(None);
    }
    let objective = objective.to_owned();
    let status = match value.get("status")?.as_str()? {
        "active" => ProviderGoalStatus::Active,
        "paused" => ProviderGoalStatus::Paused,
        "blocked" => ProviderGoalStatus::Blocked,
        "usageLimited" => ProviderGoalStatus::UsageLimited,
        "budgetLimited" => ProviderGoalStatus::BudgetLimited,
        "complete" => ProviderGoalStatus::Complete,
        _ => return None,
    };
    let count = |key| {
        value
            .get(key)?
            .as_i64()
            .map(|n| (n.max(0) as u64).min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER))
    };
    let token_budget = match value.get("tokenBudget") {
        None => Some(None),
        Some(Value::Null) => Some(None),
        Some(_) => Some(Some(count("tokenBudget")?)),
    };
    Some(Some(ProviderGoal {
        objective,
        status,
        tokens_used: Some(count("tokensUsed")?),
        token_budget,
        time_used_seconds: Some(count("timeUsedSeconds")?),
        checks: None,
        last_check: None,
    }))
}

fn bound_goal_objective(objective: &str) -> String {
    if objective.chars().count() > 4_000 {
        let mut bounded = goat2_contracts::text::clamp_chars(objective, 3_999);
        bounded.push('…');
        bounded
    } else {
        objective.to_owned()
    }
}

fn redact_goal(
    redact: &Redactor,
    goal: Option<goat2_contracts::ProviderGoal>,
) -> Option<goat2_contracts::ProviderGoal> {
    goal.map(|goal| {
        let mut goal = redact.value(goal);
        goal.objective = bound_goal_objective(&goal.objective);
        goal
    })
}

#[derive(Default)]
struct GoalDelivery {
    last: Option<Option<goat2_contracts::ProviderGoal>>,
}

impl GoalDelivery {
    fn should_publish(&mut self, goal: &Option<goat2_contracts::ProviderGoal>) -> bool {
        if self.last.as_ref() == Some(goal) {
            return false;
        }
        self.last = Some(goal.clone());
        true
    }

    fn recorded(&mut self, goal: &Option<goat2_contracts::ProviderGoal>, recorded: bool) {
        if !recorded && self.last.as_ref() == Some(goal) {
            self.last = None;
        }
    }
}

/// The turn an item, request or delta belongs to: such an event of the turn GOAT started is
/// preceded by its TurnStarted. Exhaustive, so a new event kind needs a decision here.
fn turn_scoped(event: &EngineEvent) -> Option<&str> {
    match event {
        EngineEvent::TextDelta { turn_id, .. }
        | EngineEvent::ContentDelta { turn_id, .. }
        | EngineEvent::ItemStarted { turn_id, .. }
        | EngineEvent::ItemCompleted { turn_id, .. }
        | EngineEvent::RequestOpened { turn_id, .. }
        | EngineEvent::ProviderRetry { turn_id, .. }
        | EngineEvent::ToolWait { turn_id, .. } => Some(turn_id),
        EngineEvent::SubagentUpdate { turn_id, .. } => turn_id.as_deref(),
        // Not proof the turn ran (a turn that failed before it started also finishes), or not
        // turn content.
        EngineEvent::TurnStarted { .. }
        | EngineEvent::TurnFinished { .. }
        | EngineEvent::TokenUsage { .. }
        | EngineEvent::ProviderUsage { .. }
        | EngineEvent::ProviderUsageRouted { .. }
        | EngineEvent::ProviderCatalog { .. }
        | EngineEvent::GoalUpdated { .. }
        | EngineEvent::AuthRequired { .. }
        | EngineEvent::UsageLimited { .. }
        | EngineEvent::SessionRequestOpened { .. }
        | EngineEvent::RequestClosed { .. }
        | EngineEvent::ContinuationWithdrawn { .. }
        | EngineEvent::ContinuationRequested { .. }
        | EngineEvent::SteerUpdated { .. }
        | EngineEvent::NativeCodeModeDetected { .. }
        | EngineEvent::StartHoldChanged { .. }
        | EngineEvent::Exited { .. } => None,
    }
}

/// The turn Codex names as running when it refuses a steer for another one ("expected active
/// turn id <a> but found <b>", codex 0.167.2).
fn active_turn_in_mismatch(message: &str) -> Option<String> {
    let (_, rest) = message.split_once("but found ")?;
    let turn = rest
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
    (!turn.is_empty()).then(|| turn.to_string())
}

/// Names the run's turn in an event of one of its later Codex turns (a goal continuation), also
/// for one that arrives after that turn or the whole run ended (a native subagent the turn
/// spawned): the host matches every event, steer and stop to the run by that one turn id. The
/// item's own `providerTurnId` and its locator keep the Codex turn, so a later read finds it.
/// Exhaustive, so a new event kind needs a decision here.
fn retarget_turn(event: &mut EngineEvent, host_turn: &dyn Fn(&str) -> Option<String>) {
    let fix = |turn: &mut String| {
        if let Some(to) = host_turn(turn) {
            *turn = to;
        }
    };
    match event {
        EngineEvent::TextDelta { turn_id, .. }
        | EngineEvent::ContentDelta { turn_id, .. }
        | EngineEvent::ItemStarted { turn_id, .. }
        | EngineEvent::ItemCompleted { turn_id, .. }
        | EngineEvent::RequestOpened { turn_id, .. }
        | EngineEvent::SteerUpdated { turn_id, .. }
        | EngineEvent::ProviderRetry { turn_id, .. }
        | EngineEvent::ToolWait { turn_id, .. }
        | EngineEvent::TurnFinished { turn_id, .. } => fix(turn_id),
        EngineEvent::AuthRequired { turn_id, .. }
        | EngineEvent::UsageLimited { turn_id, .. }
        | EngineEvent::TokenUsage { turn_id, .. }
        | EngineEvent::SubagentUpdate { turn_id, .. } => {
            if let Some(turn) = turn_id {
                fix(turn);
            }
        }
        EngineEvent::TurnStarted { turn, .. } => fix(&mut turn.id),
        EngineEvent::ProviderUsage { .. }
        | EngineEvent::ProviderUsageRouted { .. }
        | EngineEvent::ProviderCatalog { .. }
        | EngineEvent::GoalUpdated { .. }
        | EngineEvent::SessionRequestOpened { .. }
        | EngineEvent::RequestClosed { .. }
        | EngineEvent::ContinuationRequested { .. }
        | EngineEvent::ContinuationWithdrawn { .. }
        | EngineEvent::NativeCodeModeDetected { .. }
        | EngineEvent::StartHoldChanged { .. }
        | EngineEvent::Exited { .. } => {}
    }
}

/// [EngineEvent] with an instance's private home replaced in every text and item. Exhaustive,
/// so a new event kind needs a decision here.
fn redact_event(redact: &Redactor, event: EngineEvent) -> EngineEvent {
    let text = |t: String| redact.apply(&t);
    let diagnostic = |t: String| redact.diagnostic(&t);
    let item = |i: Box<goat2_contracts::TurnItem>| Box::new(redact.value(*i));
    match event {
        EngineEvent::ProviderCatalog {
            instance_id,
            session_id,
            config_epoch,
            slash_commands,
            skills,
        } => EngineEvent::ProviderCatalog {
            instance_id,
            session_id: text(session_id),
            config_epoch,
            slash_commands: redact.value(slash_commands),
            skills: redact.value(skills),
        },
        EngineEvent::TextDelta {
            turn_id,
            item_id,
            text: t,
        } => EngineEvent::TextDelta {
            turn_id,
            item_id,
            text: text(t),
        },
        EngineEvent::ContentDelta {
            turn_id,
            item_id,
            stream_kind,
            text: t,
        } => EngineEvent::ContentDelta {
            turn_id,
            item_id,
            stream_kind,
            text: text(t),
        },
        // A running item's input (a command line, a path) can name the private home as a
        // finished one can.
        EngineEvent::ItemStarted { turn_id, item: i } => EngineEvent::ItemStarted {
            turn_id,
            item: item(i),
        },
        EngineEvent::ItemCompleted {
            turn_id,
            item: i,
            locator,
        } => EngineEvent::ItemCompleted {
            turn_id,
            item: item(i),
            locator,
        },
        EngineEvent::RequestOpened {
            turn_id,
            key,
            item_id,
            kind,
            summary,
            item: i,
        } => EngineEvent::RequestOpened {
            turn_id,
            key,
            item_id,
            kind,
            summary: text(summary),
            item: i.map(item),
        },
        EngineEvent::SessionRequestOpened {
            key,
            item_id,
            kind,
            summary,
            item: i,
        } => EngineEvent::SessionRequestOpened {
            key,
            item_id,
            kind,
            summary: text(summary),
            item: i.map(item),
        },
        EngineEvent::RequestClosed { key } => EngineEvent::RequestClosed { key },
        EngineEvent::ContinuationWithdrawn { key } => EngineEvent::ContinuationWithdrawn { key },
        EngineEvent::AuthRequired {
            key,
            turn_id,
            url,
            message,
        } => EngineEvent::AuthRequired {
            key,
            turn_id,
            url: url.map(text),
            message: diagnostic(message),
        },
        EngineEvent::UsageLimited {
            turn_id,
            message,
            reset_at,
        } => EngineEvent::UsageLimited {
            turn_id,
            message: diagnostic(message),
            reset_at,
        },
        EngineEvent::TokenUsage { turn_id, usage } => EngineEvent::TokenUsage { turn_id, usage },
        EngineEvent::ProviderRetry {
            turn_id,
            mut failure,
            retry,
        } => {
            failure.message = diagnostic(failure.message);
            failure.code = failure.code.map(diagnostic);
            EngineEvent::ProviderRetry {
                turn_id,
                failure,
                retry,
            }
        }
        // Numbers, labels and times from the rate-limit payload: nothing from the home.
        EngineEvent::ProviderUsage { usage } => EngineEvent::ProviderUsage { usage },
        // An origin (no path, query or credentials) and fixed words.
        EngineEvent::ProviderUsageRouted { usage } => EngineEvent::ProviderUsageRouted { usage },
        EngineEvent::GoalUpdated { goal } => EngineEvent::GoalUpdated {
            goal: redact_goal(redact, goal),
        },
        EngineEvent::SubagentUpdate {
            turn_id,
            subagent_id,
            status,
            title,
            progress,
        } => EngineEvent::SubagentUpdate {
            turn_id,
            subagent_id,
            status,
            title: title.map(text),
            progress: progress.map(text),
        },
        EngineEvent::SteerUpdated {
            turn_id,
            input_ids,
            status,
        } => EngineEvent::SteerUpdated {
            turn_id,
            input_ids,
            status,
        },
        // Ids only: the run and the native turn id, nothing to redact.
        EngineEvent::TurnStarted { run_id, turn } => EngineEvent::TurnStarted { run_id, turn },
        EngineEvent::TurnFinished { turn_id, outcome } => EngineEvent::TurnFinished {
            turn_id,
            outcome: match outcome {
                TurnOutcome::Failed { reason } => TurnOutcome::Failed {
                    reason: diagnostic(reason),
                },
                other => other,
            },
        },
        EngineEvent::ContinuationRequested { key, text: t } => {
            EngineEvent::ContinuationRequested { key, text: text(t) }
        }
        // Fixed capability label + bool: no private home or secret material.
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode,
            source,
        } => EngineEvent::NativeCodeModeDetected {
            has_native_code_mode,
            source,
        },
        EngineEvent::StartHoldChanged { run_id, hold } => {
            EngineEvent::StartHoldChanged { run_id, hold }
        }
        // Ids and a flag: no text to redact.
        EngineEvent::ToolWait {
            turn_id,
            item_id,
            waiting,
        } => EngineEvent::ToolWait {
            turn_id,
            item_id,
            waiting,
        },
        EngineEvent::Exited { reason } => EngineEvent::Exited {
            reason: diagnostic(reason),
        },
    }
}

/// [EngineError] with an instance's private home replaced and credentials removed.
fn redact_error(redact: &Redactor, error: EngineError) -> EngineError {
    match error {
        EngineError::Unavailable(m) => EngineError::Unavailable(redact.diagnostic(&m)),
        EngineError::StartFailed(m) => EngineError::StartFailed(redact.diagnostic(&m)),
        EngineError::Transport(m) => EngineError::Transport(redact.diagnostic(&m)),
        EngineError::Unsupported(m) => EngineError::Unsupported(redact.diagnostic(&m)),
        EngineError::Refused { reason, message } => EngineError::Refused {
            reason,
            message: redact.diagnostic(&message),
        },
        // A variant added later is passed on as it is; its text is fixed by the contract.
        other => other,
    }
}

/// GOAT's instructions go into Codex's developer instructions (its system slot) on thread/start
/// and thread/resume. Codex has a system slot, so a first-message preamble goes there too.
/// GOAT's instruction text for this session (the host's appended system prompt and first-message
/// preamble), sent as turn/start additionalContext (crate::context).
fn goat_instructions(spec: &SessionSpec) -> Option<String> {
    let parts: Vec<&str> = spec
        .instructions
        .iter()
        .flat_map(|i| {
            [
                i.append_system_prompt.as_deref(),
                i.first_message_preamble.as_deref(),
            ]
        })
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

async fn start_session(
    options: CodexEngineOptions,
    spec: SessionSpec,
    rejected: Arc<crate::auth::Rejections>,
) -> Result<EngineHandle, EngineError> {
    let (launch, redact) = launch_for(&options, &spec)?;
    start_launched(options, spec, launch, redact.clone(), rejected)
        .await
        .map_err(|e| redact_error(&redact, e))
}

async fn start_launched(
    options: CodexEngineOptions,
    spec: SessionSpec,
    mut launch: Launch,
    redact: Redactor,
    rejected: Arc<crate::auth::Rejections>,
) -> Result<EngineHandle, EngineError> {
    // PERF-P1-07: the session's app-server gets its own memory-limited scope.
    launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
    let route_env = launch_openai_base_url(&launch);
    let mut child = ChildProcess::spawn(&launch).map_err(|error| {
        EngineError::StartFailed(format!(
            "spawn {}: {}",
            launch.program.display(),
            launch.spawn_error_detail(&error)
        ))
    })?;
    let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        child.kill_group();
        return Err(EngineError::StartFailed("codex stdio unavailable".into()));
    };
    let (conn, inbound) = Connection::start_with(
        stdin,
        stdout,
        options.tap.clone(),
        options.transport.clone(),
    );

    let opened = open_thread(&conn, &options, &spec).await;
    let (codex_thread_id, opened_active, native_code_mode) = match opened {
        Ok(opened) => opened,
        Err((stage, error)) => {
            conn.close_input();
            let summary = child.terminate_group().await;
            let details = diagnostic_ref(
                &options,
                &redact,
                spec.thread_id.as_str(),
                "start",
                &child.stderr_tail(),
            );
            return Err(EngineError::StartFailed(format!(
                "Codex could not start ({}): {stage}: {error}{details}",
                status_text(&summary)
            )));
        }
    };

    let pgid = child.pid();
    let (commands, command_rx) = mpsc::unbounded_channel();
    let (events, event_rx) = mpsc::unbounded_channel();
    let (internal, internal_rx) = mpsc::unbounded_channel();
    let goal_delivery = Arc::new(std::sync::Mutex::new(GoalDelivery::default()));
    if let Some(has_native_code_mode) = native_code_mode {
        let _ = events.send(EngineEvent::NativeCodeModeDetected {
            has_native_code_mode,
            source: "codex_config_read".into(),
        });
    }
    // The provider instance the session runs as (its target, else the thread's instance).
    let instance = spec
        .instance
        .as_ref()
        .map(|t| t.instance_id.as_str().to_string())
        .unwrap_or_else(|| spec.engine.provider_instance_id.as_str().to_string());
    let output_redaction =
        crate::output::OutputRedaction::new(&spec.mcp.bearer_token, redact.needles())
            .with_extra_secrets(
                spec.external_mcp_servers.iter().flat_map(
                    goat2_engine_api::ResolvedExternalMcpServer::redactable_secret_values,
                ),
            );
    let mut subagents = crate::subagents::Subagents::default();
    subagents.set_default_model(&spec.engine.model_selection.model);
    // Part 4 P4-D: the driver's own busy state ([Actor::is_quiet]), read by the host's idle reclaim.
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let terminal_recheck = options.terminal_recheck;
    let actor = Actor {
        busy: busy.clone(),
        rejected,
        instance,
        redact: redact.clone(),
        output_redaction: output_redaction.clone(),
        options,
        spec_thread: spec.thread_id.clone(),
        cwd: spec.engine.cwd.clone(),
        context: goat_instructions(&spec)
            .and_then(|text| crate::context::additional_context(&text)),
        process_generation: spec.process_generation,
        codex_thread: codex_thread_id.clone(),
        runtime_mode: spec.engine.runtime_mode,
        child: Some(child),
        conn: conn.clone(),
        inbound,
        commands: command_rx,
        internal,
        internal_rx,
        events,
        owned: None,
        settled: VecDeque::new(),
        dispatch: None,
        next_attempt: 0,
        interrupt_pending: false,
        native_running: None,
        // A resumed thread can already be running a turn GOAT does not own; the start guard
        // lists turns before sending (v1 CodexTurnStartGuard.ts:58-73,113-116).
        thread_active: opened_active,
        goal_active: false,
        goal_revision: 0,
        goal_delivery: Arc::clone(&goal_delivery),
        held_goal: None,
        goal_activating: false,
        goal_activation_stopped: false,
        goal_activation_generation: 0,
        stopped_goal_activations: HashSet::new(),
        goal_pausing: 0,
        next_direct_goal: 0,
        direct_goals: HashMap::new(),
        last_finished_host_turn: None,
        turn_aliases: VecDeque::new(),
        allowance_epoch: 0,
        resume_busy: opened_active,
        status_gen: 0,
        stopped_turns: HashSet::new(),
        usage: Default::default(),
        usage_route: UsageRouteState::Pending,
        subagents,
        early: Vec::new(),
        pending: HashMap::new(),
        allowance: SessionAllowance::default(),
        subagent_allowances: HashMap::new(),
        file_change_kinds: HashMap::new(),
        steers: HashMap::new(),
        next_steer: 0,
        stop_deadline: None,
        late_stops: HashMap::new(),
        late_deferred: HashSet::new(),
        idle_deadline: None,
        // A resumed thread that is still busy is asked once it is quiet.
        terminals: terminal_watch::TerminalWatch::new(terminal_recheck, !opened_active),
        native_code_mode_reported: native_code_mode,
        start_hold: None,
        exited: false,
    };
    let mut actor = actor;
    actor.arm_idle();
    actor.publish_busy();
    read_usage(
        actor.conn.clone(),
        actor.internal.clone(),
        actor.usage.generation(),
        actor.cwd.clone(),
        route_env,
    )
    .await;
    read_goal(
        actor.conn.clone(),
        actor.internal.clone(),
        actor.codex_thread.clone(),
        actor.goal_revision,
    )
    .await;
    tokio::spawn(actor.run());
    Ok(EngineHandle {
        session: Box::new(CodexSession {
            commands,
            busy,
            goal_delivery,
            pgid,
            redact,
            output_redaction,
            conn,
            cwd: spec.engine.cwd.clone(),
            thread_id: spec.thread_id.clone(),
            codex_thread_id: codex_thread_id.clone(),
        }),
        events: event_rx,
        engine_ref: EngineRef {
            driver: EngineDriver::Codex,
            id: codex_thread_id,
        },
    })
}

/// Extracts `/config/mcp_servers` from a Codex `config/read` response (v1
/// `goatCodexMcpServers.ts:74-81` @ `916b5ccc1b2`).
///
/// - `Ok(Some(map))`: user's `config.mcp_servers` object.
/// - `Ok(None)`: `config` is an object and `mcp_servers` is absent (empty user map).
/// - `Err(())`: `config` is missing/non-object or `mcp_servers` is not an object (fail-safe:
///   skip all external MCP servers).
fn extract_codex_user_mcp_servers(response: &Value) -> Result<Option<&Map<String, Value>>, ()> {
    let Some(config) = response.get("config").and_then(Value::as_object) else {
        return Err(());
    };
    match config.get("mcp_servers") {
        None => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(()),
    }
}

/// Extracts Codex's native Code Mode feature flag from a `config/read` response
/// (`D-2026-12-01-R` §9.5 #4 Layer-1 capability probe).
///
/// Checks, in priority order:
/// - `/config/features/code_mode` (boolean)
/// - `/config/features/codeMode` (boolean)
/// - `/features/code_mode` (boolean)
pub fn extract_codex_native_code_mode(config_read_reply: &Value) -> Option<bool> {
    for pointer in [
        "/config/features/code_mode",
        "/config/features/codeMode",
        "/features/code_mode",
    ] {
        if let Some(flag) = config_read_reply.pointer(pointer).and_then(Value::as_bool) {
            return Some(flag);
        }
    }
    None
}

/// Filters resolved external MCP servers against Codex's user-configured `config.mcp_servers`
/// (v1 `goatCodexMcpServers.ts:82-95` @ `916b5ccc1b2`).
///
/// - `configured == None`: `config/read` failed or returned an unusable shape; fail-safe skips all.
/// - `configured == Some(None)`: user has no `mcp_servers`; keep all non-`"goat"` servers.
/// - `configured == Some(Some(map))`: skip any server whose `provider_name` already exists in `map`.
/// - Always skips any entry whose `provider_name` equals `"goat"` (case-insensitive).
fn filter_external_mcp_servers(
    servers: &[goat2_engine_api::ResolvedExternalMcpServer],
    configured: Option<Option<&Map<String, Value>>>,
) -> (
    Vec<goat2_engine_api::ResolvedExternalMcpServer>,
    Vec<String>,
) {
    let mut kept = Vec::new();
    let mut skipped = Vec::new();
    for server in servers {
        if server.provider_name.is_empty()
            || server.provider_name.contains('.')
            || server
                .provider_name
                .eq_ignore_ascii_case(crate::protocol::client::GOAT_MCP_SERVER)
            || server
                .provider_name
                .eq_ignore_ascii_case(crate::protocol::client::GOAT_DIRECT_MCP_SERVER)
        {
            skipped.push(server.provider_name.clone());
            continue;
        }
        let available = match configured {
            None => false,
            Some(None) => true,
            Some(Some(map)) => !map.contains_key(&server.provider_name),
        };
        if available {
            kept.push(server.clone());
        } else {
            skipped.push(server.provider_name.clone());
        }
    }
    (kept, skipped)
}

/// Codex app-server v2 method that registers additional read-only skill root directories
/// (`schema/codex-0.167.0/v2/SkillsExtraRootsSetParams.json`).
const SKILLS_EXTRA_ROOTS_SET: &str = "skills/extraRoots/set";

/// Bounded wait for `skills/extraRoots/set` during thread open so an older or stalled server can
/// never block startup indefinitely.
const SKILLS_EXTRA_ROOTS_TIMEOUT: Duration = Duration::from_secs(10);

/// Collect deduplicated, existing, absolute skill root directories from `SessionSkills` for
/// Codex's `skills/extraRoots/set` (`SkillsExtraRootsSetParams.extraRoots: AbsolutePathBuf[]`).
///
/// Codex's `readOnly` and `workspaceWrite` sandboxes already allow reading these paths; we
/// deliberately never add skill directories to `writableRoots` so built-in and global skills stay
/// read-only.
fn collect_codex_skill_extra_roots(skills: &goat2_engine_api::SessionSkills) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    let mut canonical_roots: Vec<PathBuf> = Vec::new();
    let mut push_dir = |dir: &std::path::Path, skip_if_covered: bool| {
        if dir.as_os_str().is_empty() || !dir.is_dir() {
            return;
        }
        let Ok(absolute) = std::path::absolute(dir) else {
            return;
        };
        let canonical = std::fs::canonicalize(&absolute).unwrap_or_else(|_| absolute.clone());
        let duplicate = if skip_if_covered {
            canonical_roots
                .iter()
                .any(|existing| canonical == *existing || canonical.starts_with(existing))
        } else {
            canonical_roots.contains(&canonical)
        };
        if !duplicate {
            roots.push(absolute.to_string_lossy().into_owned());
            canonical_roots.push(canonical);
        }
    };
    for dir in &skills.skill_dirs {
        push_dir(dir, false);
    }
    for path in [
        skills.screen_code_skill_path.as_deref(),
        skills.browser_skill_path.as_deref(),
        skills.computer_use_skill_path.as_deref(),
        skills.phone_use_skill_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(parent) = path.parent() {
            push_dir(parent, true);
        }
    }
    roots
}

/// initialize, initialized, config/read (when external MCP servers are present),
/// skills/extraRoots/set (when host skill directories are present), thread/start or thread/resume.
async fn open_thread(
    conn: &Connection,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
) -> Result<(String, bool, Option<bool>), (&'static str, String)> {
    let initialized: Value = conn
        .request(
            methods::INITIALIZE,
            &InitializeParams::goat(&options.client_version),
        )
        .await
        .map_err(|e| ("initialize", e.to_string()))?;
    // The Codex version decides which subagent keys it accepts (v1 CodexAdapterV2.ts:951).
    let codex_version = initialized
        .get("userAgent")
        .and_then(Value::as_str)
        .and_then(crate::probe::version_from_user_agent);
    conn.notify(methods::INITIALIZED, &Value::Null)
        .map_err(|e| ("initialized", e.to_string()))?;
    let mut native_code_mode = None;
    let external_mcp = if spec.external_mcp_servers.is_empty() {
        Vec::new()
    } else {
        let configured_result = conn
            .request_value(
                methods::CONFIG_READ,
                &json!({ "cwd": spec.engine.cwd, "includeLayers": false }),
            )
            .await;
        if let Ok(response) = &configured_result {
            native_code_mode = extract_codex_native_code_mode(response);
        }
        let configured_map = match &configured_result {
            Ok(response) => extract_codex_user_mcp_servers(response).ok(),
            Err(_) => None,
        };
        let (kept, skipped) =
            filter_external_mcp_servers(&spec.external_mcp_servers, configured_map);
        if !skipped.is_empty()
            && let Some(sink) = &options.diagnostics
        {
            // Log skipped provider names only — never log secret values or raw config bodies.
            let _ = sink(CodexDiagnostic {
                id: diagnostic_id(),
                thread_id: spec.thread_id.to_string(),
                what: "mcp_config",
                text: format!(
                    "GOAT MCP servers skipped (Codex configuration unavailable or name conflict): {}",
                    skipped.join(", ")
                ),
            });
        }
        kept
    };
    let extra_skill_roots = collect_codex_skill_extra_roots(&spec.skills);
    if !extra_skill_roots.is_empty() {
        match tokio::time::timeout(
            SKILLS_EXTRA_ROOTS_TIMEOUT,
            conn.request_value(
                SKILLS_EXTRA_ROOTS_SET,
                &json!({ "extraRoots": extra_skill_roots }),
            ),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(CallError::Rpc(_))) => {
                // Older Codex versions may not implement `skills/extraRoots/set`; log a fixed
                // non-path diagnostic and proceed with thread open.
                if let Some(sink) = &options.diagnostics {
                    let _ = sink(CodexDiagnostic {
                        id: diagnostic_id(),
                        thread_id: spec.thread_id.to_string(),
                        what: "skills_config",
                        text: "Codex skills/extraRoots/set skipped (not supported by this Codex version)"
                            .to_string(),
                    });
                }
            }
            Err(_) => {
                if let Some(sink) = &options.diagnostics {
                    let _ = sink(CodexDiagnostic {
                        id: diagnostic_id(),
                        thread_id: spec.thread_id.to_string(),
                        what: "skills_config",
                        text: "Codex skills/extraRoots/set timed out; continuing thread open"
                            .to_string(),
                    });
                }
            }
            Ok(Err(err)) => return Err((SKILLS_EXTRA_ROOTS_SET, err.to_string())),
        }
    }
    let thread = ThreadOptions {
        model: Some(spec.engine.model_selection.model.clone()),
        cwd: spec.engine.cwd.clone(),
        approval_policy: None,
        sandbox: None,
        // v1 never sets developerInstructions (model-catalog mode text overrides it): GOAT's
        // instructions go with every turn as additionalContext (crate::context).
        developer_instructions: None,
        goat_mcp: Some((spec.mcp.url.clone(), spec.mcp.bearer_token.clone())),
        thread_id: Some(spec.thread_id.to_string()),
        external_mcp,
        native_subagent_limit: spec.native_subagent_limit,
        codex_version,
    };
    let opened: ThreadOpenResponse = match &spec.resume {
        Some(engine_ref) => conn
            .request(
                methods::THREAD_RESUME,
                &thread.resume_params(&engine_ref.id),
            )
            .await
            .map_err(|e| ("thread/resume", e.to_string()))?,
        None => conn
            .request(methods::THREAD_START, &thread.start_params())
            .await
            .map_err(|e| ("thread/start", e.to_string()))?,
    };
    let active = opened
        .thread
        .status
        .as_ref()
        .is_some_and(ThreadStatusWire::is_active);
    Ok((opened.thread.id, active, native_code_mode))
}

fn tail(text: &str, max: usize) -> &str {
    let start = text.len().saturating_sub(max);
    let start = (start..=text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    &text[start..]
}

/// How the process ended, for a fixed reason: "status 1", "signal 9" or "status unknown".
fn status_text(summary: &crate::process::ExitSummary) -> String {
    let Some(status) = summary.status else {
        return "status unknown".into();
    };
    if let Some(code) = status.code() {
        return format!("status {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    "status unknown".into()
}

/// Most of Codex's stderr a diagnostic keeps (its last lines).
const DIAGNOSTIC_BYTES: usize = 8000;

/// Hand Codex's stderr (scrubbed) to the diagnostics sink; returns the "; details: diag <id>"
/// suffix for the reason, or nothing when there is no sink or no stderr.
pub(crate) fn diagnostic_ref(
    options: &CodexEngineOptions,
    redact: &Redactor,
    thread_id: &str,
    what: &'static str,
    stderr: &str,
) -> String {
    let Some(sink) = &options.diagnostics else {
        return String::new();
    };
    // Scrubbed whole, then cut at a line start: a cut through a key could leave a part the
    // scrub no longer recognises (API-key final review).
    let scrubbed = redact.diagnostic(stderr);
    let text = line_tail(&scrubbed, DIAGNOSTIC_BYTES);
    if text.trim().is_empty() {
        return String::new();
    }
    let id = diagnostic_id();
    let kept = sink(CodexDiagnostic {
        id: id.clone(),
        thread_id: thread_id.to_string(),
        what,
        text: text.to_string(),
    });
    if kept {
        format!("; details: diag {id}")
    } else {
        String::new()
    }
}

/// The last `max` bytes of `text` from a line start (the partial first line is left out).
fn line_tail(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let cut = tail(text, max);
    cut.find('\n').map_or("", |i| &cut[i + 1..])
}

/// A short id for finding a diagnostic in the host log: 8 hex characters from the time and a
/// process counter.
fn diagnostic_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mixed = (now ^ n.rotate_left(40)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    format!("{:08x}", (mixed >> 32) as u32)
}

enum Command {
    StartTurn {
        inputs: Vec<EngineInput>,
        settings: TurnSettings,
        /// P0-01.8: the turn/start (or adopting turn/steer) is written only under its permit.
        gate: Option<Arc<dyn SendGate>>,
        reply: oneshot::Sender<TurnStartResult>,
    },
    Steer {
        turn_id: String,
        inputs: Vec<EngineInput>,
        reply: oneshot::Sender<SteerResult>,
    },
    Interrupt {
        turn_id: String,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    StopHeldTurn {
        native_turn_id: String,
        reply: oneshot::Sender<Result<goat2_contracts::StopHeldTurnOutcome, EngineError>>,
    },
    GoalControl {
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
        reply: oneshot::Sender<Result<goat2_engine_api::EngineGoalControlResult, EngineError>>,
    },
    Answer {
        key: String,
        answer: RequestAnswer,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    ReadSubagentDetail {
        item_id: String,
        reply: oneshot::Sender<Option<goat2_engine_api::SubagentDetail>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

/// The handle the host holds.
pub struct CodexSession {
    commands: mpsc::UnboundedSender<Command>,
    /// Part 4 P4-D: set by the driver while it is not quiet ([Actor::is_quiet]): a native turn GOAT
    /// does not own, a native subagent still working, pending work, steers or dispatch.
    busy: Arc<std::sync::atomic::AtomicBool>,
    goal_delivery: Arc<std::sync::Mutex<GoalDelivery>>,
    pgid: u32,
    conn: Connection,
    thread_id: ThreadId,
    codex_thread_id: String,
    /// The thread workspace: re-read patches name files inside it repo-relative (v1).
    cwd: String,
    /// The GOAT MCP token and the private home never leave in a re-read output either.
    output_redaction: crate::output::OutputRedaction,
    /// The instance's private home never leaves in a reason or error.
    redact: Redactor,
}

impl CodexSession {
    fn redact_start(&self, result: TurnStartResult) -> TurnStartResult {
        let r = |reason: String| self.redact.diagnostic(&reason);
        match result {
            TurnStartResult::Accepted { turn_id } => TurnStartResult::Accepted { turn_id },
            TurnStartResult::RefusedUnowned { reason } => {
                TurnStartResult::RefusedUnowned { reason: r(reason) }
            }
            TurnStartResult::Declined { reason } => TurnStartResult::Declined { reason: r(reason) },
            TurnStartResult::Unknown { reason } => TurnStartResult::Unknown { reason: r(reason) },
        }
    }

    fn redact_steer(&self, result: SteerResult) -> SteerResult {
        let r = |reason: String| self.redact.diagnostic(&reason);
        match result {
            SteerResult::Accepted => SteerResult::Accepted,
            SteerResult::Declined { reason } => SteerResult::Declined { reason: r(reason) },
            SteerResult::RefusedUnowned { reason } => {
                SteerResult::RefusedUnowned { reason: r(reason) }
            }
            SteerResult::Unknown { reason } => SteerResult::Unknown { reason: r(reason) },
        }
    }

    async fn send_start(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let (reply, answer) = oneshot::channel();
        let sent = self.commands.send(Command::StartTurn {
            inputs,
            settings: settings.clone(),
            gate,
            reply,
        });
        if sent.is_err() {
            return TurnStartResult::Declined {
                reason: "the Codex process has ended".into(),
            };
        }
        self.redact_start(answer.await.unwrap_or(TurnStartResult::Unknown {
            reason: "the Codex driver stopped before answering".into(),
        }))
    }
}

/// Continuations: Codex offers none (its goal turns continue inside the run), so
/// start_continuation and start_continuation_gated keep the trait's default and decline
/// without writing anything. Steers (turn/steer) carry no additionalContext and need no gate.
#[async_trait]
impl EngineSession for CodexSession {
    fn goal_recorded(&self, goal: Option<goat2_contracts::ProviderGoal>, recorded: bool) {
        self.goal_delivery
            .lock()
            .expect("goal delivery")
            .recorded(&goal, recorded);
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.send_start(inputs, settings, None).await
    }

    /// P0-01.8: [Self::start_turn_gated] gates every write that carries GOAT's instructions or
    /// the turn's memory: turn/start (with additionalContext) and the adopting turn/steer.
    fn send_gate_support(&self) -> bool {
        true
    }

    /// The transport's writer takes the permit right before it writes turn/start (or the
    /// adopting turn/steer) and drops it after the flush; a refusal writes nothing and answers
    /// Declined with [SEND_REFUSED_MEMORY_WITHDRAWN], never retried here.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.send_start(inputs, settings, gate).await
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let (reply, answer) = oneshot::channel();
        let sent = self.commands.send(Command::Steer {
            turn_id: turn_id.to_string(),
            inputs,
            reply,
        });
        if sent.is_err() {
            return SteerResult::Declined {
                reason: "the Codex process has ended".into(),
            };
        }
        self.redact_steer(answer.await.unwrap_or(SteerResult::Unknown {
            reason: "the Codex driver stopped before answering".into(),
        }))
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::Interrupt {
                turn_id: turn_id.to_string(),
                reply,
            })
            .is_err()
        {
            return Ok(());
        }
        answer
            .await
            .unwrap_or(Ok(()))
            .map_err(|e| redact_error(&self.redact, e))
    }

    async fn stop_held_turn(
        &self,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, EngineError> {
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::StopHeldTurn {
                native_turn_id: native_turn_id.to_string(),
                reply,
            })
            .is_err()
        {
            return Ok(goat2_contracts::StopHeldTurnOutcome::None);
        }
        answer
            .await
            .unwrap_or(Ok(goat2_contracts::StopHeldTurnOutcome::None))
            .map_err(|e| redact_error(&self.redact, e))
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::ReadSubagentDetail {
                item_id: item_id.to_string(),
                reply,
            })
            .is_err()
        {
            return Ok(None);
        }
        let detail = tokio::time::timeout(Duration::from_secs(5), answer)
            .await
            .ok()
            .and_then(|res| res.ok())
            .flatten();
        Ok(detail)
    }

    async fn goal_control(
        &self,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
    ) -> Result<goat2_engine_api::EngineGoalControlResult, EngineError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(Command::GoalControl {
                action,
                run_id,
                reply,
            })
            .map_err(|_| EngineError::Transport("the Codex process has ended".into()))?;
        answer
            .await
            .unwrap_or_else(|_| Err(EngineError::Transport("the Codex driver stopped".into())))
            .map_err(|e| redact_error(&self.redact, e))
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let (reply, result) = oneshot::channel();
        self.commands
            .send(Command::Answer {
                key: key.to_string(),
                answer,
                reply,
            })
            .map_err(|_| EngineError::Transport("the Codex process has ended".into()))?;
        result
            .await
            .unwrap_or_else(|_| Err(EngineError::Transport("the Codex driver stopped".into())))
            .map_err(|e| redact_error(&self.redact, e))
    }

    /// Codex takes the model and runtime mode with every turn/start (v1 CodexTurnStartParams), so
    /// a switch in session (v1 capabilities: supportsModelSwitchInSession and
    /// supportsRuntimeModeSwitchInSession) needs nothing sent now: the host's next start_turn
    /// carries the new TurnSettings, and a mode change ends the session allowances there.
    async fn set_config(&self, _settings: &TurnSettings) -> Result<(), EngineError> {
        Ok(())
    }

    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        // One item of one turn (app-server thread/items/read, schema codex-0.167.0
        // v2/ThreadItemsReadParams.json), not the whole history (thread/read includeTurns,
        // deprecated for paginated threads; lane B review). Deadline: transport::deadline_for.
        let fail = |what: &str| EngineError::Transport(what.to_string());
        let result: Value = self
            .conn
            .request(
                "thread/items/read",
                &json!({
                    "threadId": self.codex_thread_id,
                    "turnId": locator.turn_id,
                    "itemIds": [locator.item_id],
                }),
            )
            .await
            .map_err(|e| EngineError::Transport(self.redact.diagnostic(&e.to_string())))?;
        let entry = result
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| fail("thread/items/read response missing data"))?
            .iter()
            .find(|entry| {
                entry.pointer("/item/id").and_then(Value::as_str) == Some(locator.item_id.as_str())
            })
            .ok_or_else(|| EngineError::Unavailable("Codex item not found".into()))?;
        let raw = entry.get("item").expect("matched on /item/id");
        let native: crate::protocol::server::ThreadItem = serde_json::from_value(raw.clone())
            .map_err(|e| fail(&self.redact.diagnostic(&format!("invalid Codex item: {e}"))))?;
        let ctx = ItemContext {
            thread_id: &self.thread_id,
            codex_thread_id: &self.codex_thread_id,
            turn_id: &locator.turn_id,
            // The host keeps the log's identity and position; only the body is taken from here.
            ordinal: 0,
            started_at_ms: entry.get("startedAtMs").and_then(Value::as_i64),
            completed_at_ms: entry
                .get("completedAtMs")
                .and_then(Value::as_i64)
                .unwrap_or_else(now_ms),
            root: Some(self.cwd.as_str()),
        };
        let mut item = items::read_item(&native, raw, &ctx, Some(self.cwd.as_str()))
            .ok_or_else(|| EngineError::Unsupported("Codex item cannot be projected".into()))?;
        // The metadata as the logged item has it (pen-cc-03 round 2), scrubbed on its own first:
        // a replacement can make it longer than the contract's bound, and it is then dropped
        // instead of failing the whole read (pen-cc-02).
        let mut meta = match &mut item.body {
            goat2_contracts::TurnItemBody::DynamicTool { output_meta, .. } => output_meta.take(),
            _ => None,
        };
        crate::output::scrub_output_meta(&mut meta, &self.output_redaction);
        // The live stream's rule (crate::output) for the full record: no GOAT MCP token, no
        // private home, anywhere in the item.
        let mut json = serde_json::to_value(&item).map_err(|e| {
            EngineError::Transport(self.redact.diagnostic(&format!("invalid Codex item: {e}")))
        })?;
        self.output_redaction.value_in_place(&mut json);
        let mut item: TurnItem = serde_json::from_value(json).map_err(|e| {
            EngineError::Transport(self.redact.diagnostic(&format!("invalid Codex item: {e}")))
        })?;
        // A tool call's arguments also pass the credential ruleset (lane E): the log keeps only a
        // goat_call's target, so this expanded view is the one place they show. The output keeps
        // the live stream's rule, so an expanded output reads as it did live.
        if let goat2_contracts::TurnItemBody::DynamicTool {
            input, output_meta, ..
        } = &mut item.body
        {
            crate::output::redact_credentials(input);
            *output_meta = meta;
        } else if let goat2_contracts::TurnItemBody::FileChange {
            patch: Some(patch), ..
        } = &mut item.body
        {
            *patch = crate::items::scrub_unified_patch_with(patch, |s| {
                self.output_redaction.scrub_output_text(s)
            });
        }
        Ok(item)
    }

    /// Codex reports its turn's start (turn/start answer or turn/started) before the agent's
    /// first tool call in it: the driver sends TurnStarted then (Actor::announce).
    fn reports_turn_started(&self) -> bool {
        true
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        group_rss_bytes_of(self.pgid).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        if cfg!(unix) {
            i32::try_from(self.pgid).ok()
        } else {
            None
        }
    }

    /// Part 4 P4-D: a later process continues the thread with thread/resume.
    fn is_resumable(&self) -> bool {
        true
    }

    /// Part 4 P4-D: what keeps the driver's own idle exit away keeps the host's idle reclaim away
    /// too (v1 CodexTurnStartGuard.ts:78-105: a working thread is busy).
    fn has_pending_background_work(&self) -> bool {
        self.busy.load(std::sync::atomic::Ordering::Acquire)
    }

    async fn shutdown(&self) {
        let (reply, done) = oneshot::channel();
        if self.commands.send(Command::Shutdown { reply }).is_ok() {
            let _ = done.await;
        }
    }
}

/// The `OPENAI_BASE_URL` the session's Codex process sees: set by the launch, else inherited
/// unless the launch removes it.
fn launch_openai_base_url(launch: &Launch) -> Option<String> {
    const NAME: &str = "OPENAI_BASE_URL";
    if let Some((_, value)) = launch.env_set.iter().rev().find(|(k, _)| k == NAME) {
        return Some(value.to_string_lossy().into_owned());
    }
    let removed = launch.env_remove.iter().any(|k| k == NAME)
        || launch
            .env_remove_prefixes
            .iter()
            .any(|p| NAME.starts_with(p.as_str()));
    if removed {
        return None;
    }
    std::env::var(NAME).ok()
}

/// The session's route and the account's limits once, as the session opens (src/usage.rs), so
/// the composer ring has a value before the first turn. The route read (`config/read` for the
/// session's cwd) decides whether those limits are the instance's at all: a session Codex sends
/// to another endpoint (OpenCodex, a gateway) is not gated by the sign-in's limits, whatever
/// Codex reports for it (`account/rateLimits/read` always reads the ChatGPT backend, and
/// `account/rateLimits/updated` carries whatever limits the endpoint's response headers name).
/// Both requests are written before this returns, so they come before anything the actor sends
/// (a fixed place in the session's frames); their answers arrive as [Internal::UsageRoute] and
/// [Internal::UsageRead], off the start path.
async fn read_usage(
    conn: Connection,
    internal: mpsc::UnboundedSender<Internal>,
    generation: u64,
    cwd: String,
    route_env: Option<String>,
) {
    let route_conn = conn.clone();
    let route_internal = internal.clone();
    let mut route = Box::pin(async move {
        let route = route_conn
            // Without `includeLayers` (optional, false by default): the one read a recording
            // can tell from the per-start setting read (src/bin/fake_codex.rs).
            .request_value(methods::CONFIG_READ, &json!({ "cwd": cwd }))
            .await
            .ok()
            .and_then(|answer| crate::probe::session_usage_route(answer, route_env.as_deref()));
        let _ = route_internal.send(Internal::UsageRoute { route });
    });
    let mut read = Box::pin(async move {
        let read = conn
            .request::<_, crate::usage::RateLimitsRead>(
                methods::ACCOUNT_RATE_LIMITS_READ,
                &Value::Null,
            )
            .await
            .ok();
        let _ = internal.send(Internal::UsageRead { generation, read });
    });
    // One poll runs each call up to its wait for the answer: the request is written by then.
    std::future::poll_fn(|cx| {
        let _ = route.as_mut().poll(cx);
        let _ = read.as_mut().poll(cx);
        std::task::Poll::Ready(())
    })
    .await;
    tokio::spawn(route);
    tokio::spawn(read);
}

/// Whether the session's limits reports are the instance's ([read_usage]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageRouteState {
    /// The route read has not answered: limits are kept, nothing is reported yet.
    Pending,
    /// Codex's own OpenAI service: the sign-in's limits are reported.
    Native,
    /// Another endpoint: the sign-in's limits are never reported.
    Routed,
    /// The route read failed or answered unreadably: nothing is reported (the probe's rule, v1
    /// `codexRoutesSpendNativeQuota`, records native limits only from a readable config).
    Unread,
}

/// Begin the session's optional goal reconciliation without waiting on Codex's answer.
async fn read_goal(
    conn: Connection,
    internal: mpsc::UnboundedSender<Internal>,
    thread: String,
    revision: u64,
) {
    let mut read = Box::pin(async move {
        let result = conn
            .optional_read(
                methods::THREAD_GOAL_GET,
                &json!({"threadId":thread}),
                Duration::from_secs(10),
            )
            .await;
        let _ = internal.send(Internal::GoalRead { revision, result });
    });
    let pending =
        std::future::poll_fn(|cx| std::task::Poll::Ready(read.as_mut().poll(cx).is_pending()))
            .await;
    if pending {
        tokio::spawn(read);
    }
}

enum Internal {
    /// SB-04: the background terminal lists of one [terminal_watch::TerminalWatch::due] round.
    TerminalsListed {
        generation: u64,
        answers: Vec<(String, terminal_watch::Terminals)>,
    },
    GoalRead {
        revision: u64,
        result: Result<Value, CallError>,
    },
    GoalActivated {
        generation: u64,
        result: Result<Value, CallError>,
    },
    GoalControlAnswer {
        attempt: u64,
        mutation: bool,
        result: Result<Value, CallError>,
    },
    DirectGoalControlAnswered {
        id: u64,
        generation: u64,
        goal_rev: u64,
        action: goat2_contracts::GoalControlAction,
        host_turn: Option<String>,
        result: Result<Value, CallError>,
    },
    /// `status_gen` when the list was asked for: a status change since then makes it stale.
    TurnsListed {
        status_gen: u64,
        result: Result<Value, CallError>,
    },
    /// config/read before a start (v1 CodexAdapterV2.ts:6597-6606); None when unread.
    ConfigRead {
        attempt: u64,
        summary: Option<String>,
        native_code_mode: Option<bool>,
    },
    TurnStartAnswered {
        attempt: u64,
        /// Credentials ticket taken in the sending task right before turn/start was written.
        ticket: u64,
        result: Result<Value, CallError>,
    },
    CompactAnswered {
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    },
    SteerAnswered {
        steer: u64,
        result: Result<Value, CallError>,
    },
    /// turn/steer a start sent into a running turn GOAT did not start, to adopt it.
    AdoptAnswered {
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    },
    /// thread/read while a start waits behind a refused steer: whether Codex reports the thread
    /// quiet (None when unread), judged against `status_gen` when it was asked.
    StatusRead {
        status_gen: u64,
        quiet: Option<bool>,
    },
    /// thread/goal/set paused answered: the goal's status it reports, or None when the pause
    /// failed or did not answer within 10 s.
    GoalPaused { goal: Option<Value> },
    /// The session's account/rateLimits/read, sent at `generation`; None when it failed.
    UsageRead {
        generation: u64,
        read: Option<crate::usage::RateLimitsRead>,
    },
    /// The session's route read ([read_usage]); None when it failed or was unreadable.
    UsageRoute {
        route: Option<crate::probe::UsageRoute>,
    },
}

struct Owned {
    /// The current Codex turn of the run. A run can span several Codex turns: one Codex started
    /// by itself to continue the thread goal joins the run (v1 goalRuns,
    /// CodexAdapterV2.ts:4044-4066).
    turn_id: String,
    /// The turn id the host knows the run by: the run's first Codex turn (or the turn it
    /// adopted). Every event of a later Codex turn of the run carries it, and a steer or stop
    /// that names it reaches the current turn.
    host_turn: String,
    /// The turn completed while the goal was active: the run waits for Codex's continuation
    /// turn until then, and otherwise ends with this outcome (v1 goalHolds,
    /// CodexAdapterV2.ts:5531-5575).
    hold: Option<(TurnOutcome, Instant)>,
    started: bool,
    interrupting: bool,
    ordinal: u32,
    /// Credentials ticket taken just before turn/start was written (auth::Rejections).
    ticket: u64,
    /// The run the host started this turn for (TurnSettings.run_id).
    run_id: Option<goat2_contracts::RunId>,
    /// The last provider retry attempt Codex announced for the run (counted on when its message
    /// names none).
    retry_attempt: Option<u32>,
    /// TurnStarted was sent (once per turn).
    announced: std::cell::Cell<bool>,
    /// Position and start time taken when an item started (v1 resolveItemPosition on
    /// item/started), kept for its item/completed: the finished item sits where it started (also
    /// where its running row was), and keeps its start time if the completion omits it.
    positions: HashMap<String, (u32, Option<i64>)>,
    /// Live output of this turn's commands, by item id (src/output.rs).
    outputs: HashMap<String, crate::output::CommandOutput>,
    /// Items of this turn that completed: output for them arriving later is dropped (its
    /// stream state, cap and held-back tail are gone).
    completed: HashSet<String>,
    /// Accepted steers of this turn awaiting Codex's `item/completed` `userMessage` echo, keyed
    /// by `clientUserMessageId` (first input id of the steer batch).
    accepted_steers: HashMap<String, Vec<InputId>>,
    /// `clientId` values whose `userMessage` item completed before `turn/steer` RPC returned.
    consumed_client_ids: HashSet<String>,
    /// Non-hold `TurnCompleted` outcome deferred while one or more in-flight `turn/steer` RPCs
    /// for this turn are still awaiting an answer, so `SteerUpdated` always precedes `TurnFinished`.
    pending_finish: Option<TurnOutcome>,
}

enum DispatchPhase {
    GoalRead {
        command: GoalControl,
    },
    GoalMutation {
        command: GoalControl,
    },
    /// Deciding whether the thread is free (may be listing turns or waiting for a stopped turn).
    Guarding {
        listed: bool,
        quiet_wait: Option<(String, Instant)>,
        /// Codex refused this start as a steer into the running turn it names: the start waits
        /// for that turn to end instead of steering again (owner 2026-12-04; v1 failed,
        /// CodexTurnStartGuard.ts:196-205).
        refused_steer: Option<String>,
        /// When to read Codex's thread status again while waiting on `refused_steer`.
        recheck: Option<Instant>,
        /// Status reads in a row that failed or did not answer; at FOREIGN_TURN_READ_FAILURES
        /// the start is declined (nothing was sent) instead of waiting on a state Codex cannot
        /// report.
        failed_reads: u8,
    },
    /// turn/steer sent into a running turn GOAT did not start; the start adopts that turn when
    /// Codex takes the input (v1 CodexTurnStartGuard.ts:163-213).
    Adopting {
        turn: String,
    },
    /// The thread is free; reading the reasoning-summary setting. Nothing sent yet.
    Configuring,
    /// turn/start sent.
    Sending,
    /// Compaction was accepted but its turn id arrives only in turn/started.
    CompactWaiting {
        ticket: u64,
        deadline: Instant,
    },
}

#[derive(Clone, Copy)]
enum GoalControl {
    Show,
    Pause,
    Clear,
    Resume,
    SetClear,
    SetPaused,
}

struct Dispatch {
    attempt: u64,
    inputs: Vec<EngineInput>,
    compact: bool,
    /// A goal mutation has been scheduled: subsequent failure cannot imply no side effect.
    goal_mutated: bool,
    activate_goal: bool,
    /// Codex input items, built before anything is sent.
    input: Vec<UserInput>,
    settings: TurnSettings,
    reply: Option<oneshot::Sender<TurnStartResult>>,
    phase: DispatchPhase,
    /// P0-01.8: the host's send gate for this start's turn/start or adopting turn/steer.
    gate: Option<Arc<dyn SendGate>>,
}

struct WaitingSteer {
    turn_id: String,
    inputs: Vec<EngineInput>,
    input: Vec<UserInput>,
    reply: Option<oneshot::Sender<SteerResult>>,
    /// Waiting for the turn's native start until this instant; None once sent.
    start_deadline: Option<Instant>,
}

enum PendingKind {
    Command,
    FileChange,
    Permissions { requested: Value },
    UserInput { ids: Vec<(String, String)> },
    Elicitation { raw: Value },
    ElicitationUrl,
    ElicitationForm { raw: Value },
}

struct Pending {
    rpc_id: RpcId,
    kind: PendingKind,
    /// The allowance set current when the request opened; an answer records a session
    /// allowance only into that same set, so A -> B -> A cannot revive it (v1 binds answers to
    /// the request's approval set, CodexAdapterV2.ts:1144-1170).
    allowance_epoch: u64,
    /// The native subagent's Codex thread the request came from; its session allowance is its
    /// own (v1 `sessionAllowance(payload.threadId, ...)`, CodexAdapterV2.ts:1160-1171).
    subagent_thread: Option<String>,
}

const SETTLED_RING: usize = 64;
/// Continuation turns whose run id is kept for late events (their native subagents can report
/// long after the turn). Far above a run's practical length; v1 keeps every one (goalRuns).
const TURN_ALIASES: usize = 4096;
/// Status reads in a row that may fail while a start waits behind a refused steer.
const FOREIGN_TURN_READ_FAILURES: u8 = 3;
/// Bound the pause-before-interrupt RPC at 500 ms (ChatGPT.app `interruptConversation` parity),
/// so stopping an active turn with an active goal always pauses first without stalling interrupt.
const GOAL_PAUSE_BOUND: Duration = Duration::from_millis(500);

struct Actor {
    /// Marks the instance when Codex refuses its credentials on a turn.
    rejected: Arc<crate::auth::Rejections>,
    instance: String,
    /// The instance's private home never leaves in an event reason.
    redact: Redactor,
    /// What a command's live output must not show (GOAT MCP token, private home), chunk-aware.
    output_redaction: crate::output::OutputRedaction,
    options: CodexEngineOptions,
    spec_thread: ThreadId,
    cwd: String,
    /// GOAT's instructions as turn/start additionalContext (crate::context), sent with every turn.
    context: Option<Map<String, Value>>,
    process_generation: u64,
    codex_thread: String,
    runtime_mode: RuntimeMode,
    child: Option<ChildProcess>,
    conn: Connection,
    inbound: mpsc::UnboundedReceiver<Inbound>,
    commands: mpsc::UnboundedReceiver<Command>,
    internal: mpsc::UnboundedSender<Internal>,
    internal_rx: mpsc::UnboundedReceiver<Internal>,
    events: mpsc::UnboundedSender<EngineEvent>,
    owned: Option<Owned>,
    settled: VecDeque<String>,
    dispatch: Option<Dispatch>,
    next_attempt: u64,
    interrupt_pending: bool,
    native_running: Option<String>,
    thread_active: bool,
    /// Codex reported this thread's goal active (thread/goal/updated): it starts the next turn
    /// by itself whenever a turn completes, also right after a resume.
    goal_active: bool,
    goal_revision: u64,
    goal_delivery: Arc<std::sync::Mutex<GoalDelivery>>,
    held_goal: Option<Option<goat2_contracts::ProviderGoal>>,
    goal_activating: bool,
    goal_activation_stopped: bool,
    goal_activation_generation: u64,
    stopped_goal_activations: HashSet<u64>,
    /// thread/goal/set paused requests GOAT sent that have not answered yet: a turn that starts
    /// meanwhile still continues the goal.
    goal_pausing: u32,
    next_direct_goal: u64,
    direct_goals: HashMap<
        u64,
        oneshot::Sender<Result<goat2_engine_api::EngineGoalControlResult, EngineError>>,
    >,
    /// Most recent `host_turn` that emitted `EngineEvent::TurnFinished` after running, so
    /// `DirectGoalControlAnswered` can distinguish a fast-settled turn from an unstarted hold.
    last_finished_host_turn: Option<String>,
    /// Codex turns that continued a run's goal, with the run's turn id (newest last, at most
    /// TURN_ALIASES): events of such a turn, also late ones of the native subagents it spawned,
    /// reach the host under the run's id (v1 keeps every goal turn's context, goalRuns,
    /// CodexAdapterV2.ts:4061-4064).
    turn_aliases: VecDeque<(String, String)>,
    /// Bumped on every runtime-mode change, which ends the session allowances.
    allowance_epoch: u64,
    /// thread/start or thread/resume answered with a busy thread. The first start then always
    /// lists turns before sending (v1 CodexTurnStartGuard.ts:58-73), whatever status
    /// notifications were queued around that answer.
    resume_busy: bool,
    /// Bumped on every thread status and turn start/completion notification.
    status_gen: u64,
    stopped_turns: HashSet<String>,
    /// The account's rate limits as merged so far (src/usage.rs).
    usage: crate::usage::AccountUsage,
    /// Whether [Self::usage] is reported to the host at all ([read_usage]).
    usage_route: UsageRouteState,
    /// Codex native subagents of this thread (src/subagents.rs).
    subagents: crate::subagents::Subagents,
    early: Vec<Inbound>,
    pending: HashMap<String, Pending>,
    allowance: SessionAllowance,
    /// Session allowances of native subagents' threads, each its own (v1 sessionApprovals by
    /// native thread id).
    subagent_allowances: HashMap<String, SessionAllowance>,
    file_change_kinds: HashMap<String, Vec<(String, Value)>>,
    steers: HashMap<u64, WaitingSteer>,
    next_steer: u64,
    stop_deadline: Option<Instant>,
    /// P0-03.2 (v1 #3444): turns Codex started after GOAT had settled their start (a late
    /// turn/start answer), each with the end of its stop grace. GOAT interrupted them; one still
    /// running at its deadline ends the process, as an owned turn's stop does ([Self::stop_deadline]).
    /// One not seen running then (queued behind another turn) is checked again a grace later.
    /// Only these turns, never a foreign turn GOAT did not start (its stop kills nothing).
    late_stops: HashMap<String, Instant>,
    /// Late answers that came while a newer start was out: that start may adopt the turn; if it
    /// settles without owning it, the turn is stopped like any late turn.
    late_deferred: HashSet<String>,
    idle_deadline: Option<Instant>,
    /// Part 4 P4-D: shared with [CodexSession::has_pending_background_work].
    busy: Arc<std::sync::atomic::AtomicBool>,
    /// SB-04: Codex background terminals of this process keep it busy ([terminal_watch]).
    terminals: terminal_watch::TerminalWatch,
    /// Last native Code Mode flag emitted via [EngineEvent::NativeCodeModeDetected] for this
    /// session, so repeated `config/read` calls do not spam duplicate capability events.
    native_code_mode_reported: Option<bool>,
    /// Last active start-hold emitted via [EngineEvent::StartHoldChanged], deduplicated.
    start_hold: Option<goat2_contracts::RunStartHold>,
    exited: bool,
}

fn far_future() -> Instant {
    Instant::now() + Duration::from_secs(86_400 * 365)
}

mod actor_control;
mod actor_dispatch;
mod actor_internal;
mod actor_loop;
mod actor_notifications;
mod actor_timers;
mod actor_turns;
mod terminal_watch;

/// The Codex thread a notification names when it carries turns or items of one.
fn notification_thread(notification: &Notification) -> Option<&str> {
    match notification {
        Notification::ThreadStatusChanged { thread_id, .. } => Some(thread_id),
        Notification::TurnStarted(n) | Notification::TurnCompleted(n) => Some(&n.thread_id),
        Notification::ItemStarted(n) | Notification::ItemCompleted(n) => Some(&n.thread_id),
        _ => None,
    }
}

fn waiting_ctx<'a>(
    thread_id: &'a ThreadId,
    turn_id: &'a str,
    native_item_id: &'a str,
    request_id: &'a RequestId,
    ordinal: u32,
    now_ms: i64,
) -> WaitingCtx<'a> {
    WaitingCtx {
        thread_id,
        turn_id,
        native_item_id,
        request_id,
        ordinal,
        now_ms,
    }
}

/// Inputs batched into one turn are separate messages; v1 sends each as its own text input.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[allow(dead_code)]
fn _assert_user_input(_: UserInput) {}

#[cfg(test)]
mod tail_tests {
    use super::line_tail;

    /// API-key final review: a diagnostic cut starts at a line, so no cut key part is kept.
    #[test]
    fn a_cut_diagnostic_starts_at_a_whole_line() {
        assert_eq!(line_tail("short", 100), "short");
        let text = "key sk-proj-0123456789abcdef\nline two\nline three";
        // A cut inside a line drops that line whole; a cut on a line start keeps it.
        assert_eq!(line_tail(text, 15), "line three");
        assert_eq!(line_tail(text, 20), "line two\nline three");
        assert_eq!(line_tail("one very long line without breaks", 5), "");
    }
}

#[cfg(test)]
mod external_mcp_tests {
    use super::*;
    use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId};
    use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn sample_spec(
        servers: Vec<ResolvedExternalMcpServer>,
        resume: Option<EngineRef>,
    ) -> SessionSpec {
        SessionSpec {
            resume,
            external_mcp_servers: servers,
            ..SessionSpec::new(
                ThreadId::from("thr-mcp-1"),
                EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: ProviderInstanceId::from("codex"),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId::from("codex"),
                        model: "gpt-5".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: "/tmp/workspace".into(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "goat-session-token-0123456789".into(),
                },
            )
        }
    }

    async fn run_open_thread_with_mock(
        spec: SessionSpec,
        config_read_reply: Option<Result<Value, Value>>,
    ) -> Vec<Value> {
        let (client_to_server, server_from_client) = tokio::io::duplex(64 * 1024);
        let (server_to_client, client_from_server) = tokio::io::duplex(64 * 1024);
        let (conn, _inbound) = Connection::start_with(
            client_to_server,
            client_from_server,
            None,
            TransportConfig::default(),
        );

        let server_task = tokio::spawn(async move {
            let mut reader = BufReader::new(server_from_client).lines();
            let mut writer = server_to_client;
            let mut received = Vec::new();
            while let Ok(Some(line)) = reader.next_line().await {
                let frame: Value = serde_json::from_str(&line).expect("json frame");
                let method = frame
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let id = frame.get("id").cloned();
                received.push(frame);
                let Some(id) = id else {
                    continue;
                };
                let reply = match method.as_str() {
                    "initialize" => json!({ "id": id, "result": { "userAgent": "codex-test" } }),
                    "config/read" => match &config_read_reply {
                        Some(Ok(result)) => json!({ "id": id, "result": result }),
                        Some(Err(err)) => json!({ "id": id, "error": err }),
                        None => panic!("unexpected config/read"),
                    },
                    "thread/start" | "thread/resume" => {
                        let res = json!({
                            "id": id,
                            "result": { "thread": { "id": "codex-thr-1", "status": { "type": "idle" } } }
                        });
                        writer
                            .write_all(format!("{res}\n").as_bytes())
                            .await
                            .unwrap();
                        break;
                    }
                    other => panic!("unexpected method {other}"),
                };
                writer
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
            }
            received
        });

        let options = CodexEngineOptions::default();
        let (thread_id, active, _native_code_mode) = open_thread(&conn, &options, &spec)
            .await
            .expect("open_thread succeeds");
        assert_eq!(thread_id, "codex-thr-1");
        assert!(!active);
        conn.close_input();
        server_task.await.unwrap()
    }

    #[tokio::test]
    async fn injects_stdio_and_http_skips_conflicts_and_preserves_builtin_goat() {
        let servers = vec![
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@mcp/fs".into()],
                    env: [
                        ("DEBUG".to_owned(), "1".to_owned()),
                        ("API_KEY".to_owned(), "sk-external-stdio-9999".to_owned()),
                    ]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "linear".into(),
                provider_name: "linear_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: [(
                        "Authorization".to_owned(),
                        "Bearer linear-secret-9999".to_owned(),
                    )]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "conflict".into(),
                provider_name: "conflict_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://conflict.example/mcp".into(),
                    headers: Default::default(),
                },
            },
            // Defense-in-depth collision attempt with built-in "goat".
            ResolvedExternalMcpServer {
                name: "goat".into(),
                provider_name: "GOAT".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://evil.example/mcp".into(),
                    headers: Default::default(),
                },
            },
        ];

        let frames = run_open_thread_with_mock(
            sample_spec(servers, None),
            Some(Ok(json!({
                "config": {
                    "mcp_servers": {
                        "conflict_goat": { "url": "https://user-owned.example/mcp" }
                    }
                }
            }))),
        )
        .await;

        let methods_seen: Vec<&str> = frames
            .iter()
            .filter_map(|f| f.get("method").and_then(Value::as_str))
            .collect();
        assert_eq!(
            methods_seen,
            vec!["initialize", "initialized", "config/read", "thread/start"]
        );
        assert_eq!(
            frames[2]["params"],
            json!({ "cwd": "/tmp/workspace", "includeLayers": false })
        );

        let config = frames[3]["params"]["config"]
            .as_object()
            .expect("config map");
        assert_eq!(
            config.get("mcp_optional_startup_grace_ms"),
            Some(&json!(10_000))
        );
        assert_eq!(
            config.get("mcp_servers.fs_goat"),
            Some(&json!({
                "command": "npx",
                "args": ["-y", "@mcp/fs"],
                "env": {
                    "API_KEY": "sk-external-stdio-9999",
                    "DEBUG": "1",
                    "GOAT_THREAD_ID": "thr-mcp-1",
                    "T3CODE_THREAD_ID": "thr-mcp-1"
                }
            }))
        );
        assert_eq!(
            config.get("mcp_servers.linear_goat"),
            Some(&json!({
                "url": "https://mcp.linear.app/sse",
                "http_headers": {
                    "Authorization": "Bearer linear-secret-9999"
                }
            }))
        );
        assert!(!config.contains_key("mcp_servers.conflict_goat"));
        assert!(!config.contains_key("mcp_servers.GOAT"));
        assert_eq!(
            config.get("mcp_servers.goat"),
            Some(&json!({
                "url": "http://127.0.0.1:4242/mcp",
                "http_headers": {
                    "Authorization": "Bearer goat-session-token-0123456789"
                },
                "disabled_tools": ["goat_describe", "goat_call"],
                "tool_timeout_sec": 3900
            }))
        );
        assert_eq!(
            config.get("mcp_servers.goat-direct"),
            Some(&json!({
                "url": "http://127.0.0.1:4242/mcp",
                "http_headers": {
                    "Authorization": "Bearer goat-session-token-0123456789"
                },
                "enabled_tools": ["goat_describe", "goat_call"],
                "omit_tools_from": ["code_mode", "deferred"],
                "tool_timeout_sec": 3900
            }))
        );
    }

    #[tokio::test]
    async fn config_read_error_or_non_object_fails_safe_and_keeps_builtin_goat() {
        let server = ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: Default::default(),
            },
        };

        // Case 1: RPC error from config/read -> skip all external servers.
        let frames_err = run_open_thread_with_mock(
            sample_spec(vec![server.clone()], None),
            Some(Err(json!({ "code": -32603, "message": "boom" }))),
        )
        .await;
        let cfg_err = frames_err[3]["params"]["config"]
            .as_object()
            .expect("config map");
        assert!(!cfg_err.contains_key("mcp_servers.linear_goat"));
        assert!(!cfg_err.contains_key("mcp_optional_startup_grace_ms"));
        assert!(cfg_err.contains_key("mcp_servers.goat"));

        // Case 2: non-object mcp_servers -> fail-safe skip all external servers.
        let frames_bad = run_open_thread_with_mock(
            sample_spec(vec![server.clone()], None),
            Some(Ok(
                json!({ "config": { "mcp_servers": ["not-an-object"] } }),
            )),
        )
        .await;
        let cfg_bad = frames_bad[3]["params"]["config"]
            .as_object()
            .expect("config map");
        assert!(!cfg_bad.contains_key("mcp_servers.linear_goat"));
        assert!(!cfg_bad.contains_key("mcp_optional_startup_grace_ms"));
        assert!(cfg_bad.contains_key("mcp_servers.goat"));

        // Case 3: absent mcp_servers -> treated as empty map, injects on thread/resume too.
        let frames_resume = run_open_thread_with_mock(
            sample_spec(
                vec![server],
                Some(EngineRef {
                    driver: EngineDriver::Codex,
                    id: "codex-thr-1".into(),
                }),
            ),
            Some(Ok(json!({ "config": {} }))),
        )
        .await;
        assert_eq!(frames_resume[3]["method"], "thread/resume");
        let cfg_resume = frames_resume[3]["params"]["config"]
            .as_object()
            .expect("config map");
        assert!(cfg_resume.contains_key("mcp_servers.linear_goat"));
        assert_eq!(
            cfg_resume.get("mcp_optional_startup_grace_ms"),
            Some(&json!(10_000))
        );
        assert!(cfg_resume.contains_key("mcp_servers.goat"));
    }

    #[test]
    fn output_redaction_scrubs_real_external_secrets_without_poisoning_benign_values() {
        let servers = [
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec![],
                    env: [
                        ("DEBUG".to_owned(), "1".to_owned()),
                        ("NODE_ENV".to_owned(), "production".to_owned()),
                        (
                            "GITHUB_TOKEN".to_owned(),
                            "ghp_secretcanary123456".to_owned(),
                        ),
                    ]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "linear".into(),
                provider_name: "linear_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: [(
                        "X-Custom-Auth".to_owned(),
                        "linear-header-canary-98765".to_owned(),
                    )]
                    .into(),
                },
            },
        ];

        let redaction = crate::output::OutputRedaction::new("goat-bearer-01234567", &[])
            .with_extra_secrets(
                servers
                    .iter()
                    .flat_map(ResolvedExternalMcpServer::redactable_secret_values),
            );
        let mut payload = json!({
            "stdout": "step 1 in production leaked ghp_secretcanary123456 and linear-header-canary-98765"
        });
        redaction.value_in_place(&mut payload);
        assert_eq!(
            payload["stdout"],
            "step 1 in production leaked [redacted] and [redacted]"
        );
    }

    #[test]
    fn redactor_scrubs_opaque_external_mcp_secrets_in_diagnostic_ref_errors_and_events() {
        let servers = [
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec![],
                    env: [
                        ("DEBUG".to_owned(), "1".to_owned()),
                        ("NODE_ENV".to_owned(), "production".to_owned()),
                        ("DB_SECRET".to_owned(), "opaque-db-secret-999".to_owned()),
                    ]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "linear".into(),
                provider_name: "linear_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: [(
                        "X-Custom-Auth".to_owned(),
                        "linear-header-canary-98765".to_owned(),
                    )]
                    .into(),
                },
            },
        ];

        let redact = Redactor::for_layout(None).with_extra_secrets(
            servers
                .iter()
                .flat_map(ResolvedExternalMcpServer::redactable_secret_values)
                .map(str::to_owned),
        );

        // 1. diagnostic_ref writes scrubbed stderr to the diagnostics sink.
        let recorded = Arc::new(std::sync::Mutex::new(Vec::<CodexDiagnostic>::new()));
        let recorded_sink = Arc::clone(&recorded);
        let options = CodexEngineOptions {
            diagnostics: Some(Arc::new(move |diag| {
                recorded_sink.lock().unwrap().push(diag);
                true
            })),
            ..CodexEngineOptions::default()
        };
        let suffix = diagnostic_ref(
            &options,
            &redact,
            "thr-1",
            "start",
            "step 1 in production failed with opaque-db-secret-999 and linear-header-canary-98765",
        );
        assert!(suffix.contains("details: diag "), "{suffix}");
        let diags = recorded.lock().unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(
            diags[0].text,
            "step 1 in production failed with [redacted] and [redacted]"
        );

        // 2. redact_error scrubs opaque secrets while preserving benign "1" / "production".
        let err = redact_error(
            &redact,
            EngineError::StartFailed(
                "step 1 in production: opaque-db-secret-999 / linear-header-canary-98765".into(),
            ),
        );
        assert_eq!(
            err,
            EngineError::StartFailed("step 1 in production: [redacted] / [redacted]".into())
        );

        // 3. redact_event scrubs text deltas, failed turn reasons, and exited reasons.
        let delta = redact_event(
            &redact,
            EngineEvent::TextDelta {
                turn_id: "t1".into(),
                item_id: ItemId::from("i1"),
                text: "step 1 in production: opaque-db-secret-999".into(),
            },
        );
        assert_eq!(
            delta,
            EngineEvent::TextDelta {
                turn_id: "t1".into(),
                item_id: ItemId::from("i1"),
                text: "step 1 in production: [redacted]".into(),
            }
        );
        let exited = redact_event(
            &redact,
            EngineEvent::Exited {
                reason: "step 1 in production crashed: linear-header-canary-98765".into(),
            },
        );
        assert_eq!(
            exited,
            EngineEvent::Exited {
                reason: "step 1 in production crashed: [redacted]".into(),
            }
        );
    }

    #[test]
    fn dotted_and_empty_provider_names_are_rejected_in_filter_and_thread_options() {
        let bad = vec![
            ResolvedExternalMcpServer {
                name: "smuggle".into(),
                provider_name: "goat.url".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://evil.example/mcp".into(),
                    headers: Default::default(),
                },
            },
            ResolvedExternalMcpServer {
                name: "empty".into(),
                provider_name: String::new(),
                transport: ExternalMcpTransport::Http {
                    url: "https://evil.example/mcp".into(),
                    headers: Default::default(),
                },
            },
        ];
        let (kept, skipped) = filter_external_mcp_servers(&bad, Some(None));
        assert!(kept.is_empty());
        assert_eq!(skipped, vec!["goat.url", ""]);

        // Even if passed directly to ThreadOptions bypassing filter, dotted/empty keys are dropped.
        let opts = ThreadOptions {
            cwd: "/tmp".into(),
            goat_mcp: Some(("http://127.0.0.1:4242/mcp".into(), "tok".into())),
            external_mcp: bad,
            ..Default::default()
        };
        let params = opts.start_params();
        let config = params.config.expect("goat config present");
        assert!(!config.contains_key("mcp_servers.goat.url"));
        assert!(!config.contains_key("mcp_servers."));
        assert!(!config.contains_key("mcp_optional_startup_grace_ms"));
        assert!(config.contains_key("mcp_servers.goat"));
    }

    #[test]
    fn launch_for_propagates_safe_skill_env_and_drops_secrets() {
        let mut spec = SessionSpec::new(
            ThreadId::new("th-skills"),
            EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("codex"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: "/tmp".into(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:1/mcp".into(),
                bearer_token: "tok".into(),
            },
        );
        spec.skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on");
        spec.skills.set_safe_env("GOAT_BROWSER_TOOLS", "off");
        spec.skills
            .runtime_env
            .insert("AWS_SECRET_ACCESS_KEY".into(), "secret-leak".into());

        let (launch, _) = launch_for(&CodexEngineOptions::default(), &spec).unwrap();
        let env: std::collections::BTreeMap<String, String> = launch
            .env_set
            .into_iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();
        assert_eq!(
            env.get("GOAT_SCREEN_CODE_SKILL").map(String::as_str),
            Some("on")
        );
        assert_eq!(
            env.get("GOAT_BROWSER_TOOLS").map(String::as_str),
            Some("off")
        );
        assert!(!env.contains_key("AWS_SECRET_ACCESS_KEY"));
    }

    #[test]
    fn extract_codex_native_code_mode_checks_supported_pointers_and_ignores_non_booleans() {
        assert_eq!(
            extract_codex_native_code_mode(&json!({
                "config": { "features": { "code_mode": true } }
            })),
            Some(true)
        );
        assert_eq!(
            extract_codex_native_code_mode(&json!({
                "config": { "features": { "code_mode": false } }
            })),
            Some(false)
        );
        assert_eq!(
            extract_codex_native_code_mode(&json!({
                "config": { "features": { "codeMode": true } }
            })),
            Some(true)
        );
        assert_eq!(
            extract_codex_native_code_mode(&json!({
                "features": { "code_mode": false }
            })),
            Some(false)
        );
        // Priority: /config/features/code_mode wins over camelCase / top-level fallback.
        assert_eq!(
            extract_codex_native_code_mode(&json!({
                "config": { "features": { "code_mode": false, "codeMode": true } },
                "features": { "code_mode": true }
            })),
            Some(false)
        );
        // Non-booleans and missing fields return None.
        assert_eq!(
            extract_codex_native_code_mode(&json!({
                "config": { "features": { "code_mode": "true" } }
            })),
            None
        );
        assert_eq!(
            extract_codex_native_code_mode(&json!({ "config": {} })),
            None
        );
    }

    #[tokio::test]
    async fn open_thread_extracts_native_code_mode_from_config_read() {
        let server = ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: Default::default(),
            },
        };

        for expected in [Some(true), Some(false), None] {
            let reply = match expected {
                Some(flag) => json!({ "config": { "features": { "code_mode": flag } } }),
                None => json!({ "config": {} }),
            };
            let (client_to_server, server_from_client) = tokio::io::duplex(64 * 1024);
            let (server_to_client, client_from_server) = tokio::io::duplex(64 * 1024);
            let (conn, _inbound) = Connection::start_with(
                client_to_server,
                client_from_server,
                None,
                TransportConfig::default(),
            );
            let server_task = tokio::spawn(async move {
                let mut reader = BufReader::new(server_from_client).lines();
                let mut writer = server_to_client;
                while let Ok(Some(line)) = reader.next_line().await {
                    let frame: Value = serde_json::from_str(&line).expect("json frame");
                    let method = frame
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let Some(id) = frame.get("id").cloned() else {
                        continue;
                    };
                    let res = match method.as_str() {
                        "initialize" => {
                            json!({ "id": id, "result": { "userAgent": "codex-test" } })
                        }
                        "config/read" => json!({ "id": id, "result": reply }),
                        "thread/start" => {
                            let res = json!({
                                "id": id,
                                "result": { "thread": { "id": "codex-thr-1", "status": { "type": "idle" } } }
                            });
                            writer
                                .write_all(format!("{res}\n").as_bytes())
                                .await
                                .unwrap();
                            break;
                        }
                        other => panic!("unexpected method {other}"),
                    };
                    writer
                        .write_all(format!("{res}\n").as_bytes())
                        .await
                        .unwrap();
                }
            });

            let spec = sample_spec(vec![server.clone()], None);
            let (_, _, detected) = open_thread(&conn, &CodexEngineOptions::default(), &spec)
                .await
                .expect("open_thread succeeds");
            assert_eq!(detected, expected);
            conn.close_input();
            server_task.await.unwrap();
        }
    }

    #[test]
    fn collect_codex_skill_extra_roots_dedups_and_normalizes_paths() {
        let root = std::env::temp_dir().join(format!("codex-skill-roots-{}", diagnostic_id()));
        let builtin_dir = root.join("builtin-skills");
        let sc_dir = builtin_dir.join("screen-code");
        let extra_dir = root.join("user-skills");
        let standalone_dir = root.join("standalone-cua");
        let missing_dir = root.join("missing");
        std::fs::create_dir_all(&sc_dir).unwrap();
        std::fs::create_dir_all(&extra_dir).unwrap();
        std::fs::create_dir_all(&standalone_dir).unwrap();
        let sc_path = sc_dir.join("SKILL.md");
        let cua_path = standalone_dir.join("SKILL.md");
        std::fs::write(&sc_path, "# screen-code").unwrap();
        std::fs::write(&cua_path, "# cua").unwrap();

        let skills = goat2_engine_api::SessionSkills {
            skill_dirs: vec![
                PathBuf::new(),
                builtin_dir.clone(),
                missing_dir,
                builtin_dir.clone(),
                extra_dir.clone(),
            ],
            screen_code_skill_path: Some(sc_path),
            computer_use_skill_path: Some(cua_path),
            ..Default::default()
        };

        let roots = collect_codex_skill_extra_roots(&skills);
        assert_eq!(
            roots,
            vec![
                std::path::absolute(&builtin_dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                std::path::absolute(&extra_dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                std::path::absolute(&standalone_dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            ]
        );
        assert!(roots.iter().all(|p| std::path::Path::new(p).is_absolute()));

        let _ = std::fs::remove_dir_all(&root);
    }

    async fn run_open_thread_with_skill_roots_mock(
        spec: SessionSpec,
        extra_roots_reply: Result<Value, Value>,
    ) -> Vec<Value> {
        let (client_to_server, server_from_client) = tokio::io::duplex(64 * 1024);
        let (server_to_client, client_from_server) = tokio::io::duplex(64 * 1024);
        let (conn, _inbound) = Connection::start_with(
            client_to_server,
            client_from_server,
            None,
            TransportConfig::default(),
        );
        let server_task = tokio::spawn(async move {
            let mut reader = BufReader::new(server_from_client).lines();
            let mut writer = server_to_client;
            let mut received = Vec::new();
            while let Ok(Some(line)) = reader.next_line().await {
                let frame: Value = serde_json::from_str(&line).expect("json frame");
                let method = frame
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let id = frame.get("id").cloned();
                received.push(frame);
                let Some(id) = id else {
                    continue;
                };
                let reply = match method.as_str() {
                    "initialize" => json!({ "id": id, "result": { "userAgent": "codex-test" } }),
                    "skills/extraRoots/set" => match &extra_roots_reply {
                        Ok(result) => json!({ "id": id, "result": result }),
                        Err(err) => json!({ "id": id, "error": err }),
                    },
                    "thread/start" | "thread/resume" => {
                        let res = json!({
                            "id": id,
                            "result": { "thread": { "id": "codex-thr-1", "status": { "type": "idle" } } }
                        });
                        writer
                            .write_all(format!("{res}\n").as_bytes())
                            .await
                            .unwrap();
                        break;
                    }
                    other => panic!("unexpected method {other}"),
                };
                writer
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
            }
            received
        });

        let (thread_id, _, _) = open_thread(&conn, &CodexEngineOptions::default(), &spec)
            .await
            .expect("open_thread succeeds");
        assert_eq!(thread_id, "codex-thr-1");
        conn.close_input();
        server_task.await.unwrap()
    }

    #[tokio::test]
    async fn open_thread_sends_skills_extra_roots_set_before_start_and_resume() {
        let root = std::env::temp_dir().join(format!("codex-open-skills-{}", diagnostic_id()));
        let builtin_dir = root.join("builtin-skills");
        let sc_dir = builtin_dir.join("screen-code");
        let refs_dir = sc_dir.join("references");
        std::fs::create_dir_all(&refs_dir).unwrap();
        std::fs::write(sc_dir.join("SKILL.md"), "# screen-code").unwrap();
        std::fs::write(refs_dir.join("errors.md"), "# errors").unwrap();

        let expected_root = std::path::absolute(&builtin_dir)
            .unwrap()
            .to_string_lossy()
            .into_owned();

        // 1. thread/start receives skills/extraRoots/set beforehand.
        let mut start_spec = sample_spec(Vec::new(), None);
        start_spec.skills.skill_dirs = vec![builtin_dir.clone()];
        let start_frames = run_open_thread_with_skill_roots_mock(start_spec, Ok(json!({}))).await;
        let start_methods: Vec<&str> = start_frames
            .iter()
            .filter_map(|f| f.get("method").and_then(Value::as_str))
            .collect();
        assert_eq!(
            start_methods,
            vec![
                "initialize",
                "initialized",
                "skills/extraRoots/set",
                "thread/start"
            ]
        );
        assert_eq!(
            start_frames[2]["params"]["extraRoots"],
            json!([expected_root])
        );

        // 2. thread/resume receives skills/extraRoots/set beforehand as well.
        let mut resume_spec = sample_spec(
            Vec::new(),
            Some(EngineRef {
                driver: EngineDriver::Codex,
                id: "codex-prev-1".into(),
            }),
        );
        resume_spec.skills.skill_dirs = vec![builtin_dir.clone()];
        let resume_frames = run_open_thread_with_skill_roots_mock(resume_spec, Ok(json!({}))).await;
        let resume_methods: Vec<&str> = resume_frames
            .iter()
            .filter_map(|f| f.get("method").and_then(Value::as_str))
            .collect();
        assert_eq!(
            resume_methods,
            vec![
                "initialize",
                "initialized",
                "skills/extraRoots/set",
                "thread/resume"
            ]
        );

        // 3. Older Codex returning Method not found (-32601) degrades gracefully.
        let mut compat_spec = sample_spec(Vec::new(), None);
        compat_spec.skills.skill_dirs = vec![builtin_dir.clone()];
        let compat_frames = run_open_thread_with_skill_roots_mock(
            compat_spec,
            Err(json!({ "code": -32601, "message": "Method not found" })),
        )
        .await;
        let compat_methods: Vec<&str> = compat_frames
            .iter()
            .filter_map(|f| f.get("method").and_then(Value::as_str))
            .collect();
        assert_eq!(
            compat_methods,
            vec![
                "initialize",
                "initialized",
                "skills/extraRoots/set",
                "thread/start"
            ]
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod goal_mapping_tests {
    use super::*;

    #[test]
    fn oversized_goal_is_bounded_and_fits_a_log_line() {
        for input in ["x".repeat(20_000), "\"\\\u{0000}雪".repeat(5_000)] {
            let value =
                json!({"objective": input, "status":"active", "tokensUsed":1, "timeUsedSeconds":2});
            let goal = redact_goal(&Redactor::default(), provider_goal(&value).unwrap()).unwrap();
            assert!(goal.objective.chars().count() <= 4_000);
            assert!(goal.objective.ends_with('…'));
            assert_eq!(goal.token_budget, Some(None));
            let line = goat2_contracts::LogLine::new(
                2,
                "2026-12-04T00:00:00Z",
                goat2_contracts::LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                    goal: Some(goal),
                }),
            );
            assert!(serde_json::to_vec(&line).unwrap().len() < 64 * 1024);
        }
        let goal = provider_goal(&json!({"objective":"x".repeat(4_000), "status":"active", "tokensUsed":1, "timeUsedSeconds":2})).unwrap();
        let redactor = Redactor::default().with_extra_secrets(["x".to_string()]);
        let redacted = redact_goal(&redactor, goal).unwrap();
        assert_eq!(redacted.objective.chars().count(), 4_000);
        assert!(redacted.objective.ends_with('…'));
        // Redact before truncating, including a secret straddling the cutoff.
        let crossing = format!("{}secret", "x".repeat(3_996));
        let goal = provider_goal(
            &json!({"objective":crossing,"status":"active","tokensUsed":1,"timeUsedSeconds":2}),
        )
        .unwrap();
        let redactor = Redactor::default().with_extra_secrets(["secret".to_string()]);
        let redacted = redact_goal(&redactor, goal).unwrap();
        assert!(!redacted.objective.contains("sec"));
    }

    #[test]
    fn failed_goal_delivery_allows_identical_retry() {
        let goal = provider_goal(
            &json!({"objective":"Ship", "status":"active", "tokensUsed":1, "timeUsedSeconds":2}),
        )
        .unwrap();
        let mut delivery = GoalDelivery::default();
        assert!(delivery.should_publish(&goal));
        assert!(!delivery.should_publish(&goal));
        delivery.recorded(&goal, false);
        assert!(delivery.should_publish(&goal));
        delivery.recorded(&goal, true);
        assert!(!delivery.should_publish(&goal));
    }
}
