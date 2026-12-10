//! Driver over `apps/engine-helper`: one Node helper process per thread (own process group,
//! `nice` +10), spoken to with the JSONL shape in `apps/engine-helper/PROTOCOL.md`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use goat2_contracts::{
    ChatAttachment, EngineDriver, ProviderCapabilities, ProviderProbeResult, ThreadId,
};
use goat2_engine_api::{EngineError, LaunchSpec, ProviderTarget, SessionSpec};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::jsonl::{Connection, Inbound};
use crate::process::{ChildProcess, Launch};
use auth::{AuthFlows, encode_path_segment};
use session::{
    Client, HelperDialect, launch_json, launch_json_with_skills, safe_runtime_mode, skills_json,
};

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
    /// The desktop app named the Node it ships beside the helper: that Node does not read the host's
    /// `NODE_OPTIONS` (as the app's own binary, whose fuse turns `NODE_OPTIONS` off, did before). The value
    /// rides to the helper's own children in [HELPER_CHILD_NODE_OPTIONS] instead.
    pub isolate_node_options: bool,
}

/// Carries the host's `NODE_OPTIONS` past a shipped Node to the processes the helper starts; the helper
/// puts it back as `NODE_OPTIONS` first thing (apps/engine-helper/src/runtimeEnv.ts).
pub const HELPER_CHILD_NODE_OPTIONS: &str = "GOAT2_HELPER_CHILD_NODE_OPTIONS";

impl HelperLaunch {
    pub fn new(node: impl Into<PathBuf>, entry: impl Into<PathBuf>) -> Self {
        Self {
            node: node.into(),
            node_args: Vec::new(),
            entry: entry.into(),
            env: Vec::new(),
            isolate_node_options: false,
        }
    }

    /// `GOAT2_ENGINE_HELPER_ENTRY` (required) and `GOAT2_ENGINE_HELPER_NODE` (default `node`),
    /// as lane G's app bundle sets them. `GOAT2_ENGINE_HELPER_RUN_AS_NODE=1` (the Dev app uses its
    /// Electron binary as Node) sets `ELECTRON_RUN_AS_NODE=1` on the helper child only; the host's
    /// own env never carries it, so Electron apps that agents launch keep working.
    /// Without `GOAT2_ENGINE_HELPER_ENTRY` (a headless install: nothing sets it), the helper and Node the
    /// server archive ships beside the host are used (`engine-helper/dist/main.js`, `node/bin/node`).
    /// A named entry with no named Node and no run-as-node uses the Node shipped beside the helper
    /// (`<resources>/node/bin/node`, Windows `node\node.exe`) when there is one, so the app's own binary
    /// never has to run as Node and its RunAsNode fuse can stay off.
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
        let run_as_node = run_as_node.is_some_and(|value| value == "1");
        let named_entry = entry.is_some();
        let (entry, node) = match entry {
            Some(entry) => {
                let shipped = (!run_as_node)
                    .then(|| shipped_node_beside(Path::new(&entry)))
                    .flatten();
                let node = node
                    .or_else(|| shipped.map(PathBuf::into_os_string))
                    .unwrap_or_else(|| "node".into());
                (entry, node)
            }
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
        if run_as_node {
            launch = launch.with_env("ELECTRON_RUN_AS_NODE", "1");
        } else if named_entry {
            launch.isolate_node_options = shipped_node_beside(&launch.entry)
                .is_some_and(|shipped| same_file(&shipped, &launch.node));
        }
        Some(launch)
    }

    /// The command that starts this helper: Node, its heap ceiling, the entry, the helper's variables.
    pub fn command(&self) -> Launch {
        self.command_with(
            std::env::var_os("NODE_OPTIONS"),
            goat2_engine_api::node_inspector::inspector_allowed(),
        )
    }

    /// [Self::command] over the host's `NODE_OPTIONS` and inspector decision.
    fn command_with(&self, host_node_options: Option<OsString>, inspector_allowed: bool) -> Launch {
        let mut launch = Launch::new(&self.node);
        launch.args.extend(self.node_args.iter().cloned());
        let mut launch = launch.arg(&self.entry).without_host_identity();
        // Only a value vetted here may ride to the helper's children, never one the host inherited.
        launch.env_remove.push(HELPER_CHILD_NODE_OPTIONS.into());
        if self.isolate_node_options {
            launch.env_remove.push("NODE_OPTIONS".into());
            let carried = host_node_options.filter(|value| {
                !value.is_empty()
                    && (inspector_allowed
                        || !goat2_engine_api::node_inspector::node_options_mention_inspector(value))
            });
            if let Some(value) = carried {
                launch
                    .env_set
                    .push((HELPER_CHILD_NODE_OPTIONS.into(), value));
            }
        }
        launch.env_set.extend(self.env.iter().cloned());
        launch
    }

    pub fn with_env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }
}

/// [EngineFactory](goat2_engine_api::EngineFactory) for one helper engine.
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
        let mut launch = self.launch.command();
        launch.cwd = cwd;
        launch.memory_limit = memory_limit;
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

/// The Node shipped beside a helper whose entry is `<root>/<helper>/dist/main.js`: `<root>/node/bin/node`
/// (Windows `<root>\node\node.exe`), the layout of both the desktop app's resources and a server install.
fn shipped_node_beside(entry: &Path) -> Option<PathBuf> {
    let root = entry.parent()?.parent()?.parent()?;
    goat2_engine_api::process::bundled_node(root)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

mod auth;
#[cfg(test)]
mod auth_tests;
mod factory;
#[cfg(test)]
mod launch_tests;
mod session;
pub(crate) mod translator;

type Spawned = (ChildProcess, Client, mpsc::UnboundedReceiver<Inbound>);
