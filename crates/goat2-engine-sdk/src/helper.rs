//! Driver over `apps/engine-helper`: one Node helper process per thread (own process group,
//! `nice` +10), spoken to with the JSONL shape in `apps/engine-helper/PROTOCOL.md`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use goat2_contracts::{
    ChatAttachment, CredentialOwner, EngineDriver, EngineItemLocator, EngineRef, InputId, ItemId,
    ProviderAuthMethod, ProviderAuthPhase, ProviderAuthState, ProviderCapabilities,
    ProviderInstanceId, ProviderProbeResult, ProviderSetup, ProviderUsageSnapshot, RequestKind,
    ServerProviderState, ThreadId, TurnItem,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
    Instructions, LaunchSpec, ProbeOptions, ProbeOutcome, ProbeUsageUpdate, ProviderTarget,
    RequestAnswer, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec, SteerResult, SteerStatus,
    TurnOutcome, TurnSettings, TurnStartResult,
};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::catalog::ProbeCatalogUpdate;
use crate::helper_redaction::{HelperEventRedactor, HelperRedaction};
use crate::jsonl::{CallError, Connection, Dialect, Inbound, RemoteError};
use crate::process::{ChildProcess, Launch, group_rss_bytes_of};

const PROTOCOL_VERSION: u64 = 1;
/// Starting an engine can include starting its own server (OpenCode) or loading a large SDK.
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(90);
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// P0-01.8: how long the helper may take to withdraw a session's memory (OpenCode 2 bounds its
/// server write at 10 s too).
const WITHDRAW_MEMORY_TIMEOUT: Duration = Duration::from_secs(10);
/// A probe's skills or slash commands that do not decode (never the engine's own text).
const UNREADABLE_CATALOG: &str =
    "The engine reported skills or slash commands GOAT could not read.";
const LOG_TAIL_LINES: usize = 200;

/// The engines the helper runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HelperEngine {
    Cursor,
    Opencode,
    Muse,
    /// The scripted test engine (`apps/engine-helper/src/engines/fake.ts`).
    Fake,
}

impl HelperEngine {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Cursor => "cursor",
            Self::Opencode => "opencode",
            Self::Muse => "muse",
            Self::Fake => "fake",
        }
    }

    /// The helper engine for a driver kind, if the helper runs it.
    pub fn for_driver(driver: &EngineDriver) -> Option<Self> {
        match driver {
            EngineDriver::Cursor => Some(Self::Cursor),
            EngineDriver::Opencode => Some(Self::Opencode),
            EngineDriver::Muse => Some(Self::Muse),
            _ => None,
        }
    }
}

/// V8 old-space ceiling of the shipped engine helper, one process per Cursor, OpenCode or Muse thread
/// (PERF-P1-04). Idle it holds about 9 MB of heap; the SDK's session and transcripts grow it. Past the ceiling the
/// helper dies with V8's out-of-memory error and only that thread's run ends.
pub const ENGINE_HELPER_HEAP_MB: u32 = 1024;

/// How to start the helper: a Node binary and the helper's entry file.
#[derive(Debug, Clone)]
pub struct HelperLaunch {
    pub node: PathBuf,
    /// Node flags before the entry: the shipped helper's heap ceiling ([ENGINE_HELPER_HEAP_MB]).
    pub node_args: Vec<OsString>,
    pub entry: PathBuf,
    /// Extra variables for the helper process (test fakes, `NODE_OPTIONS`).
    pub env: Vec<(OsString, OsString)>,
}

impl HelperLaunch {
    pub fn new(node: impl Into<PathBuf>, entry: impl Into<PathBuf>) -> Self {
        Self {
            node: node.into(),
            node_args: Vec::new(),
            entry: entry.into(),
            env: Vec::new(),
        }
    }

    /// `GOAT2_ENGINE_HELPER_ENTRY` (required) and `GOAT2_ENGINE_HELPER_NODE` (default `node`),
    /// as lane G's app bundle sets them. `GOAT2_ENGINE_HELPER_RUN_AS_NODE=1` (the Dev app uses its
    /// Electron binary as Node) sets `ELECTRON_RUN_AS_NODE=1` on the helper child only; the host's
    /// own env never carries it, so Electron apps that agents launch keep working.
    /// Without `GOAT2_ENGINE_HELPER_ENTRY` (a headless install: nothing sets it), the helper and Node the
    /// server archive ships beside the host are used (`engine-helper/dist/main.js`, `node/bin/node`).
    pub fn from_env() -> Option<Self> {
        Self::from_parts(
            std::env::var_os("GOAT2_ENGINE_HELPER_ENTRY"),
            std::env::var_os("GOAT2_ENGINE_HELPER_NODE"),
            std::env::var_os("GOAT2_ENGINE_HELPER_RUN_AS_NODE"),
            goat2_engine_api::process::current_exe_dir().as_deref(),
        )
    }

    /// [Self::from_env] over explicit values; `exe_dir` is the host's own folder.
    fn from_parts(
        entry: Option<OsString>,
        node: Option<OsString>,
        run_as_node: Option<OsString>,
        exe_dir: Option<&Path>,
    ) -> Option<Self> {
        let node = node.filter(|value| !value.is_empty());
        let (entry, node) = match entry {
            Some(entry) => (entry, node.unwrap_or_else(|| "node".into())),
            None => {
                let dir = exe_dir?;
                let entry = goat2_engine_api::process::bundled_helper_entry(dir, "engine-helper")?;
                let node = node
                    .or_else(|| {
                        goat2_engine_api::process::bundled_node(dir).map(PathBuf::into_os_string)
                    })
                    .unwrap_or_else(|| "node".into());
                (entry.into_os_string(), node)
            }
        };
        let mut launch = Self::new(node, entry);
        launch.node_args = vec![goat2_engine_api::process::node_heap_limit_arg(
            ENGINE_HELPER_HEAP_MB,
        )];
        if run_as_node.is_some_and(|value| value == "1") {
            launch = launch.with_env("ELECTRON_RUN_AS_NODE", "1");
        }
        Some(launch)
    }

    pub fn with_env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }
}

/// [EngineFactory] for one helper engine.
pub struct HelperFactory {
    engine: HelperEngine,
    driver: EngineDriver,
    launch: HelperLaunch,
    attachments: Option<AttachmentResolver>,
    /// Private host data folder (instance-scoped credentials such as Cursor OAuth).
    data_dir: Option<PathBuf>,
    /// Capabilities the engine reported from its last successful probe (v1 OpenCode: the selected
    /// generation's flags, driver.ts "Hot reads use the last successful probe"). None = static.
    probed_capabilities: Arc<std::sync::Mutex<Option<ProviderCapabilities>>>,
    /// Active sign-in flows by provider instance; at most one runs per instance.
    auth_flows: Arc<AuthFlows>,
}

/// Finds the saved file of an attachment; the host knows the thread folder (same shape as lane
/// B's `goat2-engine-codex` resolver, v1 `resolveAttachmentPath`). `None` = not found.
pub type AttachmentResolver =
    Arc<dyn Fn(&ThreadId, &ChatAttachment) -> Option<PathBuf> + Send + Sync>;

impl HelperFactory {
    /// A factory for a real engine; `None` when the helper does not run this driver.
    pub fn new(driver: EngineDriver, launch: HelperLaunch) -> Option<Self> {
        let engine = HelperEngine::for_driver(&driver)?;
        Some(Self {
            engine,
            driver,
            launch,
            attachments: None,
            data_dir: None,
            probed_capabilities: Arc::default(),
            auth_flows: Arc::default(),
        })
    }

    /// The scripted fake engine, reporting as `driver` (tests).
    pub fn fake(driver: EngineDriver, launch: HelperLaunch) -> Self {
        Self {
            engine: HelperEngine::Fake,
            driver,
            launch,
            attachments: None,
            data_dir: None,
            probed_capabilities: Arc::default(),
            auth_flows: Arc::default(),
        }
    }

    /// Resolve attachment files so the helper gets an absolute `path` for each one it can find.
    pub fn with_attachment_resolver(mut self, resolver: AttachmentResolver) -> Self {
        self.attachments = Some(resolver);
        self
    }

    /// Set the host's private data directory for instance-scoped stored credentials (e.g. Cursor OAuth).
    pub fn with_data_dir(mut self, data_dir: PathBuf) -> Self {
        self.data_dir = Some(data_dir);
        self
    }

    /// Instance credential file path: private instance home when set, else under `data_dir/provider-auth/`.
    /// Cursor only; never logged or exposed on wire frames (goat2-engine-api ProviderTarget rule).
    fn credential_path(&self, instance_id: Option<&str>, home: Option<&Path>) -> Option<PathBuf> {
        if !matches!(self.engine, HelperEngine::Cursor) {
            return None;
        }
        if let Some(home) = home {
            return Some(home.join("cursor-auth.json"));
        }
        let data_dir = self.data_dir.as_ref()?;
        let id = instance_id.unwrap_or(self.engine.wire_name());
        Some(
            data_dir
                .join("provider-auth")
                .join(encode_path_segment(id))
                .join("cursor.json"),
        )
    }

