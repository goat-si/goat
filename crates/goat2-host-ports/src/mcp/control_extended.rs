//! The extended control-plane MCP paths (moved from goat2-host `mcp/control_extended.rs`, PART_HOT
//! Wave 2 W2-ports): the router and core both route by them. W2-mcp added what the router half
//! (goat2-host-mcp) and the host half (goat2-host `mcp/control_extended.rs`) both run: the typed
//! arguments, the shared validators, the gate-target digests and the settings schema.

use goat2_contracts::{BotFace, ModelSelection, RuntimeMode, limits::BOT_INSTRUCTIONS_MAX_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{ErrorCode, SurfaceResult};
use crate::skills::builtin::{built_in_skill_names_for_display, canonical_built_in_skill_name};

pub use super::secret_fetch::*;

/// Returns `true` when `path` is handled by this module.
pub fn handles(path: &str) -> bool {
    matches!(
        path,
        "environment.settings_schema"
            | "bot.list"
            | "bot.read"
            | "bot.create"
            | "bot.update"
            | "mcp_server.list"
            | "mcp_server.status"
            | "mcp.events"
            | "workflow.run"
            | "skill.list"
            | "skill.set_enabled"
            | "secret.list"
            | "secret.fetch"
            | "secret.locate_peer_vault"
            | "channel.list"
            | "channel.status"
    ) || super::control_plane::handles(path)
}

pub const MAX_SCHEMA_KEYS: usize = 64;
pub const MAX_CLIENT_REQUEST_ID_UTF16: usize = 256;
pub const MAX_BOT_NAME_CHARS: usize = 120;
pub const MAX_BOT_PURPOSE_CHARS: usize = 2000;
pub const MAX_BOT_INSTRUCTIONS_CHARS: usize = 16_384;
pub const MAX_SKILL_NAME_LEN: usize = 128;

pub const VALID_BOT_SHAPES: [&str; 17] = [
    "goat", "round", "squircle", "bean", "pebble", "hex", "tri", "cloud", "flower", "drop",
    "diamond", "shield", "tall", "cat", "star", "clover", "ghost",
];
pub const VALID_BOT_COLORS: [&str; 11] = [
    "zinc", "slate", "stone", "clay", "ember", "wheat", "moss", "glacier", "goat", "dusk",
    "heather",
];

// ------------------------------------------------------------------ Typed Input Structs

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

pub fn bot_create_gate_target(args: &BotCreateArgs) -> String {
    let face_json = args
        .face
        .as_ref()
        .and_then(|face| serde_json::to_string(face).ok())
        .unwrap_or_default();
    let model_json = args
        .default_model_selection
        .as_ref()
        .and_then(|sel| serde_json::to_string(sel).ok())
        .unwrap_or_default();
    let purpose_present = if args.purpose.is_some() { "1" } else { "0" };
    let instructions_present = if args.instructions.is_some() {
        "1"
    } else {
        "0"
    };
    crate::util::stable_id(&[
        "bot.create",
        args.client_request_id.trim(),
        args.name.trim(),
        purpose_present,
        args.purpose.as_deref().unwrap_or(""),
        &face_json,
        &model_json,
        instructions_present,
        args.instructions.as_deref().unwrap_or(""),
    ])
}

pub fn bot_update_gate_target(args: &BotUpdateArgs) -> String {
    let bot_id = args.bot_id.trim();
    let name_trimmed = args.name.as_deref().map(str::trim);
    let name_present = if name_trimmed.is_some() { "1" } else { "0" };
    let purpose_present = if args.purpose.is_some() { "1" } else { "0" };
    let face_json = args
        .face
        .as_ref()
        .and_then(|face| serde_json::to_string(face).ok())
        .unwrap_or_default();
    let model_json = args
        .default_model_selection
        .as_ref()
        .and_then(|sel| serde_json::to_string(sel).ok())
        .unwrap_or_default();
    let instructions_present = if args.instructions.is_some() {
        "1"
    } else {
        "0"
    };
    let mut parts = vec![
        "bot.update",
        bot_id,
        args.client_request_id.trim(),
        name_present,
        name_trimmed.unwrap_or(""),
        purpose_present,
        args.purpose.as_deref().unwrap_or(""),
        &face_json,
        &model_json,
        instructions_present,
        args.instructions.as_deref().unwrap_or(""),
    ];
    // Only a call that sets a runtime mode adds it, so every other call keeps its approval key. The
    // mode also follows the digest (`<botId>:<digest>@<mode>`) so the approval card names it.
    let mode = args.runtime_mode.as_ref().map(|m| m.as_str().to_owned());
    let keyed = mode.as_deref().map(|m| format!("runtimeMode={m}"));
    if let Some(keyed) = keyed.as_deref() {
        parts.push(keyed);
    }
    // Bind the exact change to approval. Only a patch touching the destination adds
    // a part, so older approvals keep their digest. An empty id is reserved for clear.
    let machine = args
        .default_work_machine_id
        .as_ref()
        .map(|id| format!("defaultWorkMachineId={}", id.as_deref().unwrap_or_default()));
    if let Some(field) = machine.as_deref() {
        parts.push(field);
    }
    let digest = crate::util::stable_id(&parts);
    let mut target = match mode {
        Some(mode) => format!("{bot_id}:{digest}@{mode}"),
        None => format!("{bot_id}:{digest}"),
    };
    if let Some(field) = machine {
        target.push('#');
        target.push_str(&field);
    }
    target
}

// ------------------------------------------------------------------ Shared Validation Helpers

pub fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

pub fn valid_client_request_id(id: &str) -> bool {
    !id.trim().is_empty() && id.encode_utf16().count() <= MAX_CLIENT_REQUEST_ID_UTF16
}

pub fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.encode_utf16().count() <= MAX_CLIENT_REQUEST_ID_UTF16
}

