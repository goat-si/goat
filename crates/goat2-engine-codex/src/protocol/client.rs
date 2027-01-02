//! What GOAT sends to Codex, and the responses it reads back. Field names follow
//! `schema/codex-0.180.0` (camelCase). Responses ignore unknown fields.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

mod gateway_oauth;
mod settings;
pub use gateway_oauth::{
    GatewayOAuthCancelResponse, GatewayOAuthLoginParams, GatewayOAuthLoginResponse,
    GatewayOAuthPrompt, GatewayOAuthReadParams, GatewayOAuthReadResponse, GatewayOAuthStatus,
    GatewayOAuthTarget,
};
pub use settings::{ThreadSettingsUpdateParams, TurnSettingsUpdateParams};

/// `initialize` params.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub client_info: ClientInfo,
    pub capabilities: InitializeCapabilities,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub version: String,
}

/// Client capabilities. GOAT opts into the experimental API (structured questions, approval
/// decision lists) and out of `turn/diff/updated`, as GOAT v1 does
/// (`CodexAdapterV2.ts` `CODEX_CLIENT_CAPABILITIES`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeCapabilities {
    pub experimental_api: bool,
    pub opt_out_notification_methods: Vec<String>,
}

impl InitializeParams {
    /// Identify GOAT in Codex's client info; catalog routing uses the separate originator.
    pub fn goat(version: &str) -> Self {
        Self {
            client_info: ClientInfo {
                name: CODEX_CLIENT_NAME.into(),
                title: Some(CODEX_CLIENT_NAME.into()),
                version: version.into(),
            },
            capabilities: InitializeCapabilities {
                experimental_api: true,
                opt_out_notification_methods: vec!["turn/diff/updated".into()],
            },
        }
    }
}

/// The originator Codex sends to its backend and records in each session, set through
/// `CODEX_INTERNAL_ORIGINATOR_OVERRIDE`. The backend can pick its model catalog by this value, so
/// compare `model/list` before changing it.
pub const CODEX_ORIGINATOR: &str = "goat2";

/// Initialize client name and title; Codex appends `(<name>; <version>)` to its User-Agent.
pub const CODEX_CLIENT_NAME: &str = "GOAT";

/// `initialize` result (fields GOAT reads).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub platform_os: Option<String>,
}

/// `thread/start` params.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_workspace_roots: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// `"untrusted" | "on-request" | "never"` or a granular object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<Value>,
    /// `"read-only" | "workspace-write" | "danger-full-access"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// Dotted config overrides, e.g. `mcp_servers.goat`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    /// Codex 0.181: refuse the start instead of marking the folder trusted in the person's
    /// config. Older versions ignore it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_implicit_project_trust: Option<bool>,
}

/// `thread/resume` params.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResumeParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_workspace_roots: Option<Vec<String>>,
    pub thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    /// Always true: GOAT never needs the history, only the live status.
    pub exclude_turns: bool,
}

/// `thread/fork` params (pinned codex 0.180.0 `ThreadForkParams`; the fields GOAT sets).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForkParams {
    pub thread_id: String,
    /// Fork through this turn, inclusive; None forks the whole thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_workspace_roots: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    /// Always true: GOAT reads only the new thread's id.
    pub exclude_turns: bool,
}

/// `thread/start`, `thread/resume` and `thread/fork` result (fields GOAT reads).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadOpenResponse {
    pub thread: ThreadInfo,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadInfo {
    pub id: String,
    #[serde(default)]
    pub status: Option<ThreadStatusWire>,
}

/// `ThreadStatus`; unknown future kinds decode as `Other`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ThreadStatusWire {
    NotLoaded,
    Idle,
    SystemError,
    Active {
        #[serde(default, rename = "activeFlags")]
        active_flags: Vec<String>,
    },
    #[serde(other)]
    Other,
}

impl ThreadStatusWire {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active { .. })
    }
}