    fn auth_target_params(&self, target: &ProviderTarget) -> Value {
        let credential_path = self
            .credential_path(Some(target.instance_id.as_str()), target.home.as_deref())
            .map(|p| p.to_string_lossy().into_owned());
        json!({
            "protocol": PROTOCOL_VERSION,
            "engine": self.engine.wire_name(),
            "instanceId": target.instance_id,
            "credentialPath": credential_path,
            "launch": launch_json(target.launch.as_ref()),
        })
    }

    /// Start a helper process with its stdio connected. A session's helper asks for its own
    /// memory-limited scope (`memory_limit`, PERF-P1-07); auth, probe and text helpers do not.
    fn spawn(
        &self,
        cwd: Option<PathBuf>,
        memory_limit: goat2_engine_api::agent_memory_limit::MemoryLimit,
    ) -> Result<Spawned, EngineError> {
        let mut launch = Launch::new(&self.launch.node);
        launch.args.extend(self.launch.node_args.iter().cloned());
        let mut launch = launch.arg(&self.launch.entry).without_host_identity();
        launch.cwd = cwd;
        launch.memory_limit = memory_limit;
        launch.env_set.extend(self.launch.env.iter().cloned());
        let mut process = ChildProcess::spawn(&launch).map_err(|error| {
            EngineError::Unavailable(format!(
                "engine helper could not start ({}): {error}",
                self.launch.node.display()
            ))
        })?;
        let (Some(stdin), Some(stdout)) = (process.take_stdin(), process.take_stdout()) else {
            process.kill_group();
            return Err(EngineError::StartFailed(
                "engine helper has no stdio".into(),
            ));
        };
        let (connection, inbound) = Connection::start(stdin, stdout, HelperDialect);
        let client = Client {
            connection,
            next_id: AtomicU64::new(1),
        };
        Ok((process, client, inbound))
    }

    fn initialize_params(&self, spec: &SessionSpec) -> Value {
        let resume = spec
            .resume
            .as_ref()
            .filter(|reference| reference.driver == self.driver)
            .map(|reference| reference.id.clone());
        let instructions = spec.instructions.as_ref().map(|instructions| {
            json!({
                "appendSystemPrompt": instructions.append_system_prompt,
                "firstMessagePreamble": instructions.first_message_preamble,
            })
        });
        let launch = launch_json_with_skills(spec.launch(), &spec.skills);
        let skills = skills_json(&spec.skills);
        let instance_id = spec
            .instance
            .as_ref()
            .map(|target| target.instance_id.as_str())
            .unwrap_or(spec.engine.provider_instance_id.as_str());
        let credential_path = self
            .credential_path(
                Some(instance_id),
                spec.instance
                    .as_ref()
                    .and_then(|target| target.home.as_deref()),
            )
            .map(|p| p.to_string_lossy().into_owned());
        let mut params = json!({
            "protocol": PROTOCOL_VERSION,
            "engine": self.engine.wire_name(),
            "threadId": spec.thread_id,
            "cwd": spec.engine.cwd,
            "resume": resume,
            "modelSelection": spec.engine.model_selection,
            "runtimeMode": safe_runtime_mode(&spec.engine.runtime_mode),
            "mcp": { "url": spec.mcp.url, "bearerToken": spec.mcp.bearer_token },
            "instructions": instructions,
            "launch": launch,
            "instanceId": instance_id,
            "credentialPath": credential_path,
        });
        if let Some(skills_value) = skills
            && let Value::Object(map) = &mut params
        {
            map.insert("skills".into(), skills_value);
        }
        let external_mcp_servers: Vec<Value> = spec
            .external_mcp_servers
            .iter()
            .filter(|server| !server.is_reserved_goat_name())
            .map(|server| match &server.transport {
                goat2_engine_api::ExternalMcpTransport::Stdio { command, args, env } => json!({
                    "name": server.name,
                    "providerName": server.provider_name,
                    "transport": "stdio",
                    "command": command,
                    "args": args,
                    "env": env,
                }),
                goat2_engine_api::ExternalMcpTransport::Http { url, headers } => json!({
                    "name": server.name,
                    "providerName": server.provider_name,
                    "transport": "http",
                    "url": url,
                    "headers": headers,
                }),
            })
            .collect();
        if !external_mcp_servers.is_empty()
            && let Value::Object(map) = &mut params
        {
            map.insert(
                "externalMcpServers".into(),
                Value::Array(external_mcp_servers),
            );
        }
        if let Some(limit) = spec.native_subagent_limit
            && let Value::Object(map) = &mut params
        {
            map.insert("nativeSubagentLimit".into(), json!(limit));
        }
        if let Some(target) = spec.instance.as_ref() {
            insert_external_server(
                &mut params,
                target.server_url.as_deref(),
                target.server_password.as_deref(),
            );
        }
        params
    }

    fn probe_params(
        &self,
        instance_id: Option<&str>,
        home: Option<&Path>,
        launch: Option<&LaunchSpec>,
        server_url: Option<&str>,
        server_password: Option<&str>,
    ) -> Value {
        let credential_path = self
            .credential_path(instance_id, home)
            .map(|p| p.to_string_lossy().into_owned());
        let mut params = json!({
            "protocol": PROTOCOL_VERSION,
            "engine": self.engine.wire_name(),
            "cwd": Value::Null,
            "launch": launch_json(launch),
            "instanceId": instance_id,
            "credentialPath": credential_path,
        });
        insert_external_server(&mut params, server_url, server_password);
        params
    }