pub fn validate_bot_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("name must not be blank".into());
    }
    if trimmed.chars().count() > MAX_BOT_NAME_CHARS {
        return Err(format!(
            "name must be at most {MAX_BOT_NAME_CHARS} characters"
        ));
    }
    Ok(())
}

pub fn validate_bot_purpose(purpose: &str) -> Result<(), String> {
    if purpose.chars().count() > MAX_BOT_PURPOSE_CHARS {
        return Err(format!(
            "purpose must be at most {MAX_BOT_PURPOSE_CHARS} characters"
        ));
    }
    Ok(())
}

pub fn validate_bot_instructions(instructions: &str) -> Result<(), String> {
    if !crate::bot::registry::instructions_fit(Some(instructions))
        || instructions.chars().count() > MAX_BOT_INSTRUCTIONS_CHARS
    {
        return Err(format!(
            "instructions must fit in {BOT_INSTRUCTIONS_MAX_BYTES} UTF-8 bytes"
        ));
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
pub fn validate_bot_face(face: &BotFace, entry: Option<&Value>) -> Result<(), SurfaceResult> {
    if face.goat {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "The main bot emblem flag cannot be set on bot faces.",
            false,
        ));
    }
    if !VALID_BOT_SHAPES.contains(&face.shape.as_str()) {
        let msg = format!(
            "Invalid face.shape. Expected one of: {}.",
            VALID_BOT_SHAPES.join(", ")
        );
        return Err(match entry {
            Some(e) => super::invalid(e, msg),
            None => invalid_params(msg),
        });
    }
    if !VALID_BOT_COLORS.contains(&face.color.as_str()) {
        let msg = format!(
            "Invalid face.color. Expected one of: {}.",
            VALID_BOT_COLORS.join(", ")
        );
        return Err(match entry {
            Some(e) => super::invalid(e, msg),
            None => invalid_params(msg),
        });
    }
    Ok(())
}

pub fn validate_model_selection_syntax(selection: &ModelSelection) -> Result<(), String> {
    if !crate::control::provider::validate_instance_id(selection.instance_id.as_str()) {
        return Err(
            "defaultModelSelection.instanceId must start with a letter and use only letters, digits, '_' or '-' (1 to 64 characters)"
                .into(),
        );
    }
    if selection.model.trim().is_empty() {
        return Err("defaultModelSelection.model must not be blank".into());
    }
    Ok(())
}