/// `thread/turns/list` params.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTurnsListParams {
    pub thread_id: String,
    pub limit: u32,
    pub sort_direction: String,
    pub items_view: String,
}

impl ThreadTurnsListParams {
    /// Newest turns first, without item bodies.
    pub fn recent(thread_id: &str) -> Self {
        Self {
            thread_id: thread_id.into(),
            limit: 10,
            sort_direction: "desc".into(),
            items_view: "summary".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TurnsListResponse {
    /// Required by the schema; a reply without it is unreadable, and an unreadable list never
    /// settles a busy thread (the start guard fails closed).
    pub data: Vec<TurnInfo>,
}

/// Maximum page size accepted by Codex `thread/metadata/list`.
pub const THREAD_METADATA_LIST_MAX_LIMIT: u32 = 128;

/// `thread/metadata/list` params (Codex `0.177.4` v2 protocol).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMetadataListParams {
    pub thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl ThreadMetadataListParams {
    pub fn new(
        thread_id: impl Into<String>,
        turn_id: Option<&str>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Self {
        Self {
            thread_id: thread_id.into(),
            turn_id: turn_id.map(str::to_owned),
            cursor: cursor.map(str::to_owned),
            limit: limit.map(|n| n.clamp(1, THREAD_METADATA_LIST_MAX_LIMIT)),
        }
    }
}

/// One metadata fact emitted by `thread/metadata/list` or inline on a turn's summary page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMetadataEntry {
    pub turn_id: String,
    pub first_seen_ordinal: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_item_id: Option<String>,
    pub record: Value,
}

/// First page of metadata carried inline on a `thread/turns/list` turn summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTurnMetadataPage {
    pub data: Vec<ThreadMetadataEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// `thread/metadata/list` response (Codex `0.177.4` v2 protocol).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMetadataListResponse {
    pub data: Vec<ThreadMetadataEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub unavailable_turn_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum UserInput {
    Text {
        text: String,
        /// Codex names this field in snake_case on the wire.
        text_elements: Vec<Value>,
    },
    LocalImage {
        path: PathBuf,
    },
    LocalAudio {
        path: PathBuf,
    },
    Audio {
        url: String,
    },
    /// An image by URL.
    Image {
        url: String,
    },
    /// The one skill of this name to run. Several skills can share a name, and Codex runs none of them
    /// for a plain `$name`.
    Skill {
        name: String,
        path: PathBuf,
    },
}

impl UserInput {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            text_elements: Vec::new(),
        }
    }
}

/// `turn/start` params.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    /// Caller-supplied opaque turn identifier echoed back on `Turn.clientTurnId` (Codex `0.177.4`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_user_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approvals_reviewer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_policy: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collaboration_mode: Option<Value>,
    /// GOAT's instructions as context entries (crate::context), on every turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<Map<String, Value>>,
}

/// `turn/steer` params. `expectedTurnId` is required: Codex refuses the steer when it does not
/// match the running turn.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSteerParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    pub expected_turn_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_user_message_id: Option<String>,
}

/// `turn/interrupt` params.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptParams {
    pub thread_id: String,
    pub turn_id: String,
}

/// `turn/start` result.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TurnStartResponse {
    pub turn: TurnInfo,
}

/// `turn/steer` result.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSteerResponse {
    pub turn_id: String,
}