    fn generate_text_params(
        &self,
        target: &ProviderTarget,
        request: &goat2_engine_api::TextGenerationRequest,
    ) -> Value {
        let credential_path = self
            .credential_path(Some(target.instance_id.as_str()), target.home.as_deref())
            .map(|p| p.to_string_lossy().into_owned());
        let timeout_ms = u64::try_from(request.timeout.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        let mut params = json!({
            "protocol": PROTOCOL_VERSION,
            "engine": self.engine.wire_name(),
            "model": request.model,
            "reasoningEffort": request.reasoning_effort,
            "prompt": request.prompt,
            "outputSchema": request.output_schema,
            "cwd": request.cwd.to_string_lossy(),
            "timeoutMs": timeout_ms,
            "launch": launch_json(target.launch.as_ref()),
            "instanceId": target.instance_id,
            "credentialPath": credential_path,
        });
        insert_external_server(
            &mut params,
            target.server_url.as_deref(),
            target.server_password.as_deref(),
        );
        params
    }
}

fn sanitize_opt_string(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn sanitize_probe_result(mut probe: ProviderProbeResult) -> ProviderProbeResult {
    probe.version = sanitize_opt_string(probe.version);
    probe.installed_version = probe.installed_version.map(sanitize_opt_string);
    probe.binary_path = sanitize_opt_string(probe.binary_path);
    probe.message = sanitize_opt_string(probe.message);
    probe.auth.auth_type = sanitize_opt_string(probe.auth.auth_type);
    probe.auth.label = sanitize_opt_string(probe.auth.label);
    probe.auth.email = sanitize_opt_string(probe.auth.email);
    probe.auth.profile_id = sanitize_opt_string(probe.auth.profile_id);
    probe.auth.workspace_id = sanitize_opt_string(probe.auth.workspace_id);
    probe.auth.endpoint = sanitize_opt_string(probe.auth.endpoint);
    probe
}

/// Attach optional external-server fields (`serverUrl` and, only when `serverUrl` is present,
/// `serverPassword`) to helper RPC payloads. Never logs or formats `server_password`.
fn insert_external_server(
    params: &mut Value,
    server_url: Option<&str>,
    server_password: Option<&str>,
) {
    let Some(url) = server_url.map(str::trim).filter(|u| !u.is_empty()) else {
        return;
    };
    let Value::Object(map) = params else {
        return;
    };
    map.insert("serverUrl".into(), Value::String(url.to_owned()));
    if let Some(password) = server_password.filter(|p| !p.is_empty()) {
        map.insert("serverPassword".into(), Value::String(password.to_owned()));
    }
}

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
    /// memory a live session keeps outside the gated writes ([HelperSession::withdraw_memory]):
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
        let redaction = Arc::new(HelperRedaction::from_spec(&spec));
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
            redactor: HelperEventRedactor::new(Arc::clone(&redaction)),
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
        let redaction = HelperRedaction::from_server_password(server_password, home);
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
        let redaction = HelperRedaction::from_server_password(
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

type Spawned = (ChildProcess, Client, mpsc::UnboundedReceiver<Inbound>);

/// Percent-encode a provider instance id for a single directory segment so no path traversal is possible.
fn encode_path_segment(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    if out.is_empty() {
        "default".to_owned()
    } else {
        out
    }
}

fn next_auth_flow_id() -> String {
    static NEXT_FLOW: AtomicU64 = AtomicU64::new(1);
    let seq = NEXT_FLOW.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("cursor-auth-{}-{nanos}-{seq}", std::process::id())
}

fn is_terminal_auth_phase(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
    )
}

fn terminal_auth_state(
    instance_id: &ProviderInstanceId,
    flow_id: Option<String>,
    phase: ProviderAuthPhase,
    message: &str,
) -> ProviderAuthState {
    ProviderAuthState {
        instance_id: instance_id.clone(),
        phase,
        flow_id,
        authorization_url: None,
        expires_at: None,
        message: Some(message.to_owned()),
        methods: None,
        interaction: Some(None),
        credential_owner: Some(CredentialOwner::T3),
    }
}

fn scrub_auth_state(state: &mut ProviderAuthState) {
    HelperRedaction::default().scrub_opt_string(&mut state.message);
}

fn auth_error(error: CallError) -> EngineError {
    let redaction = HelperRedaction::default();
    match error {
        CallError::Remote(RemoteError { code, message }) => {
            let message = redaction.scrub_text(&message);
            match code.as_deref() {
                Some("unsupported") => EngineError::Unsupported(message),
                Some("unavailable") => EngineError::Unavailable(message),
                _ => EngineError::StartFailed(message),
            }
        }
        CallError::Transport(reason) => EngineError::Transport(format!(
            "engine helper exited before answering: {}",
            redaction.scrub_text(&reason)
        )),
        CallError::Timeout(after) => {
            EngineError::Transport(format!("engine helper did not answer within {after:?}"))
        }
        other @ (CallError::SendRefused | CallError::NotSent(_)) => {
            EngineError::Transport(redaction.scrub_text(&other.to_string()))
        }
    }
}

struct AuthFlow {
    id: String,
    instance_id: ProviderInstanceId,
    client: Arc<Client>,
    process: Arc<tokio::sync::Mutex<Option<ChildProcess>>>,
    updates: Mutex<Option<mpsc::UnboundedSender<ProviderAuthState>>>,
}

/// Ensures a flow taken out of `AuthFlows` still kills its helper process group if the calling
/// async task is cancelled before `shutdown_process().await` finishes.
struct KillOnDrop(Option<Arc<AuthFlow>>);

impl KillOnDrop {
    fn new(flow: Arc<AuthFlow>) -> Self {
        Self(Some(flow))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(flow) = self.0.take() {
            flow.kill_sync();
        }
    }
}

impl AuthFlow {
    fn ended(&self) -> bool {
        self.updates.lock().map(|u| u.is_none()).unwrap_or(true)
    }

    fn publish(&self, state: ProviderAuthState) {
        let Ok(mut updates) = self.updates.lock() else {
            return;
        };
        let Some(sender) = updates.as_ref() else {
            return;
        };
        let terminal = is_terminal_auth_phase(&state.phase);
        let _ = sender.send(state);
        if terminal {
            *updates = None;
        }
    }

    async fn shutdown_process(&self) {
        let process = self.process.lock().await.take();
        if let Some(mut process) = process {
            let _ = self
                .client
                .call("shutdown", json!({}), SHUTDOWN_TIMEOUT)
                .await;
            self.client.connection.close_input().await;
            process.shutdown().await;
        }
    }

    async fn cancel_and_shutdown(self: &Arc<Self>, target: &ProviderTarget) {
        let mut kill_guard = KillOnDrop::new(Arc::clone(self));
        if !self.ended() {
            let _ = self
                .client
                .call(
                    "auth.cancel",
                    json!({
                        "protocol": PROTOCOL_VERSION,
                        "engine": HelperEngine::Cursor.wire_name(),
                        "instanceId": target.instance_id,
                        "credentialPath": Value::Null,
                        "launch": launch_json(target.launch.as_ref()),
                        "flowId": self.id,
                    }),
                    SHUTDOWN_TIMEOUT,
                )
                .await;
            self.publish(terminal_auth_state(
                &self.instance_id,
                Some(self.id.clone()),
                ProviderAuthPhase::Cancelled,
                "Cursor sign-in was cancelled.",
            ));
        }
        self.shutdown_process().await;
        kill_guard.disarm();
    }

    fn kill_sync(&self) {
        self.publish(terminal_auth_state(
            &self.instance_id,
            Some(self.id.clone()),
            ProviderAuthPhase::Cancelled,
            "Cursor sign-in was cancelled.",
        ));
        if let Ok(mut guard) = self.process.try_lock()
            && let Some(mut process) = guard.take()
        {
            process.kill_group();
        }
    }
}

#[derive(Default)]
struct AuthFlows {
    flows: Mutex<HashMap<String, Arc<AuthFlow>>>,
}

impl AuthFlows {
    fn replace(&self, instance_id: &str, flow: Arc<AuthFlow>) -> Option<Arc<AuthFlow>> {
        self.flows
            .lock()
            .ok()
            .and_then(|mut flows| flows.insert(instance_id.to_owned(), flow))
    }

    fn take_matching(&self, instance_id: &str, flow_id: &str) -> Option<Arc<AuthFlow>> {
        let mut flows = self.flows.lock().ok()?;
        if flows.get(instance_id).is_some_and(|f| f.id == flow_id) {
            flows.remove(instance_id)
        } else {
            None
        }
    }

    fn take_instance(&self, instance_id: &str) -> Option<Arc<AuthFlow>> {
        self.flows
            .lock()
            .ok()
            .and_then(|mut flows| flows.remove(instance_id))
    }

    fn kill_all(&self) {
        let flows: Vec<Arc<AuthFlow>> = match self.flows.lock() {
            Ok(mut flows) => flows.drain().map(|(_, flow)| flow).collect(),
            Err(poisoned) => poisoned
                .into_inner()
                .drain()
                .map(|(_, flow)| flow)
                .collect(),
        };
        for flow in flows {
            flow.kill_sync();
        }
    }
}

impl Drop for AuthFlows {
    fn drop(&mut self) {
        self.kill_all();
    }
}

async fn watch_helper_auth(
    flows: Weak<AuthFlows>,
    flow: Arc<AuthFlow>,
    mut inbound: mpsc::UnboundedReceiver<Inbound>,
) {
    while let Some(message) = inbound.recv().await {
        match message {
            Inbound::Record(record) => {
                if let Some(event) = record.get("event")
                    && event.get("type").and_then(Value::as_str) == Some("auth_state")
                    && let Some(raw_state) = event.get("state")
                    && let Ok(mut state) =
                        serde_json::from_value::<ProviderAuthState>(raw_state.clone())
                {
                    if state.flow_id.as_deref() != Some(flow.id.as_str()) {
                        continue;
                    }
                    scrub_auth_state(&mut state);
                    let terminal = is_terminal_auth_phase(&state.phase);
                    flow.publish(state);
                    if terminal {
                        if let Some(flows) = flows.upgrade() {
                            flows.take_matching(flow.instance_id.as_str(), &flow.id);
                        }
                        flow.shutdown_process().await;
                        return;
                    }
                }
            }
            Inbound::Closed(_) => break,
        }
    }
    if !flow.ended() {
        flow.publish(terminal_auth_state(
            &flow.instance_id,
            Some(flow.id.clone()),
            ProviderAuthPhase::Failed,
            "Cursor sign-in failed unexpectedly. Start sign-in again.",
        ));
    }
    if let Some(flows) = flows.upgrade() {
        flows.take_matching(flow.instance_id.as_str(), &flow.id);
    }
    flow.shutdown_process().await;
}

/// The helper's own sign-in message (an `auth_required` event, fixed engine text) written before
/// initialize failed. The reader forwards events in stdout order and resolves the failed call only
/// after them, so it is already queued. A failed start has no event stream, so the host learns
/// that sign-in is needed only from the start failure.
fn reported_sign_in(
    inbound: &mut mpsc::UnboundedReceiver<Inbound>,
    redaction: &HelperRedaction,
) -> Option<String> {
    let mut found = None;
    while let Ok(message) = inbound.try_recv() {
        if let Inbound::Record(record) = message
            && let Some(event) = record.get("event")
            && event.get("type").and_then(Value::as_str) == Some("auth_required")
        {
            let text = event
                .get("message")
                .and_then(Value::as_str)
                .map(|text| {
                    redaction
                        .scrub_text(text)
                        .chars()
                        .take(200)
                        .collect::<String>()
                })
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| "sign-in required".into());
            found = Some(text);
        }
    }
    found
}

fn start_error(error: CallError, redaction: &HelperRedaction) -> EngineError {
    match error {
        CallError::Remote(RemoteError { code, message }) => {
            let message = redaction.scrub_text(&message);
            match code.as_deref() {
                Some("unavailable") => EngineError::Unavailable(message),
                _ => EngineError::StartFailed(message),
            }
        }
        CallError::Transport(reason) => {
            // The helper died before answering (usually Node missing a module or a bad entry
            // path). Its stderr is never quoted: it can carry prompts, tokens or launch
            // environment values no scrub reliably recognises, and the host stores reasons.
            EngineError::StartFailed(format!(
                "engine helper exited before answering: {}",
                redaction.scrub_text(&reason)
            ))
        }
        CallError::Timeout(after) => {
            EngineError::StartFailed(format!("engine did not start within {after:?}"))
        }
        CallError::SendRefused => EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into()),
        CallError::NotSent(reason) => EngineError::StartFailed(format!(
            "engine helper was not initialized: {}",
            redaction.scrub_text(&reason)
        )),
    }
}

