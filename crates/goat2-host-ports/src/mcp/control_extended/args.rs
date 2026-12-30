//! Typed input structs for the extended control-plane MCP paths.

use goat2_contracts::{BotFace, ModelSelection, RuntimeMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `environment.settings_schema` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSettingsSchemaArgs {
    #[serde(default)]
    pub keys: Option<Vec<String>>,
    #[serde(default)]
    pub writable_by: Option<String>,
}

/// `bot.list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotListArgs {
    #[serde(default)]
    pub role: Option<String>,
}

/// `bot.read` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotReadArgs {
    pub bot_id: String,
}

/// `bot.create` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotCreateArgs {
    pub name: String,
    #[serde(default)]
    pub purpose: Option<String>,
    #[serde(default)]
    pub face: Option<BotFace>,
    #[serde(default)]
    pub default_model_selection: Option<ModelSelection>,
    #[serde(default)]
    pub instructions: Option<String>,
    pub client_request_id: String,
}

/// `bot.update` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotUpdateArgs {
    pub bot_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub purpose: Option<String>,
    #[serde(default)]
    pub face: Option<BotFace>,
    #[serde(default)]
    pub default_model_selection: Option<ModelSelection>,
    #[serde(default)]
    pub instructions: Option<String>,
    /// The bot thread's runtime mode (`BotProfile.runtimeMode`, #4407). An agent may set at most
    /// its own thread's mode; a person approves every `bot.update` either way.
    #[serde(default)]
    pub runtime_mode: Option<RuntimeMode>,
    /// Missing leaves the destination untouched, null clears it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "goat2_contracts::execution_machine::work_machine::deserialize_patch"
    )]
    pub default_work_machine_id: Option<Option<String>>,
    pub client_request_id: String,
}

impl BotUpdateArgs {
    /// True when the call names no field to change (`empty_patch`).
    pub fn is_empty_patch(&self) -> bool {
        self.name.is_none()
            && self.purpose.is_none()
            && self.face.is_none()
            && self.default_model_selection.is_none()
            && self.instructions.is_none()
            && self.runtime_mode.is_none()
            && self.default_work_machine_id.is_none()
    }
}

/// `mcp_server.list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpServerListArgs {
    #[serde(default)]
    pub enabled_only: Option<bool>,
}

/// `mcp_server.status` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpServerStatusArgs {
    #[serde(default)]
    pub name: Option<String>,
}

/// `mcp.events` arguments (cursor-based poll or bounded long-poll).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpEventsArgs {
    #[serde(default)]
    pub after_seq: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    #[serde(default)]
    pub wait_ms: Option<u64>,
}

/// `workflow.run` arguments (H-28 sandboxed dynamic workflow execution).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowRunArgs {
    pub client_request_id: String,
    pub interpreter: String,
    #[serde(default)]
    pub script_path: Option<String>,
    #[serde(default)]
    pub script: Option<String>,
    #[serde(default)]
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub payload: Option<Value>,
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub allow_workspace_write: Option<bool>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// Loopback ports the script may use; needs `network: "loopback_only"`.
    #[serde(default)]
    pub allow_local_ports: Option<Vec<u16>>,
    /// Paths outside the workspace a person must approve for this run.
    #[serde(default)]
    pub filesystem_ask: Option<Vec<goat2_host_projects::sandbox::FilesystemAskRule>>,
}

/// `skill.list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillListArgs {
    #[serde(default)]
    pub include_built_in: Option<bool>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub enabled_only: Option<bool>,
}

/// `skill.set_enabled` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillSetEnabledArgs {
    pub name: String,
    #[serde(default)]
    pub scope: Option<String>,
    pub enabled: bool,
    pub client_request_id: String,
}

/// `secret.list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretListArgs {
    #[serde(default)]
    pub scope: Option<String>,
}

/// `channel.list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChannelListArgs {
    #[serde(default)]
    pub kind: Option<String>,
}

/// `channel.status` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChannelStatusArgs {
    #[serde(default)]
    pub channel_id: Option<String>,
}