/// A `Turn` (fields GOAT reads).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnInfo {
    pub id: String,
    /// Caller-supplied opaque identifier echoed by Codex `0.177.4+`.
    #[serde(default)]
    pub client_turn_id: Option<String>,
    #[serde(default)]
    pub status: Option<TurnStatusWire>,
    #[serde(default)]
    pub error: Option<TurnError>,
    /// Optional first metadata page returned on `thread/turns/list` entries (`thread/metadata/list`
    /// continues via `nextCursor`).
    #[serde(default)]
    pub metadata: Option<ThreadTurnMetadataPage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnStatusWire {
    Completed,
    Interrupted,
    Failed,
    InProgress,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnError {
    pub message: String,
    #[serde(default)]
    pub additional_details: Option<String>,
    /// Pinned CodexErrorInfo (a string code or a tagged object with an HTTP status).
    #[serde(default)]
    pub codex_error_info: Option<serde_json::Value>,
}

impl TurnError {
    /// Codex says its credentials were refused: CodexErrorInfo "unauthorized", or an HTTP
    /// failure with status 401.
    pub fn is_unauthorized(&self) -> bool {
        match &self.codex_error_info {
            Some(serde_json::Value::String(code)) => code == "unauthorized",
            Some(serde_json::Value::Object(tagged)) => tagged.values().any(|inner| {
                inner
                    .get("httpStatusCode")
                    .and_then(serde_json::Value::as_u64)
                    == Some(401)
            }),
            _ => false,
        }
    }
}

/// The name Codex knows GOAT's MCP server by (its `mcp_servers` key and an mcpToolCall's
/// `server`).
pub const GOAT_MCP_SERVER: &str = "goat";

/// The second name GOAT's MCP server goes by in Codex: the [GOAT_DIRECT_TOOLS] only, kept out of
/// Codex code mode and deferred tool loading so the model can call them directly (adapted from
/// GOAT v1 `CodexThreadRuntimeParams.ts:90-101` @ 916b5ccc1b2, `goat-direct`).
pub const GOAT_DIRECT_MCP_SERVER: &str = "goat-direct";

/// Served only on [GOAT_DIRECT_MCP_SERVER], so the model sees them without a tool search and calls
/// them without a Code Mode cell around them.
pub const GOAT_DIRECT_TOOLS: [&str; 3] = ["goat_describe", "goat_call", "goat_screen_run"];

/// Codex waits this long for a GOAT MCP call: longer than GOAT's hour-long wait tools (v1
/// `CODEX_GOAT_MCP_TOOL_TIMEOUT_SEC`, CodexThreadRuntimeParams.ts:28).
pub const GOAT_MCP_TOOL_TIMEOUT_SEC: u64 = 65 * 60;

/// Codex waits this long for optional MCP servers before the first model request when external
/// MCP servers are injected (GOAT v1 `CodexThreadRuntimeParams.ts:19` @ `916b5ccc1b2`).
pub const MCP_OPTIONAL_STARTUP_GRACE_MS: u64 = 10_000;

/// Dotted config override key exposing the active GOAT thread id to Codex shell commands.
pub const SHELL_ENV_GOAT_THREAD_ID_KEY: &str = "shell_environment_policy.set.GOAT_THREAD_ID";

/// Build the dotted config overrides that give Codex the GOAT MCP server, twice: `goat` with
/// [GOAT_DIRECT_TOOLS] disabled (serving the other listed tools such as `goat_run`), and
/// `goat-direct` with only [GOAT_DIRECT_TOOLS], outside code mode and deferred loading.
pub fn goat_mcp_config(url: &str, token: &str) -> Map<String, Value> {
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), format!("Bearer {token}"));
    let mut config = Map::new();
    config.insert(
        format!("mcp_servers.{GOAT_MCP_SERVER}"),
        serde_json::json!({
            "url": url,
            "http_headers": headers,
            "disabled_tools": GOAT_DIRECT_TOOLS,
            "tool_timeout_sec": GOAT_MCP_TOOL_TIMEOUT_SEC,
        }),
    );
    config.insert(
        format!("mcp_servers.{GOAT_DIRECT_MCP_SERVER}"),
        serde_json::json!({
            "url": url,
            "http_headers": headers,
            "enabled_tools": GOAT_DIRECT_TOOLS,
            "omit_tools_from": ["code_mode", "deferred"],
            "tool_timeout_sec": GOAT_MCP_TOOL_TIMEOUT_SEC,
        }),
    );
    config
}