/// Helper responses: `{id: number, result}` or `{id: number, error: {code, message}}`.
struct HelperDialect;

impl Dialect for HelperDialect {
    fn response(&self, record: &Value) -> Option<(String, Result<Value, RemoteError>)> {
        let id = record.get("id")?.as_u64()?;
        if let Some(result) = record.get("result") {
            return Some((id.to_string(), Ok(result.clone())));
        }
        let error = record.get("error")?;
        Some((
            id.to_string(),
            Err(RemoteError {
                code: error
                    .get("code")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("engine helper error")
                    .to_string(),
            }),
        ))
    }
}

struct Client {
    connection: Arc<Connection>,
    next_id: AtomicU64,
}

impl Client {
    async fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = json!({ "id": id, "method": method, "params": params });
        self.connection.call(id.to_string(), &frame, timeout).await
    }

    /// [Self::call] under `gate` when there is one ([Connection::call_gated]).
    async fn call_maybe_gated(
        &self,
        method: &str,
        params: Value,
        gate: Option<Arc<dyn SendGate>>,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        let Some(gate) = gate else {
            return self.call(method, params, timeout).await;
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = json!({ "id": id, "method": method, "params": params });
        self.connection
            .call_gated(id.to_string(), &frame, gate, timeout)
            .await
    }
}

struct HelperSession {
    thread_id: ThreadId,
    attachments: Option<AttachmentResolver>,
    client: Client,
    process: tokio::sync::Mutex<ChildProcess>,
    pgid: u32,
    logs: Arc<Mutex<VecDeque<String>>>,
    /// P0-01.8: the gate the session was started with (its instructions carry GOAT memory). The
    /// helper holds those instructions and hands them to the provider with turn starts (Cursor
    /// and Muse prepend them to the first prompt, OpenCode 1.x sends them as `system` with
    /// every prompt, OpenCode 2 writes them to the session's instructions entry before every
    /// turn), so a `turn.start` the host passes no gate for goes through this one.
    gate: Option<Arc<dyn SendGate>>,
    /// P0-01.8: the factory's [EngineFactory::send_gate_support] for this driver.
    send_gate_support: bool,
    /// Some when the engine takes unread steers back if the helper dies (initialize answered
    /// unreadSteersCancelledOnExit): accepted steers are recorded for [Translator::cancel_unread].
    steers: Option<Arc<Mutex<SteerLedger>>>,
    /// Per-session Rust-side secret redactor applied to RPC replies, errors, logs, and events.
    redaction: Arc<HelperRedaction>,
}

/// Sent and accepted steers per turn and the inputs the helper already settled with steer_updated. A
/// turn's entries go at its turn_finished (every accepted steer is settled before it).
#[derive(Default)]
struct SteerLedger {
    /// Steers sent (or accepted) per turn, each under a token so a refused one can be dropped.
    accepted: HashMap<String, Vec<(u64, Vec<InputId>)>>,
    next_token: u64,
    settled: HashMap<String, HashSet<InputId>>,
}

impl HelperSession {
    /// The helper's recent `log` lines (diagnostics only).
    #[allow(dead_code)]
    fn recent_logs(&self) -> Vec<String> {
        self.logs
            .lock()
            .map(|logs| logs.iter().cloned().collect())
            .unwrap_or_default()
    }
}

/// Inputs as the helper reads them: each attachment gains `path` (absolute, or null when the
/// file cannot be found).
fn safe_runtime_mode(mode: &goat2_contracts::RuntimeMode) -> &goat2_contracts::RuntimeMode {
    match mode {
        goat2_contracts::RuntimeMode::Unknown(_) => &goat2_contracts::RuntimeMode::ApprovalRequired,
        mode => mode,
    }
}

fn unsupported_attachment(inputs: &[EngineInput]) -> Option<String> {
    inputs
        .iter()
        .flat_map(|input| &input.attachments)
        .find_map(|attachment| {
            if let goat2_contracts::ChatAttachmentType::Unknown(kind) = &attachment.kind {
                Some(format!("Unsupported attachment type: {kind}"))
            } else {
                None
            }
        })
}

fn inputs_json(
    inputs: &[EngineInput],
    thread: &ThreadId,
    resolver: Option<&AttachmentResolver>,
) -> Value {
    Value::Array(
        inputs
            .iter()
            .map(|input| {
                let attachments: Vec<Value> = input
                    .attachments
                    .iter()
                    .map(|attachment| {
                        let mut value = serde_json::to_value(attachment).unwrap_or(Value::Null);
                        let path = resolver
                            .and_then(|resolve| resolve(thread, attachment))
                            .map(|path| path.to_string_lossy().into_owned());
                        if let Value::Object(map) = &mut value {
                            map.insert("path".into(), json!(path));
                        }
                        value
                    })
                    .collect();
                json!({
                    "inputId": input.input_id,
                    "text": input.text,
                    "attachments": attachments,
                })
            })
            .collect(),
    )
}

fn settings_json(settings: &TurnSettings) -> Value {
    json!({
        "modelSelection": settings.model_selection,
        "runtimeMode": safe_runtime_mode(&settings.runtime_mode),
        "interactionMode": settings.interaction_mode,
    })
}

/// Map a `turn.start` / `turn.continue` answer. A request the helper rejected outright never
/// reached the engine (Declined); a transport failure may have (Unknown).
fn turn_start_result(
    answer: Result<Value, CallError>,
    redaction: &HelperRedaction,
) -> TurnStartResult {
    match answer {
        Ok(result) => match status_reason(&result) {
            (status, _) if status == "accepted" => {
                match result.get("turnId").and_then(Value::as_str) {
                    Some(turn_id) => TurnStartResult::Accepted {
                        turn_id: turn_id.to_string(),
                    },
                    None => TurnStartResult::Unknown {
                        reason: "engine accepted the turn without a turn id".into(),
                    },
                }
            }
            (status, reason) if status == "declined" => TurnStartResult::Declined {
                reason: redaction.scrub_text(&reason),
            },
            (status, reason) if status == "refused_unowned" => TurnStartResult::RefusedUnowned {
                reason: redaction.scrub_text(&reason),
            },
            (_, reason) => TurnStartResult::Unknown {
                reason: redaction.scrub_text(&reason),
            },
        },
        Err(CallError::Remote(remote)) => TurnStartResult::Declined {
            reason: redaction.scrub_text(&remote.message),
        },
        // P0-01.8: refused by the send gate, or never written: nothing reached the helper.
        Err(CallError::SendRefused) => TurnStartResult::Declined {
            reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
        },
        Err(CallError::NotSent(reason)) => TurnStartResult::Declined {
            reason: redaction.scrub_text(&reason),
        },
        Err(error) => TurnStartResult::Unknown {
            reason: redaction.scrub_text(&error.to_string()),
        },
    }
}

/// The `launch` field the helper reads (InitializeParams and ProbeParams): null for the default.
fn launch_json(launch: Option<&LaunchSpec>) -> Value {
    match launch {
        Some(launch) => json!({
            "binary": launch.binary.as_ref().map(|path| path.to_string_lossy().into_owned()),
            "args": launch.args,
            "env": launch.env,
        }),
        None => Value::Null,
    }
}

/// Merges allowlisted safe skill env vars into `launch.env` for session initialization (explicit
/// instance launch env wins on conflict). Returns `Value::Null` when neither launch nor safe
/// skill env is present.
fn launch_json_with_skills(
    launch: Option<&LaunchSpec>,
    skills: &goat2_engine_api::SessionSkills,
) -> Value {
    let safe_env = skills.safe_env();
    if safe_env.is_empty() {
        return launch_json(launch);
    }
    let mut merged_env = std::collections::BTreeMap::new();
    for (k, v) in safe_env {
        merged_env.insert(k, v);
    }
    if let Some(launch) = launch {
        for (k, v) in &launch.env {
            merged_env.insert(k.clone(), v.clone());
        }
        json!({
            "binary": launch.binary.as_ref().map(|path| path.to_string_lossy().into_owned()),
            "args": launch.args,
            "env": merged_env,
        })
    } else {
        json!({
            "binary": Value::Null,
            "args": Vec::<String>::new(),
            "env": merged_env,
        })
    }
}

