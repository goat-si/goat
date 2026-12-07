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
        | EngineEvent::ProviderCatalog { .. }
        | EngineEvent::GoalUpdated { .. }
        | EngineEvent::AuthRequired { .. }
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
        | EngineEvent::TokenUsage { turn_id, .. }
        | EngineEvent::SubagentUpdate { turn_id, .. } => {
            if let Some(turn) = turn_id {
                fix(turn);
            }
        }
        EngineEvent::TurnStarted { turn, .. } => fix(&mut turn.id),
        EngineEvent::ProviderUsage { .. }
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
    launch: Launch,
    redact: Redactor,
    rejected: Arc<crate::auth::Rejections>,
) -> Result<EngineHandle, EngineError> {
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
    let actor = Actor {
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
        native_code_mode_reported: native_code_mode,
        start_hold: None,
        exited: false,
    };
    let mut actor = actor;
    actor.arm_idle();
    read_usage(
        actor.conn.clone(),
        actor.internal.clone(),
        actor.usage.generation(),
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

    async fn shutdown(&self) {
        let (reply, done) = oneshot::channel();
        if self.commands.send(Command::Shutdown { reply }).is_ok() {
            let _ = done.await;
        }
    }
}

/// The account's limits once, as the session opens (src/usage.rs), so the composer ring has a
/// value before the first turn. The request is written before this returns, so it comes before
/// anything the actor sends (a fixed place in the session's frames); its answer arrives as
/// [Internal::UsageRead], off the start path.
async fn read_usage(conn: Connection, internal: mpsc::UnboundedSender<Internal>, generation: u64) {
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
    // One poll runs the call up to its wait for the answer: the request is written by then.
    std::future::poll_fn(|cx| {
        let _ = read.as_mut().poll(cx);
        std::task::Poll::Ready(())
    })
    .await;
    tokio::spawn(read);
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

impl Actor {
    async fn run(mut self) {
        // Everything Codex sent before its thread/start or thread/resume answer is already
        // queued; handle it before any host command, so a status notification older than that
        // answer is never taken for a newer one.
        while let Ok(inbound) = self.inbound.try_recv() {
            self.on_inbound_event(Some(inbound)).await;
            if self.exited {
                break;
            }
        }
        loop {
            if self.exited {
                // Answer whatever is still asked, then stop.
                // Closed first: a send after this fails at the session (Declined, nothing sent)
                // instead of landing in a queue that is dropped unanswered (Unknown).
                self.commands.close();
                // recv (not try_recv): after close it still waits for a send that has counted
                // its message but not yet published it, and returns None only when none is left.
                while let Some(command) = self.commands.recv().await {
                    self.refuse_after_exit(command);
                }
                break;
            }
            let deadline = self.next_deadline();
            tokio::select! {
                command = self.commands.recv() => match command {
                    Some(command) => self.on_command(command).await,
                    None => self.exit("the GOAT session was dropped", true).await,
                },
                inbound = self.inbound.recv() => self.on_inbound_event(inbound).await,
                Some(internal) = self.internal_rx.recv() => self.on_internal(internal).await,
                _ = tokio::time::sleep_until(deadline) => self.on_timer().await,
            }
            // A quiet session starts its idle clock (it is reset only by a host command).
            if self.idle_deadline.is_none() {
                self.arm_idle();
            }
        }
    }

    /// Codex closed its output: end the group and read stderr to its end first, so the
    /// diagnostic the reason names has Codex's last lines (owner decision: the reason itself is
    /// fixed text).
    async fn exit_after_close(&mut self) {
        let mut reason = "Codex exited unexpectedly (status unknown)".to_string();
        if let Some(mut child) = self.child.take() {
            self.conn.close_input();
            let summary = child.terminate_group().await;
            let details = diagnostic_ref(
                &self.options,
                &self.redact,
                self.spec_thread.as_str(),
                "exit",
                &child.stderr_tail(),
            );
            reason = format!(
                "Codex exited unexpectedly ({}){details}",
                status_text(&summary)
            );
        }
        self.exit(&reason, false).await;
    }

    async fn on_inbound_event(&mut self, inbound: Option<Inbound>) {
        match inbound {
            Some(Inbound::Retired { method }) => {
                self.exit(
                    &format!("Codex stopped answering ({method} past its deadline)"),
                    false,
                )
                .await;
            }
            Some(Inbound::Closed) | None => self.exit_after_close().await,
            Some(inbound) => self.on_inbound(inbound).await,
        }
    }

    fn next_deadline(&self) -> Instant {
        let mut deadline = far_future();
        let mut take = |at: Option<Instant>| {
            if let Some(at) = at {
                deadline = deadline.min(at);
            }
        };
        take(self.stop_deadline);
        for at in self.late_stops.values() {
            take(Some(*at));
        }
        take(self.idle_deadline);
        if let Some(Dispatch {
            phase: DispatchPhase::CompactWaiting { deadline: at, .. },
            ..
        }) = &self.dispatch
        {
            take(Some(*at));
        }
        if let Some(Dispatch {
            phase:
                DispatchPhase::Guarding {
                    quiet_wait: Some((_, at)),
                    ..
                },
            ..
        }) = &self.dispatch
        {
            take(Some(*at));
        }
        for steer in self.steers.values() {
            take(steer.start_deadline);
        }
        if let Some((_, until)) = self.owned.as_ref().and_then(|o| o.hold.as_ref()) {
            take(Some(*until));
        }
        if let Some(Dispatch {
            phase: DispatchPhase::Guarding {
                recheck: Some(at), ..
            },
            ..
        }) = &self.dispatch
        {
            take(Some(*at));
        }
        deadline
    }

    /// Every event reaching the host has the instance's private home replaced (never shown or
    /// logged): reasons and Codex's text, request summaries and the waiting and completed
    /// items with their commands, file paths and prompts.
    fn emit(&self, mut event: EngineEvent) {
        if let EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. } =
            &mut event
        {
            crate::output::scrub_tool_call(item, &self.output_redaction);
        }
        // TurnStarted comes before anything of the turn GOAT started (engine API promise).
        if let Some(turn) = turn_scoped(&event)
            && self.owned.as_ref().is_some_and(|o| o.turn_id == turn)
        {
            self.announce();
        }
        // A goal continuation turn of a run reaches the host under the run's turn id.
        if !self.turn_aliases.is_empty() {
            retarget_turn(&mut event, &|turn| self.host_turn_of(turn));
        }
        let _ = self.events.send(redact_event(&self.redact, event));
    }

    /// TurnStarted for the turn GOAT started, once: when Codex reports it running (its
    /// turn/start answer says inProgress, or turn/started arrives for it), or before its first
    /// item, request or delta. Never for a turn GOAT did not start (v1 CodexAdapterV2.ts:4012-4030
    /// resolves only its own turn context's start on turn/started).
    fn announce(&self) {
        if let Some(owned) = &self.owned
            && !owned.announced.get()
            // A turn GOAT is stopping (also one stopped before Codex answered its start) is
            // never announced: the host must not bind calls to a stopped run.
            && !owned.interrupting
            && let Some(run_id) = &owned.run_id
        {
            owned.announced.set(true);
            let _ = self.events.send(EngineEvent::TurnStarted {
                run_id: run_id.clone(),
                turn: EngineTurnRef {
                    driver: EngineDriver::Codex,
                    id: owned.host_turn.clone(),
                },
            });
        }
    }

    fn arm_idle(&mut self) {
        self.idle_deadline = match self.options.idle_timeout {
            Some(idle) if self.is_quiet() => Some(Instant::now() + idle),
            _ => None,
        };
    }

    /// Nothing runs or waits. A native turn GOAT does not own keeps the process too: stopping
    /// it would kill that turn (v1 treats a working thread as busy, CodexTurnStartGuard.ts:78-105),
    /// and so does a native subagent still working (v1 keeps background subagents alive).
    fn is_quiet(&self) -> bool {
        self.owned.is_none()
            && self.dispatch.is_none()
            && self.pending.is_empty()
            && self.steers.is_empty()
            && self.direct_goals.is_empty()
            && !self.thread_active
            && self.native_running.is_none()
            && !self.subagents.any_active()
    }

    // ---- commands ----

    async fn on_command(&mut self, command: Command) {
        self.idle_deadline = None;
        match command {
            Command::StartTurn {
                inputs,
                settings,
                gate,
                reply,
            } => self.start_turn(inputs, settings, gate, reply).await,
            Command::Steer {
                turn_id,
                inputs,
                reply,
            } => self.steer(turn_id, inputs, reply),
            Command::Interrupt { turn_id, reply } => {
                let _ = reply.send(self.interrupt(&turn_id));
            }
            Command::StopHeldTurn {
                native_turn_id,
                reply,
            } => {
                let _ = reply.send(self.stop_held_turn(&native_turn_id));
            }
            Command::GoalControl {
                action,
                run_id,
                reply,
            } => self.direct_goal_control(action, run_id, reply),
            Command::Answer { key, answer, reply } => {
                let _ = reply.send(self.answer(&key, answer));
            }
            Command::ReadSubagentDetail { item_id, reply } => {
                let detail = self.subagents.detail_for_item(&item_id, &|text| {
                    self.output_redaction.scrub_output_text(text)
                });
                let _ = reply.send(detail);
            }
            Command::Shutdown { reply } => {
                self.exit("shut down by GOAT", true).await;
                let _ = reply.send(());
            }
        }
        self.arm_idle();
    }

    fn refuse_after_exit(&self, command: Command) {
        let reason = "the Codex process has ended".to_string();
        match command {
            Command::StartTurn { reply, .. } => {
                let _ = reply.send(TurnStartResult::Declined { reason });
            }
            Command::Steer { reply, .. } => {
                let _ = reply.send(SteerResult::Declined { reason });
            }
            Command::Interrupt { reply, .. } => {
                let _ = reply.send(Ok(()));
            }
            Command::StopHeldTurn { reply, .. } => {
                let _ = reply.send(Ok(goat2_contracts::StopHeldTurnOutcome::None));
            }
            Command::GoalControl { reply, .. } => {
                let _ = reply.send(Err(EngineError::Transport(reason)));
            }
            Command::Answer { reply, .. } => {
                let _ = reply.send(Err(EngineError::Transport(reason)));
            }
            Command::ReadSubagentDetail { reply, .. } => {
                let _ = reply.send(None);
            }
            Command::Shutdown { reply } => {
                let _ = reply.send(());
            }
        }
    }

    async fn start_turn(
        &mut self,
        inputs: Vec<EngineInput>,
        settings: TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
        reply: oneshot::Sender<TurnStartResult>,
    ) {
        self.subagents
            .set_default_model(&settings.model_selection.model);
        if self.owned.is_some() || self.dispatch.is_some() {
            let _ = reply.send(TurnStartResult::Declined {
                reason: "a turn is already running in this thread".into(),
            });
            return;
        }
        let goal_control = if inputs.len() == 1 && inputs[0].attachments.is_empty() {
            match goat2_engine_api::codex_goal_command(&inputs[0].text) {
                Some(goat2_engine_api::CodexGoalCommand::Show) => Some(GoalControl::Show),
                Some(goat2_engine_api::CodexGoalCommand::Pause) => Some(GoalControl::Pause),
                Some(goat2_engine_api::CodexGoalCommand::Clear) => Some(GoalControl::Clear),
                Some(goat2_engine_api::CodexGoalCommand::Resume) => Some(GoalControl::Resume),
                Some(goat2_engine_api::CodexGoalCommand::Set(objective)) => {
                    let length = objective.chars().count();
                    if length > 4000 {
                        let _ = reply.send(TurnStartResult::Declined { reason: format!("The goal objective is {length} characters; Codex supports at most 4000. Shorten it and send /goal again. The current goal was not changed.") });
                        return;
                    }
                    Some(GoalControl::SetPaused)
                }
                _ => None,
            }
        } else {
            None
        };
        if goal_control.is_some() {
            self.goal_revision = self.goal_revision.wrapping_add(1);
        }
        if goal_control.is_some_and(|command| !matches!(command, GoalControl::Show))
            && (self.goal_activating || self.goal_pausing > 0)
        {
            let _ = reply.send(TurnStartResult::Declined {
                reason: "The previous goal is still settling; send /goal again when it finishes."
                    .into(),
            });
            return;
        }
        let mut codex_inputs = inputs.clone();
        if matches!(goal_control, Some(GoalControl::SetPaused)) {
            let Some(goat2_engine_api::CodexGoalCommand::Set(objective)) =
                goat2_engine_api::codex_goal_command(&inputs[0].text)
            else {
                unreachable!()
            };
            codex_inputs[0].text = format!(
                "This thread's goal is already set. Do not call create_goal. Start working on it now: {objective}"
            );
        }
        let input = match attachments::codex_input(
            &self.spec_thread,
            &codex_inputs,
            self.options.attachment_resolver.as_ref(),
        ) {
            Ok(input) => input,
            Err(reason) => {
                let _ = reply.send(TurnStartResult::Declined { reason });
                return;
            }
        };
        let input = if matches!(goal_control, Some(GoalControl::Resume)) {
            Vec::new()
        } else {
            input
        };
        // v1 endSessionApprovalsOnModeChange (CodexAdapterV2.ts:1150-1158): a mode change ends
        // every session allowance, so A -> B -> A does not bring A's allowances back.
        if settings.runtime_mode != self.runtime_mode {
            self.allowance = SessionAllowance::default();
            self.subagent_allowances.clear();
            self.allowance_epoch += 1;
        }
        self.runtime_mode = settings.runtime_mode.clone();
        self.next_attempt += 1;
        if inputs.len() != 1
            && inputs.iter().any(|input| {
                matches!(
                    input.kind,
                    goat2_engine_api::EngineInputKind::Compact { .. }
                )
            })
        {
            let _ = reply.send(TurnStartResult::Declined {
                reason: "Context compaction must run as a separate turn.".into(),
            });
            return;
        }
        let compact_args = match inputs.as_slice() {
            [input] => match &input.kind {
                goat2_engine_api::EngineInputKind::Compact { instructions } => {
                    Some(instructions.as_str())
                }
                goat2_engine_api::EngineInputKind::Prompt => None,
            },
            _ => None,
        };
        if compact_args.is_some_and(|args| !args.is_empty()) {
            let _ = reply.send(TurnStartResult::Declined {
                reason: "Codex compaction does not support additional instructions.".into(),
            });
            return;
        }
        let compact = compact_args.is_some();
        self.dispatch = Some(Dispatch {
            attempt: self.next_attempt,
            inputs,
            compact,
            goal_mutated: false,
            activate_goal: matches!(
                goal_control,
                Some(GoalControl::SetPaused | GoalControl::Resume)
            ),
            input,
            settings,
            reply: Some(reply),
            gate,
            phase: if let Some(command) = goal_control {
                DispatchPhase::GoalRead { command }
            } else {
                DispatchPhase::Guarding {
                    listed: false,
                    quiet_wait: None,
                    refused_steer: None,
                    recheck: None,
                    failed_reads: 0,
                }
            },
        });
        if goal_control.is_some() {
            self.spawn_goal_control(false);
            return;
        }
        self.advance_dispatch().await;
    }

    fn spawn_goal_control(&mut self, mutation: bool) {
        let Some(dispatch) = &mut self.dispatch else {
            return;
        };
        if mutation {
            dispatch.goal_mutated = true;
        }
        let command = match dispatch.phase {
            DispatchPhase::GoalRead { command } | DispatchPhase::GoalMutation { command } => {
                command
            }
            _ => return,
        };
        let attempt = dispatch.attempt;
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let objective = dispatch.inputs.first().and_then(|input| {
            match goat2_engine_api::codex_goal_command(&input.text) {
                Some(goat2_engine_api::CodexGoalCommand::Set(text)) => Some(text.to_owned()),
                _ => None,
            }
        });
        tokio::spawn(async move {
            // P0-01.8: ungated on purpose. GOAT's context (frozen <goat_memory>) goes out only as turn/start additionalContext, under the send gate;
            // goal get/set/clear carry only the goal's status and the person's objective.
            let (method, params) = if !mutation {
                ("thread/goal/get", json!({"threadId": thread}))
            } else {
                match command {
                    GoalControl::Clear => ("thread/goal/clear", json!({"threadId": thread})),
                    GoalControl::Pause => (
                        "thread/goal/set",
                        json!({"threadId": thread, "status": "paused"}),
                    ),
                    GoalControl::SetClear => ("thread/goal/clear", json!({"threadId": thread})),
                    GoalControl::SetPaused => (
                        "thread/goal/set",
                        json!({"threadId": thread, "objective": objective, "status": "paused"}),
                    ),
                    GoalControl::Resume => return,
                    GoalControl::Show => return,
                }
            };
            let result = conn.request_value(method, &params).await;
            let _ = internal.send(Internal::GoalControlAnswer {
                attempt,
                mutation,
                result,
            });
        });
    }

    fn complete_goal_control(&mut self, text: String) {
        let Some(dispatch) = self.dispatch.as_ref() else {
            return;
        };
        let settings = dispatch.settings.clone();
        let input_id = &dispatch
            .inputs
            .first()
            .expect("goal command input")
            .input_id;
        let turn = format!("goal:{input_id}");
        if let Some(run_id) = settings.run_id.clone() {
            self.emit(EngineEvent::TurnStarted {
                run_id,
                turn: EngineTurnRef {
                    driver: EngineDriver::Codex,
                    id: turn.clone(),
                },
            });
        }
        let now = goat2_engine_api::now_rfc3339();
        let item_id = format!("goal-message:{input_id}");
        self.emit(EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            locator: None,
            item: Box::new(TurnItem {
                id: ItemId::new(&item_id),
                thread_id: self.spec_thread.clone(),
                run_id: settings.run_id,
                provider_thread_id: Some(self.codex_thread.clone()),
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 0,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(now.clone()),
                completed_at: Some(now.clone()),
                updated_at: now,
                body: TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id: goat2_contracts::MessageId::new(&item_id),
                    text,
                    attachments: None,
                    streaming: false,
                },
            }),
        });
        self.emit(EngineEvent::TurnFinished {
            turn_id: turn.clone(),
            outcome: TurnOutcome::Done,
        });
        self.finish_dispatch(TurnStartResult::Accepted { turn_id: turn });
    }

    /// v1 CodexAdapterV2.ts:6716-6741 releases the hold when activation fails; make the failure
    /// visible in the run as well.
    fn goal_activation_failure_notice(&self) {
        let Some(owned) = &self.owned else { return };
        if owned.interrupting {
            return;
        }
        let turn = owned.host_turn.clone();
        let item_id = format!("{turn}-goal-activation-failed");
        let now = goat2_engine_api::now_rfc3339();
        self.emit(EngineEvent::ItemCompleted {
            turn_id: turn,
            locator: None,
            item: Box::new(TurnItem {
                id: ItemId::new(&item_id),
                thread_id: self.spec_thread.clone(),
                run_id: owned.run_id.clone(),
                provider_thread_id: Some(self.codex_thread.clone()),
                provider_turn_id: Some(owned.turn_id.clone()),
                native_item_ref: None,
                parent_item_id: None,
                ordinal: owned.ordinal,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(now.clone()),
                completed_at: Some(now.clone()),
                updated_at: now,
                body: TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id: goat2_contracts::MessageId::new(&item_id),
                    text:
                        "Could not activate the goal. Its status may need checking before resuming."
                            .into(),
                    attachments: None,
                    streaming: false,
                },
            }),
        });
    }

    fn emit_start_hold(&mut self, hold: Option<goat2_contracts::RunStartHold>) {
        if self.start_hold == hold {
            return;
        }
        let Some(run_id) = hold
            .as_ref()
            .map(|h| h.run_id.clone())
            .or_else(|| self.start_hold.as_ref().map(|h| h.run_id.clone()))
            .or_else(|| {
                self.dispatch
                    .as_ref()
                    .and_then(|d| d.settings.run_id.clone())
            })
        else {
            self.start_hold = hold;
            return;
        };
        self.start_hold = hold.clone();
        self.emit(EngineEvent::StartHoldChanged { run_id, hold });
    }

    fn clear_start_hold(&mut self) {
        self.emit_start_hold(None);
    }

    /// v1 CodexTurnStartGuard.ts:77-105 classify + 113-172 dispatch, for a start (not a steer).
    async fn advance_dispatch(&mut self) {
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        let run_id = dispatch.settings.run_id.clone();
        let compact = dispatch.compact;
        let DispatchPhase::Guarding {
            listed,
            quiet_wait,
            refused_steer,
            recheck,
            ..
        } = &mut dispatch.phase
        else {
            return;
        };
        let busy_turn = self.native_running.clone();
        if !self.thread_active && busy_turn.is_none() && !self.resume_busy {
            self.clear_start_hold();
            if compact {
                self.send_compact_start();
            } else {
                self.send_turn_start();
            }
            return;
        }
        match busy_turn {
            Some(turn) if self.stopped_turns.contains(&turn) => {
                if let Some((_, at)) = quiet_wait {
                    if Instant::now() >= *at {
                        self.finish_dispatch(TurnStartResult::Declined {
                            reason: "A turn GOAT already stopped is still running in Codex and did not stop within 10 seconds, so this message was not sent. Stop the thread and send it again.".into(),
                        });
                    } else if let Some(run_id) = run_id {
                        self.emit_start_hold(Some(goat2_contracts::RunStartHold {
                            run_id,
                            reason: goat2_contracts::RunStartHoldReason::RestartSurvivor,
                            native_turn_id: Some(turn),
                        }));
                    }
                    return;
                }
                *quiet_wait = Some((turn.clone(), Instant::now() + self.options.stop_grace));
                self.spawn_interrupt(&turn);
                if let Some(run_id) = run_id {
                    self.emit_start_hold(Some(goat2_contracts::RunStartHold {
                        run_id,
                        reason: goat2_contracts::RunStartHoldReason::RestartSurvivor,
                        native_turn_id: Some(turn),
                    }));
                }
            }
            // Codex refused this start as a steer into that turn: wait for it to end (owner
            // 2026-12-04: the input waits instead of failing the run). A GOAT stop interrupts it.
            Some(turn) if refused_steer.as_deref() == Some(turn.as_str()) => {
                recheck.get_or_insert_with(|| Instant::now() + self.options.foreign_turn_recheck);
                if let Some(run_id) = run_id {
                    self.emit_start_hold(Some(goat2_contracts::RunStartHold {
                        run_id,
                        reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
                        native_turn_id: Some(turn),
                    }));
                }
            }
            // A compaction cannot go into a running turn: it waits for the turn to end.
            Some(turn) if compact => {
                *refused_steer = Some(turn.clone());
                recheck.get_or_insert_with(|| Instant::now() + self.options.foreign_turn_recheck);
                if let Some(run_id) = run_id {
                    self.emit_start_hold(Some(goat2_contracts::RunStartHold {
                        run_id,
                        reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
                        native_turn_id: Some(turn),
                    }));
                }
            }
            Some(_) if dispatch.activate_goal => {
                self.finish_dispatch(TurnStartResult::RefusedUnowned {
                    reason: "Codex is still running a turn; send /goal again when it ends.".into(),
                });
            }
            // v1 CodexTurnStartGuard.ts:139-213: an ordinary start onto a turn GOAT never owned is
            // sent into it as a steer, and the run adopts that turn.
            Some(turn) => {
                self.clear_start_hold();
                self.send_adopting_steer(turn);
            }
            None if !*listed => {
                *listed = true;
                self.spawn_turns_list();
            }
            None => {
                self.finish_dispatch(TurnStartResult::RefusedUnowned {
                    reason: "Codex is running a turn on this conversation that GOAT did not start, so this could not start. Try again when that turn ends.".into(),
                });
            }
        }
    }

    fn finish_dispatch(&mut self, result: TurnStartResult) {
        self.clear_start_hold();
        let result = if self.dispatch.as_ref().is_some_and(|d| d.goal_mutated) {
            match result {
                TurnStartResult::Declined { reason }
                | TurnStartResult::RefusedUnowned { reason } => TurnStartResult::Unknown {
                    reason: format!("{reason} (the goal may already have changed)"),
                },
                other => other,
            }
        } else {
            result
        };
        // A start that ran nothing (refused or declined) leaves no turn for a pending stop.
        if std::mem::take(&mut self.interrupt_pending)
            && self.owned.is_none()
            && matches!(
                result,
                TurnStartResult::Declined { .. } | TurnStartResult::RefusedUnowned { .. }
            )
        {
            self.stop_deadline = None;
        }
        if let Some(mut dispatch) = self.dispatch.take()
            && let Some(reply) = dispatch.reply.take()
        {
            let adopted = match &result {
                TurnStartResult::Accepted { turn_id } => Some(turn_id.clone()),
                _ => None,
            };
            let _ = reply.send(result);
            self.stop_deferred_late_turns(adopted.as_deref());
        } else {
            self.stop_deferred_late_turns(None);
        }
        if !self.goal_activating {
            self.flush_goal();
        }
        self.interrupt_pending = false;
    }

    /// v1 listedRunningTurn (CodexTurnStartGuard.ts:58-73): newest turns, 5 s bound.
    fn spawn_turns_list(&self) {
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let limit = self.options.guard_list_timeout;
        let status_gen = self.status_gen;
        tokio::spawn(async move {
            let params = ThreadTurnsListParams::recent(&thread);
            let call = conn.request_value(methods::THREAD_TURNS_LIST, &params);
            let result =
                tokio::time::timeout(limit, call)
                    .await
                    .unwrap_or(Err(CallError::Deadline {
                        method: methods::THREAD_TURNS_LIST.into(),
                    }));
            let _ = internal.send(Internal::TurnsListed { status_gen, result });
        });
    }

    /// thread/read, bounded like the guard's list, for a start that waits behind a refused steer.
    fn spawn_status_read(&self) {
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let limit = self.options.guard_list_timeout;
        let status_gen = self.status_gen;
        tokio::spawn(async move {
            let params = json!({ "threadId": thread, "includeTurns": false });
            let call = conn.request_value(methods::THREAD_READ, &params);
            let quiet = tokio::time::timeout(limit, call)
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|v| {
                    v.pointer("/thread/status/type")
                        .and_then(Value::as_str)
                        .map(|t| matches!(t, "idle" | "notLoaded" | "systemError"))
                });
            let _ = internal.send(Internal::StatusRead { status_gen, quiet });
        });
    }

    /// The thread is free: read the reasoning-summary setting for this start, then send it
    /// (v1 reads it once the start is admitted, CodexAdapterV2.ts:6597-6606; a failed read
    /// leaves the setting unset).
    fn send_turn_start(&mut self) {
        self.clear_start_hold();
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        dispatch.phase = DispatchPhase::Configuring;
        let attempt = dispatch.attempt;
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let cwd = self.cwd.clone();
        tokio::spawn(async move {
            let reply = conn
                .request_value(
                    methods::CONFIG_READ,
                    &json!({ "cwd": cwd, "includeLayers": false }),
                )
                .await
                .ok();
            let summary = reply.as_ref().and_then(|v| {
                v.pointer("/config/model_reasoning_summary")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
            let native_code_mode = reply.as_ref().and_then(extract_codex_native_code_mode);
            let _ = internal.send(Internal::ConfigRead {
                attempt,
                summary,
                native_code_mode,
            });
        });
    }

    fn send_compact_start(&mut self) {
        self.clear_start_hold();
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        dispatch.phase = DispatchPhase::Sending;
        let attempt = dispatch.attempt;
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let rejected = Arc::clone(&self.rejected);
        tokio::spawn(async move {
            let ticket = rejected.ticket();
            // P0-01.8: ungated on purpose. GOAT's context (frozen <goat_memory>) goes out only as turn/start additionalContext, under the send gate;
            // compaction carries only the thread id.
            let result = conn
                .request_value("thread/compact/start", &json!({"threadId": thread}))
                .await;
            let _ = internal.send(Internal::CompactAnswered {
                attempt,
                ticket,
                result,
            });
        });
    }

    fn send_configured_turn_start(&mut self, attempt: u64, summary: Option<String>) {
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        if dispatch.attempt != attempt || !matches!(dispatch.phase, DispatchPhase::Configuring) {
            return;
        }
        dispatch.phase = DispatchPhase::Sending;
        let settings = &dispatch.settings;
        let selection = &settings.model_selection;
        let defaults =
            runtime::turn_defaults(settings.runtime_mode.clone(), &settings.interaction_mode);
        let effort = runtime::reasoning_effort(selection);
        let client_id = dispatch.inputs.first().map(|i| i.input_id.to_string());
        let mut params = turn_start_params(
            &self.codex_thread,
            dispatch.input.clone(),
            client_id.as_deref(),
            Some(&selection.model),
            effort.as_deref(),
        );
        params.cwd = Some(PathBuf::from(&self.cwd));
        params.approval_policy = Some(defaults.approval_policy);
        params.approvals_reviewer = Some(defaults.approvals_reviewer.to_string());
        params.sandbox_policy = Some(defaults.sandbox_policy);
        params.summary = Some(summary.unwrap_or_else(|| "auto".into()));
        params.service_tier = runtime::service_tier(selection);
        params.collaboration_mode = Some(runtime::collaboration_mode(
            &selection.model,
            effort.as_deref(),
            &settings.interaction_mode,
        ));
        params.additional_context = self.context.clone();
        let attempt = dispatch.attempt;
        let gate = dispatch.gate.clone();
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let rejected = Arc::clone(&self.rejected);
        tokio::spawn(async move {
            // The ticket is taken in the task that writes turn/start, right before it is handed
            // to the writer (API-key final review P2: not when the task was scheduled). The send
            // gate's wait (P0-01.8) can sit between the ticket and the write; that only widens
            // the window a credential change must miss, so a counted turn stays a true reading.
            // Across sessions the ticket order can differ slightly from the order Codex reads the
            // writes. That cannot misjudge a turn: a turn counts only if no credential change
            // overlapped it, so two counted turns ran on the same credentials and either one's
            // result is a true reading of them.
            let ticket = rejected.ticket();
            // P0-01.8: the transport's writer takes the gate's permit right before the write.
            let result = conn
                .request_value_gated(methods::TURN_START, &params, gate)
                .await;
            let _ = internal.send(Internal::TurnStartAnswered {
                attempt,
                ticket,
                result,
            });
        });
    }

    fn steer(
        &mut self,
        turn_id: String,
        inputs: Vec<EngineInput>,
        reply: oneshot::Sender<SteerResult>,
    ) {
        if inputs.iter().any(|input| {
            matches!(
                input.kind,
                goat2_engine_api::EngineInputKind::Compact { .. }
            )
        }) {
            let _ = reply.send(SteerResult::Declined {
                reason: "Context compaction must run as a separate turn.".into(),
            });
            return;
        }
        match &self.owned {
            // The run's turn id reaches its current Codex turn (a goal continuation included).
            Some(owned) if owned.turn_id == turn_id || owned.host_turn == turn_id => {}
            Some(_) => {
                let _ = reply.send(SteerResult::RefusedUnowned {
                    reason: format!("turn {turn_id} is not the turn GOAT is running"),
                });
                return;
            }
            None if self.native_running.as_deref() == Some(turn_id.as_str()) => {
                let _ = reply.send(SteerResult::RefusedUnowned {
                    reason: "Codex is running a turn GOAT did not start".into(),
                });
                return;
            }
            None => {
                let _ = reply.send(SteerResult::Declined {
                    reason: format!("turn {turn_id} is not active and cannot be steered"),
                });
                return;
            }
        }
        let input = match attachments::codex_input(
            &self.spec_thread,
            &inputs,
            self.options.attachment_resolver.as_ref(),
        ) {
            Ok(input) => input,
            Err(reason) => {
                let _ = reply.send(SteerResult::Declined { reason });
                return;
            }
        };
        self.next_steer += 1;
        let id = self.next_steer;
        let (started, turn_id) = match self.owned.as_ref() {
            Some(o) => (o.started, o.host_turn.clone()),
            None => (false, turn_id),
        };
        self.steers.insert(
            id,
            WaitingSteer {
                turn_id,
                inputs,
                input,
                reply: Some(reply),
                start_deadline: (!started).then(|| Instant::now() + self.options.steer_start_wait),
            },
        );
        if started {
            self.send_steer(id);
        }
    }

    fn send_steer(&mut self, id: u64) {
        let Some(steer) = self.steers.get_mut(&id) else {
            return;
        };
        steer.start_deadline = None;
        let client_id = steer.inputs.first().map(|i| i.input_id.to_string());
        // Kept by the run's turn id: it goes into the run's current Codex turn.
        let expected = match &self.owned {
            Some(o) if o.host_turn == steer.turn_id => o.turn_id.as_str(),
            _ => steer.turn_id.as_str(),
        };
        let params = turn_steer_params(
            &self.codex_thread,
            expected,
            steer.input.clone(),
            client_id.as_deref(),
        );
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        tokio::spawn(async move {
            // P0-01.8: ungated on purpose. GOAT's context (frozen <goat_memory>) goes out only as turn/start additionalContext, under the send gate;
            // turn/steer has no additionalContext and carries only the steer's own input.
            let result = conn.request_value(methods::TURN_STEER, &params).await;
            let _ = internal.send(Internal::SteerAnswered { steer: id, result });
        });
    }

    fn interrupt(&mut self, turn_id: &str) -> Result<(), EngineError> {
        // A run held for its goal's next turn has no Codex turn running: it ends interrupted now,
        // and the goal is paused so Codex does not continue it (v1 resolveGoalStopTarget,
        // CodexAdapterV2.ts:6365-6435). A continuation turn that starts anyway is an orphan.
        if self
            .owned
            .as_ref()
            .is_some_and(|o| o.hold.is_some() && (o.host_turn == turn_id || o.turn_id == turn_id))
        {
            if self.goal_activating {
                self.goal_activation_stopped = true;
                self.stopped_goal_activations
                    .insert(self.goal_activation_generation);
            }
            if self.goal_active {
                self.spawn_goal_pause(Vec::new());
            }
            self.settle_hold(Some(TurnOutcome::Interrupted));
            return Ok(());
        }
        if let Some(owned) = self.owned.as_mut()
            && (owned.turn_id == turn_id || owned.host_turn == turn_id)
        {
            if self.goal_activating {
                self.goal_activation_stopped = true;
                self.stopped_goal_activations
                    .insert(self.goal_activation_generation);
            }
            owned.interrupting = true;
            let turn = owned.turn_id.clone();
            self.stopped_turns.insert(turn.clone());
            self.stop_deadline = Some(Instant::now() + self.options.stop_grace);
            // v1 Stop interrupts the turn's descendants too (codexSubagents.ts, #1636).
            let mut targets = vec![(self.codex_thread.clone(), turn.clone())];
            targets.extend(self.subagents.stop(&turn));
            if self.goal_active {
                // The goal is paused first, so Codex does not continue it after the stop; the
                // stop's grace counts from when the interrupt can go out (review r2 P2).
                self.stop_deadline =
                    Some(Instant::now() + GOAL_PAUSE_BOUND + self.options.stop_grace);
                self.spawn_goal_pause(targets);
            } else {
                self.spawn_interrupts(targets);
            }
            return Ok(());
        }
        // A start that waits behind a turn GOAT did not start: the stop interrupts that turn too.
        if let Some(foreign) = self.native_running.clone()
            && self.owned.is_none()
            && matches!(
                self.dispatch.as_ref().map(|d| &d.phase),
                Some(DispatchPhase::Guarding { .. })
            )
        {
            self.stopped_turns.insert(foreign.clone());
            let targets = vec![(self.codex_thread.clone(), foreign)];
            if self.goal_active {
                self.spawn_goal_pause(targets);
            } else {
                self.spawn_interrupts(targets);
            }
        }
        match self.dispatch.as_ref().map(|d| &d.phase) {
            // Nothing was sent yet: the stop cancels the start; there is nothing to kill.
            Some(
                DispatchPhase::Guarding { .. }
                | DispatchPhase::Configuring
                | DispatchPhase::GoalRead { .. },
            ) => {
                self.finish_dispatch(TurnStartResult::Declined {
                    reason: "GOAT stopped this before it was sent to Codex".into(),
                });
            }
            Some(DispatchPhase::GoalMutation { .. }) => {
                self.finish_dispatch(TurnStartResult::Unknown {
                    reason: "Goal change was sent before Stop; its result is unknown".into(),
                });
            }
            // turn/start (or the adopting steer) is out: stop the turn once Codex answers, or end
            // the process if it does not answer within the stop grace (the turn may be running).
            Some(_) => {
                self.interrupt_pending = true;
                self.stop_deadline = Some(Instant::now() + self.options.stop_grace);
            }
            None => {}
        }
        Ok(())
    }

    /// Stops only the named unowned native turn currently holding a guarded start, without
    /// cancelling the pending `dispatch` (so the held message starts once Codex finishes that
    /// turn, matching GOAT 1 `CodexHeldTurnStop.ts`).
    fn stop_held_turn(
        &mut self,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, EngineError> {
        let holding_named_unowned = self.owned.is_none()
            && matches!(
                self.dispatch.as_ref().map(|d| &d.phase),
                Some(DispatchPhase::Guarding { .. })
            )
            && self.start_hold.as_ref().is_some_and(|hold| {
                hold.reason == goat2_contracts::RunStartHoldReason::UnownedTurn
                    && hold.native_turn_id.as_deref() == Some(native_turn_id)
            })
            && self.native_running.as_deref() == Some(native_turn_id);
        if !holding_named_unowned {
            return Ok(goat2_contracts::StopHeldTurnOutcome::None);
        }
        // Do NOT insert into `self.stopped_turns`: that set turns the guard into
        // `RestartSurvivor` (re-interrupting and declining this run after `stop_grace`).
        // Here we only interrupt the foreign turn while keeping `self.dispatch` alive in
        // `UnownedTurn` hold so the held message starts as soon as Codex ends that turn.
        let targets = vec![(self.codex_thread.clone(), native_turn_id.to_owned())];
        if self.goal_active {
            self.spawn_goal_pause(targets);
        } else {
            self.spawn_interrupts(targets);
        }
        Ok(goat2_contracts::StopHeldTurnOutcome::Stopping)
    }

    /// Direct non-chat 1-click goal control (`thread/goal/set` / `thread/goal/clear` with
    /// `origin: "user"`), matching ChatGPT.app without injecting chat messages, without empty
    /// `turn/start`, and without synthetic assistant turns.
    fn direct_goal_control(
        &mut self,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
        reply: oneshot::Sender<Result<goat2_engine_api::EngineGoalControlResult, EngineError>>,
    ) {
        use goat2_contracts::GoalControlAction;
        self.goal_revision = self.goal_revision.wrapping_add(1);
        match action {
            GoalControlAction::Resume => {
                if self.owned.is_some()
                    || self.dispatch.is_some()
                    || self.thread_active
                    || self.native_running.is_some()
                    || self.resume_busy
                {
                    let _ = reply.send(Err(EngineError::NotAllowed(
                        "Codex is already running a turn; wait for it to finish before resuming the goal."
                            .into(),
                    )));
                    return;
                }
                if self.goal_activating || self.goal_pausing > 0 {
                    let _ = reply.send(Err(EngineError::NotAllowed(
                        "The previous goal change is still settling; try again in a moment.".into(),
                    )));
                    return;
                }
                self.next_direct_goal += 1;
                let id = self.next_direct_goal;
                let host_turn = format!("goal-resume-{}-{id}", self.process_generation);
                // Arm a run-hold slot before sending `thread/goal/set { status: "active" }` so
                // Codex's server-side `continue_if_idle()` -> `start_goal_turn_if_idle()` turn
                // is adopted into this run instead of being killed as an unsolicited orphan.
                self.owned = Some(Owned {
                    turn_id: host_turn.clone(),
                    host_turn: host_turn.clone(),
                    hold: Some((TurnOutcome::Done, far_future())),
                    started: false,
                    interrupting: false,
                    ordinal: 0,
                    ticket: self.rejected.ticket(),
                    run_id,
                    retry_attempt: None,
                    announced: std::cell::Cell::new(false),
                    positions: HashMap::new(),
                    outputs: HashMap::new(),
                    completed: HashSet::new(),
                    accepted_steers: HashMap::new(),
                    consumed_client_ids: HashSet::new(),
                });
                self.goal_activating = true;
                self.goal_activation_stopped = false;
                self.last_finished_host_turn = None;
                self.goal_activation_generation += 1;
                let generation = self.goal_activation_generation;
                let goal_rev = self.goal_revision;
                self.direct_goals.insert(id, reply);
                let conn = self.conn.clone();
                let internal = self.internal.clone();
                let thread = self.codex_thread.clone();
                tokio::spawn(async move {
                    // P0-01.8: ungated on purpose; goal set carries only the goal's status.
                    let result = conn
                        .request_value(
                            methods::THREAD_GOAL_SET,
                            &json!({ "threadId": thread, "origin": "user", "status": "active" }),
                        )
                        .await;
                    let _ = internal.send(Internal::DirectGoalControlAnswered {
                        id,
                        generation,
                        goal_rev,
                        action,
                        host_turn: Some(host_turn),
                        result,
                    });
                });
            }
            GoalControlAction::Pause | GoalControlAction::Clear => {
                if self.goal_activating {
                    self.goal_activation_stopped = true;
                    self.stopped_goal_activations
                        .insert(self.goal_activation_generation);
                }
                self.next_direct_goal += 1;
                let id = self.next_direct_goal;
                self.direct_goals.insert(id, reply);
                let conn = self.conn.clone();
                let internal = self.internal.clone();
                let thread = self.codex_thread.clone();
                tokio::spawn(async move {
                    // P0-01.8: ungated on purpose; goal set/clear carry no GOAT context.
                    let (method, params) = match action {
                        GoalControlAction::Pause => (
                            methods::THREAD_GOAL_SET,
                            json!({ "threadId": thread, "origin": "user", "status": "paused" }),
                        ),
                        GoalControlAction::Clear => (
                            methods::THREAD_GOAL_CLEAR,
                            json!({ "threadId": thread, "origin": "user" }),
                        ),
                        GoalControlAction::Resume => unreachable!(),
                    };
                    let result = conn.request_value(method, &params).await;
                    let _ = internal.send(Internal::DirectGoalControlAnswered {
                        id,
                        generation: 0,
                        goal_rev: 0,
                        action,
                        host_turn: None,
                        result,
                    });
                });
            }
        }
    }

    fn spawn_interrupt(&self, turn_id: &str) {
        self.spawn_interrupts(vec![(self.codex_thread.clone(), turn_id.to_string())]);
    }

    fn spawn_interrupt_on(&self, thread_id: &str, turn_id: &str) {
        self.spawn_interrupts(vec![(thread_id.to_string(), turn_id.to_string())]);
    }

    /// turn/interrupt for each (thread, turn), written in this order (a request is written when
    /// first polled, so polling them together keeps the order without waiting for answers).
    fn spawn_interrupts(&self, targets: Vec<(String, String)>) {
        self.spawn_ordered(None, targets);
    }

    /// thread/goal/set paused, then, once it answered, turn/interrupt for each target (v1 pauses
    /// the goal before it stops a goal turn, CodexAdapterV2.ts:4068-4095, 6401-6412). The pause is
    /// bounded at 10 s (v1 CodexAdapterV2.ts:5604-5610); until it answers, a turn Codex starts
    /// counts as continuing the goal.
    fn spawn_goal_pause(&mut self, targets: Vec<(String, String)>) {
        self.goal_revision = self.goal_revision.wrapping_add(1);
        self.goal_pausing += 1;
        self.spawn_ordered(Some(self.internal.clone()), targets);
    }

    fn spawn_ordered(
        &self,
        pause: Option<mpsc::UnboundedSender<Internal>>,
        targets: Vec<(String, String)>,
    ) {
        use std::future::Future;
        use std::pin::Pin;
        use std::task::Poll;
        let conn = self.conn.clone();
        let thread = self.codex_thread.clone();
        tokio::spawn(async move {
            let mut calls: Vec<Pin<Box<dyn Future<Output = ()> + Send>>> = Vec::new();
            if let Some(internal) = pause {
                let conn = conn.clone();
                // The pause is answered (or times out at 500 ms, ChatGPT.app parity) before any
                // interrupt goes out, so Codex never sees a goal turn stopped while its goal
                // still reads active (v1 awaits it, CodexAdapterV2.ts:4080-4090, 5605-5620).
                let params = json!({ "threadId": thread, "origin": "user", "status": "paused" });
                // P0-01.8: ungated on purpose. GOAT's context (frozen <goat_memory>) goes out only as turn/start additionalContext, under the send gate;
                // goal set carries only the goal's status (and the person's objective).
                let call = conn.request_value(methods::THREAD_GOAL_SET, &params);
                let goal = tokio::time::timeout(GOAL_PAUSE_BOUND, call)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|v| v.get("goal").cloned());
                let _ = internal.send(Internal::GoalPaused { goal });
            }
            calls.extend(targets.into_iter().map(|(thread_id, turn_id)| {
                let conn = conn.clone();
                Box::pin(async move {
                    let params = TurnInterruptParams { thread_id, turn_id };
                    let _ = conn.request_value(methods::TURN_INTERRUPT, &params).await;
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }));
            std::future::poll_fn(|cx| {
                calls.retain_mut(|call| call.as_mut().poll(cx).is_pending());
                if calls.is_empty() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
        });
    }

    fn answer(&mut self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let generation = key
            .strip_prefix("codex:")
            .and_then(|rest| rest.split(':').next())
            .and_then(|g| g.parse::<u64>().ok());
        if generation != Some(self.process_generation) {
            return Err(EngineError::Transport(format!(
                "request {key} belongs to another Codex process"
            )));
        }
        let Some(pending) = self.pending.get(key) else {
            return Err(EngineError::Transport(format!("no open request {key}")));
        };
        let outcome = answer.outcome;
        let mode = self.runtime_mode.clone();
        let body: Result<Value, String> = match &pending.kind {
            PendingKind::Command => approvals::command_decision(outcome.clone())
                .map(|decision| json!({ "decision": decision.to_value() }))
                .map_err(|e| e.to_string()),
            PendingKind::FileChange => approvals::file_change_decision(outcome.clone())
                .map(|decision| json!({ "decision": decision }))
                .map_err(|e| e.to_string()),
            PendingKind::Permissions { requested } => {
                approvals::permissions_response(outcome.clone(), requested)
                    .map_err(|e| e.to_string())
            }
            PendingKind::UserInput { ids } => match outcome {
                RequestOutcome::Answered => Ok(approvals::user_input_answers(
                    &answer.answers.clone().unwrap_or_default(),
                    ids,
                )),
                RequestOutcome::Cancel => Ok(approvals::user_input_answers(&Map::new(), ids)),
                ref other => Err(format!("a question is answered, not {other:?}")),
            },
            PendingKind::Elicitation { raw } => {
                approvals::elicitation::response(raw, outcome.clone()).map_err(|e| e.to_string())
            }
            PendingKind::ElicitationUrl => {
                Ok(approvals::elicitation::url_response(outcome.clone()))
            }
            PendingKind::ElicitationForm { raw } => Ok(approvals::elicitation::form_response(
                raw,
                outcome.clone(),
                answer.answers.as_ref(),
            )),
        };
        let body = body.map_err(EngineError::Transport)?;
        let allowance_kind = match pending.kind {
            PendingKind::Command => Some(ProviderRequestKind::Command),
            PendingKind::FileChange => Some(ProviderRequestKind::FileChange),
            _ => None,
        };
        self.conn
            .respond(&pending.rpc_id, body)
            .map_err(|e| EngineError::Transport(e.to_string()))?;
        if let Some(kind) = allowance_kind
            && approvals::records_session_allowance(outcome)
            && pending.allowance_epoch == self.allowance_epoch
        {
            let thread = pending.subagent_thread.clone();
            self.allowance_for(thread.as_deref())
                .kinds_for(mode)
                .insert(kind);
        }
        self.pending.remove(key);
        Ok(())
    }

    // ---- inbound ----

    async fn on_inbound(&mut self, inbound: Inbound) {
        if let Some(Dispatch {
            phase: DispatchPhase::CompactWaiting { ticket, .. },
            ..
        }) = &self.dispatch
            && let Inbound::Notification(Notification::TurnStarted(n)) = &inbound
            && n.thread_id == self.codex_thread
        {
            let ticket = *ticket;
            let turn = n.turn.id.clone();
            let attempt = self.dispatch.as_ref().unwrap().attempt;
            self.early.push(inbound);
            self.on_turn_start_answer(
                attempt,
                ticket,
                Ok(json!({"turn":{"id":turn,"status":"inProgress"}})),
            )
            .await;
            return;
        }
        // While turn/start (or a steer that adopts a turn) is unanswered, frames for turns not
        // yet claimed wait for the answer.
        if matches!(
            self.dispatch,
            Some(Dispatch {
                phase: DispatchPhase::Sending | DispatchPhase::Adopting { .. },
                ..
            })
        ) && self.is_unclaimed(&inbound)
        {
            self.early.push(inbound);
            return;
        }
        self.handle_inbound(inbound).await;
    }

    fn is_unclaimed(&self, inbound: &Inbound) -> bool {
        // v1 awaits the registered turn for an elicitation that names none
        // (CodexAdapterV2.ts:5061-5066): hold it until the start answer registers ours.
        if let Inbound::Request {
            request: ServerRequest::Elicitation(p),
            ..
        } = inbound
            && p.turn_id.is_none()
        {
            return self.owned.is_none();
        }
        let turn = match inbound {
            Inbound::Notification(n) => n.turn_id().map(str::to_string),
            Inbound::Request { request, .. } => request.turn_id().map(str::to_string),
            _ => None,
        };
        turn.is_some_and(|t| self.owned.as_ref().is_none_or(|o| o.turn_id != t))
    }

    async fn handle_inbound(&mut self, inbound: Inbound) {
        match inbound {
            Inbound::Notification(notification) => self.on_notification(notification).await,
            Inbound::Request { id, request } => self.on_request(id, request),
            Inbound::LateResponse { method, result, .. } => {
                if method == methods::TURN_START {
                    self.on_late_turn_start(result);
                }
            }
            Inbound::Retired { .. } | Inbound::Closed | Inbound::Diagnostic(_) => {}
        }
    }

    /// v1 CodexAdapterV2.ts:6611-6640: stop a turn Codex started after its start timed out,
    /// unless a run owns it or a newer start is on its way.
    fn on_late_turn_start(&mut self, result: Result<Value, RpcError>) {
        let Some(turn) = result.ok().and_then(|v| {
            v.pointer("/turn/id")
                .and_then(Value::as_str)
                .map(str::to_string)
        }) else {
            return;
        };
        let owned = self.owned.as_ref().is_some_and(|o| o.turn_id == turn);
        if owned || self.settled.contains(&turn) {
            return;
        }
        // A newer start is on its way and may adopt this turn (v1 CodexAdapterV2.ts:6622-6628);
        // once it settles without owning it, the turn is stopped ([Self::stop_deferred_late_turns]).
        if self.dispatch.is_some() {
            self.late_deferred.insert(turn);
            return;
        }
        self.stop_late_turn(turn);
    }

    /// Interrupts a late turn no run owns and bounds it with the stop grace: Codex may accept the
    /// interrupt and keep the turn running (v1 #3444), and the thread reads idle, so no Stop can
    /// reach it.
    fn stop_late_turn(&mut self, turn: String) {
        self.stopped_turns.insert(turn.clone());
        self.late_stops
            .insert(turn.clone(), Instant::now() + self.options.stop_grace);
        self.spawn_interrupt(&turn);
    }

    fn publish_goal(&mut self, goal: Option<goat2_contracts::ProviderGoal>) {
        let redacted = redact_goal(&self.redact, goal.clone());
        let publish = self
            .goal_delivery
            .lock()
            .expect("goal delivery")
            .should_publish(&redacted);
        if publish {
            self.emit(EngineEvent::GoalUpdated { goal });
        }
    }

    fn observe_goal(&mut self, goal: Option<goat2_contracts::ProviderGoal>) {
        if self.goal_updates_held() {
            self.held_goal = Some(goal);
        } else {
            self.publish_goal(goal);
        }
    }

    fn flush_goal(&mut self) {
        if let Some(goal) = self.held_goal.take() {
            self.publish_goal(goal);
        }
    }

    fn goal_updates_held(&self) -> bool {
        self.goal_activating || self.dispatch.as_ref().is_some_and(|d| d.activate_goal)
    }

    /// After a start settled: each late turn that arrived meanwhile and that this start did not
    /// adopt is stopped as a late turn.
    fn stop_deferred_late_turns(&mut self, adopted: Option<&str>) {
        for turn in std::mem::take(&mut self.late_deferred) {
            let owned = self.owned.as_ref().is_some_and(|o| o.turn_id == turn);
            if owned || adopted == Some(turn.as_str()) || self.settled.contains(&turn) {
                continue;
            }
            self.stop_late_turn(turn);
        }
    }

    async fn on_notification(&mut self, notification: Notification) {
        match &notification {
            Notification::GoalUpdated {
                thread_id,
                status,
                goal,
            } if *thread_id == self.codex_thread => {
                self.goal_revision = self.goal_revision.wrapping_add(1);
                if self.goal_activating && self.goal_activation_stopped {
                    return;
                }
                self.goal_active = status == "active";
                if let Some(goal) = provider_goal(goal) {
                    self.observe_goal(goal);
                }
                // A goal that is no longer active ends a run held for its next turn (v1
                // releaseGoalHold, CodexAdapterV2.ts:4106-4118).
                if !self.goal_active && !self.goal_activating {
                    self.release_hold();
                }
                return;
            }
            Notification::GoalCleared { thread_id } if *thread_id == self.codex_thread => {
                self.goal_revision = self.goal_revision.wrapping_add(1);
                self.goal_active = false;
                self.observe_goal(None);
                if !self.goal_activating {
                    self.release_hold();
                }
                return;
            }
            // A native subagent's goal is its own.
            Notification::GoalUpdated { .. } | Notification::GoalCleared { .. } => return,
            _ => {}
        }
        // Turns, items and status of another Codex thread belong to a native subagent of this
        // one (v1 child turn contexts), never to this thread's own turns or its start guard.
        if notification_thread(&notification).is_some_and(|t| t != self.codex_thread) {
            self.on_child_notification(notification);
            return;
        }
        if matches!(
            notification,
            Notification::ThreadStatusChanged { .. }
                | Notification::TurnStarted(_)
                | Notification::TurnCompleted(_)
        ) {
            self.status_gen += 1;
        }
        match notification {
            Notification::ThreadStatusChanged { status, .. } => {
                self.thread_active = status.is_active();
                if matches!(status, ThreadStatusWire::Idle | ThreadStatusWire::NotLoaded) {
                    self.native_running = None;
                }
                self.after_quiet().await;
            }
            Notification::TurnStarted(n) => {
                let turn = n.turn.id;
                match self.owned.as_mut() {
                    Some(owned) if owned.turn_id == turn => {
                        owned.started = true;
                        self.announce();
                        let ready: Vec<u64> = self
                            .steers
                            .iter()
                            .filter(|(_, s)| s.start_deadline.is_some() && s.turn_id == turn)
                            .map(|(id, _)| *id)
                            .collect();
                        for id in ready {
                            self.send_steer(id);
                        }
                    }
                    // The goal's next turn, while the run waits for it: it joins the run (v1
                    // goalHolds, CodexAdapterV2.ts:4044-4066).
                    Some(owned) if owned.hold.is_some() => {
                        owned.hold = None;
                        owned.turn_id = turn.clone();
                        owned.started = true;
                        let host_turn = owned.host_turn.clone();
                        self.turn_aliases.push_back((turn, host_turn.clone()));
                        while self.turn_aliases.len() > TURN_ALIASES {
                            self.turn_aliases.pop_front();
                        }
                        self.announce();
                        let ready: Vec<u64> = self
                            .steers
                            .iter()
                            .filter(|(_, s)| s.start_deadline.is_some() && s.turn_id == host_turn)
                            .map(|(id, _)| *id)
                            .collect();
                        for id in ready {
                            self.send_steer(id);
                        }
                    }
                    // A goal turn no run owns (Codex continues an active goal right after a
                    // resume, or after a run ended): the goal is paused and the turn stopped, so
                    // it never works unseen and the thread stays free (v1
                    // CodexAdapterV2.ts:4066-4095).
                    None if self.goal_active || self.goal_pausing > 0 => {
                        self.stopped_turns.insert(turn.clone());
                        self.native_running = Some(turn.clone());
                        let targets = vec![(self.codex_thread.clone(), turn)];
                        if self.goal_active {
                            self.spawn_goal_pause(targets);
                        } else {
                            self.spawn_interrupts(targets);
                        }
                    }
                    _ => self.native_running = Some(turn),
                }
            }
            Notification::TurnCompleted(n) => {
                let turn = n.turn.id.clone();
                if self.owned.as_ref().is_some_and(|o| o.turn_id == turn) {
                    // Output still held back for a command of this turn goes out before the end.
                    let mut held: Vec<String> = self
                        .owned
                        .as_ref()
                        .map(|o| o.outputs.keys().cloned().collect())
                        .unwrap_or_default();
                    held.sort();
                    for item in held {
                        self.finish_output(&turn, &item);
                    }
                    let owned = self.owned.take().expect("owned turn");
                    let host_turn = owned.host_turn.clone();
                    let outcome = match n.turn.status {
                        Some(TurnStatusWire::Completed) if owned.interrupting => {
                            TurnOutcome::Interrupted
                        }
                        Some(TurnStatusWire::Completed) => {
                            // A turn that ran proves the instance's credentials work.
                            let _ = self.rejected.report(&self.instance, owned.ticket, false);
                            TurnOutcome::Done
                        }
                        Some(TurnStatusWire::Interrupted) => TurnOutcome::Interrupted,
                        Some(TurnStatusWire::Failed)
                            if n.turn.error.as_ref().is_some_and(|e| e.is_unauthorized()) =>
                        {
                            // Owner decision: refused credentials (a wrong API key) show on the
                            // provider, not only as a failed turn. A turn that started before a
                            // newer sign-in or turn is stale and asks for nothing.
                            if self.rejected.report(&self.instance, owned.ticket, true) {
                                self.emit(EngineEvent::AuthRequired {
                                    key: None,
                                    turn_id: Some(host_turn.clone()),
                                    url: None,
                                    message: CREDENTIALS_REJECTED.into(),
                                });
                            }
                            TurnOutcome::Failed {
                                reason: CREDENTIALS_REJECTED_REASON.into(),
                            }
                        }
                        Some(TurnStatusWire::Failed) => TurnOutcome::Failed {
                            reason: n
                                .turn
                                .error
                                .as_ref()
                                .map(|e| e.message.clone())
                                .unwrap_or_else(|| "the turn failed".into()),
                        },
                        _ => TurnOutcome::Failed {
                            reason: "Codex ended the turn without a final status".into(),
                        },
                    };
                    // With the goal active Codex starts the next turn by itself: the run stays
                    // open for it (v1 holdsForGoal, CodexAdapterV2.ts:5955-5965, 5531-5575).
                    let holds = matches!(outcome, TurnOutcome::Done)
                        && (self.goal_active
                            || (self.goal_activating && !self.goal_activation_stopped))
                        && !owned.interrupting;
                    self.stopped_turns.remove(&turn);
                    self.remember_settled(turn.clone());
                    self.stop_deadline = None;
                    // Subagents of a turn GOAT stopped that run no turn of their own end with it.
                    for emit in self.subagents.sweep(&turn) {
                        self.emit_subagent(emit);
                    }
                    if holds {
                        let mut owned = owned;
                        owned.started = false;
                        owned.hold = Some((
                            outcome,
                            if self.goal_activating {
                                far_future()
                            } else {
                                Instant::now() + self.options.goal_continuation_grace
                            },
                        ));
                        self.owned = Some(owned);
                    } else {
                        self.cancel_unread_steers(&host_turn, owned.accepted_steers);
                        self.decline_waiting_steers(&host_turn);
                        self.last_finished_host_turn = Some(host_turn.clone());
                        self.emit(EngineEvent::TurnFinished {
                            turn_id: host_turn,
                            outcome,
                        });
                    }
                } else {
                    if self.native_running.as_deref() == Some(turn.as_str()) {
                        self.native_running = None;
                    }
                    self.stopped_turns.remove(&turn);
                    // A late turn/start answer for this turn may still come: it then finds the
                    // turn ended and stops nothing.
                    self.remember_settled(turn.clone());
                }
                self.late_stops.remove(&turn);
                self.late_deferred.remove(&turn);
                self.after_quiet().await;
            }
            Notification::ItemStarted(n) => {
                if let crate::protocol::server::ThreadItem::FileChange { id, changes, .. } = &n.item
                {
                    self.file_change_kinds.insert(
                        id.clone(),
                        changes
                            .iter()
                            .map(|c| (c.path.clone(), c.kind.clone()))
                            .collect(),
                    );
                }
                let activity = matches!(
                    &n.item,
                    crate::protocol::server::ThreadItem::SubAgentActivity { kind, .. }
                        if kind.as_deref() == Some("started")
                )
                .then(|| n.clone());
                self.on_item_started(n);
                if let Some(n) = activity {
                    self.register_activity(&n);
                }
            }
            Notification::ItemCompleted(n) => {
                if self.on_subagent_item(&n) {
                    return;
                }
                if self.owned.as_ref().is_none_or(|o| o.turn_id != n.turn_id) {
                    return;
                }
                if let Some(id) = n.item.id() {
                    self.file_change_kinds.remove(id);
                }
                if let crate::protocol::server::ThreadItem::UserMessage {
                    client_id: Some(cid),
                    ..
                } = &n.item
                {
                    let completed_steer = if let Some(owned) =
                        self.owned.as_mut().filter(|o| o.turn_id == n.turn_id)
                    {
                        if let Some(input_ids) = owned.accepted_steers.remove(cid) {
                            Some((owned.host_turn.clone(), input_ids))
                        } else {
                            let in_flight = self.steers.values().any(|s| {
                                s.inputs.first().is_some_and(|i| i.input_id.as_str() == cid)
                            });
                            if in_flight {
                                owned.consumed_client_ids.insert(cid.clone());
                            }
                            None
                        }
                    } else {
                        None
                    };
                    if let Some((turn_id, input_ids)) = completed_steer {
                        self.emit(EngineEvent::SteerUpdated {
                            turn_id,
                            input_ids,
                            status: SteerStatus::Completed,
                        });
                    }
                }
                if let crate::protocol::server::ThreadItem::Sleep { id, .. } = &n.item {
                    self.emit(EngineEvent::ToolWait {
                        turn_id: n.turn_id.clone(),
                        item_id: ItemId::new(id.as_str()),
                        waiting: false,
                    });
                }
                // What the command printed last streams before its completed item.
                if let Some(id) = n.item.id().map(str::to_string) {
                    self.finish_output(&n.turn_id, &id);
                    if let Some(owned) = self.owned.as_mut() {
                        owned.completed.insert(id);
                    }
                }
                let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
                    return;
                };
                let reserved = n.item.id().and_then(|id| owned.positions.remove(id));
                let ctx = ItemContext {
                    thread_id: &self.spec_thread,
                    codex_thread_id: &self.codex_thread,
                    turn_id: &n.turn_id,
                    ordinal: reserved.map_or(owned.ordinal, |(ordinal, _)| ordinal),
                    started_at_ms: n.started_at_ms.or(reserved.and_then(|(_, at)| at)),
                    completed_at_ms: n.completed_at_ms.unwrap_or_else(now_ms),
                    root: Some(self.cwd.as_str()),
                };
                if let Some(mut item) = items::completed_item(&n.item, &ctx) {
                    if reserved.is_none() {
                        owned.ordinal += 1;
                    }
                    // Codex's native `imageView` (`tools.view_image`) and file-saved
                    // `imageGeneration` items report only the image file path (often in a scratch
                    // dir outside the workspace). Read the raster image off-thread here so the host
                    // persists it into the thread's `blobs/` before scratch files change or vanish.
                    let image_file_path = match &n.item {
                        crate::protocol::server::ThreadItem::ImageView {
                            path: Some(path), ..
                        } => Some(path.clone()),
                        crate::protocol::server::ThreadItem::ImageGeneration {
                            saved_path: Some(path),
                            ..
                        } if item.status == goat2_contracts::TurnItemStatus::Completed => {
                            Some(path.clone())
                        }
                        _ => None,
                    };
                    if let Some(path) = image_file_path {
                        let cwd = self.cwd.clone();
                        if let Ok(Some(block)) = tokio::task::spawn_blocking(move || {
                            crate::detail::load_raster_image_block(&path, Some(&cwd))
                        })
                        .await
                            && let goat2_contracts::TurnItemBody::DynamicTool {
                                output,
                                output_omitted,
                                ..
                            } = &mut item.body
                        {
                            *output = Some(serde_json::Value::Array(vec![block]));
                            *output_omitted = None;
                        }
                    }
                    let locator = n.item.id().map(|item_id| EngineItemLocator {
                        turn_id: n.turn_id.clone(),
                        item_id: item_id.to_string(),
                    });
                    self.emit(EngineEvent::ItemCompleted {
                        turn_id: n.turn_id,
                        item: Box::new(item),
                        locator,
                    });
                }
            }
            Notification::AgentMessageDelta(d)
                if self.owned.as_ref().is_some_and(|o| o.turn_id == d.turn_id) =>
            {
                self.emit(EngineEvent::TextDelta {
                    turn_id: d.turn_id,
                    item_id: ItemId::new(d.item_id),
                    text: d.delta,
                });
            }
            // v1 CodexAdapterV2.ts item/commandExecution/outputDelta (916b5ccc1b2): a running
            // command's output streams live under its item id (never stored; the completed item
            // keeps no output). v1 has no file-change output stream (Codex no longer sends one).
            Notification::CommandOutputDelta(d)
                if self.owned.as_ref().is_some_and(|o| o.turn_id == d.turn_id) =>
            {
                let owned = self.owned.as_mut().expect("owned turn");
                if owned.completed.contains(&d.item_id) {
                    return;
                }
                let ready = owned
                    .outputs
                    .entry(d.item_id.clone())
                    .or_default()
                    .push(&self.output_redaction, &d.delta);
                if let Some(text) = ready {
                    self.emit_output(d.turn_id, d.item_id, text);
                }
            }
            // v1 CodexAdapterV2.ts account/rateLimits/updated: the account's limits, whatever
            // turn runs; the host gets the whole snapshot when its windows change.
            Notification::RateLimitsUpdated(update) => {
                self.usage.on_update(update);
                let instance = goat2_contracts::ProviderInstanceId::new(self.instance.clone());
                if let Some(usage) = self.usage.changed(&instance, now_ms()) {
                    self.emit(EngineEvent::ProviderUsage { usage });
                }
            }
            Notification::TokenUsageUpdated { turn_id, usage, .. } => {
                let target_turn = match (&turn_id, &self.owned) {
                    (Some(t), Some(o)) if o.turn_id == *t => Some(t.clone()),
                    (None, Some(o)) => Some(o.turn_id.clone()),
                    _ => None,
                };
                if let Some(turn_id) = target_turn
                    && let Some(snapshot) = crate::usage::parse_token_usage(&usage)
                {
                    self.emit(EngineEvent::TokenUsage {
                        turn_id: Some(turn_id),
                        usage: snapshot,
                    });
                }
            }
            // Codex retries its provider for the run's turn (v1 CodexAdapterV2.ts:4121): the host
            // shows the wait and gives up when its budget runs out. A final error (no willRetry)
            // comes back with the turn's completion.
            Notification::Error(n) if n.will_retry => {
                if let Some(owned) = self.owned.as_mut()
                    && owned.turn_id == n.turn_id
                {
                    let (failure, retry) = crate::retry::retry(&n.error, owned.retry_attempt);
                    owned.retry_attempt = Some(retry.attempt);
                    let turn_id = owned.host_turn.clone();
                    self.emit(EngineEvent::ProviderRetry {
                        turn_id,
                        failure,
                        retry,
                    });
                }
            }
            Notification::ServerRequestResolved { request_id, .. } => {
                let key = self
                    .pending
                    .iter()
                    .find(|(_, p)| p.rpc_id == request_id)
                    .map(|(k, _)| k.clone());
                if let Some(key) = key {
                    self.pending.remove(&key);
                    self.emit(EngineEvent::RequestClosed { key });
                }
            }
            _ => {}
        }
    }

    /// v1 CodexAdapterV2.ts item/started (916b5ccc1b2): a command, MCP or dynamic tool, web
    /// search, image generation or context compaction of the owned turn shows as a running item
    /// (live only, [EngineEvent::ItemStarted]); its item/completed, with the same id and the
    /// position taken here, supersedes it. A file change shows only when it completes (v1 records
    /// its change kinds at start and emits nothing).
    fn on_item_started(&mut self, n: crate::protocol::server::ItemNotification) {
        use crate::protocol::server::ThreadItem;
        // v1 takes a position at start for every item but reasoning; the user's own message is
        // the host's input, never a driver item.
        if matches!(
            n.item,
            ThreadItem::Reasoning { .. } | ThreadItem::UserMessage { .. }
        ) {
            return;
        }
        let running = matches!(
            n.item,
            ThreadItem::CommandExecution { .. }
                | ThreadItem::McpToolCall { .. }
                | ThreadItem::DynamicToolCall { .. }
                | ThreadItem::WebSearch { .. }
                | ThreadItem::ImageGeneration { .. }
                | ThreadItem::ContextCompaction { .. }
        );
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
            return;
        };
        let Some(id) = n.item.id() else {
            return;
        };
        let ordinal = match owned.positions.get(id) {
            Some((ordinal, _)) => *ordinal,
            None => {
                let ordinal = owned.ordinal;
                owned.ordinal += 1;
                owned
                    .positions
                    .insert(id.to_string(), (ordinal, n.started_at_ms));
                ordinal
            }
        };
        // A `sleep` is no item of its own (v1 shows nothing for it), but the turn waits on it,
        // up to minutes: the host counts it as in flight until its item/completed.
        if matches!(n.item, ThreadItem::Sleep { .. }) {
            self.emit(EngineEvent::ToolWait {
                turn_id: n.turn_id.clone(),
                item_id: ItemId::new(id),
                waiting: true,
            });
            return;
        }
        if !running {
            return;
        }
        let ctx = ItemContext {
            thread_id: &self.spec_thread,
            codex_thread_id: &self.codex_thread,
            turn_id: &n.turn_id,
            ordinal,
            started_at_ms: n.started_at_ms,
            completed_at_ms: n.started_at_ms.unwrap_or_else(now_ms),
            root: Some(self.cwd.as_str()),
        };
        if let Some(item) = items::started_item(&n.item, &ctx) {
            self.emit(EngineEvent::ItemStarted {
                turn_id: n.turn_id.clone(),
                item: Box::new(item),
            });
        }
    }

    /// A command's held-back output, when it completes or its turn ends.
    fn finish_output(&mut self, turn_id: &str, item_id: &str) {
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == turn_id) else {
            return;
        };
        let Some(mut output) = owned.outputs.remove(item_id) else {
            return;
        };
        if let Some(text) = output.finish(&self.output_redaction) {
            self.emit_output(turn_id.to_string(), item_id.to_string(), text);
        }
    }

    // ---- native subagents (src/subagents.rs) ----

    /// A subagent's change as events: SubagentUpdate (idle protection and progress), then its
    /// item, running (ItemStarted, live only) or ended (ItemCompleted, stored), in the GOAT turn
    /// that spawned it.
    fn emit_subagent(&self, emit: crate::subagents::Emit) {
        let frame = crate::subagents::Frame {
            thread_id: &self.spec_thread,
            codex_thread: &self.codex_thread,
            instance: &self.instance,
        };
        let Some(projected) = self.subagents.project(&emit, &frame, now_ms()) else {
            return;
        };
        let progress = match &projected.item.body {
            TurnItemBody::Subagent { progress, .. } => progress.clone(),
            _ => None,
        };
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: Some(projected.origin_turn.clone()),
            subagent_id: projected.subagent_id,
            status: projected.item.status.clone(),
            title: projected.item.title.clone(),
            progress,
        });
        let turn_id = projected.origin_turn;
        let item = Box::new(projected.item);
        self.emit(match emit {
            crate::subagents::Emit::Live(_) => EngineEvent::ItemStarted { turn_id, item },
            crate::subagents::Emit::Final(_) => EngineEvent::ItemCompleted {
                turn_id,
                item,
                locator: None,
            },
        });
    }

    /// A child thread's turn or item: the subagent it belongs to (v1 child turn contexts).
    fn on_child_notification(&mut self, notification: Notification) {
        use crate::protocol::server::ThreadItem;
        use crate::subagents::{TurnStart, turn_status};
        match notification {
            Notification::TurnStarted(n) => {
                match self.subagents.turn_started(&n.thread_id, &n.turn.id) {
                    TurnStart::Show(emit) => self.emit_subagent(emit),
                    TurnStart::Interrupt => self.spawn_interrupt_on(&n.thread_id, &n.turn.id),
                    TurnStart::Nothing => {}
                }
            }
            Notification::TurnCompleted(n) => {
                let status = turn_status(n.turn.status);
                self.subagents.touch(&n.thread_id, now_ms());
                if let Some(emit) = self
                    .subagents
                    .turn_completed(&n.thread_id, &n.turn.id, status)
                {
                    self.emit_subagent(emit);
                }
            }
            // v1 reportSubagentProgress: the child's running command or tool is its row's line.
            Notification::ItemStarted(n) => {
                let line = match &n.item {
                    ThreadItem::CommandExecution { command, .. } => Some(command.clone()),
                    ThreadItem::McpToolCall { .. } | ThreadItem::DynamicToolCall { .. } => {
                        let ctx = ItemContext {
                            thread_id: &self.spec_thread,
                            codex_thread_id: &n.thread_id,
                            turn_id: &n.turn_id,
                            ordinal: 0,
                            started_at_ms: n.started_at_ms,
                            completed_at_ms: now_ms(),
                            root: Some(self.cwd.as_str()),
                        };
                        items::started_item(&n.item, &ctx).and_then(|item| {
                            item.title.or(match item.body {
                                TurnItemBody::DynamicTool { tool_name, .. } => tool_name,
                                _ => None,
                            })
                        })
                    }
                    _ => None,
                };
                if let Some(line) = line
                    && let Some(emit) = self.subagents.progress(&n.thread_id, &line)
                {
                    self.emit_subagent(emit);
                }
            }
            Notification::ItemCompleted(n) => {
                let at_ms = n.completed_at_ms.unwrap_or_else(now_ms);
                match &n.item {
                    // v1 :4825-4840: the child's final answer is the subagent's result; record
                    // commentary and final assistant messages as bounded model steps.
                    ThreadItem::AgentMessage { text, phase, .. } => {
                        self.subagents
                            .record_model_message(&n.thread_id, text, None, at_ms);
                        if matches!(phase.as_deref(), None | Some("final_answer"))
                            && let Some(emit) = self.subagents.result(&n.thread_id, text)
                        {
                            self.emit_subagent(emit);
                        }
                    }
                    ThreadItem::CommandExecution {
                        command,
                        exit_code,
                        status,
                        aggregated_output,
                        ..
                    } => {
                        let failed = exit_code.is_some_and(|code| code != 0)
                            || matches!(status.as_deref(), Some("failed" | "error" | "declined"));
                        self.subagents.record_command(
                            &n.thread_id,
                            command,
                            aggregated_output.as_deref(),
                            failed,
                            at_ms,
                        );
                    }
                    ThreadItem::McpToolCall {
                        server,
                        tool,
                        status,
                        error,
                        ..
                    } => {
                        let failed = error.is_some()
                            || matches!(status.as_deref(), Some("failed" | "error"));
                        let name = if server.is_empty() {
                            tool.clone()
                        } else {
                            format!("{server}.{tool}")
                        };
                        self.subagents.record_tool(
                            &n.thread_id,
                            &name,
                            error.as_ref().map(|e| e.message.as_str()),
                            failed,
                            at_ms,
                        );
                    }
                    ThreadItem::DynamicToolCall {
                        tool,
                        namespace,
                        status,
                        success,
                        ..
                    } => {
                        let failed = *success == Some(false)
                            || matches!(status.as_deref(), Some("failed" | "error"));
                        let name = namespace
                            .as_deref()
                            .filter(|ns| !ns.is_empty())
                            .map_or_else(|| tool.clone(), |ns| format!("{ns}.{tool}"));
                        self.subagents
                            .record_tool(&n.thread_id, &name, None, failed, at_ms);
                    }
                    ThreadItem::FileChange {
                        changes, status, ..
                    } => {
                        let failed =
                            matches!(status.as_deref(), Some("failed" | "error" | "declined"));
                        let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
                        self.subagents
                            .record_file_change(&n.thread_id, &paths, failed, at_ms);
                    }
                    // A child's wait or close reports its own children's states (v1 runs
                    // updateSubagentStates for every non-spawn collab item).
                    ThreadItem::CollabAgentToolCall {
                        tool,
                        agents_states,
                        ..
                    } if tool.as_deref() != Some("spawnAgent") => {
                        for emit in self.subagents.states(agents_states) {
                            self.emit_subagent(emit);
                        }
                    }
                    _ => {}
                }
            }
            // A child thread's status never changes this thread's.
            _ => {}
        }
    }

    /// This thread's collab tool calls and subagent activity (v1 emitCompletedItem
    /// :4474-4486, :4678-4697). True when the item was one: it is never an item of its own,
    /// the subagent rows stand for it.
    fn on_subagent_item(&mut self, n: &crate::protocol::server::ItemNotification) -> bool {
        use crate::protocol::server::ThreadItem;
        use crate::subagents::Spawn;
        let owned = self.owned.as_ref().is_some_and(|o| o.turn_id == n.turn_id);
        match &n.item {
            ThreadItem::CollabAgentToolCall {
                id,
                tool,
                prompt,
                receiver_thread_ids,
                agents_states,
                ..
            } => {
                // v1 drops the collab items of a turn GOAT stopped.
                if self.stopped_turns.contains(&n.turn_id) {
                    return true;
                }
                let reserved = self
                    .owned
                    .as_mut()
                    .filter(|_| owned)
                    .and_then(|o| o.positions.remove(id));
                if owned && tool.as_deref() == Some("spawnAgent") {
                    // v1 registerSubagentThreads: one subagent per spawned thread, the first in
                    // the place the call took when it started.
                    let started_ms = n
                        .started_at_ms
                        .or(reserved.and_then(|(_, at)| at))
                        .unwrap_or_else(now_ms);
                    let mut first = reserved.map(|(ordinal, _)| ordinal);
                    for thread in receiver_thread_ids {
                        let ordinal = first.take().unwrap_or_else(|| {
                            let owned = self.owned.as_mut().expect("owned turn");
                            owned.ordinal += 1;
                            owned.ordinal - 1
                        });
                        if let Some(emit) = self.subagents.register(Spawn {
                            thread,
                            item_id: format!("{id}:{thread}"),
                            origin_turn: &n.turn_id,
                            ordinal,
                            started_ms,
                            prompt: prompt.as_deref().unwrap_or_default(),
                            title: None,
                        }) {
                            self.emit_subagent(emit);
                        }
                    }
                } else if owned {
                    // New input for a child from a later turn: work a Stop ended may run again.
                    self.subagents.resume(receiver_thread_ids);
                }
                for emit in self.subagents.states(agents_states) {
                    self.emit_subagent(emit);
                }
                true
            }
            ThreadItem::SubAgentActivity {
                id,
                agent_thread_id,
                kind,
                ..
            } => {
                let ended = match kind.as_deref() {
                    Some("started") => {
                        self.register_activity(n);
                        None
                    }
                    Some("interrupted") => Some(TurnItemStatus::Interrupted),
                    Some("completed") => Some(TurnItemStatus::Completed),
                    _ => None,
                };
                if let Some(status) = ended
                    && let Some(emit) = self.subagents.activity_ended(agent_thread_id, status)
                {
                    self.emit_subagent(emit);
                }
                if let Some(o) = self.owned.as_mut().filter(|_| owned) {
                    o.positions.remove(id);
                }
                true
            }
            _ => false,
        }
    }

    /// v1 registerSubagentActivity "started": a subagent named by its path, in the place the
    /// activity took in the GOAT turn that runs.
    fn register_activity(&mut self, n: &crate::protocol::server::ItemNotification) {
        let crate::protocol::server::ThreadItem::SubAgentActivity {
            id,
            agent_path,
            agent_thread_id,
            ..
        } = &n.item
        else {
            return;
        };
        if self.subagents.is_known(agent_thread_id) {
            return;
        }
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
            return;
        };
        let (ordinal, at) = match owned.positions.get(id) {
            Some(&(ordinal, at)) => (ordinal, at),
            None => {
                let ordinal = owned.ordinal;
                owned.ordinal += 1;
                owned
                    .positions
                    .insert(id.clone(), (ordinal, n.started_at_ms));
                (ordinal, n.started_at_ms)
            }
        };
        if let Some(emit) = self.subagents.register(crate::subagents::Spawn {
            thread: agent_thread_id,
            item_id: format!("{id}:{agent_thread_id}"),
            origin_turn: &n.turn_id,
            ordinal,
            started_ms: n.started_at_ms.or(at).unwrap_or_else(now_ms),
            prompt: "",
            title: Some(agent_path),
        }) {
            self.emit_subagent(emit);
        }
    }

    fn emit_output(&self, turn_id: String, item_id: String, text: String) {
        self.emit(EngineEvent::ContentDelta {
            turn_id,
            item_id: ItemId::new(item_id),
            stream_kind: goat2_contracts::ContentStreamKind::CommandOutput,
            text,
        });
    }

    /// Called when a turn ends or the thread goes idle: a start waiting for a stopped turn may go.
    async fn after_quiet(&mut self) {
        let waiting = matches!(
            &self.dispatch,
            Some(Dispatch {
                phase: DispatchPhase::Guarding {
                    quiet_wait: Some(_),
                    ..
                } | DispatchPhase::Guarding {
                    refused_steer: Some(_),
                    ..
                },
                ..
            })
        );
        if waiting {
            if let Some(Dispatch {
                phase: DispatchPhase::Guarding { quiet_wait, .. },
                ..
            }) = self.dispatch.as_mut()
                && let Some((turn, _)) = quiet_wait.as_ref()
                && self.native_running.as_deref() != Some(turn.as_str())
            {
                *quiet_wait = None;
            }
            self.advance_dispatch().await;
        }
    }

    fn remember_settled(&mut self, turn: String) {
        self.settled.push_back(turn);
        while self.settled.len() > SETTLED_RING {
            self.settled.pop_front();
        }
    }

    /// A fixed line for the host's local diagnostics log (never shown, never synced).
    fn note(&self, what: &'static str, text: &str) {
        if let Some(sink) = &self.options.diagnostics {
            let _ = sink(CodexDiagnostic {
                id: diagnostic_id(),
                thread_id: self.spec_thread.to_string(),
                what,
                text: text.to_string(),
            });
        }
    }

    /// The run's turn id for a Codex turn that continued its goal.
    fn host_turn_of(&self, turn: &str) -> Option<String> {
        self.turn_aliases
            .iter()
            .rev()
            .find(|(codex, _)| codex == turn)
            .map(|(_, host)| host.clone())
    }

    /// Steers still waiting for the run's next Codex turn: the run ended, so they are declined
    /// (the host queues them again as a followup).
    fn decline_waiting_steers(&mut self, host_turn: &str) {
        let stale: Vec<u64> = self
            .steers
            .iter()
            .filter(|(_, s)| s.turn_id == host_turn && s.start_deadline.is_some())
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            if let Some(mut s) = self.steers.remove(&id)
                && let Some(reply) = s.reply.take()
            {
                let _ = reply.send(SteerResult::Declined {
                    reason: "the turn ended before the steer was sent".into(),
                });
            }
        }
    }

    /// Ends a run held for its goal's next turn, with `outcome` or the outcome its last turn
    /// ended with (v1 settleGoalHold, CodexAdapterV2.ts:5632-5645).
    /// Cancel any accepted steers that never received a `userMessage` completion echo before
    /// the turn ended, matching Claude and Pi so unconfirmed steers are never silently dropped.
    fn cancel_unread_steers(&mut self, host_turn: &str, accepted: HashMap<String, Vec<InputId>>) {
        if accepted.is_empty() {
            return;
        }
        let mut remaining: Vec<(String, Vec<InputId>)> = accepted.into_iter().collect();
        remaining.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, input_ids) in remaining {
            self.emit(EngineEvent::SteerUpdated {
                turn_id: host_turn.to_string(),
                input_ids,
                status: SteerStatus::Cancelled {
                    reason: "The turn ended before Codex read the message.".into(),
                },
            });
        }
    }

    fn settle_hold(&mut self, outcome: Option<TurnOutcome>) {
        let Some(owned) = self.owned.take_if(|o| o.hold.is_some()) else {
            return;
        };
        let Some((held, _)) = owned.hold else {
            return;
        };
        self.cancel_unread_steers(&owned.host_turn, owned.accepted_steers);
        self.decline_waiting_steers(&owned.host_turn);
        if owned.announced.get() {
            self.last_finished_host_turn = Some(owned.host_turn.clone());
        }
        self.emit(EngineEvent::TurnFinished {
            turn_id: owned.host_turn,
            outcome: outcome.unwrap_or(held),
        });
    }

    /// The goal stopped being active while the run waited for its next turn: the run ends as its
    /// last turn did (v1 releaseGoalHold, CodexAdapterV2.ts:5647-5656).
    fn release_hold(&mut self) {
        self.settle_hold(None);
    }

    /// v1 CodexTurnStartGuard.ts:163-213: the start's input goes into the running turn GOAT did
    /// not start as a steer; the run adopts that turn once Codex takes it. turn/steer has no
    /// settings or context fields, so the adopted turn keeps its own model, effort, permissions
    /// and instructions (v1: "the adopted turn keeps its own").
    fn send_adopting_steer(&mut self, turn: String) {
        self.clear_start_hold();
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        let attempt = dispatch.attempt;
        let client_id = dispatch.inputs.first().map(|i| i.input_id.to_string());
        let params = turn_steer_params(
            &self.codex_thread,
            &turn,
            dispatch.input.clone(),
            client_id.as_deref(),
        );
        dispatch.phase = DispatchPhase::Adopting { turn };
        // P0-01.8: the start's input (with any turn memory) goes out here: gated like turn/start.
        let gate = dispatch.gate.clone();
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let rejected = Arc::clone(&self.rejected);
        tokio::spawn(async move {
            let ticket = rejected.ticket();
            let result = conn
                .request_value_gated(methods::TURN_STEER, &params, gate)
                .await;
            let _ = internal.send(Internal::AdoptAnswered {
                attempt,
                ticket,
                result,
            });
        });
    }

    async fn on_adopt_answer(
        &mut self,
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    ) {
        let turn = match &self.dispatch {
            Some(Dispatch {
                attempt: current,
                phase: DispatchPhase::Adopting { turn },
                ..
            }) if *current == attempt => turn.clone(),
            _ => return,
        };
        // Frames of the turn held while the steer was out (a turn/completed among them) apply
        // after the answer, to the run that owns the turn by then.
        let early = std::mem::take(&mut self.early);
        match result {
            Ok(value) => match value.get("turnId").and_then(Value::as_str) {
                Some(taken) => {
                    let taken = taken.to_string();
                    if self.native_running.as_deref() == Some(taken.as_str()) {
                        self.native_running = None;
                    }
                    let run_id = self
                        .dispatch
                        .as_ref()
                        .and_then(|d| d.settings.run_id.clone());
                    let interrupt = std::mem::take(&mut self.interrupt_pending);
                    self.owned = Some(Owned {
                        turn_id: taken.clone(),
                        host_turn: taken.clone(),
                        hold: None,
                        retry_attempt: None,
                        started: true,
                        interrupting: interrupt,
                        ordinal: 0,
                        ticket,
                        run_id,
                        announced: std::cell::Cell::new(false),
                        positions: HashMap::new(),
                        outputs: HashMap::new(),
                        completed: HashSet::new(),
                        accepted_steers: HashMap::new(),
                        consumed_client_ids: HashSet::new(),
                    });
                    self.announce();
                    self.finish_dispatch(TurnStartResult::Accepted {
                        turn_id: taken.clone(),
                    });
                    for inbound in early {
                        Box::pin(self.handle_inbound(inbound)).await;
                    }
                    if interrupt && self.owned.as_ref().is_some_and(|o| o.turn_id == taken) {
                        let _ = self.interrupt(&taken);
                    }
                }
                None => {
                    self.finish_dispatch(TurnStartResult::Unknown {
                        reason: "Codex answered the steer with a body GOAT cannot read".into(),
                    });
                    for inbound in early {
                        Box::pin(self.handle_inbound(inbound)).await;
                    }
                    self.decode_failure("turn/steer answered without a turnId")
                        .await;
                }
            },
            // P0-01.8: the gate refused the steer's write; nothing reached Codex. The host decides
            // what to send again; a stop that came meanwhile stops the turn Codex runs, as below.
            Err(CallError::SendRefused) => {
                let stopped = self.interrupt_pending;
                self.finish_dispatch(TurnStartResult::Declined {
                    reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                });
                for inbound in early {
                    Box::pin(self.handle_inbound(inbound)).await;
                }
                if stopped {
                    self.stop_running_foreign(self.native_running.clone());
                }
            }
            // Codex did not take the input (the turn ended, or it cannot be steered): owner
            // 2026-12-04, the start waits for that turn to end and then starts its own (v1 failed
            // here, CodexTurnStartGuard.ts:196-205). Nothing reached Codex.
            Err(CallError::Rpc(error)) => {
                if std::mem::take(&mut self.interrupt_pending) {
                    // Stopped while the steer was out: start nothing, and stop the turn Codex
                    // runs, judged after the frames held meanwhile and the refusal's own naming of
                    // it (review r2 P1), with the goal paused first when it is active.
                    self.stop_deadline = None;
                    self.finish_dispatch(TurnStartResult::Declined {
                        reason: "GOAT stopped this before it was sent to Codex".into(),
                    });
                    for inbound in early {
                        Box::pin(self.handle_inbound(inbound)).await;
                    }
                    let target = active_turn_in_mismatch(&error.message)
                        .filter(|t| *t != turn)
                        .or_else(|| self.native_running.clone());
                    self.stop_running_foreign(target);
                    return;
                }
                // Codex names the turn it runs when the one GOAT steered into is not it (a turn
                // listed as running that ended, e.g. killed): steer into that one instead.
                let active = active_turn_in_mismatch(&error.message).filter(|t| *t != turn);
                let refused_steer = match active {
                    Some(active) => {
                        self.native_running = Some(active);
                        None
                    }
                    None => Some(turn),
                };
                if let Some(dispatch) = self.dispatch.as_mut() {
                    dispatch.phase = DispatchPhase::Guarding {
                        listed: false,
                        quiet_wait: None,
                        refused_steer,
                        recheck: None,
                        failed_reads: 0,
                    };
                }
                for inbound in early {
                    Box::pin(self.handle_inbound(inbound)).await;
                }
                self.advance_dispatch().await;
            }
            // Codex may have taken it: never sent again.
            Err(error) => {
                self.finish_dispatch(TurnStartResult::Unknown {
                    reason: error.to_string(),
                });
                for inbound in early {
                    Box::pin(self.handle_inbound(inbound)).await;
                }
            }
        }
    }

    /// A start stopped while it was going into a turn GOAT did not start: stop that turn (once
    /// it is known, not settled, and no turn of GOAT's runs), pausing the goal first when it is
    /// active.
    fn stop_running_foreign(&mut self, target: Option<String>) {
        if let Some(target) = target
            && self.owned.is_none()
            && !self.settled.contains(&target)
        {
            self.native_running = Some(target.clone());
            self.stopped_turns.insert(target.clone());
            let targets = vec![(self.codex_thread.clone(), target)];
            if self.goal_active {
                self.spawn_goal_pause(targets);
            } else {
                self.spawn_interrupts(targets);
            }
        }
    }

    /// The session allowance a request's answers record into: this thread's, or a native
    /// subagent thread's own.
    fn allowance_for(&mut self, subagent_thread: Option<&str>) -> &mut SessionAllowance {
        match subagent_thread {
            Some(thread) => self
                .subagent_allowances
                .entry(thread.to_string())
                .or_default(),
            None => &mut self.allowance,
        }
    }

    fn on_request(&mut self, id: RpcId, request: ServerRequest) {
        let turn = request.turn_id().map(str::to_string);
        let owned_turn = self.owned.as_ref().map(|o| o.turn_id.clone());
        // v1 approvalOwnerCodexTurn (CodexAdapterV2.ts:485-498, 3590): a native subagent's request
        // belongs to the GOAT turn its work runs under, which v1 reparents to the parent thread's
        // active turn (CodexSubagents.reparent). With no GOAT turn running it is a session-level
        // request (EngineEvent::SessionRequestOpened), so the host still shows it.
        let subagent_thread = (request.thread_id() != self.codex_thread
            && self.subagents.is_known(request.thread_id()))
        .then(|| request.thread_id().to_string());
        // v1: requests are handled in the context of the active turn they name (elicitations
        // without a turn use the thread's active turn).
        let context = match (&turn, &owned_turn) {
            _ if subagent_thread.is_some() => Some(owned_turn.clone()),
            (Some(t), Some(o)) if t == o => Some(Some(o.clone())),
            (None, Some(o)) if matches!(request, ServerRequest::Elicitation(_)) => {
                Some(Some(o.clone()))
            }
            _ => None,
        };
        let Some(in_turn) = context else {
            match request {
                ServerRequest::Elicitation(_) => {
                    let _ = self.conn.respond(&id, json!({ "action": "cancel" }));
                }
                other => {
                    let _ = self.conn.respond_error(
                        &id,
                        &RpcError {
                            code: INTERNAL_ERROR,
                            message: format!(
                                "No active Codex turn context for {} turn {}.",
                                other.method(),
                                turn.as_deref().unwrap_or("?")
                            ),
                            data: None,
                        },
                    );
                }
            }
            return;
        };
        // A request for the turn GOAT started proves it runs: its TurnStarted comes first, also
        // when the request is answered here without reaching the host (full-access approval).
        if in_turn.is_some() {
            self.announce();
        }
        // The waiting item names the GOAT turn it shows in; a session-level one names the
        // subagent's own turn.
        let turn_id = in_turn.clone().or_else(|| turn.clone()).unwrap_or_default();
        let mode = self.runtime_mode.clone();
        let key = format!("codex:{}:{id}", self.process_generation);
        let request_id = RequestId::new(key.clone());
        let ordinal = self
            .owned
            .as_ref()
            .filter(|_| in_turn.is_some())
            .map(|o| o.ordinal)
            .unwrap_or(0);
        let now = now_ms();
        let (item, kind, pending_kind) = match request {
            ServerRequest::CommandApproval(p) => {
                if approvals::full_access_accepts_command(mode.clone(), &p) {
                    let _ = self.conn.respond(&id, json!({ "decision": "accept" }));
                    return;
                }
                if self
                    .allowance_for(subagent_thread.as_deref())
                    .kinds_for(mode)
                    .contains(&ProviderRequestKind::Command)
                {
                    let _ = self
                        .conn
                        .respond(&id, json!({ "decision": "acceptForSession" }));
                    return;
                }
                let native = p.approval_id.clone().unwrap_or_else(|| p.item_id.clone());
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &native,
                    &request_id,
                    ordinal,
                    now,
                );
                let item = approvals::approval_item(
                    &ctx,
                    ProviderRequestKind::Command,
                    approvals::command_prompt(&p),
                    p.reason.as_deref(),
                    None,
                    None,
                );
                (item, RequestKind::Approval, PendingKind::Command)
            }
            ServerRequest::FileChangeApproval(p) => {
                if self
                    .allowance_for(subagent_thread.as_deref())
                    .kinds_for(mode)
                    .contains(&ProviderRequestKind::FileChange)
                {
                    let _ = self
                        .conn
                        .respond(&id, json!({ "decision": "acceptForSession" }));
                    return;
                }
                let changes = self
                    .file_change_kinds
                    .get(&p.item_id)
                    .cloned()
                    .unwrap_or_default();
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &p.item_id,
                    &request_id,
                    ordinal,
                    now,
                );
                let item = approvals::approval_item(
                    &ctx,
                    ProviderRequestKind::FileChange,
                    approvals::file_change_prompt(&changes, p.grant_root.as_deref()),
                    p.reason.as_deref(),
                    None,
                    None,
                );
                (item, RequestKind::Approval, PendingKind::FileChange)
            }
            ServerRequest::PermissionsApproval(p) => {
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &p.item_id,
                    &request_id,
                    ordinal,
                    now,
                );
                let item = approvals::approval_item(
                    &ctx,
                    approvals::request_kind_from_permissions(&p.permissions),
                    approvals::permissions_prompt(&p.permissions),
                    p.reason.as_deref(),
                    None,
                    None,
                );
                (
                    item,
                    RequestKind::Approval,
                    PendingKind::Permissions {
                        requested: p.permissions.clone(),
                    },
                )
            }
            ServerRequest::UserInput(p) => {
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &p.item_id,
                    &request_id,
                    ordinal,
                    now,
                );
                let (item, ids) =
                    approvals::user_input_item(&ctx, &p.questions, subagent_thread.is_some());
                (item, RequestKind::Question, PendingKind::UserInput { ids })
            }
            ServerRequest::Elicitation(p) => {
                if mode == RuntimeMode::FullAccess {
                    let auto = approvals::elicitation::auto_approve(&p.raw);
                    if auto["action"] == "accept" {
                        let _ = self.conn.respond(&id, auto);
                        return;
                    }
                }
                let native = if p.mode.as_deref() == Some("url") {
                    p.elicitation_id
                        .clone()
                        .unwrap_or_else(|| format!("mcp-elicitation:{}", p.server_name))
                } else {
                    format!("mcp-elicitation:{}", p.server_name)
                };
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &native,
                    &request_id,
                    ordinal,
                    now,
                );
                let accept = approvals::elicitation::response(&p.raw, RequestOutcome::Accept);
                if p.mode.as_deref() == Some("url") {
                    let (app_name, options) = approvals::elicitation::describe(&p.raw);
                    let url = p
                        .raw
                        .get("url")
                        .and_then(Value::as_str)
                        .filter(|u| !u.trim().is_empty());
                    let prompt = match (p.message.as_deref(), url) {
                        (Some(msg), Some(u)) if !msg.trim().is_empty() => {
                            Some(format!("{msg}\n{u}"))
                        }
                        (Some(msg), _) if !msg.trim().is_empty() => Some(msg.to_owned()),
                        (_, Some(u)) => Some(u.to_owned()),
                        _ => Some(format!("{} requested confirmation.", p.server_name)),
                    };
                    let item = approvals::approval_item(
                        &ctx,
                        ProviderRequestKind::McpElicitation,
                        prompt,
                        None,
                        Some(app_name),
                        Some(options),
                    );
                    (item, RequestKind::Approval, PendingKind::ElicitationUrl)
                } else if !matches!(&accept, Ok(v) if v["action"] == "accept") {
                    let fallback = p
                        .message
                        .as_deref()
                        .unwrap_or("MCP server requested input.");
                    let questions = approvals::elicitation::form_questions(&p.raw, fallback);
                    if !questions.is_empty() {
                        let item = approvals::elicitation_form_item(&ctx, questions);
                        (
                            item,
                            RequestKind::Question,
                            PendingKind::ElicitationForm { raw: p.raw.clone() },
                        )
                    } else {
                        let (app_name, options) = approvals::elicitation::describe(&p.raw);
                        let item = approvals::approval_item(
                            &ctx,
                            ProviderRequestKind::McpElicitation,
                            p.message.clone(),
                            None,
                            Some(app_name),
                            Some(options),
                        );
                        (item, RequestKind::Approval, PendingKind::ElicitationUrl)
                    }
                } else {
                    let (app_name, options) = approvals::elicitation::describe(&p.raw);
                    let item = approvals::approval_item(
                        &ctx,
                        ProviderRequestKind::McpElicitation,
                        p.message.clone(),
                        None,
                        Some(app_name),
                        Some(options),
                    );
                    (
                        item,
                        RequestKind::Approval,
                        PendingKind::Elicitation { raw: p.raw.clone() },
                    )
                }
            }
        };
        if in_turn.is_some()
            && let Some(owned) = self.owned.as_mut()
        {
            owned.ordinal += 1;
        }
        self.idle_deadline = None;
        self.pending.insert(
            key.clone(),
            Pending {
                rpc_id: id,
                kind: pending_kind,
                allowance_epoch: self.allowance_epoch,
                subagent_thread,
            },
        );
        let summary = approvals::summary(&item);
        self.emit(match in_turn {
            Some(turn_id) => EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id: Some(item.id.clone()),
                kind,
                summary,
                item: Some(Box::new(item)),
            },
            None => EngineEvent::SessionRequestOpened {
                key,
                item_id: Some(item.id.clone()),
                kind,
                summary,
                item: Some(Box::new(item)),
            },
        });
    }

    // ---- internal completions ----

    async fn on_internal(&mut self, internal: Internal) {
        match internal {
            Internal::GoalRead { revision, result } => {
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
                }
                if revision != self.goal_revision {
                    return;
                }
                if let Ok(value) = result
                    && let Some(goal) = value.get("goal").and_then(provider_goal)
                {
                    self.goal_active = goal.as_ref().is_some_and(|goal| {
                        goal.status == goat2_contracts::ProviderGoalStatus::Active
                    });
                    self.observe_goal(goal);
                    if !self.goal_active && !self.goal_activating {
                        self.release_hold();
                    }
                }
            }
            Internal::GoalActivated { generation, result } => {
                // As with TurnsListed and ConfigRead, apply queued notifications first so the
                // RPC answer wins over frames read before it. A notification read after the
                // answer but already queued can also be drained here (the same ordering limit).
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
                }
                let stopped = self.stopped_goal_activations.remove(&generation);
                if generation != self.goal_activation_generation {
                    if stopped && !matches!(result, Err(CallError::Rpc(_))) {
                        self.spawn_goal_pause(Vec::new());
                    }
                    return;
                }
                self.goal_activating = false;
                if stopped {
                    if matches!(result, Err(CallError::Rpc(_))) {
                        self.note("goal_activation", "Goal activation failed after Stop");
                        self.flush_goal();
                    } else {
                        self.spawn_goal_pause(Vec::new());
                    }
                    return;
                }
                match result {
                    Ok(value)
                        if value.pointer("/goal/status").and_then(Value::as_str)
                            == Some("active") =>
                    {
                        self.goal_active = true;
                        if let Some(goal) = value.get("goal").and_then(provider_goal) {
                            self.held_goal = Some(goal);
                        }
                        self.flush_goal();
                        if self.goal_activation_stopped && self.goal_active {
                            self.spawn_goal_pause(Vec::new());
                        }
                        if !self.goal_active {
                            self.release_hold();
                        }
                        if self.goal_active
                            && let Some(owned) = self.owned.as_mut()
                            && let Some((_, until)) = &mut owned.hold
                        {
                            *until = Instant::now() + self.options.goal_continuation_grace;
                        }
                    }
                    _ => {
                        self.flush_goal();
                        self.goal_active = false;
                        self.goal_activation_failure_notice();
                        self.release_hold();
                        self.note(
                            "goal_activation",
                            "Goal activation failed or returned a malformed response",
                        );
                    }
                }
            }
            Internal::GoalControlAnswer {
                attempt,
                mutation,
                result,
            } => {
                // Match the other RPC answer handlers: queued frames are applied before the
                // answer, including the same possible post-answer frames described above.
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
                }
                let command = match self.dispatch.as_ref() {
                    Some(Dispatch {
                        attempt: current,
                        phase: DispatchPhase::GoalRead { command },
                        ..
                    }) if *current == attempt && !mutation => *command,
                    Some(Dispatch {
                        attempt: current,
                        phase: DispatchPhase::GoalMutation { command },
                        ..
                    }) if *current == attempt && mutation => *command,
                    _ => return,
                };
                let value = match result {
                    Ok(value) => value,
                    Err(error) => {
                        let reason = format!("Goal command failed: {error}");
                        let result = if mutation && !matches!(error, CallError::Rpc(_)) {
                            TurnStartResult::Unknown { reason }
                        } else {
                            TurnStartResult::Declined { reason }
                        };
                        self.finish_dispatch(result);
                        return;
                    }
                };
                if !mutation {
                    let Some(goal) = value.get("goal") else {
                        self.finish_dispatch(TurnStartResult::Declined {
                            reason: "Malformed goal read".into(),
                        });
                        return;
                    };
                    if !goal.is_null()
                        && (!matches!(
                            goal.get("status").and_then(Value::as_str),
                            Some(
                                "active"
                                    | "paused"
                                    | "blocked"
                                    | "usageLimited"
                                    | "budgetLimited"
                                    | "complete"
                            )
                        ) || goal.get("objective").and_then(Value::as_str).is_none())
                    {
                        self.finish_dispatch(TurnStartResult::Declined {
                            reason: "Malformed goal read".into(),
                        });
                        return;
                    }
                    // v1 CodexTurnStartGuard.ts:113-137 classifies unknown turns and waits for
                    // stopped turns. Goal commands conservatively refuse both until the thread
                    // is quiet, avoiding a goal mutation while that classification is uncertain.
                    if matches!(command, GoalControl::SetPaused | GoalControl::Resume)
                        && (self.thread_active || self.native_running.is_some() || self.resume_busy)
                    {
                        self.finish_dispatch(TurnStartResult::RefusedUnowned {
                            reason: "Codex is still running a turn; send /goal again when it ends."
                                .into(),
                        });
                        return;
                    }
                    if matches!(command, GoalControl::Show) {
                        if let Some(goal) = provider_goal(goal) {
                            self.publish_goal(goal);
                        }
                        let text = if goal.is_null() {
                            "No goal is set.".into()
                        } else {
                            format!(
                                "Goal {}: {}",
                                match goal["status"].as_str().expect("validated") {
                                    "usageLimited" => "usage limited",
                                    "budgetLimited" => "budget limited",
                                    status => status,
                                },
                                goal["objective"].as_str().expect("validated")
                            )
                        };
                        self.complete_goal_control(text);
                    } else if goal.is_null()
                        && matches!(command, GoalControl::Pause | GoalControl::Resume)
                    {
                        self.publish_goal(None);
                        self.complete_goal_control("No goal is set.".into());
                    } else if matches!(command, GoalControl::Resume) {
                        if let Some(dispatch) = self.dispatch.as_mut() {
                            dispatch.phase = DispatchPhase::Guarding {
                                listed: false,
                                quiet_wait: None,
                                refused_steer: None,
                                recheck: None,
                                failed_reads: 0,
                            };
                        }
                        self.advance_dispatch().await;
                    } else {
                        if let Some(dispatch) = self.dispatch.as_mut() {
                            let command =
                                if matches!(command, GoalControl::SetPaused) && !goal.is_null() {
                                    GoalControl::SetClear
                                } else {
                                    command
                                };
                            dispatch.phase = DispatchPhase::GoalMutation { command };
                        }
                        self.spawn_goal_control(true);
                    }
                } else {
                    if matches!(command, GoalControl::SetClear) {
                        if value.get("cleared").and_then(Value::as_bool).is_none() {
                            self.finish_dispatch(TurnStartResult::Unknown {
                                reason: "Malformed goal clear response".into(),
                            });
                            return;
                        }
                        self.held_goal = Some(None);
                        if let Some(dispatch) = self.dispatch.as_mut() {
                            dispatch.phase = DispatchPhase::GoalMutation {
                                command: GoalControl::SetPaused,
                            };
                        }
                        self.spawn_goal_control(true);
                        return;
                    }
                    if matches!(command, GoalControl::SetPaused) {
                        if value.pointer("/goal/status").and_then(Value::as_str) != Some("paused") {
                            self.finish_dispatch(TurnStartResult::Unknown {
                                reason: "Malformed goal set response".into(),
                            });
                            return;
                        }
                        if let Some(goal) = value.get("goal").and_then(provider_goal) {
                            self.held_goal = Some(goal);
                        }
                        self.goal_active = false;
                        if let Some(dispatch) = self.dispatch.as_mut() {
                            dispatch.phase = DispatchPhase::Guarding {
                                listed: false,
                                quiet_wait: None,
                                refused_steer: None,
                                recheck: None,
                                failed_reads: 0,
                            };
                        }
                        self.advance_dispatch().await;
                        return;
                    }
                    let text = match command {
                        GoalControl::Clear => match value.get("cleared").and_then(Value::as_bool) {
                            Some(true) => "Goal cleared.",
                            Some(false) => "No goal is set.",
                            None => {
                                self.finish_dispatch(TurnStartResult::Unknown {
                                    reason: "Malformed goal clear response".into(),
                                });
                                return;
                            }
                        },
                        GoalControl::Pause
                            if value.pointer("/goal/status").and_then(Value::as_str)
                                == Some("paused") =>
                        {
                            "Goal paused."
                        }
                        _ => {
                            self.finish_dispatch(TurnStartResult::Unknown {
                                reason: "Malformed goal pause response".into(),
                            });
                            return;
                        }
                    };
                    self.goal_active = false;
                    match command {
                        GoalControl::Clear => self.publish_goal(None),
                        GoalControl::Pause => {
                            if let Some(goal) = value.get("goal").and_then(provider_goal) {
                                self.publish_goal(goal);
                            }
                        }
                        _ => {}
                    }
                    self.complete_goal_control(text.into());
                }
            }
            Internal::DirectGoalControlAnswered {
                id,
                generation,
                goal_rev,
                action,
                host_turn,
                result,
            } => {
                use goat2_contracts::GoalControlAction;
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
                }
                let Some(reply) = self.direct_goals.remove(&id) else {
                    return;
                };
                match action {
                    GoalControlAction::Resume => {
                        let stopped = self.stopped_goal_activations.remove(&generation)
                            || self.goal_activation_stopped;
                        if generation == self.goal_activation_generation {
                            self.goal_activating = false;
                            self.goal_activation_stopped = false;
                        }
                        if stopped {
                            if !matches!(result, Err(CallError::Rpc(_))) {
                                self.spawn_goal_pause(Vec::new());
                            }
                            self.owned.take_if(|o| {
                                host_turn.as_deref() == Some(o.host_turn.as_str())
                                    && o.hold.is_some()
                            });
                            self.flush_goal();
                            let _ = reply.send(Err(EngineError::NotAllowed(
                                "Goal resume was interrupted.".into(),
                            )));
                            return;
                        }
                        match result {
                            Ok(value) => {
                                let parsed_goal = value.get("goal").and_then(provider_goal);
                                if value.pointer("/goal/status").and_then(Value::as_str)
                                    == Some("active")
                                {
                                    // Preserve any newer non-active goal state observed in the
                                    // drained inbound batch instead of forcing goal_active=true.
                                    let drained_non_active =
                                        self.goal_revision != goal_rev && !self.goal_active;
                                    let drained_goal = drained_non_active
                                        .then(|| self.held_goal.clone())
                                        .flatten();
                                    if !drained_non_active {
                                        self.goal_active = true;
                                        if let Some(goal) = parsed_goal.clone() {
                                            self.held_goal = Some(goal);
                                        }
                                    }
                                    self.flush_goal();
                                    if !self.goal_active {
                                        if self.owned.as_ref().is_some_and(|o| {
                                            host_turn.as_deref() == Some(o.host_turn.as_str())
                                                && o.hold.is_some()
                                                && !o.announced.get()
                                        }) {
                                            // Unstarted hold: drop silently so no spurious
                                            // TurnFinished is emitted when no host run is armed.
                                            self.owned = None;
                                        } else {
                                            self.release_hold();
                                        }
                                    }
                                    if self.goal_active
                                        && let Some(owned) = self.owned.as_mut()
                                        && host_turn.as_deref() == Some(owned.host_turn.as_str())
                                        && let Some((_, until)) = &mut owned.hold
                                    {
                                        *until =
                                            Instant::now() + self.options.goal_continuation_grace;
                                    }
                                    let still_owned = self.owned.as_ref().is_some_and(|o| {
                                        host_turn.as_deref() == Some(o.host_turn.as_str())
                                    });
                                    let finished_in_drain = self
                                        .last_finished_host_turn
                                        .as_deref()
                                        .is_some_and(|t| host_turn.as_deref() == Some(t));
                                    let resumed_turn_id = if still_owned || finished_in_drain {
                                        host_turn
                                    } else {
                                        None
                                    };
                                    let reported_goal = if let Some(goal) = drained_goal {
                                        redact_goal(&self.redact, goal)
                                    } else {
                                        redact_goal(&self.redact, parsed_goal.flatten())
                                    };
                                    let cleared = drained_non_active && reported_goal.is_none();
                                    let _ =
                                        reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                                            goal: reported_goal,
                                            cleared,
                                            resumed_turn_id,
                                        }));
                                } else if let Some(goal) = parsed_goal {
                                    self.goal_active = false;
                                    self.held_goal = Some(goal.clone());
                                    self.flush_goal();
                                    self.owned.take_if(|o| {
                                        host_turn.as_deref() == Some(o.host_turn.as_str())
                                            && o.hold.is_some()
                                    });
                                    let _ =
                                        reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                                            goal: redact_goal(&self.redact, goal),
                                            cleared: false,
                                            resumed_turn_id: None,
                                        }));
                                } else {
                                    self.goal_active = false;
                                    self.flush_goal();
                                    self.owned.take_if(|o| {
                                        host_turn.as_deref() == Some(o.host_turn.as_str())
                                            && o.hold.is_some()
                                    });
                                    let _ = reply.send(Err(EngineError::Transport(
                                        "Malformed goal set response".into(),
                                    )));
                                }
                            }
                            Err(error) => {
                                self.goal_active = false;
                                self.flush_goal();
                                self.owned.take_if(|o| {
                                    host_turn.as_deref() == Some(o.host_turn.as_str())
                                        && o.hold.is_some()
                                });
                                let _ = reply.send(Err(EngineError::Transport(format!(
                                    "Goal resume failed: {error}"
                                ))));
                            }
                        }
                    }
                    GoalControlAction::Pause => match result {
                        Ok(value)
                            if value.pointer("/goal/status").and_then(Value::as_str)
                                == Some("paused") =>
                        {
                            self.goal_active = false;
                            let goal = value.get("goal").and_then(provider_goal).flatten();
                            self.held_goal = None;
                            self.publish_goal(goal.clone());
                            self.release_hold();
                            let _ = reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                                goal: redact_goal(&self.redact, goal),
                                cleared: false,
                                resumed_turn_id: None,
                            }));
                        }
                        Ok(_) => {
                            let _ = reply.send(Err(EngineError::Transport(
                                "Malformed goal pause response".into(),
                            )));
                        }
                        Err(error) => {
                            let _ = reply.send(Err(EngineError::Transport(format!(
                                "Goal pause failed: {error}"
                            ))));
                        }
                    },
                    GoalControlAction::Clear => match result {
                        Ok(value) => {
                            if let Some(cleared) = value.get("cleared").and_then(Value::as_bool) {
                                self.goal_active = false;
                                self.held_goal = None;
                                self.publish_goal(None);
                                self.release_hold();
                                let _ = reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                                    goal: None,
                                    cleared,
                                    resumed_turn_id: None,
                                }));
                            } else {
                                let _ = reply.send(Err(EngineError::Transport(
                                    "Malformed goal clear response".into(),
                                )));
                            }
                        }
                        Err(error) => {
                            let _ = reply.send(Err(EngineError::Transport(format!(
                                "Goal clear failed: {error}"
                            ))));
                        }
                    },
                }
            }
            Internal::TurnsListed { status_gen, result } => {
                // Notifications Codex sent before answering the list are queued: apply them
                // first, so the list is judged against the state at its answer (v1 re-checks
                // after the list, CodexTurnStartGuard.ts:78-86).
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
                }
                let list = result
                    .ok()
                    .and_then(|value| serde_json::from_value::<TurnsListResponse>(value).ok())
                    // The schema requires every turn's status; one without it cannot be judged.
                    .filter(|list| list.data.iter().all(|turn| turn.status.is_some()));
                if status_gen != self.status_gen {
                    // A status or turn notification came after the list was asked for (so after
                    // the open answer too): the live status is current and settles a busy
                    // resume. As v1 re-checks after the list (CodexTurnStartGuard.ts:78-86), the
                    // listed turn counts only while the thread is still working.
                    self.resume_busy = false;
                    if self.thread_active
                        && self.native_running.is_none()
                        && let Some(list) = list
                    {
                        self.native_running = list
                            .data
                            .into_iter()
                            .find(|t| t.status == Some(TurnStatusWire::InProgress))
                            .map(|t| t.id);
                    }
                    self.advance_dispatch().await;
                    return;
                }
                match list {
                    Some(list) => {
                        // Only a readable list settles a busy resume.
                        self.resume_busy = false;
                        if self.native_running.is_none() {
                            self.native_running = list
                                .data
                                .into_iter()
                                .find(|t| t.status == Some(TurnStatusWire::InProgress))
                                .map(|t| t.id);
                        }
                    }
                    None if self.resume_busy && self.native_running.is_none() => {
                        // v1 classify: busy with no turn named is "unknown" and fails closed;
                        // the busy resume stays unsettled, so a retry lists again.
                        self.finish_dispatch(TurnStartResult::RefusedUnowned {
                            reason: "Codex reported this conversation busy and its turns could not be listed, so this could not start. Try again when that turn ends.".into(),
                        });
                        return;
                    }
                    None => {}
                }
                self.advance_dispatch().await;
            }
            Internal::TurnStartAnswered {
                attempt,
                ticket,
                result,
            } => {
                self.on_turn_start_answer(attempt, ticket, result).await;
            }
            Internal::CompactAnswered {
                attempt,
                ticket,
                result,
            } => {
                if !self.dispatch.as_ref().is_some_and(|d| {
                    d.attempt == attempt && d.compact && matches!(d.phase, DispatchPhase::Sending)
                }) {
                    return;
                }
                match result {
                    Ok(_) => {
                        let turn = self.early.iter().find_map(|inbound| match inbound {
                            Inbound::Notification(Notification::TurnStarted(n))
                                if n.thread_id == self.codex_thread =>
                            {
                                Some(n.turn.id.clone())
                            }
                            _ => None,
                        });
                        if let Some(turn) = turn {
                            self.on_turn_start_answer(
                                attempt,
                                ticket,
                                Ok(json!({"turn":{"id":turn,"status":"inProgress"}})),
                            )
                            .await;
                        } else if let Some(dispatch) = self.dispatch.as_mut() {
                            dispatch.phase = DispatchPhase::CompactWaiting {
                                ticket,
                                deadline: Instant::now() + Duration::from_secs(30),
                            };
                        }
                    }
                    Err(CallError::Rpc(error)) => {
                        self.finish_dispatch(TurnStartResult::Declined {
                            reason: error.message,
                        });
                        for inbound in std::mem::take(&mut self.early) {
                            Box::pin(self.handle_inbound(inbound)).await;
                        }
                    }
                    Err(error) => {
                        self.finish_dispatch(TurnStartResult::Unknown {
                            reason: error.to_string(),
                        });
                        self.exit("Codex compaction outcome is unknown", false)
                            .await;
                    }
                }
            }
            Internal::ConfigRead {
                attempt,
                summary,
                native_code_mode,
            } => {
                // What Codex sent before answering config/read is queued: apply it first.
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
                }
                if let Some(has_native_code_mode) = native_code_mode
                    && self.native_code_mode_reported != Some(has_native_code_mode)
                {
                    self.native_code_mode_reported = Some(has_native_code_mode);
                    self.emit(EngineEvent::NativeCodeModeDetected {
                        has_native_code_mode,
                        source: "codex_config_read".into(),
                    });
                }
                let current = self.dispatch.as_ref().is_some_and(|d| {
                    d.attempt == attempt && matches!(d.phase, DispatchPhase::Configuring)
                });
                if !current {
                    return;
                }
                if self.thread_active || self.native_running.is_some() || self.resume_busy {
                    // A turn GOAT does not own appeared while the setting was read: judge the
                    // start again before anything is sent (v1 CodexTurnStartGuard.ts:113-116).
                    if let Some(dispatch) = self.dispatch.as_mut() {
                        dispatch.phase = DispatchPhase::Guarding {
                            listed: false,
                            quiet_wait: None,
                            refused_steer: None,
                            recheck: None,
                            failed_reads: 0,
                        };
                    }
                    self.advance_dispatch().await;
                    return;
                }
                self.send_configured_turn_start(attempt, summary);
            }
            Internal::UsageRead { generation, read } => {
                // A failed or timed-out read changes nothing (no status field yet, lane C C5-17).
                if let Some(read) = read {
                    self.usage.on_read(generation, read);
                    let instance = goat2_contracts::ProviderInstanceId::new(self.instance.clone());
                    if let Some(usage) = self.usage.changed(&instance, now_ms()) {
                        self.emit(EngineEvent::ProviderUsage { usage });
                    }
                }
            }
            Internal::AdoptAnswered {
                attempt,
                ticket,
                result,
            } => self.on_adopt_answer(attempt, ticket, result).await,
            Internal::StatusRead { status_gen, quiet } => {
                // Codex reports the thread quiet and nothing newer arrived since the read: the
                // turn the start waits for no longer runs (a stale list entry).
                let waiting = matches!(
                    &self.dispatch,
                    Some(Dispatch {
                        phase: DispatchPhase::Guarding {
                            refused_steer: Some(_),
                            ..
                        },
                        ..
                    })
                );
                if !waiting {
                    return;
                }
                if quiet == Some(true) && status_gen == self.status_gen {
                    self.thread_active = false;
                    self.resume_busy = false;
                    self.native_running = None;
                    self.advance_dispatch().await;
                    return;
                }
                // A read that failed or did not answer counts; one that answered resets the count.
                // Codex that cannot report its thread at all for that long gets the start
                // declined: nothing was sent, so the input waits for the person (review r2 P1).
                let mut give_up = false;
                if let Some(Dispatch {
                    phase: DispatchPhase::Guarding { failed_reads, .. },
                    ..
                }) = self.dispatch.as_mut()
                {
                    if quiet.is_none() {
                        *failed_reads += 1;
                        give_up = *failed_reads >= FOREIGN_TURN_READ_FAILURES;
                    } else {
                        *failed_reads = 0;
                    }
                }
                if give_up {
                    self.finish_dispatch(TurnStartResult::Declined {
                        reason: "Codex is running a turn GOAT did not start and could not report whether it is still running, so this message was not sent. Send it again.".into(),
                    });
                }
            }
            Internal::GoalPaused { goal } => {
                self.goal_pausing = self.goal_pausing.saturating_sub(1);
                match goal
                    .as_ref()
                    .and_then(|g| g.get("status"))
                    .and_then(Value::as_str)
                {
                    Some(status) => {
                        self.goal_active = status == "active";
                        if let Some(goal) = goal.as_ref().and_then(provider_goal) {
                            self.held_goal = None;
                            self.publish_goal(goal);
                        }
                    }
                    // Codex may continue the goal; a turn it starts is stopped as an orphan while
                    // the goal reads active.
                    None => self.note(
                        "goal_pause",
                        "thread/goal/set paused failed or did not answer within 500 ms",
                    ),
                }
            }
            Internal::SteerAnswered { steer, result } => {
                let Some(mut waiting) = self.steers.remove(&steer) else {
                    return;
                };
                let answer = match result {
                    Ok(value) => {
                        if value.get("turnId").and_then(Value::as_str).is_some() {
                            SteerResult::Accepted
                        } else {
                            // Codex accepted something GOAT cannot confirm (v1 treats it as maybe-taken).
                            self.decode_failure("turn/steer answered without a turnId")
                                .await;
                            SteerResult::Unknown {
                                reason: "Codex answered the steer with a body GOAT cannot read"
                                    .into(),
                            }
                        }
                    }
                    Err(CallError::Rpc(error)) => SteerResult::Declined {
                        reason: error.message,
                    },
                    Err(error) => SteerResult::Unknown {
                        reason: error.to_string(),
                    },
                };
                let accepted = matches!(answer, SteerResult::Accepted);
                if let Some(reply) = waiting.reply.take() {
                    let _ = reply.send(answer);
                }
                if accepted
                    && let Some(cid) = waiting.inputs.first().map(|i| i.input_id.to_string())
                {
                    let input_ids: Vec<InputId> =
                        waiting.inputs.iter().map(|i| i.input_id.clone()).collect();
                    let completed_now =
                        if let Some(owned) = self.owned.as_mut().filter(|o| {
                            o.host_turn == waiting.turn_id || o.turn_id == waiting.turn_id
                        }) {
                            if owned.consumed_client_ids.remove(&cid) {
                                Some((owned.host_turn.clone(), input_ids))
                            } else {
                                owned.accepted_steers.insert(cid, input_ids);
                                None
                            }
                        } else {
                            None
                        };
                    if let Some((turn_id, input_ids)) = completed_now {
                        self.emit(EngineEvent::SteerUpdated {
                            turn_id,
                            input_ids,
                            status: SteerStatus::Completed,
                        });
                    }
                }
            }
        }
    }

    async fn on_turn_start_answer(
        &mut self,
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    ) {
        if self.dispatch.as_ref().map(|d| d.attempt) != Some(attempt) {
            return;
        }
        let early = std::mem::take(&mut self.early);
        match result {
            Ok(value) => match value.pointer("/turn/id").and_then(Value::as_str) {
                Some(turn) => {
                    let started = value.pointer("/turn/status").and_then(Value::as_str)
                        == Some("inProgress")
                        || self.native_running.as_deref() == Some(turn);
                    if self.native_running.as_deref() == Some(turn) {
                        self.native_running = None;
                    }
                    let run_id = self
                        .dispatch
                        .as_ref()
                        .and_then(|d| d.settings.run_id.clone());
                    let activate_goal = self.dispatch.as_ref().is_some_and(|d| d.activate_goal);
                    // GOAT stopped this start before Codex answered: the turn is stopping from
                    // the moment it is known, so it is never announced (review r1 P1).
                    let interrupt = std::mem::take(&mut self.interrupt_pending);
                    self.owned = Some(Owned {
                        turn_id: turn.to_string(),
                        host_turn: turn.to_string(),
                        hold: None,
                        retry_attempt: None,
                        started,
                        interrupting: interrupt,
                        ordinal: 0,
                        ticket,
                        run_id,
                        announced: std::cell::Cell::new(false),
                        positions: HashMap::new(),
                        outputs: HashMap::new(),
                        completed: HashSet::new(),
                        accepted_steers: HashMap::new(),
                        consumed_client_ids: HashSet::new(),
                    });
                    if started {
                        self.announce();
                    }
                    if activate_goal && !interrupt {
                        self.goal_activating = true;
                        self.goal_activation_stopped = false;
                        self.goal_activation_generation += 1;
                        let generation = self.goal_activation_generation;
                        let conn = self.conn.clone();
                        let internal = self.internal.clone();
                        let thread = self.codex_thread.clone();
                        tokio::spawn(async move {
                            // P0-01.8: ungated on purpose; goal set carries only the goal's
                            // status, never GOAT's context (turn/start additionalContext only).
                            let result = conn
                                .request_value(
                                    "thread/goal/set",
                                    &json!({"threadId": thread, "status": "active"}),
                                )
                                .await;
                            let _ = internal.send(Internal::GoalActivated { generation, result });
                        });
                    }
                    self.finish_dispatch(TurnStartResult::Accepted {
                        turn_id: turn.to_string(),
                    });
                    if interrupt {
                        let turn = turn.to_string();
                        let _ = self.interrupt(&turn);
                    }
                }
                None => {
                    self.finish_dispatch(TurnStartResult::Unknown {
                        reason: "Codex answered turn/start with a body GOAT cannot read".into(),
                    });
                    self.decode_failure("turn/start answered without a turn id")
                        .await;
                    return;
                }
            },
            // P0-01.8: the gate refused the write; nothing reached Codex and nothing is retried
            // here (the host sends again without the withdrawn memory, or on a fresh session).
            Err(CallError::SendRefused) => self.finish_dispatch(TurnStartResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            }),
            Err(CallError::Rpc(error)) => self.finish_dispatch(TurnStartResult::Declined {
                reason: error.message,
            }),
            Err(error) => self.finish_dispatch(TurnStartResult::Unknown {
                reason: error.to_string(),
            }),
        }
        for inbound in early {
            Box::pin(self.handle_inbound(inbound)).await;
        }
    }

    async fn decode_failure(&mut self, what: &str) {
        self.exit(&format!("{what}; GOAT stopped the Codex process"), false)
            .await;
    }

    // ---- timers ----

    async fn on_timer(&mut self) {
        let now = Instant::now();
        if matches!(&self.dispatch, Some(Dispatch { phase: DispatchPhase::CompactWaiting { deadline, .. }, .. }) if now >= *deadline)
        {
            self.finish_dispatch(TurnStartResult::Unknown {
                reason: "Codex accepted compaction but did not report its turn".into(),
            });
            self.exit("Codex did not report the compaction turn", false)
                .await;
            return;
        }
        if self.stop_deadline.is_some_and(|at| now >= at) {
            self.stop_deadline = None;
            self.exit(
                "the stop did not finish within the grace period; GOAT ended the Codex process",
                false,
            )
            .await;
            return;
        }
        let due: Vec<String> = self
            .late_stops
            .iter()
            .filter(|(_, at)| now >= **at)
            .map(|(turn, _)| turn.clone())
            .collect();
        for turn in due {
            // Ended: nothing to stop. Running and not ended within the grace: end the process.
            // Running means Codex named it (turn/started) or reports the thread active with no
            // other turn it named and no run of GOAT's (the late answer said it started). Not
            // running (queued, or the thread idle): it costs nothing yet; look again a grace later.
            let running = self.native_running.as_deref() == Some(turn.as_str())
                || (self.native_running.is_none() && self.owned.is_none() && self.thread_active);
            if self.settled.contains(&turn) {
                self.late_stops.remove(&turn);
            } else if running {
                self.late_stops.clear();
                self.exit(
                    "the stop did not finish within the grace period; GOAT ended the Codex process",
                    false,
                )
                .await;
                return;
            } else {
                self.late_stops.insert(turn, now + self.options.stop_grace);
            }
        }
        // The goal's next turn did not start within the grace: the goal is paused, so Codex does
        // not continue it unowned, and the run ends as its last turn did (v1 pauseClaimedGoal,
        // CodexAdapterV2.ts:5562-5620).
        if self
            .owned
            .as_ref()
            .and_then(|o| o.hold.as_ref())
            .is_some_and(|(_, until)| now >= *until)
        {
            if self.goal_active {
                self.spawn_goal_pause(Vec::new());
            }
            self.settle_hold(None);
        }
        if self.idle_deadline.is_some_and(|at| now >= at) {
            self.idle_deadline = None;
            if !self.is_quiet() {
                // Became busy after the clock was armed; the loop re-arms once quiet again.
                return;
            }
            if self.resume_busy {
                // The resume answered busy and nothing has settled it yet: list turns instead of
                // stopping; a running turn keeps the process, an idle thread re-arms the clock.
                self.spawn_turns_list();
                return;
            }
            self.exit("idle", true).await;
            return;
        }
        let quiet_due = matches!(
            &self.dispatch,
            Some(Dispatch {
                phase: DispatchPhase::Guarding {
                    quiet_wait: Some((_, at)),
                    ..
                },
                ..
            }) if now >= *at
        );
        if quiet_due {
            self.advance_dispatch().await;
        }
        let interval = self.options.foreign_turn_recheck;
        if let Some(Dispatch {
            phase: DispatchPhase::Guarding {
                recheck: Some(at), ..
            },
            ..
        }) = self.dispatch.as_mut()
            && now >= *at
        {
            *at = now + interval;
            self.spawn_status_read();
        }
        let expired: Vec<u64> = self
            .steers
            .iter()
            .filter(|(_, s)| s.start_deadline.is_some_and(|at| now >= at))
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            if let Some(mut s) = self.steers.remove(&id)
                && let Some(reply) = s.reply.take()
            {
                let _ = reply.send(SteerResult::Declined {
                    reason: "the turn has not started in Codex, so the steer was not sent".into(),
                });
            }
        }
    }

    // ---- exit ----

    /// End the process once: close open requests, answer waiting calls, kill the group, emit
    /// Exited (v1 CodexAppServerExit.ts: the session ends and the next open starts a fresh one).
    async fn exit(&mut self, reason: &str, orderly: bool) {
        if self.exited {
            return;
        }
        self.clear_start_hold();
        self.exited = true;
        let keys: Vec<String> = self.pending.drain().map(|(key, _)| key).collect();
        for key in keys {
            self.emit(EngineEvent::RequestClosed { key });
        }
        // Only a start that wrote turn/start may have reached Codex; one still guarding or
        // reading its settings sent nothing (host: Declined holds the inputs for a safe retry).
        let sent = self.dispatch.as_ref().is_some_and(|d| d.goal_mutated)
            || matches!(
                self.dispatch.as_ref().map(|d| &d.phase),
                Some(
                    DispatchPhase::Sending
                        | DispatchPhase::CompactWaiting { .. }
                        | DispatchPhase::Adopting { .. }
                )
            );
        self.finish_dispatch(if sent {
            TurnStartResult::Unknown {
                reason: reason.to_string(),
            }
        } else {
            TurnStartResult::Declined {
                reason: reason.to_string(),
            }
        });
        for (_, reply) in self.direct_goals.drain() {
            let _ = reply.send(Err(EngineError::Transport(reason.to_string())));
        }
        for (_, mut steer) in self.steers.drain() {
            if let Some(reply) = steer.reply.take() {
                // A steer still waiting for its turn's native start was never written.
                let reason = reason.to_string();
                let _ = reply.send(if steer.start_deadline.is_some() {
                    SteerResult::Declined { reason }
                } else {
                    SteerResult::Unknown { reason }
                });
            }
        }
        // Subagents still working end with the process (as ACP's do; v1 ends them interrupted
        // when their work stops).
        for emit in self.subagents.end_all() {
            self.emit_subagent(emit);
        }
        self.conn.close_input();
        if let Some(mut child) = self.child.take() {
            if orderly {
                child.shutdown().await;
            } else {
                child.terminate_group().await;
            }
        }
        self.emit(EngineEvent::Exited {
            reason: reason.to_string(),
        });
    }
}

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
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thr-mcp-1"),
            engine: EngineConfig {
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
            resume,
            mcp: McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-session-token-0123456789".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: servers,
            native_subagent_limit: None,
            skills: Default::default(),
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
        let mut spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::new("th-skills"),
            engine: EngineConfig {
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
            resume: None,
            mcp: McpEndpoint {
                url: "http://127.0.0.1:1/mcp".into(),
                bearer_token: "tok".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        };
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