/// Thread settings that both the driver and the session recorder turn into `thread/start` and
/// `thread/resume` params, so recorded frames and driver frames are built the same way.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThreadOptions {
    pub runtime_workspace_roots: Option<Vec<String>>,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub cwd: String,
    pub approval_policy: Option<String>,
    pub sandbox: Option<String>,
    pub developer_instructions: Option<String>,
    /// `(url, token)` of the GOAT MCP server.
    pub goat_mcp: Option<(String, String)>,
    /// GOAT thread id forwarded into external stdio MCP server env as `GOAT_THREAD_ID`.
    pub thread_id: Option<String>,
    /// External MCP servers already filtered against user `config/read`.
    pub external_mcp: Vec<goat2_engine_api::ResolvedExternalMcpServer>,
    /// SessionSpec `native_subagent_limit` (crate::subagent_config).
    pub native_subagent_limit: Option<u32>,
    /// The Codex version from `initialize`'s user agent; None leaves out the subagent keys older
    /// Codex rejects.
    pub codex_version: Option<String>,
    /// Native background pre-compaction config overrides (`crate::compaction`).
    pub async_compaction_config: Map<String, Value>,
    /// Strict MCP-only sandbox mode (used by Agentic Dreaming): disables all user MCP servers,
    /// shell/plugin/hook/app features, `goat-direct`, and restricts `mcp_servers.goat` strictly
    /// to these tool names.
    pub strict_mcp_only_tools: Option<Vec<String>>,
    /// Bot API confinement: zero built-in tools, zero MCP servers (no GOAT server entry), and a
    /// resumable thread. Unlike [Self::strict_mcp_only_tools], this is not ephemeral and does not
    /// keep an allow-listed GOAT server.
    pub bot_api_confined: bool,
    /// User-configured MCP server names read from `config/read` to explicitly disable under
    /// strict MCP-only sandbox mode (`mcp_servers.<name>.enabled = false`).
    pub disabled_user_mcp_servers: Vec<String>,
}

/// Also disable web_search in [ThreadOptions::bot_api_confined_config]. The pinned schema lacks
/// view_image and apply_patch switches, so disable shell and unified exec.
const BOT_API_CONFINED_FEATURES_OFF: [&str; 8] = [
    "features.connectors",
    "features.plugins",
    "features.apps",
    "features.hooks",
    "features.codex_hooks",
    "features.shell_tool",
    "features.unified_exec",
    "features.web_search",
];