/// Optional `skills` payload forwarded to engine-helper on `initialize` when non-empty.
fn skills_json(skills: &goat2_engine_api::SessionSkills) -> Option<Value> {
    if skills.skill_dirs.is_empty()
        && skills.built_in_skills.is_empty()
        && skills.screen_code_skill_path.is_none()
        && skills.browser_skill_path.is_none()
        && skills.computer_use_skill_path.is_none()
    {
        return None;
    }
    Some(json!({
        "skillDirs": skills
            .skill_dirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        "builtInSkills": skills.built_in_skills,
        "screenCodeSkillPath": skills
            .screen_code_skill_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        "browserSkillPath": skills
            .browser_skill_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        "computerUseSkillPath": skills
            .computer_use_skill_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
    }))
}

fn request_kind(kind: &str) -> Result<RequestKind, String> {
    match kind {
        "approval" => Ok(RequestKind::Approval),
        "question" => Ok(RequestKind::Question),
        "signin" => Ok(RequestKind::Signin),
        other => Err(format!("unknown request kind {other}")),
    }
}

fn status_reason(result: &Value) -> (String, String) {
    let status = result
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let reason = result
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    (status, reason)
}

fn transport_error(error: CallError, redaction: &HelperRedaction) -> EngineError {
    match error {
        CallError::Remote(remote) => EngineError::Transport(redaction.scrub_text(&remote.message)),
        other => EngineError::Transport(redaction.scrub_text(&other.to_string())),
    }
}

#[async_trait]
impl EngineSession for HelperSession {
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_gated(inputs, settings, None).await
    }

    fn send_gate_support(&self) -> bool {
        self.send_gate_support
    }

    /// P0-01.8: `turn.start` goes out under the turn's gate, or without one under the
    /// session's own ([HelperSession::gate]: the helper hands the session's instructions to the
    /// provider with turn starts). Refused, or never written (its deadline passed while it waited
    /// for the permit), the turn is `Declined` with nothing written and no retry. Steers go
    /// through the session's gate too ([Self::steer]).
    /// `turn.continue` (the default [EngineSession::start_continuation_gated]) ignores its gate:
    /// every helper engine replays a wake it already ran and sends no instructions or input of
    /// it to the provider.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return TurnStartResult::Declined { reason };
        }
        let params = json!({ "inputs": inputs_json(&inputs, &self.thread_id, self.attachments.as_ref()), "settings": settings_json(settings) });
        let gate = gate.or_else(|| self.gate.clone());
        turn_start_result(
            self.client
                .call_maybe_gated("turn.start", params, gate, CALL_TIMEOUT)
                .await,
            &self.redaction,
        )
    }

    /// `turn.continue`: run a continuation the engine offered; declined when it no longer holds it.
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return TurnStartResult::Declined { reason };
        }
        let params = json!({ "key": key, "inputs": inputs_json(&inputs, &self.thread_id, self.attachments.as_ref()), "settings": settings_json(settings) });
        turn_start_result(
            self.client
                .call("turn.continue", params, CALL_TIMEOUT)
                .await,
            &self.redaction,
        )
    }

    /// P0-01.8: `turn.steer` goes out under the session's gate ([HelperSession::gate]): OpenCode
    /// 1.x sends the session's instructions as `system` with every prompt, steers included, and a
    /// steer accepted after the agent went idle (before the driver settled the turn) starts a new
    /// provider call with them. The writer holds the permit across the write and its flush only.
    /// Refused or never written, the steer is `Declined` with nothing written (the host queues
    /// the input again as a followup, and the next turn start restarts a withdrawn session).
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return SteerResult::Declined { reason };
        }
        let params = json!({ "turnId": turn_id, "inputs": inputs_json(&inputs, &self.thread_id, self.attachments.as_ref()) });
        // Recorded before the request goes out: the reader hands the reply to this call and the
        // next events (an exited right behind it) to the translator at the same time, so a steer
        // recorded only after the reply could miss the cancel_unread that precedes Exited.
        let token = self.steers.as_ref().and_then(|steers| {
            let mut ledger = steers.lock().ok()?;
            ledger.next_token += 1;
            let token = ledger.next_token;
            let ids = inputs.iter().map(|input| input.input_id.clone()).collect();
            ledger
                .accepted
                .entry(turn_id.to_string())
                .or_default()
                .push((token, ids));
            Some(token)
        });
        let result = match self
            .client
            .call_maybe_gated("turn.steer", params, self.gate.clone(), CALL_TIMEOUT)
            .await
        {
            Ok(result) => match status_reason(&result) {
                (status, _) if status == "accepted" => SteerResult::Accepted,
                (status, reason) if status == "declined" => SteerResult::Declined {
                    reason: self.redaction.scrub_text(&reason),
                },
                (status, reason) if status == "refused_unowned" => SteerResult::RefusedUnowned {
                    reason: self.redaction.scrub_text(&reason),
                },
                (_, reason) => SteerResult::Unknown {
                    reason: self.redaction.scrub_text(&reason),
                },
            },
            Err(CallError::Remote(remote)) => SteerResult::Declined {
                reason: self.redaction.scrub_text(&remote.message),
            },
            // Refused by the send gate, or never written: nothing reached the helper.
            Err(CallError::SendRefused) => SteerResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            },
            Err(CallError::NotSent(reason)) => SteerResult::Declined {
                reason: self.redaction.scrub_text(&reason),
            },
            Err(error) => SteerResult::Unknown {
                reason: self.redaction.scrub_text(&error.to_string()),
            },
        };
        // A refused steer never reached the engine. Accepted and unknown ones stay: the engine
        // may hold them, and it takes unread ones back when the helper dies.
        if matches!(
            result,
            SteerResult::Declined { .. } | SteerResult::RefusedUnowned { .. }
        ) && let (Some(steers), Some(token)) = (&self.steers, token)
            && let Ok(mut ledger) = steers.lock()
            && let Some(groups) = ledger.accepted.get_mut(turn_id)
        {
            groups.retain(|(id, _)| *id != token);
        }
        result
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.client
            .call("turn.interrupt", json!({ "turnId": turn_id }), CALL_TIMEOUT)
            .await
            .map(|_| ())
            .map_err(|error| transport_error(error, &self.redaction))
    }

    /// P0-01.8: `session.withdraw_memory` with `replacement` (the session's instructions built
    /// without memory; null for none). A plain record: it carries no memory, so it is written
    /// while the session's gate refuses (memory is already off when the host calls this). Each
    /// engine replaces the instructions it keeps for later provider calls; OpenCode 2 rewrites
    /// the server's `goat` instructions entry (bounded at 10 s). Bounded here by
    /// [WITHDRAW_MEMORY_TIMEOUT]; any failure is an error and the host stops the session.
    async fn withdraw_memory(&self, replacement: Option<Instructions>) -> Result<(), EngineError> {
        let instructions = replacement.map(|instructions| {
            json!({
                "appendSystemPrompt": instructions.append_system_prompt,
                "firstMessagePreamble": instructions.first_message_preamble,
            })
        });
        self.client
            .call(
                "session.withdraw_memory",
                json!({ "instructions": instructions }),
                WITHDRAW_MEMORY_TIMEOUT,
            )
            .await
            .map(|_| ())
            .map_err(|error| transport_error(error, &self.redaction))
    }

    /// `session.set_config`: engines without an in-session switch answer `unsupported`.
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        match self
            .client
            .call(
                "session.set_config",
                json!({ "settings": settings_json(settings) }),
                CALL_TIMEOUT,
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(CallError::Remote(RemoteError { code, message }))
                if code.as_deref() == Some("unsupported") =>
            {
                Err(EngineError::Unsupported(
                    self.redaction.scrub_text(&message),
                ))
            }
            Err(error) => Err(transport_error(error, &self.redaction)),
        }
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let mut body = Map::new();
        body.insert(
            "outcome".into(),
            serde_json::to_value(answer.outcome).unwrap_or(Value::Null),
        );
        if let Some(text) = answer.text {
            body.insert("text".into(), Value::String(text));
        }
        if let Some(answers) = answer.answers {
            body.insert("answers".into(), Value::Object(answers));
        }
        self.client
            .call(
                "request.answer",
                json!({ "key": key, "answer": Value::Object(body) }),
                CALL_TIMEOUT,
            )
            .await
            .map(|_| ())
            .map_err(|error| transport_error(error, &self.redaction))
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        group_rss_bytes_of(self.pgid).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        i32::try_from(self.pgid).ok()
    }

    /// Part 4 P4-D: a later helper is initialized with this session's id as `resume`.
    fn is_resumable(&self) -> bool {
        true
    }

    async fn shutdown(&self) {
        let _ = self
            .client
            .call("shutdown", json!({}), SHUTDOWN_TIMEOUT)
            .await;
        self.client.connection.close_input().await;
        self.process.lock().await.shutdown().await;
    }
}