pub fn validate_skill_set_enabled(name: &str, scope: Option<&str>) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("name must not be blank".into());
    }
    if trimmed.len() > MAX_SKILL_NAME_LEN || trimmed.chars().any(char::is_control) {
        return Err(format!(
            "name must be at most {MAX_SKILL_NAME_LEN} bytes and contain no control characters"
        ));
    }
    match scope {
        None => Ok(()),
        Some("global") => Ok(()),
        Some("built_in") => {
            if canonical_built_in_skill_name(trimmed).is_none() {
                return Err(format!(
                    "Unknown built-in skill '{}'. Expected one of: {}.",
                    crate::secrets::redact::redact_text(trimmed),
                    built_in_skill_names_for_display()
                ));
            }
            Ok(())
        }
        Some(_) => Err("scope must be 'global' or 'built_in'".into()),
    }
}

pub fn is_valid_channel_kind(kind: &str) -> bool {
    matches!(
        kind,
        "all" | "bot_alerts" | "mesh" | "phone" | "browser_relay" | "forge"
    )
}

pub struct SettingSchemaSpec {
    pub key: &'static str,
    pub value_type: &'static str,
    pub description: &'static str,
    pub writable_by: &'static str,
    pub readable_by_agent: bool,
    pub allowed_values: Option<&'static [&'static str]>,
    pub reason: Option<&'static str>,
}