impl ThreadOptions {
    fn config(&self) -> Option<Map<String, Value>> {
        if self.bot_api_confined {
            return Some(self.bot_api_confined_config());
        }
        let mut config = Map::new();
        let mut injected_external = false;
        for server in &self.external_mcp {
            // Defense in depth: reject blank, dotted (e.g. "goat.url"), or built-in "goat" keys.
            if server.provider_name.trim().is_empty()
                || server.provider_name.contains('.')
                || server.provider_name.eq_ignore_ascii_case(GOAT_MCP_SERVER)
                || server
                    .provider_name
                    .eq_ignore_ascii_case(GOAT_DIRECT_MCP_SERVER)
            {
                continue;
            }
            let entry = match &server.transport {
                goat2_engine_api::ExternalMcpTransport::Stdio { command, args, env } => {
                    let mut env_map = crate::protocol::mcp_headers::sanitize_stdio_env(env);
                    if let Some(thread_id) = &self.thread_id {
                        env_map.insert("GOAT_THREAD_ID".to_string(), thread_id.clone());
                    }
                    serde_json::json!({
                        "command": command,
                        "args": args,
                        "env": env_map,
                    })
                }
                goat2_engine_api::ExternalMcpTransport::Http { url, headers } => {
                    let sanitized = crate::protocol::mcp_headers::sanitize_http_mcp_headers(
                        headers, None, None,
                    );
                    serde_json::json!({
                        "url": url,
                        "http_headers": sanitized.http_headers,
                    })
                }
            };
            config.insert(format!("mcp_servers.{}", server.provider_name), entry);
            injected_external = true;
        }
        if injected_external {
            config.insert(
                "mcp_optional_startup_grace_ms".to_string(),
                serde_json::json!(MCP_OPTIONAL_STARTUP_GRACE_MS),
            );
        }
        if let Some(allowed_tools) = &self.strict_mcp_only_tools {
            for user_server in &self.disabled_user_mcp_servers {
                if user_server.is_empty()
                    || user_server.contains('.')
                    || user_server.eq_ignore_ascii_case(GOAT_MCP_SERVER)
                    || user_server.eq_ignore_ascii_case(GOAT_DIRECT_MCP_SERVER)
                {
                    continue;
                }
                config.insert(
                    format!("mcp_servers.{user_server}.enabled"),
                    Value::Bool(false),
                );
            }
            for key in [
                "features.connectors",
                "features.plugins",
                "features.apps",
                "features.hooks",
                "features.codex_hooks",
                "features.shell_tool",
                "features.unified_exec",
            ] {
                config.insert(key.to_string(), Value::Bool(false));
            }
            config.extend(
                crate::subagent_config::native_subagent_config(
                    Some(0),
                    self.codex_version.as_deref(),
                )
                .config,
            );
            if let Some((url, token)) = &self.goat_mcp {
                let mut headers = BTreeMap::new();
                headers.insert("Authorization".to_string(), format!("Bearer {token}"));
                config.insert(
                    format!("mcp_servers.{GOAT_MCP_SERVER}"),
                    serde_json::json!({
                        "url": url,
                        "http_headers": headers,
                        "enabled_tools": allowed_tools,
                        "omit_tools_from": ["code_mode", "deferred"],
                        "tool_timeout_sec": GOAT_MCP_TOOL_TIMEOUT_SEC,
                    }),
                );
            }
            return (!config.is_empty()).then_some(config);
        }
        // v1 codexThreadRuntimeParams applies the subagent limit before GOAT's servers.
        config.extend(
            crate::subagent_config::native_subagent_config(
                self.native_subagent_limit,
                self.codex_version.as_deref(),
            )
            .config,
        );
        config.extend(self.async_compaction_config.clone());
        // Expose the active GOAT thread id to Codex shell commands without legacy env names.
        if let Some(thread_id) = self.thread_id.as_deref().filter(|id| !id.trim().is_empty()) {
            config.insert(
                SHELL_ENV_GOAT_THREAD_ID_KEY.to_string(),
                Value::String(thread_id.to_string()),
            );
        }
        // Insert built-in "goat" and "goat-direct" LAST so they always win.
        if let Some((url, token)) = &self.goat_mcp {
            for (k, v) in goat_mcp_config(url, token) {
                config.insert(k, v);
            }
        }
        (!config.is_empty()).then_some(config)
    }

    /// A session GOAT runs for itself never makes Codex trust the folder. A person's own thread
    /// keeps Codex's rule: refusing it would stop a writable start in every new folder.
    pub fn start_params(&self) -> ThreadStartParams {
        let restricted = self.bot_api_confined || self.strict_mcp_only_tools.is_some();
        // A writable sandbox in the person's config would make Codex refuse a restricted start.
        // Its turns are read-only anyway (runtime_defaults).
        let sandbox = (self.sandbox.clone()).or_else(|| restricted.then(|| "read-only".into()));
        ThreadStartParams {
            model: self.model.clone(),
            cwd: Some(self.cwd.clone()),
            runtime_workspace_roots: self.runtime_workspace_roots.clone(),
            approval_policy: self.approval_policy.clone().map(Value::String),
            sandbox,
            config: self.config(),
            developer_instructions: self.developer_instructions.clone(),
            ephemeral: (self.strict_mcp_only_tools.is_some() && !self.bot_api_confined)
                .then_some(true),
            service_name: None,
            service_tier: self.service_tier.clone(),
            disable_implicit_project_trust: restricted.then_some(true),
        }
    }