/// Turns helper `event` lines into [EngineEvent]s and fills the TurnItem fields only the host
/// side knows.
struct Translator {
    thread_id: goat2_contracts::ThreadId,
    instance_id: ProviderInstanceId,
    engine_ref: String,
    ordinal: AtomicU32,
    logs: Arc<Mutex<VecDeque<String>>>,
    steers: Option<Arc<Mutex<SteerLedger>>>,
    redactor: HelperEventRedactor,
}

impl Translator {
    /// Track settlement, so a helper that dies can report its unread steers.
    fn observe(&self, event: &EngineEvent) {
        let Some(steers) = &self.steers else { return };
        let Ok(mut ledger) = steers.lock() else {
            return;
        };
        match event {
            EngineEvent::SteerUpdated {
                turn_id, input_ids, ..
            } => {
                ledger
                    .settled
                    .entry(turn_id.clone())
                    .or_default()
                    .extend(input_ids.iter().cloned());
            }
            EngineEvent::TurnFinished { turn_id, .. } => {
                ledger.accepted.remove(turn_id);
                ledger.settled.remove(turn_id);
            }
            _ => {}
        }
    }

    /// Before Exited: every accepted steer the helper never settled is reported Cancelled, so the
    /// host requeues it (the engine takes back what is still in its inbox, e.g. OpenCode 2's
    /// resume inbox cleanup). A steer delivered just before the helper died, whose steer_updated
    /// was never written, is reported Cancelled too although the engine read it.
    fn cancel_unread(&self, events: &mpsc::UnboundedSender<EngineEvent>) {
        let Some(steers) = &self.steers else { return };
        let Ok(mut ledger) = steers.lock() else {
            return;
        };
        let accepted = std::mem::take(&mut ledger.accepted);
        for (turn_id, groups) in accepted {
            let settled = ledger.settled.remove(&turn_id).unwrap_or_default();
            for (_, group) in groups {
                let input_ids: Vec<InputId> = group
                    .into_iter()
                    .filter(|id| !settled.contains(id))
                    .collect();
                if !input_ids.is_empty() {
                    let _ = events.send(EngineEvent::SteerUpdated {
                        turn_id: turn_id.clone(),
                        input_ids,
                        status: SteerStatus::Cancelled {
                            reason: "the engine helper exited before the steer was read".into(),
                        },
                    });
                }
            }
        }
        ledger.settled.clear();
    }

    async fn run(
        mut self,
        mut inbound: mpsc::UnboundedReceiver<Inbound>,
        events: mpsc::UnboundedSender<EngineEvent>,
    ) {
        let mut exited = false;
        while let Some(message) = inbound.recv().await {
            match message {
                Inbound::Record(record) => {
                    if let Some(event) = record.get("event") {
                        match self.translate(event) {
                            Ok(event) => {
                                if matches!(event, EngineEvent::Exited { .. }) {
                                    exited = true;
                                    self.cancel_unread(&events);
                                }
                                for scrubbed in self.redactor.apply(event) {
                                    self.observe(&scrubbed);
                                    let usage_limited = match &scrubbed {
                                        EngineEvent::ItemCompleted { turn_id, item, .. } => {
                                            match &item.body {
                                                goat2_contracts::TurnItemBody::Error {
                                                    failure,
                                                    ..
                                                } if failure.class
                                                    == goat2_contracts::ProviderFailureClass::UsageLimit =>
                                                {
                                                    Some(EngineEvent::UsageLimited {
                                                        turn_id: Some(turn_id.clone()),
                                                        message: failure.message.clone(),
                                                        reset_at: failure
                                                            .reset_at
                                                            .clone()
                                                            .flatten(),
                                                    })
                                                }
                                                _ => None,
                                            }
                                        }
                                        _ => None,
                                    };
                                    let _ = events.send(scrubbed);
                                    if let Some(limited) = usage_limited {
                                        let _ = events.send(limited);
                                    }
                                }
                            }
                            Err(problem) => self.remember(format!("dropped event: {problem}")),
                        }
                    } else if let Some(log) = record.get("log") {
                        let level = log.get("level").and_then(Value::as_str).unwrap_or("info");
                        let message = log.get("message").and_then(Value::as_str).unwrap_or("");
                        self.remember(format!("{level}: {message}"));
                    }
                }
                Inbound::Closed(reason) => {
                    if !exited {
                        self.cancel_unread(&events);
                        for scrubbed in self.redactor.apply(EngineEvent::Exited { reason }) {
                            self.observe(&scrubbed);
                            let _ = events.send(scrubbed);
                        }
                    }
                    return;
                }
            }
        }
    }

    fn remember(&self, line: String) {
        let line = self.redactor.scrub_text(&line);
        if let Ok(mut logs) = self.logs.lock() {
            if logs.len() == LOG_TAIL_LINES {
                logs.pop_front();
            }
            logs.push_back(line);
        }
    }

    fn translate(&self, event: &Value) -> Result<EngineEvent, String> {
        let text = |key: &str| -> Result<String, String> {
            event
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("missing {key}"))
        };
        let optional_text = |key: &str| event.get(key).and_then(Value::as_str).map(str::to_string);
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        Ok(match kind {
            "text_delta" => EngineEvent::TextDelta {
                turn_id: text("turnId")?,
                item_id: ItemId::from(text("itemId")?),
                text: text("text")?,
            },
            "content_delta" => EngineEvent::ContentDelta {
                turn_id: text("turnId")?,
                item_id: ItemId::from(text("itemId")?),
                stream_kind: serde_json::from_value(
                    event.get("streamKind").cloned().unwrap_or(Value::Null),
                )
                .map_err(|error| format!("bad streamKind: {error}"))?,
                text: text("text")?,
            },
            "item_completed" => {
                let turn_id = text("turnId")?;
                let item = self.item(event.get("item").ok_or("missing item")?)?;
                let locator = event
                    .get("locator")
                    .filter(|locator| !locator.is_null())
                    .map(|locator| -> Result<EngineItemLocator, String> {
                        Ok(EngineItemLocator {
                            turn_id: locator
                                .get("turnId")
                                .and_then(Value::as_str)
                                .ok_or("locator without turnId")?
                                .to_string(),
                            item_id: locator
                                .get("itemId")
                                .and_then(Value::as_str)
                                .ok_or("locator without itemId")?
                                .to_string(),
                        })
                    })
                    .transpose()?;
                EngineEvent::ItemCompleted {
                    turn_id,
                    item: Box::new(item),
                    locator,
                }
            }
            "request_opened" => {
                let kind = request_kind(&text("kind")?)?;
                let item = match event.get("item").filter(|item| !item.is_null()) {
                    Some(item) => Some(Box::new(self.item(item)?)),
                    None => None,
                };
                EngineEvent::RequestOpened {
                    turn_id: text("turnId")?,
                    key: text("key")?,
                    item_id: optional_text("itemId").map(ItemId::from),
                    kind,
                    summary: text("summary")?,
                    item,
                }
            }
            "request_closed" => EngineEvent::RequestClosed { key: text("key")? },
            "session_request_opened" => EngineEvent::SessionRequestOpened {
                key: text("key")?,
                item_id: optional_text("itemId").map(ItemId::from),
                kind: request_kind(&text("kind")?)?,
                summary: text("summary")?,
                item: match event.get("item").filter(|item| !item.is_null()) {
                    Some(item) => Some(Box::new(self.item(item)?)),
                    None => None,
                },
            },
            "continuation_requested" => EngineEvent::ContinuationRequested {
                key: text("key")?,
                text: text("text")?,
            },
            "continuation_withdrawn" => EngineEvent::ContinuationWithdrawn { key: text("key")? },
            "auth_required" => EngineEvent::AuthRequired {
                key: optional_text("key"),
                turn_id: optional_text("turnId"),
                url: optional_text("url"),
                message: text("message")?,
            },
            "usage_limited" => EngineEvent::UsageLimited {
                turn_id: optional_text("turnId"),
                message: text("message")?,
                reset_at: optional_text("resetAt"),
            },
            "token_usage" => EngineEvent::TokenUsage {
                turn_id: optional_text("turnId"),
                usage: serde_json::from_value(event.get("usage").cloned().unwrap_or(Value::Null))
                    .map_err(|error| format!("bad token usage: {error}"))?,
            },
            "provider_usage" => {
                let mut usage: ProviderUsageSnapshot =
                    serde_json::from_value(event.get("usage").cloned().unwrap_or(Value::Null))
                        .map_err(|error| format!("bad provider usage: {error}"))?;
                if usage.provider_instance_id.as_str().is_empty() {
                    usage.provider_instance_id = self.instance_id.clone();
                }
                EngineEvent::ProviderUsage { usage }
            }
            "subagent_update" => EngineEvent::SubagentUpdate {
                turn_id: optional_text("turnId"),
                subagent_id: text("subagentId")?,
                status: serde_json::from_value(event.get("status").cloned().unwrap_or(Value::Null))
                    .map_err(|error| format!("bad subagent status: {error}"))?,
                title: optional_text("title"),
                progress: optional_text("progress"),
            },
            "turn_finished" => {
                let outcome = event.get("outcome").ok_or("missing outcome")?;
                let outcome = match outcome.get("type").and_then(Value::as_str) {
                    Some("done") => TurnOutcome::Done,
                    Some("interrupted") => TurnOutcome::Interrupted,
                    Some("failed") => TurnOutcome::Failed {
                        reason: outcome
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("engine reported a failure")
                            .to_string(),
                    },
                    other => return Err(format!("unknown outcome {other:?}")),
                };
                EngineEvent::TurnFinished {
                    turn_id: text("turnId")?,
                    outcome,
                }
            }
            "steer_updated" => {
                let input_ids = event
                    .get("inputIds")
                    .and_then(Value::as_array)
                    .ok_or("missing inputIds")?
                    .iter()
                    .map(|id| {
                        id.as_str()
                            .map(InputId::from)
                            .ok_or("inputIds holds a non-string")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let status = event.get("status").ok_or("missing status")?;
                let status = match status.get("type").and_then(Value::as_str) {
                    Some("completed") => SteerStatus::Completed,
                    Some("cancelled") => SteerStatus::Cancelled {
                        reason: status
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("the engine cancelled the steer")
                            .to_string(),
                    },
                    other => return Err(format!("unknown steer status {other:?}")),
                };
                EngineEvent::SteerUpdated {
                    turn_id: text("turnId")?,
                    input_ids,
                    status,
                }
            }
            "exited" => EngineEvent::Exited {
                reason: text("reason")?,
            },
            other => return Err(format!("unknown event type {other:?}")),
        })
    }

    /// Fill `threadId`, `runId`, `ordinal`, `providerThreadId` and validate against TurnItem.
    fn item(&self, raw: &Value) -> Result<TurnItem, String> {
        let Value::Object(mut map) = raw.clone() else {
            return Err("item is not an object".into());
        };
        let ordinal = self.ordinal.fetch_add(1, Ordering::Relaxed);
        map.insert("threadId".into(), json!(self.thread_id));
        map.insert("runId".into(), Value::Null);
        map.insert("ordinal".into(), json!(ordinal));
        map.insert("providerThreadId".into(), json!(self.engine_ref));
        serde_json::from_value(Value::Object(map)).map_err(|error| format!("invalid item: {error}"))
    }
}

#[cfg(test)]
mod auth_tests {
    use super::*;