pub const SETTINGS_SCHEMA: [SettingSchemaSpec; 78] = [
    SettingSchemaSpec {
        key: "driverDefaultAccounts",
        value_type: "object",
        description: "The account each provider uses when a new session names none ({driver: instance id}).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "A person chooses which account a provider uses. An agent changes one with provider.use, which has its own approval.",
        ),
    },
    SettingSchemaSpec {
        key: "providerAccountOrder",
        value_type: "object",
        description: "Per provider, the order its other accounts are tried in when the default cannot take work ({driver: [instance id]}).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "A person chooses the order of their accounts. An agent changes it with provider.update, which has its own approval.",
        ),
    },
    SettingSchemaSpec {
        key: "pausedAccounts",
        value_type: "object",
        description: "Per provider, accounts that are never chosen for a session that names no account ({driver: [instance id]}).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "A person decides which of their accounts are paused. An agent pauses one with provider.update, which has its own approval.",
        ),
    },
    SettingSchemaSpec {
        key: "automaticAccountSwitching",
        value_type: "boolean",
        description: "Let GOAT move work off an account that cannot take it (on by default).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person decides whether work may move between their accounts."),
    },
    SettingSchemaSpec {
        key: "excludeApiKeysFromAutoSwitch",
        value_type: "boolean",
        description: "Never choose an API key account in place of a closed one, since it bills per use (on by default).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("It decides whether work may bill an API key. A person chooses it."),
    },
    SettingSchemaSpec {
        key: "codexAllowExtraCredits",
        value_type: "boolean",
        description: "Let Codex go on with paid credits after the plan limits are used up (off by default).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("It spends paid credits. A person chooses it."),
    },
    SettingSchemaSpec {
        key: "runningSessionSwitchPolicy",
        value_type: "string",
        description: "What running sessions do when their provider account is switched (ask, restart or keep).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: Some(&["ask", "restart", "keep"]),
        reason: Some("A person decides what happens to running sessions."),
    },
    SettingSchemaSpec {
        key: "claudeOAuthUsageChecks",
        value_type: "boolean",
        description: "Let GOAT read Claude usage with the account's own sign-in when a person asks for it (off by default).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("It uses the person's Claude sign-in. A person allows it."),
    },
    SettingSchemaSpec {
        key: "defaultExecutionMachine",
        value_type: "string",
        description: "Where new work starts (last, hub, or a machine node id).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("It decides where the person's new work runs. A person chooses it."),
    },
    SettingSchemaSpec {
        key: "pullRequestWatchPolicy",
        value_type: "object",
        description: "Policy for watched pull request events.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person chooses when watched pull requests wake their threads."),
    },
    // Agent-writable keys match control/settings.rs.
    SettingSchemaSpec {
        key: "computerUseEnabled",
        value_type: "boolean",
        description: "Whether desktop computer-use automation is enabled on this host. Agents may turn it off; only a person turns it on (#4146).",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "promptSuggestions",
        value_type: "boolean",
        description: "Whether the composer offers a predicted next prompt after a run completes (default true).",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "newWorktreesStartFromOrigin",
        value_type: "boolean",
        description: "Whether newly created git worktrees default to starting from the remote-tracking base ref.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "textGenerationModelSelection",
        value_type: "object",
        description: "Default provider instance and model used for background text generation such as thread titles.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "threadTitleInstructions",
        value_type: "string",
        description: "Optional extra guidance appended to automatic thread title generation (at most 4096 UTF-16 units).",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "sourceControlWritingStyle",
        value_type: "string",
        description: "Writing style for generated commit and pull request text.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: Some(&["repo_conventions", "conventional_commits", "custom"]),
        reason: None,
    },
    SettingSchemaSpec {
        key: "sourceControlCustomInstructions",
        value_type: "string",
        description: "Custom instructions for generated source-control text.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "followChangeRequestTemplates",
        value_type: "boolean",
        description: "Use the repository's change request template when available.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "disabledGlobalSkills",
        value_type: "array<string>",
        description: "List of global skill identifiers disabled on this host.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "disabledBuiltInSkills",
        value_type: "array<string>",
        description: "List of built-in skill identifiers disabled on this host.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "agentToolListing",
        value_type: "enum",
        description: "Which tool listing mode the host exposes to agent sessions.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: Some(&["core", "full", "core_eval"]),
        reason: None,
    },
    SettingSchemaSpec {
        key: "storageCleanup",
        value_type: "object",
        description: "Automatic storage and worktree retention cleanup policy.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "worktreeCleanup",
        value_type: "object|null",
        description: "Optional override for worktree cleanup thresholds; null falls back to storageCleanup.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "snoozePresets",
        value_type: "array<object>",
        description: "Ordered list of thread snooze menu presets (up to 8 entries).",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "snoozeLimitedThreads",
        value_type: "boolean",
        description: "Automatically snooze threads that hit a provider usage limit until the limit resets.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "autoResumeLimitedThreads",
        value_type: "boolean",
        description: "Automatically resume threads that hit a provider usage limit once the limit resets.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "automaticGitFetchInterval",
        value_type: "integer",
        description: "Periodic isolated upstream git fetch interval in milliseconds (0 disables automatic upstream fetches; max 3600000).",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "sidebarAutoSettleOnMerge",
        value_type: "boolean",
        description: "Automatically settle a thread once its linked pull request merges.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "sidebarAutoSettleKeepPullRequests",
        value_type: "boolean",
        description: "Keep threads with open pull requests from auto-settling due to inactivity.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "mcpLazyStartServers",
        value_type: "string[]",
        description: "Names of stdio MCP servers started on first use and stopped after two idle minutes when the host's lazy default is off (GOAT2_MCP_LAZY_DEFAULT=0); applies to new sessions.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    SettingSchemaSpec {
        key: "mcpEagerServers",
        value_type: "string[]",
        description: "Names of stdio MCP servers that start with every session and stay up; every other stdio server starts on first use and stops after two idle minutes; applies to new sessions.",
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    },
    // 4 explicit person-only keys
    SettingSchemaSpec {
        key: "mcpServers",
        value_type: "object",
        description: "Configured external MCP servers with redacted secret slot metadata.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "External MCP server configuration is person-only via CLI or settings UI; use mcp_server.list and mcp_server.status for redacted read-only inspection.",
        ),
    },
    SettingSchemaSpec {
        key: "goatBotAlerts",
        value_type: "enum",
        description: "Which bot attention events trigger notifications for the person.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: Some(&["needs_you", "needs_you_and_results", "off"]),
        reason: Some("Bot notification routing is person-only via CLI or settings UI."),
    },
    SettingSchemaSpec {
        key: "keepAwakeWhileAgentsWork",
        value_type: "boolean",
        description: "Whether the host prevents the machine from sleeping while agents are working.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Machine sleep policy is person-only via CLI or settings UI."),
    },
    SettingSchemaSpec {
        key: "artifactStorageLimitGiB",
        value_type: "number",
        description: "How much compressed text this machine's artifacts may use, in GiB (1 to 1024, default 10). The search index comes on top.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "This machine's artifact storage limit is person-only via CLI or settings UI.",
        ),
    },
    SettingSchemaSpec {
        key: "projectServerIdleMinutes",
        value_type: "number",
        description: "Minutes without use after which a project server is stopped, unless a person keeps it running (1 to 1440, default 30).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person decides how much of this machine project servers may use."),
    },
    SettingSchemaSpec {
        key: "projectServerMaxPerProject",
        value_type: "number",
        description: "How many servers one project may run at once (1 to 6, default 3).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person decides how much of this machine project servers may use."),
    },
    SettingSchemaSpec {
        key: "projectServerMaxGlobal",
        value_type: "number",
        description: "How many project servers this machine may run at once (1 to 16, default 8).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person decides how much of this machine project servers may use."),
    },
    SettingSchemaSpec {
        key: "projectServerMemoryCapMiB",
        value_type: "number",
        description: "Memory one project server may use, in MiB (256 to 6144, default 2048). One over it for a minute is ended.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person decides how much of this machine project servers may use."),
    },
    SettingSchemaSpec {
        key: "keepAwakeDisplay",
        value_type: "boolean",
        description: "Whether the host also prevents display sleep while keep-awake assertions are active.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Machine sleep policy is person-only via CLI or settings UI."),
    },
    SettingSchemaSpec {
        key: "hubStandbyReplication",
        value_type: "boolean",
        description: "Whether this machine copies its bots to a standby machine in the background while it is the bots' home.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person decides whether bot data leaves its home machine."),
    },
    SettingSchemaSpec {
        key: "hubStandbyMachines",
        value_type: "string[]",
        description: "Node ids that may hold the standby copy; empty lets GOAT choose.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person decides whether bot data leaves its home machine."),
    },
    SettingSchemaSpec {
        key: "lanConnections",
        value_type: "boolean",
        description: "Whether other machines and phones may connect to this one directly on this network (off on Windows).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Connections on this network are person-only via CLI or settings UI."),
    },
    SettingSchemaSpec {
        key: "directMode",
        value_type: "enum",
        description: "How other machines and phones reach this one directly: off (relays only), tailnet (Tailscale addresses only) or lan (this network and Tailscale); off on Windows.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: Some(&["off", "tailnet", "lan"]),
        reason: Some("Connections on this network are person-only via CLI or settings UI."),
    },
    SettingSchemaSpec {
        key: "automaticRuntimeUpdates",
        value_type: "boolean",
        description: "Whether provider CLIs and OpenCodex update on their own while this machine is idle (an OpenCodex Child follows its Home).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Automatic update policy is person-only via CLI or settings UI."),
    },
    SettingSchemaSpec {
        key: "automaticServerUpdates",
        value_type: "boolean",
        description: "Whether this machine's GOAT 2 server (and the desktop app's installs) update on their own while idle (an OpenCodex Child follows its Home).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Automatic update policy is person-only via CLI or settings UI."),
    },
    SettingSchemaSpec {
        key: "automaticUpdateWindow",
        value_type: "object|null",
        description: "The daily local time at which automatic updates stop running threads instead of waiting for them; null always waits.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Automatic update policy is person-only via CLI or settings UI."),
    },
    SettingSchemaSpec {
        key: "enableAgentThemeWrites",
        value_type: "boolean",
        description: "Whether agents with settings access are allowed to publish environment themes.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Agent theme write permission is person-only via CLI or settings UI."),
    },
    // Host-only CUA & cursor keys
    SettingSchemaSpec {
        key: "cuaStrictInputGuards",
        value_type: "boolean",
        description: "Whether strict computer-use input guards (paste block, chat send confirmation, table-cell edit guard) are enforced.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person chooses whether input guards restrict agents."),
    },
    SettingSchemaSpec {
        key: "enableComputerScreenCapture",
        value_type: "boolean",
        description: "Whether computer use may capture screen pixels; false keeps it to the accessibility tree and refuses screenshots.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person chooses whether computer use may capture screen pixels."),
    },
    SettingSchemaSpec {
        key: "finalConfirm",
        value_type: "boolean",
        description: "Whether normal threads pause once via request.ask before externally visible sends, posts, purchases, deletions, or final submits (default false).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "A person chooses whether agents pause for final confirmation before external actions.",
        ),
    },
    SettingSchemaSpec {
        key: "vaultFenceEnabled",
        value_type: "boolean",
        description: "Whether agents start behind the Vault fence, which keeps them out of GOAT's data folders and the Keychain (default false).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person chooses whether agents run behind the Vault fence."),
    },
    SettingSchemaSpec {
        key: "enforceWorkspaceTransferInFullAccess",
        value_type: "boolean",
        description: "Whether Google Workspace data is also checked before it reaches an AI account in full access (default false).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "A person decides whether Google Workspace data is checked before it reaches an AI account in full access.",
        ),
    },
    SettingSchemaSpec {
        key: "enableAgentBrowserAccess",
        value_type: "boolean",
        description: "Whether agents may use browser tabs on this machine (off refuses every agent tab call).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person chooses whether agents may use the browser."),
    },
    SettingSchemaSpec {
        key: "blockedBrowserHosts",
        value_type: "array",
        description: "Hosts agent browser tabs may never reach, each with its subdomains (bare host names).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person chooses which browser hosts agents may not use."),
    },
    SettingSchemaSpec {
        key: "browserCaptureRedaction",
        value_type: "enum",
        description: "Where browser captures hide passwords and secrets: every site, every site but localhost (default), or none.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: Some(&["all", "skip-localhost", "off"]),
        reason: Some(
            "It decides where browser capture redaction runs; a person chooses in Settings.",
        ),
    },
    // Forge account choice (#4224): which logged-in gh account GOAT uses per GitHub host.
    SettingSchemaSpec {
        key: "githubAccountChoices",
        value_type: "object",
        description: "Preferred GitHub CLI account per forge host.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person chooses which of their GitHub accounts GOAT acts as."),
    },
    SettingSchemaSpec {
        key: "showAgentCursor",
        value_type: "boolean",
        description: "Whether the agent cursor overlay is displayed during screen automation.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Agent cursor overlay display is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "cursorNameLabel",
        value_type: "enum",
        description: "When the bot name badge is displayed beside the agent cursor.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: Some(&["minimal", "always"]),
        reason: Some("Agent cursor badge visibility is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "cursorWindowBorder",
        value_type: "boolean",
        description: "Whether the native window border highlight is shown around controlled windows.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Controlled window border highlight is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "memoryEnabled",
        value_type: "boolean",
        description: "Whether the local persistent memory layer is enabled on this host.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Host memory layer toggle is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "memorySyncEnabled",
        value_type: "boolean",
        description: "Whether multi-device memory synchronization over Pen is enabled on this host.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Multi-device memory sync policy is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "memoryEpisodicRetention",
        value_type: "enum",
        description: "Retention policy for daily episodic memory shards.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: Some(&["never", "30d", "90d"]),
        reason: Some("Episodic memory retention policy is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "memoryDreamEnabled",
        value_type: "boolean",
        description: "Whether scheduled background memory dreaming consolidation is enabled on this host.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Background memory dreaming toggle is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "memoryDreamRequireL1Approval",
        value_type: "boolean",
        description: "Whether memory dreaming proposals affecting L1 memory require user approval.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Memory dreaming L1 approval policy is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "memoryDreamModel",
        value_type: "object",
        description: "Dreaming model policy: auto, a pinned model selection, or deterministic_only.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Memory dreaming model selection is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "memoryDreamAuthorizedProviders",
        value_type: "array",
        description: "Dreaming provider authorization rules ([] = connected providers enabled by default; !<id> opts out a provider; !* opts out all unless explicitly listed).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "Authorizing providers to receive memory for LLM dreaming is person-only via the settings UI.",
        ),
    },
    SettingSchemaSpec {
        key: "memorySemanticEnabled",
        value_type: "boolean",
        description: "Whether local semantic memory embeddings are enabled on this host.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Local semantic memory embeddings toggle is person-only via the settings UI."),
    },
    SettingSchemaSpec {
        key: "tailscaleProxyRouting",
        value_type: "boolean",
        description: "Whether Tailscale tailnet hosts (100.64.0.0/10, *.ts.net) are permitted for the optional secondary CLI proxy.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Tailscale proxy routing is person-only via the local Fleet/Settings UI."),
    },
    SettingSchemaSpec {
        key: "cliProxyEnabled",
        value_type: "boolean",
        description: "Whether the optional secondary CLI proxy is enabled on this host (strictly isolated from OpenCodex).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "Secondary CLI proxy settings are person-only via the local Fleet/Settings UI.",
        ),
    },
    SettingSchemaSpec {
        key: "publicWebhookBaseUrl",
        value_type: "string|null",
        description: "Public https address senders use to reach this host's webhooks.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "A person chooses the public address webhook senders are given for this machine.",
        ),
    },
    SettingSchemaSpec {
        key: "cliProxyEndpoint",
        value_type: "string|null",
        description: "Optional loopback or Tailscale endpoint URL for the secondary CLI proxy.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "Secondary CLI proxy endpoint is person-only via the local Fleet/Settings UI.",
        ),
    },
    SettingSchemaSpec {
        key: "providerOrder",
        value_type: "array",
        description: "Provider instance ids in the order Settings > Providers and the model picker's provider rail show them; unlisted providers follow in the built-in order.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("The order of providers is chosen by a person in Settings > Providers."),
    },
    SettingSchemaSpec {
        key: "modelFavorites",
        value_type: "array",
        description: "Models the person starred in the model picker ({provider, model} each, in the order starred).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person stars models in the model picker."),
    },
    SettingSchemaSpec {
        key: "remoteLiveAccess",
        value_type: "object",
        description: "How far other devices reach this machine's live devices, desktop and browser: off, view or control each (default control).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("A person chooses how far other devices see and control this machine live."),
    },
    SettingSchemaSpec {
        key: "notifications",
        value_type: "object",
        description: "Host-owned cross-surface notification policy: quiet hours, turn completion mode, phone-away and desktop-hold timing, and preview redaction (hidePreviews).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Cross-surface notification policy is person-only."),
    },
    SettingSchemaSpec {
        key: "proactiveBot",
        value_type: "object",
        description: "Proactive bot activity harvesting, channel opt-ins, quiet hours folding, and morning briefing schedule.",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some(
            "Proactive bot harvesting, channel opt-ins, and briefing schedules are person-only. The main bot changes them only in its own chat with the person, with bot.proactive_update, where it also picks the channels it reads. Reading never lets it post.",
        ),
    },
    SettingSchemaSpec {
        key: "allowedModelProviders",
        value_type: "string[]",
        description: "Allowlist of model provider instance IDs, driver kinds, or ACP agent IDs permitted on this host (empty allows all configured providers).",
        writable_by: "person_only",
        readable_by_agent: false,
        allowed_values: None,
        reason: Some("Model provider allowlist policy is person-only."),
    },
];