    /// Config for a bot API confined thread: every named user MCP server off (including one
    /// named `goat` or `goat-direct`), no GOAT server object, tool features off, native
    /// subagents off. Shell environment and external servers are omitted.
    fn bot_api_confined_config(&self) -> Map<String, Value> {
        let mut config = Map::new();
        for user_server in &self.disabled_user_mcp_servers {
            if user_server.is_empty()
                || user_server.contains('.')
                || user_server.chars().any(char::is_whitespace)
            {
                continue;
            }
            config.insert(
                format!("mcp_servers.{user_server}.enabled"),
                Value::Bool(false),
            );
        }
        for key in BOT_API_CONFINED_FEATURES_OFF {
            config.insert(key.to_string(), Value::Bool(false));
        }
        // WebSearchMode in the pinned config schema. `disabled` is the off value.
        config.insert("web_search".to_string(), Value::String("disabled".into()));
        config.extend(
            crate::subagent_config::native_subagent_config(Some(0), self.codex_version.as_deref())
                .config,
        );
        config
    }

    pub fn resume_params(&self, thread_id: &str) -> ThreadResumeParams {
        ThreadResumeParams {
            thread_id: thread_id.into(),
            model: self.model.clone(),
            cwd: Some(self.cwd.clone()),
            runtime_workspace_roots: self.runtime_workspace_roots.clone(),
            approval_policy: self.approval_policy.clone().map(Value::String),
            sandbox: self.sandbox.clone(),
            config: self.config(),
            developer_instructions: self.developer_instructions.clone(),
            service_tier: self.service_tier.clone(),
            exclude_turns: true,
        }
    }

    /// `thread/fork` params preserving every workspace, sandbox, approval, MCP, and confinement
    /// override from [ThreadOptions] when falling back from a `modelProviderMismatch` on resume.
    pub fn fork_params(&self, thread_id: &str) -> ThreadForkParams {
        ThreadForkParams {
            thread_id: thread_id.into(),
            last_turn_id: None,
            cwd: Some(self.cwd.clone()),
            model: self.model.clone(),
            runtime_workspace_roots: self.runtime_workspace_roots.clone(),
            approval_policy: self.approval_policy.clone().map(Value::String),
            sandbox: self.sandbox.clone(),
            config: self.config(),
            developer_instructions: self.developer_instructions.clone(),
            ephemeral: (self.strict_mcp_only_tools.is_some() && !self.bot_api_confined)
                .then_some(true),
            service_tier: self.service_tier.clone(),
            exclude_turns: true,
        }
    }
}

/// `turn/start` params for these input items (see [crate::attachments::codex_input]).
pub fn turn_start_params(
    thread_id: &str,
    input: Vec<UserInput>,
    client_message_id: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
) -> TurnStartParams {
    TurnStartParams {
        thread_id: thread_id.into(),
        input,
        client_turn_id: None,
        client_user_message_id: client_message_id.map(str::to_string),
        cwd: None,
        model: model.map(str::to_string),
        effort: effort.map(str::to_string),
        approval_policy: None,
        approvals_reviewer: None,
        sandbox_policy: None,
        summary: None,
        service_tier: None,
        collaboration_mode: None,
        additional_context: None,
    }
}