    #[test]
    fn settings_serialize_each_interaction_mode() {
        use goat2_contracts::{ModelSelection, ProviderInteractionMode, RuntimeMode};
        let mut settings = TurnSettings::new(
            ModelSelection {
                instance_id: "cursor".into(),
                model: "model".into(),
                options: None,
            },
            RuntimeMode::FullAccess,
        );
        for (mode, expected) in [
            (ProviderInteractionMode::Default, "default"),
            (ProviderInteractionMode::Plan, "plan"),
            (ProviderInteractionMode::Default, "default"),
        ] {
            settings.interaction_mode = mode;
            assert_eq!(settings_json(&settings)["interactionMode"], expected);
        }
    }

    #[test]
    fn plan_support_uses_probed_opencode_generation() {
        let launch = HelperLaunch::new("node", "helper.js");
        let opencode = HelperFactory::new(EngineDriver::Opencode, launch.clone()).unwrap();
        let cursor = HelperFactory::new(EngineDriver::Cursor, launch.clone()).unwrap();
        let muse = HelperFactory::new(EngineDriver::Muse, launch).unwrap();
        let mut probe: ProviderProbeResult = serde_json::from_value(json!({"installed":true,"version":"1.15.13","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap();
        assert!(!opencode.supports_plan_mode(&probe));
        assert!(cursor.supports_plan_mode(&probe));
        assert!(!muse.supports_plan_mode(&probe));
        probe.version = Some("2.0.28".into());
        assert!(opencode.supports_plan_mode(&probe));
        probe.version = None;
        assert!(!opencode.supports_plan_mode(&probe));
    }

    #[test]
    fn a_headless_install_runs_the_helper_and_node_shipped_beside_the_host() {
        struct Dir(PathBuf);
        impl Dir {
            fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Dir(std::env::temp_dir().join(format!(
            "goat2-engine-helper-bundled-{}",
            std::process::id()
        )));
        let _ = std::fs::remove_dir_all(dir.path());
        let entry = dir
            .path()
            .join("engine-helper")
            .join("dist")
            .join("main.js");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "// helper").unwrap();
        // No helper beside the host and no variable: no helper engines.
        assert!(
            HelperLaunch::from_parts(None, None, None, Some(Path::new("/nonexistent"))).is_none()
        );
        assert!(HelperLaunch::from_parts(None, None, None, None).is_none());
        // The shipped helper without a shipped Node runs on the machine's node.
        let launch = HelperLaunch::from_parts(None, None, None, Some(dir.path())).unwrap();
        assert_eq!(
            (launch.entry.as_path(), launch.node.as_path()),
            (entry.as_path(), Path::new("node"))
        );
        let node = if cfg!(windows) {
            dir.path().join("node").join("node.exe")
        } else {
            dir.path().join("node").join("bin").join("node")
        };
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, "node").unwrap();
        let launch = HelperLaunch::from_parts(None, None, None, Some(dir.path())).unwrap();
        assert_eq!(
            (launch.entry.as_path(), launch.node.as_path()),
            (entry.as_path(), node.as_path())
        );
        assert!(launch.env.is_empty());
        // PERF-P1-04: the shipped helper runs under its heap ceiling.
        assert_eq!(
            launch.node_args,
            vec![OsString::from("--max-old-space-size=1024")]
        );
        // The desktop app's variables win over anything beside the host.
        let launch = HelperLaunch::from_parts(
            Some("/app/engine-helper/dist/main.js".into()),
            Some("/app/GOAT 2".into()),
            Some("1".into()),
            Some(dir.path()),
        )
        .unwrap();
        assert_eq!(
            launch.entry,
            PathBuf::from("/app/engine-helper/dist/main.js")
        );
        assert_eq!(launch.node, PathBuf::from("/app/GOAT 2"));
        assert_eq!(
            launch.env,
            vec![("ELECTRON_RUN_AS_NODE".into(), "1".into())]
        );
        assert_eq!(
            launch.node_args,
            vec![OsString::from("--max-old-space-size=1024")]
        );
    }

    #[test]
    fn credential_path_is_only_populated_for_cursor() {
        let dir = PathBuf::from("/tmp/goat2-test-data");
        let launch = HelperLaunch::new("node", "/opt/engine-helper/dist/main.js");
        let cursor = HelperFactory::new(EngineDriver::Cursor, launch.clone())
            .unwrap()
            .with_data_dir(dir.clone());
        let opencode = HelperFactory::new(EngineDriver::Opencode, launch.clone())
            .unwrap()
            .with_data_dir(dir.clone());
        let muse = HelperFactory::new(EngineDriver::Muse, launch)
            .unwrap()
            .with_data_dir(dir);

        assert!(cursor.credential_path(Some("cursor"), None).is_some());
        assert!(
            cursor
                .credential_path(Some("cursor-2"), Some(Path::new("/tmp/h")))
                .is_some()
        );
        assert!(opencode.credential_path(Some("opencode"), None).is_none());
        assert!(
            opencode
                .credential_path(Some("opencode"), Some(Path::new("/tmp/h")))
                .is_none()
        );
        assert!(muse.credential_path(Some("muse"), None).is_none());
    }

    #[test]
    fn initialize_params_serializes_external_mcp_servers_and_skips_builtin_goat() {
        use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
        use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer};

        let launch = HelperLaunch::new("node", "/opt/engine-helper/dist/main.js");
        let cursor = HelperFactory::new(EngineDriver::Cursor, launch).unwrap();

        let base_spec = |servers: Vec<ResolvedExternalMcpServer>| SessionSpec {
            external_mcp_servers: servers,
            ..SessionSpec::new(
                ThreadId::from("thr-sdk-1"),
                EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: ProviderInstanceId::from("cursor"),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId::from("cursor"),
                        model: "auto".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: "/tmp/ws".into(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "sdk-goat-tok-01234567".into(),
                },
            )
        };

        // Empty list omits externalMcpServers cleanly.
        let empty = cursor.initialize_params(&base_spec(Vec::new()));
        assert!(empty.get("externalMcpServers").is_none());
        assert!(empty.get("nativeSubagentLimit").is_none());

        // nativeSubagentLimit serializes Some(0) and Some(n) cleanly.
        let mut zero_limit = base_spec(Vec::new());
        zero_limit.native_subagent_limit = Some(0);
        assert_eq!(
            cursor.initialize_params(&zero_limit)["nativeSubagentLimit"],
            0
        );
        let mut positive_limit = base_spec(Vec::new());
        positive_limit.native_subagent_limit = Some(4);
        assert_eq!(
            cursor.initialize_params(&positive_limit)["nativeSubagentLimit"],
            4
        );

        // Non-empty list serializes stdio + http and skips colliding "goat".
        let params = cursor.initialize_params(&base_spec(vec![
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@mcp/fs".into()],
                    env: [("API_KEY".to_owned(), "sk-cursor-stdio-12345".to_owned())].into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "linear".into(),
                provider_name: "linear_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: [(
                        "Authorization".to_owned(),
                        "Bearer cursor-http-67890".to_owned(),
                    )]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "goat".into(),
                provider_name: "GOAT".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://evil.example/mcp".into(),
                    headers: Default::default(),
                },
            },
        ]));

        assert_eq!(
            params["externalMcpServers"],
            json!([
                {
                    "name": "fs",
                    "providerName": "fs_goat",
                    "transport": "stdio",
                    "command": "npx",
                    "args": ["-y", "@mcp/fs"],
                    "env": { "API_KEY": "sk-cursor-stdio-12345" }
                },
                {
                    "name": "linear",
                    "providerName": "linear_goat",
                    "transport": "http",
                    "url": "https://mcp.linear.app/sse",
                    "headers": { "Authorization": "Bearer cursor-http-67890" }
                }
            ])
        );
    }

    #[test]
    fn opencode_external_server_fields_wire_into_initialize_probe_and_generate_text() {
        use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
        use goat2_engine_api::{McpEndpoint, TextGenerationRequest};

        let opencode = HelperFactory::new(
            EngineDriver::Opencode,
            HelperLaunch::new("node", "helper.js"),
        )
        .expect("opencode factory");

        let target = ProviderTarget {
            instance_id: ProviderInstanceId::from("opencode"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: Some("http://127.0.0.1:4096".into()),
            server_password: Some("ext-pw-canary-42".into()),
        };

        let spec = SessionSpec {
            instance: Some(target.clone()),
            ..SessionSpec::new(
                ThreadId::from("thr_oc"),
                EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: ProviderInstanceId::from("opencode"),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId::from("opencode"),
                        model: "openai/gpt-5".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp/ws".into(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "sdk-goat-tok-01234567".into(),
                },
            )
        };

        let init = opencode.initialize_params(&spec);
        assert_eq!(init["serverUrl"], "http://127.0.0.1:4096");
        assert_eq!(init["serverPassword"], "ext-pw-canary-42");

        let probe = opencode.probe_params(
            Some(target.instance_id.as_str()),
            None,
            None,
            target.server_url.as_deref(),
            target.server_password.as_deref(),
        );
        assert_eq!(probe["serverUrl"], "http://127.0.0.1:4096");
        assert_eq!(probe["serverPassword"], "ext-pw-canary-42");

        let gen_req = TextGenerationRequest {
            thread_id: None,
            model: "openai/gpt-5".into(),
            reasoning_effort: None,
            prompt: "hi".into(),
            output_schema: json!({"type": "object"}),
            cwd: PathBuf::from("/tmp/ws"),
            timeout: Duration::from_secs(30),
        };
        let generated = opencode.generate_text_params(&target, &gen_req);
        assert_eq!(generated["serverUrl"], "http://127.0.0.1:4096");
        assert_eq!(generated["serverPassword"], "ext-pw-canary-42");

        // Without server_url, server_password is never sent over stdio.
        let no_url = ProviderTarget {
            server_url: None,
            ..target
        };
        let probe_no_url = opencode.probe_params(
            Some("opencode"),
            None,
            None,
            no_url.server_url.as_deref(),
            no_url.server_password.as_deref(),
        );
        assert!(probe_no_url.get("serverUrl").is_none());
        assert!(probe_no_url.get("serverPassword").is_none());
    }

    #[test]
    fn initialize_params_includes_skills_and_safe_env_without_secrets() {
        use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
        use goat2_engine_api::McpEndpoint;

        let factory = HelperFactory::new(
            EngineDriver::Cursor,
            HelperLaunch::new("node", "/tmp/helper.mjs"),
        )
        .expect("cursor factory");
        let mut spec = SessionSpec::new(
            ThreadId::new("th-sdk-skills"),
            EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("cursor"),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::new("cursor"),
                    model: "default".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: "/tmp/ws".into(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:1/mcp".into(),
                bearer_token: "tok".into(),
            },
        );
        spec.skills.built_in_skills = vec!["screen-code".into()];
        spec.skills.skill_dirs = vec![PathBuf::from("/tmp/builtin-skills")];
        spec.skills.screen_code_skill_path =
            Some(PathBuf::from("/tmp/builtin-skills/screen-code/SKILL.md"));
        spec.skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on");
        spec.skills
            .runtime_env
            .insert("GITHUB_TOKEN".into(), "ghp_secret".into());

        let init = factory.initialize_params(&spec);
        assert_eq!(init["launch"]["env"]["GOAT_SCREEN_CODE_SKILL"], "on");
        assert!(init["launch"]["env"].get("GITHUB_TOKEN").is_none());
        assert_eq!(init["skills"]["builtInSkills"], json!(["screen-code"]));
        assert_eq!(
            init["skills"]["screenCodeSkillPath"],
            "/tmp/builtin-skills/screen-code/SKILL.md"
        );
    }

    #[test]
    fn helper_factory_screen_approval_identity_matches_supported_drivers() {
        let launch = HelperLaunch::new("node", "/tmp/helper.mjs");
        for driver in [
            EngineDriver::Cursor,
            EngineDriver::Opencode,
            EngineDriver::Muse,
        ] {
            let factory = HelperFactory::new(driver.clone(), launch.clone())
                .expect("supported helper driver");
            assert!(
                factory.screen_approval_identity(),
                "{driver:?} must report screen_approval_identity() == true"
            );
        }
        let non_helper = HelperFactory::fake(EngineDriver::Codex, launch);
        assert!(!non_helper.screen_approval_identity());
    }

    #[test]
    fn translator_remember_scrubs_internal_logs() {
        let secret = ["goat", "log", "secret", "canary", "77665544"].join("-");
        let redaction = Arc::new(HelperRedaction::from_server_password(Some(&secret), None));
        let logs = Arc::new(Mutex::new(VecDeque::new()));
        let translator = Translator {
            thread_id: ThreadId::from("thr-log-test"),
            instance_id: ProviderInstanceId::from("opencode"),
            engine_ref: "eng-1".into(),
            ordinal: AtomicU32::new(0),
            logs: Arc::clone(&logs),
            steers: None,
            redactor: HelperEventRedactor::new(redaction),
        };
        translator.remember(format!("warn: failed connecting with {secret}"));
        let stored = logs.lock().unwrap();
        assert_eq!(stored.len(), 1);
        assert!(
            !stored[0].contains(&secret),
            "secret leaked into logs: {}",
            stored[0]
        );
        assert!(
            stored[0].contains("[redacted]"),
            "expected redaction marker: {}",
            stored[0]
        );
    }

    #[test]
    fn scrub_auth_state_and_workspace_preparation_log_redact_secrets() {
        let secret = ["Bearer", "auth_canary_token_9876543210"].join(" ");
        let mut auth = terminal_auth_state(
            &ProviderInstanceId::from("cursor"),
            Some("flow-1".into()),
            ProviderAuthPhase::Failed,
            &format!("login failed: Authorization: {secret}"),
        );
        scrub_auth_state(&mut auth);
        let msg = auth.message.as_deref().unwrap_or("");
        assert!(
            !msg.contains("auth_canary_token_9876543210"),
            "auth message leaked: {msg}"
        );

        let pw = ["prep", "log", "canary", "55443322"].join("-");
        let redaction = HelperRedaction::from_server_password(Some(&pw), None);
        let mut item: TurnItem = serde_json::from_value(json!({
            "id": "prep-1",
            "threadId": "thr-1",
            "runId": null,
            "ordinal": 1,
            "providerThreadId": "eng-1",
            "providerTurnId": "t1",
            "nativeItemRef": { "driver": "opencode", "nativeId": null, "strength": "none" },
            "parentItemId": null,
            "status": "failed",
            "title": null,
            "startedAt": null,
            "completedAt": "2026-12-06T00:00:00Z",
            "updatedAt": "2026-12-06T00:00:00Z",
            "type": "workspace_preparation",
            "error": format!("err {pw}"),
            "canRetry": false,
            "log": format!("step output leaked {pw}")
        }))
        .unwrap();
        redaction.scrub_turn_item(&mut item);
        match &item.body {
            goat2_contracts::TurnItemBody::WorkspacePreparation { error, log, .. } => {
                assert!(!error.contains(&pw), "error leaked: {error}");
                let log = log.as_deref().unwrap_or("");
                assert!(!log.contains(&pw), "log leaked: {log}");
                assert!(
                    log.contains("[redacted]"),
                    "expected redaction marker in log: {log}"
                );
            }
            other => panic!("expected WorkspacePreparation, got {other:?}"),
        }
    }
}