pub fn find_schema_spec(key: &str) -> Option<&'static SettingSchemaSpec> {
    SETTINGS_SCHEMA.iter().find(|spec| spec.key == key)
}

#[allow(clippy::result_large_err)]
pub fn validate_schema_keys(keys: &[String]) -> Result<(), SurfaceResult> {
    if keys.len() > MAX_SCHEMA_KEYS {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            format!("At most {MAX_SCHEMA_KEYS} setting keys may be requested at once."),
            false,
        ));
    }
    let unknown: Vec<String> = keys
        .iter()
        .filter(|key| find_schema_spec(key.as_str()).is_none())
        .map(|key| crate::secrets::redact::redact_text(key))
        .collect();
    if !unknown.is_empty() {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key(s): {}", unknown.join(", ")),
            false,
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "control_extended_tests.rs"]
mod skill_set_enabled_tests;

#[test]
fn bot_update_machine_approval_binds_absent_clear_and_each_destination() {
    let original = serde_json::json!({"botId":"worker","clientRequestId":"change","name":"Helper"});
    let target = |value| bot_update_gate_target(&serde_json::from_value(value).unwrap());
    let legacy = crate::util::stable_id(&[
        "bot.update",
        "worker",
        "change",
        "1",
        "Helper",
        "0",
        "",
        "",
        "",
        "0",
        "",
    ]);
    let mut targets = std::collections::HashSet::new();
    assert_eq!(target(original.clone()), format!("worker:{legacy}"));
    targets.insert(target(original.clone()));
    for value in [
        serde_json::json!("desk-a"),
        serde_json::json!("desk-b"),
        Value::Null,
    ] {
        let mut patch = original.clone();
        patch["defaultWorkMachineId"] = value;
        let full = target(patch.clone());
        let (digest, _) = full.split_once('#').unwrap();
        assert!(targets.insert(digest.to_owned()));
        patch.as_object_mut().unwrap().remove("name");
        let args: BotUpdateArgs = serde_json::from_value(patch).unwrap();
        assert!(!args.is_empty_patch());
    }
}