pub fn turn_steer_params(
    thread_id: &str,
    expected_turn_id: &str,
    input: Vec<UserInput>,
    client_message_id: Option<&str>,
) -> TurnSteerParams {
    TurnSteerParams {
        thread_id: thread_id.into(),
        input,
        expected_turn_id: expected_turn_id.into(),
        client_user_message_id: client_message_id.map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn initialize_identifies_goat() {
        let params = serde_json::to_value(InitializeParams::goat("1.2.3")).unwrap();
        assert_eq!(params["clientInfo"]["name"], "GOAT");
        assert_eq!(params["clientInfo"]["title"], "GOAT");
        assert_eq!(params["clientInfo"]["version"], "1.2.3");
    }

    #[test]
    fn start_and_resume_inject_shell_env_thread_id_and_omit_tools_override() {
        let opts = ThreadOptions {
            cwd: "/workspace".into(),
            thread_id: Some("thr-launch-42".into()),
            goat_mcp: Some(("http://127.0.0.1:4242/mcp".into(), "tok-123".into())),
            ..Default::default()
        };

        let start = opts.start_params();
        let start_cfg = start.config.expect("start config present");
        assert_eq!(
            start_cfg.get(SHELL_ENV_GOAT_THREAD_ID_KEY),
            Some(&json!("thr-launch-42"))
        );
        assert!(start_cfg.contains_key("mcp_servers.goat"));
        assert!(start_cfg.contains_key("mcp_servers.goat-direct"));
        assert!(!start_cfg.contains_key("tools.mcp__goat__"));
        assert!(
            start_cfg.keys().all(|k| !k.starts_with("tools.")),
            "unexpected tools.* override keys: {:?}",
            start_cfg.keys().collect::<Vec<_>>()
        );
        // Only GOAT_THREAD_ID is injected under shell_environment_policy.set.*.
        let shell_env_keys: Vec<&str> = start_cfg
            .keys()
            .filter(|k| k.starts_with("shell_environment_policy."))
            .map(String::as_str)
            .collect();
        assert_eq!(shell_env_keys, vec![SHELL_ENV_GOAT_THREAD_ID_KEY]);

        let resume = opts.resume_params("codex-native-1");
        assert_eq!(resume.config, Some(start_cfg));
    }

    #[test]
    fn omits_shell_env_when_unset_or_blank_and_never_injects_tools_override() {
        let empty = ThreadOptions {
            cwd: "/workspace".into(),
            thread_id: None,
            goat_mcp: None,
            ..Default::default()
        };
        assert_eq!(empty.start_params().config, None);
        assert_eq!(empty.resume_params("codex-native-1").config, None);

        let blank_thread = ThreadOptions {
            cwd: "/workspace".into(),
            thread_id: Some("   ".into()),
            goat_mcp: None,
            ..Default::default()
        };
        assert_eq!(blank_thread.start_params().config, None);
        assert_eq!(blank_thread.resume_params("codex-native-1").config, None);

        // Only thread_id set -> shell env present, tools.mcp__goat__ absent.
        let thread_only = ThreadOptions {
            cwd: "/workspace".into(),
            thread_id: Some("thr-only-1".into()),
            goat_mcp: None,
            ..Default::default()
        };
        let cfg = thread_only.start_params().config.expect("config present");
        assert_eq!(
            cfg.get(SHELL_ENV_GOAT_THREAD_ID_KEY),
            Some(&json!("thr-only-1"))
        );
        assert!(!cfg.contains_key("tools.mcp__goat__"));

        // Only goat_mcp set -> MCP servers present, shell env and tools.mcp__goat__ absent.
        let mcp_only = ThreadOptions {
            cwd: "/workspace".into(),
            thread_id: None,
            goat_mcp: Some(("http://127.0.0.1:4242/mcp".into(), "tok-123".into())),
            ..Default::default()
        };
        let cfg = mcp_only
            .resume_params("codex-native-2")
            .config
            .expect("config present");
        assert!(!cfg.contains_key(SHELL_ENV_GOAT_THREAD_ID_KEY));
        assert!(cfg.contains_key("mcp_servers.goat"));
        assert!(cfg.contains_key("mcp_servers.goat-direct"));
        assert!(!cfg.contains_key("tools.mcp__goat__"));

        // Blank thread_id with goat_mcp set -> shell env omitted, tools.mcp__goat__ absent.
        let blank_with_mcp = ThreadOptions {
            cwd: "/workspace".into(),
            thread_id: Some(" \t ".into()),
            goat_mcp: Some(("http://127.0.0.1:4242/mcp".into(), "tok-123".into())),
            ..Default::default()
        };
        let cfg = blank_with_mcp
            .start_params()
            .config
            .expect("config present");
        assert!(!cfg.contains_key(SHELL_ENV_GOAT_THREAD_ID_KEY));
        assert!(!cfg.contains_key("tools.mcp__goat__"));
    }

    #[test]
    fn codex_0_177_4_client_turn_id_and_thread_metadata_list_round_trip() {
        let mut params = turn_start_params(
            "thr-1",
            vec![UserInput::text("hello")],
            Some("msg-1"),
            Some("gpt-6.1-terra"),
            Some("high"),
        );
        params.client_turn_id = Some("run_abc123".into());
        let wire = serde_json::to_value(&params).unwrap();
        assert_eq!(wire["clientTurnId"], json!("run_abc123"));
        assert_eq!(wire["clientUserMessageId"], json!("msg-1"));

        // `TurnInfo` decodes `clientTurnId` and inline `metadata` page.
        let turn: TurnInfo = serde_json::from_value(json!({
            "id": "turn-7",
            "clientTurnId": "run_abc123",
            "status": "completed",
            "metadata": {
                "data": [{
                    "turnId": "turn-7",
                    "firstSeenOrdinal": 2,
                    "sourceItemId": "item-9",
                    "record": { "type": "attachment", "path": "README.md" }
                }],
                "nextCursor": "cur-2"
            }
        }))
        .unwrap();
        assert_eq!(turn.client_turn_id.as_deref(), Some("run_abc123"));
        let page = turn.metadata.expect("inline metadata page");
        assert_eq!(page.data.len(), 1);
        assert_eq!(page.data[0].turn_id, "turn-7");
        assert_eq!(page.data[0].first_seen_ordinal, 2);
        assert_eq!(page.data[0].source_item_id.as_deref(), Some("item-9"));
        assert_eq!(page.next_cursor.as_deref(), Some("cur-2"));

        // `ThreadMetadataListParams` clamps limit into 1..=128 and serializes camelCase.
        let low = ThreadMetadataListParams::new("thr-1", Some("turn-7"), None, Some(0));
        assert_eq!(low.limit, Some(1));
        let high = ThreadMetadataListParams::new("thr-1", None, Some("cur-2"), Some(999));
        assert_eq!(high.limit, Some(THREAD_METADATA_LIST_MAX_LIMIT));
        let wire_list = serde_json::to_value(&high).unwrap();
        assert_eq!(wire_list["threadId"], json!("thr-1"));
        assert_eq!(wire_list["cursor"], json!("cur-2"));
        assert_eq!(wire_list["limit"], json!(128));
        assert!(wire_list.get("turnId").is_none());

        // `ThreadMetadataListResponse` decodes data, nextCursor, and unavailableTurnIds.
        let resp: ThreadMetadataListResponse = serde_json::from_value(json!({
            "data": [{
                "turnId": "turn-7",
                "firstSeenOrdinal": 5,
                "sourceItemId": null,
                "record": { "type": "steer", "contentIndex": 0, "input": { "type": "text", "text": "hi" } }
            }],
            "nextCursor": null,
            "unavailableTurnIds": ["turn-6"]
        }))
        .unwrap();
        assert_eq!(resp.data.len(), 1);
        assert_eq!(resp.next_cursor, None);
        assert_eq!(resp.unavailable_turn_ids, vec!["turn-6".to_owned()]);

        // `deadline_for` covers `thread/metadata/list`.
        assert_eq!(
            crate::transport::deadline_for(crate::protocol::methods::THREAD_METADATA_LIST),
            Some(std::time::Duration::from_secs(30))
        );
    }
}
