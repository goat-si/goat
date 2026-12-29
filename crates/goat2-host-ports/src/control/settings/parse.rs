//! Typed settings value parsers, MCP server slot decoding, `@file` loading, and CLI value
//! parsing.

use std::collections::BTreeMap;
use std::io::Read;

use goat2_contracts::{
    AgentToolListing, CursorNameLabel, GoatBotAlertsKnown, MAX_AUTOMATIC_GIT_FETCH_INTERVAL_MS,
    McpSecretInput, McpSecretSource, McpServerInput, MemoryEpisodicRetention, ModelSelection,
    SnoozePresetInput, StorageCleanupSettingsPatch, THREAD_TITLE_INSTRUCTIONS_MAX_UTF16,
    WorktreeCleanupPatch, is_ecmascript_whitespace, is_reserved_mcp_server_name,
    limits::MAX_SNOOZE_PRESETS, validate_mcp_server_name,
};
use serde_json::Value;

use super::MAX_SETTING_FILE_BYTES;
#[cfg(any(test, feature = "test-support"))]
use super::catalog::{is_agent_writable, is_person_only};
use super::catalog::{is_known_key, redact_unknown_key};
use super::validate::validate_human_value_for_key;
#[cfg(any(test, feature = "test-support"))]
use super::validate::{agent_value_refusal, validate_value_for_key};
use crate::api::{ErrorCode, SurfaceError};

/// The frame value of publicWebhookBaseUrl: null or an empty string clears it, an address must be canonical.
pub(super) fn parse_public_webhook_base_url(
    key: &str,
    value: &Value,
) -> Result<String, Box<SurfaceError>> {
    let raw = match value {
        Value::Null => "",
        Value::String(raw) => raw.as_str(),
        _ => return Err(invalid_value_error(key)),
    };
    goat2_contracts::public_webhook_base_url::clean(raw)
        .map(Option::unwrap_or_default)
        .map_err(|_| invalid_value_error(key))
}

pub fn invalid_value_error(key: &str) -> Box<SurfaceError> {
    Box::new(SurfaceError::new(
        ErrorCode::InvalidRequest,
        "invalid_setting_value",
        format!("Invalid value for setting '{key}'."),
        false,
    ))
}

pub fn parse_bool_value(key: &str, value: &Value) -> Result<bool, Box<SurfaceError>> {
    value.as_bool().ok_or_else(|| invalid_value_error(key))
}

fn parse_cli_bool(key: &str, raw: &str) -> Result<Value, Box<SurfaceError>> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "on" | "1" => Ok(Value::Bool(true)),
        "false" | "off" | "0" => Ok(Value::Bool(false)),
        _ => Err(invalid_value_error(key)),
    }
}

/// The frame value of automaticUpdateWindow: null waits for idle, else `04:00-05:00` or its object.
pub(super) fn parse_update_window(
    key: &str,
    value: &Value,
) -> Result<Option<goat2_contracts::AutomaticUpdateWindow>, Box<SurfaceError>> {
    let window = match value {
        Value::Null => return Ok(None),
        Value::String(text) => goat2_contracts::AutomaticUpdateWindow::parse(text),
        other => serde_json::from_value(other.clone()).ok(),
    };
    window.map(Some).ok_or_else(|| invalid_value_error(key))
}

pub(super) fn parse_standby_machines(
    key: &str,
    value: &Value,
) -> Result<Vec<String>, Box<SurfaceError>> {
    goat2_contracts::settings::hub_standby_machines::deserialize_present(value)
        .ok()
        .flatten()
        .ok_or_else(|| invalid_value_error(key))
}

pub(super) fn parse_account_defaults(
    key: &str,
    value: &Value,
) -> Result<BTreeMap<String, String>, Box<SurfaceError>> {
    let raw = serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    goat2_contracts::account_settings::clean_defaults(raw).map_err(|_| invalid_value_error(key))
}

pub(super) fn parse_account_lists(
    key: &str,
    value: &Value,
) -> Result<BTreeMap<String, Vec<String>>, Box<SurfaceError>> {
    let raw = serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    goat2_contracts::account_settings::clean_lists(raw).map_err(|_| invalid_value_error(key))
}

pub(super) fn parse_switch_policy(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::RunningSessionSwitchPolicy, Box<SurfaceError>> {
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub(super) fn parse_memory_dream_model(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::MemoryDreamModelConfig, Box<SurfaceError>> {
    let parsed: goat2_contracts::MemoryDreamModelConfig =
        serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    if parsed.mode == goat2_contracts::MemoryDreamModelMode::Pinned
        && parsed
            .selection
            .as_ref()
            .is_none_or(|s| s.instance_id.as_str().trim().is_empty() || s.model.trim().is_empty())
    {
        return Err(invalid_value_error(key));
    }
    Ok(parsed)
}

pub(super) fn parse_proactive_bot(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::ProactiveBotSettings, Box<SurfaceError>> {
    let parsed: goat2_contracts::ProactiveBotSettings =
        serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    parsed.validate().map_err(|_| invalid_value_error(key))?;
    Ok(parsed)
}

pub(super) fn parse_allowed_model_providers(
    key: &str,
    value: &Value,
) -> Result<Vec<String>, Box<SurfaceError>> {
    let raw: Vec<String> =
        serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    goat2_contracts::allowed_model_providers::clean(raw).map_err(|_| invalid_value_error(key))
}

pub fn parse_title_instructions(key: &str, value: &Value) -> Result<String, Box<SurfaceError>> {
    let raw = value.as_str().ok_or_else(|| invalid_value_error(key))?;
    let trimmed = raw.trim_matches(is_ecmascript_whitespace);
    if trimmed.encode_utf16().count() > THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 {
        return Err(invalid_value_error(key));
    }
    Ok(trimmed.to_owned())
}

pub fn parse_string_list(key: &str, value: &Value) -> Result<Vec<String>, Box<SurfaceError>> {
    let items = value.as_array().ok_or_else(|| invalid_value_error(key))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = item.as_str().ok_or_else(|| invalid_value_error(key))?;
        out.push(text.to_owned());
    }
    Ok(out)
}

pub(super) fn parse_mcp_lazy_servers(
    key: &str,
    value: &Value,
) -> Result<Vec<String>, Box<SurfaceError>> {
    let items = parse_string_list(key, value)?;
    if items.len() > 256 {
        return Err(invalid_value_error(key));
    }
    let mut out = Vec::new();
    for item in items {
        let name = item.trim();
        if name.is_empty() {
            return Err(invalid_value_error(key));
        }
        if !out.iter().any(|existing| existing == name) {
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

/// `providerOrder` (goat-si/goat#4257): distinct provider instance ids, at most
/// [goat2_contracts::MAX_PROVIDER_ORDER]; the same check `update_settings` applies.
pub fn parse_remote_live_access(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::RemoteLiveAccessPatch, Box<SurfaceError>> {
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_provider_order(key: &str, value: &Value) -> Result<Vec<String>, Box<SurfaceError>> {
    goat2_contracts::provider_order::clean(parse_string_list(key, value)?)
        .map_err(|_| invalid_value_error(key))
}

pub fn parse_dream_authorized_providers(
    key: &str,
    value: &Value,
) -> Result<Vec<String>, Box<SurfaceError>> {
    goat2_contracts::dream_authorized_providers::clean(parse_string_list(key, value)?)
        .map_err(|_| invalid_value_error(key))
}

/// `blockedBrowserHosts` (Track 6A-2): bare host names, normalized; any entry that is not a host refuses the value.
pub fn parse_blocked_browser_hosts(
    key: &str,
    value: &Value,
) -> Result<Vec<String>, Box<SurfaceError>> {
    goat2_contracts::blocked_browser_hosts::clean(parse_string_list(key, value)?)
        .map_err(|_| invalid_value_error(key))
}

pub fn parse_model_selection(
    key: &str,
    value: &Value,
) -> Result<ModelSelection, Box<SurfaceError>> {
    let obj = value.as_object().ok_or_else(|| invalid_value_error(key))?;
    if !obj
        .keys()
        .all(|k| matches!(k.as_str(), "instanceId" | "model" | "options"))
    {
        return Err(invalid_value_error(key));
    }
    let selection: ModelSelection =
        serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    if !crate::control::provider::validate_instance_id(selection.instance_id.as_str())
        || selection.model.trim().is_empty()
    {
        return Err(invalid_value_error(key));
    }
    Ok(selection)
}

pub fn parse_agent_tool_listing(
    key: &str,
    value: &Value,
) -> Result<AgentToolListing, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_storage_cleanup(
    key: &str,
    value: &Value,
) -> Result<StorageCleanupSettingsPatch, Box<SurfaceError>> {
    if !value.is_object() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_worktree_cleanup(
    key: &str,
    value: &Value,
) -> Result<Option<WorktreeCleanupPatch>, Box<SurfaceError>> {
    if value.is_null() {
        return Ok(None);
    }
    if !value.is_object() {
        return Err(invalid_value_error(key));
    }
    let patch: WorktreeCleanupPatch =
        serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    Ok(Some(patch))
}

pub fn parse_snooze_presets(
    key: &str,
    value: &Value,
) -> Result<Vec<SnoozePresetInput>, Box<SurfaceError>> {
    let items = value.as_array().ok_or_else(|| invalid_value_error(key))?;
    if items.len() > MAX_SNOOZE_PRESETS {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_goat_bot_alerts(
    key: &str,
    value: &Value,
) -> Result<GoatBotAlertsKnown, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_browser_capture_redaction(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction, Box<SurfaceError>>
{
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_cursor_name_label(
    key: &str,
    value: &Value,
) -> Result<CursorNameLabel, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

/// directMode's value: "off", "tailnet" or "lan".
pub fn parse_direct_mode(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::DirectMode, Box<SurfaceError>> {
    value
        .as_str()
        .and_then(goat2_contracts::DirectMode::parse)
        .ok_or_else(|| invalid_value_error(key))
}

pub fn parse_memory_episodic_retention(
    key: &str,
    value: &Value,
) -> Result<MemoryEpisodicRetention, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn default_true() -> bool {
    true
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StrictMcpSecretSlot {
    has_value: bool,
    #[serde(default)]
    source: McpSecretSource,
    #[serde(default)]
    reference_provider: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
pub enum StrictMcpServerEntry {
    Stdio {
        #[serde(default = "default_true")]
        enabled: bool,
        #[serde(default)]
        disabled: bool,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, Value>,
    },
    Http {
        #[serde(default = "default_true")]
        enabled: bool,
        #[serde(default)]
        disabled: bool,
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, Value>,
    },
}

pub fn parse_mcp_secret_entry(value: &Value) -> Result<McpSecretInput, ()> {
    if let Ok(input) = serde_json::from_value::<McpSecretInput>(value.clone()) {
        return Ok(input);
    }
    let slot = serde_json::from_value::<StrictMcpSecretSlot>(value.clone()).map_err(|_| ())?;
    if !slot.has_value {
        return Err(());
    }
    let _ = (slot.source, slot.reference_provider);
    Ok(McpSecretInput::Keep)
}

pub fn parse_mcp_server_entry(value: &Value) -> Result<McpServerInput, ()> {
    if let Ok(input) = serde_json::from_value::<McpServerInput>(value.clone()) {
        return Ok(input);
    }
    let entry = serde_json::from_value::<StrictMcpServerEntry>(value.clone()).map_err(|_| ())?;
    match entry {
        StrictMcpServerEntry::Stdio {
            enabled,
            disabled,
            command,
            args,
            env,
        } => {
            let mut mapped_env = BTreeMap::new();
            for (k, v) in env {
                mapped_env.insert(k, parse_mcp_secret_entry(&v)?);
            }
            Ok(McpServerInput::Stdio {
                enabled: enabled && !disabled,
                command,
                args,
                env: mapped_env,
            })
        }
        StrictMcpServerEntry::Http {
            enabled,
            disabled,
            url,
            headers,
        } => {
            let mut mapped_headers = BTreeMap::new();
            for (k, v) in headers {
                mapped_headers.insert(k, parse_mcp_secret_entry(&v)?);
            }
            Ok(McpServerInput::Http {
                enabled: enabled && !disabled,
                url,
                headers: mapped_headers,
            })
        }
    }
}

pub fn parse_mcp_servers(
    key: &str,
    value: &Value,
) -> Result<BTreeMap<String, McpServerInput>, Box<SurfaceError>> {
    let obj = value.as_object().ok_or_else(|| invalid_value_error(key))?;
    let mut out = BTreeMap::new();
    for (name, server_val) in obj {
        if is_reserved_mcp_server_name(name) || validate_mcp_server_name(name).is_err() {
            return Err(invalid_value_error(key));
        }
        let input = parse_mcp_server_entry(server_val).map_err(|_| invalid_value_error(key))?;
        crate::mcp_servers::validate_server_input(name, &input)
            .map_err(|_| invalid_value_error(key))?;
        out.insert(name.clone(), input);
    }
    Ok(out)
}

pub(super) fn parse_artifact_storage_limit(
    key: &str,
    value: &Value,
) -> Result<u32, Box<SurfaceError>> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (1..=goat2_contracts::ARTIFACT_MAX_STORAGE_LIMIT_GIB).contains(n))
        .ok_or_else(|| invalid_value_error(key))
}

/// The limits of project servers, in the ranges of [goat2_contracts::HostSettings].
pub(super) fn parse_project_server_limit(
    key: &str,
    value: &Value,
) -> Result<u32, Box<SurfaceError>> {
    let range = match key {
        "projectServerIdleMinutes" => 1..=1440,
        "projectServerMaxPerProject" => 1..=6,
        "projectServerMaxGlobal" => 1..=16,
        _ => 256..=6144,
    };
    (value.as_u64().and_then(|n| u32::try_from(n).ok()))
        .filter(|n| range.contains(n))
        .ok_or_else(|| invalid_value_error(key))
}

pub(super) fn parse_automatic_git_fetch_interval(
    key: &str,
    value: &Value,
) -> Result<u32, Box<SurfaceError>> {
    let Some(n) = value.as_u64() else {
        return Err(invalid_value_error(key));
    };
    let Ok(ms) = u32::try_from(n) else {
        return Err(invalid_value_error(key));
    };
    if ms > MAX_AUTOMATIC_GIT_FETCH_INTERVAL_MS {
        return Err(invalid_value_error(key));
    }
    Ok(ms)
}

/// Parses a CLI string value for an agent-writable setting `key` into a validated
/// `serde_json::Value`, strictly enforcing the agent allowlist.
#[cfg(any(test, feature = "test-support"))]
pub fn parse_cli_value(key: &str, raw: &str) -> Result<Value, Box<SurfaceError>> {
    if is_person_only(key) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "setting_not_allowed",
            format!("Person-only setting '{key}' cannot be changed from the agent surface."),
            false,
        )));
    }
    if !is_agent_writable(key) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "setting_not_allowed",
            format!(
                "Unknown setting '{}' cannot be updated.",
                redact_unknown_key(key)
            ),
            false,
        )));
    }

    let parsed = match key {
        "computerUseEnabled"
        | "promptSuggestions"
        | "newWorktreesStartFromOrigin"
        | "snoozeLimitedThreads"
        | "autoResumeLimitedThreads"
        | "sidebarAutoSettleOnMerge"
        | "sidebarAutoSettleKeepPullRequests"
        | "followChangeRequestTemplates" => parse_cli_bool(key, raw)?,
        "threadTitleInstructions"
        | "agentToolListing"
        | "sourceControlWritingStyle"
        | "sourceControlCustomInstructions" => Value::String(raw.to_owned()),
        "textGenerationModelSelection"
        | "mcpLazyStartServers"
        | "mcpEagerServers"
        | "disabledGlobalSkills"
        | "disabledBuiltInSkills"
        | "storageCleanup"
        | "worktreeCleanup"
        | "snoozePresets" => {
            serde_json::from_str::<Value>(raw).map_err(|_| invalid_value_error(key))?
        }
        "automaticGitFetchInterval" => {
            let ms = raw
                .trim()
                .parse::<u32>()
                .map_err(|_| invalid_value_error(key))?;
            Value::from(ms)
        }
        _ => unreachable!("is_agent_writable checked above"),
    };

    validate_value_for_key(key, &parsed)?;
    agent_value_refusal(key, &parsed)?;
    Ok(parsed)
}

fn invalid_setting_file_error(message: String) -> Box<SurfaceError> {
    Box::new(SurfaceError::new(
        ErrorCode::InvalidRequest,
        "invalid_setting_file",
        message,
        false,
    ))
}

pub fn read_setting_json_file(key: &str, path_str: &str) -> Result<Value, Box<SurfaceError>> {
    if path_str.trim().is_empty() {
        return Err(invalid_setting_file_error(format!(
            "Setting file path for '{key}' must not be empty."
        )));
    }
    let file = std::fs::File::open(path_str).map_err(|_| {
        invalid_setting_file_error(format!("Unable to read setting file for '{key}'."))
    })?;
    let meta = file.metadata().map_err(|_| {
        invalid_setting_file_error(format!("Unable to inspect setting file for '{key}'."))
    })?;
    if !meta.is_file() {
        return Err(invalid_setting_file_error(format!(
            "Setting file for '{key}' must be a regular file."
        )));
    }
    if meta.len() > MAX_SETTING_FILE_BYTES {
        return Err(invalid_setting_file_error(format!(
            "Setting file for '{key}' exceeds the 1 MiB size limit."
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SETTING_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            invalid_setting_file_error(format!("Unable to read setting file for '{key}'."))
        })?;
    if bytes.len() as u64 > MAX_SETTING_FILE_BYTES {
        return Err(invalid_setting_file_error(format!(
            "Setting file for '{key}' exceeds the 1 MiB size limit."
        )));
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|_| invalid_value_error(key))
}

/// Parses a human CLI string value (or `@path/to/file.json`) for any known `HostSettings` key
/// into a validated `serde_json::Value` without ever echoing raw values in errors.
pub fn parse_human_cli_value(key: &str, raw: &str) -> Result<Value, Box<SurfaceError>> {
    if !is_known_key(key) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key: {}", redact_unknown_key(key)),
            false,
        )));
    }

    let parsed = if let Some(path_str) = raw.strip_prefix('@') {
        read_setting_json_file(key, path_str)?
    } else {
        match key {
            "computerUseEnabled"
            | "promptSuggestions"
            | "newWorktreesStartFromOrigin"
            | "snoozeLimitedThreads"
            | "autoResumeLimitedThreads"
            | "sidebarAutoSettleOnMerge"
            | "sidebarAutoSettleKeepPullRequests"
            | "keepAwakeWhileAgentsWork"
            | "keepAwakeDisplay"
            | "hubStandbyReplication"
            | "automaticAccountSwitching"
            | "excludeApiKeysFromAutoSwitch"
            | "codexAllowExtraCredits"
            | "claudeOAuthUsageChecks"
            | "lanConnections"
            | "automaticRuntimeUpdates"
            | "automaticServerUpdates"
            | "enableAgentThemeWrites"
            | "cuaStrictInputGuards"
            | "enableComputerScreenCapture"
            | "finalConfirm"
            | "vaultFenceEnabled"
            | "enforceWorkspaceTransferInFullAccess"
            | "enableAgentBrowserAccess"
            | "showAgentCursor"
            | "cursorWindowBorder"
            | "memoryEnabled"
            | "memorySyncEnabled"
            | "memoryDreamEnabled"
            | "memoryDreamRequireL1Approval"
            | "memorySemanticEnabled"
            | "tailscaleProxyRouting"
            | "cliProxyEnabled"
            | "followChangeRequestTemplates" => parse_cli_bool(key, raw)?,
            "cliProxyEndpoint" | "publicWebhookBaseUrl" => {
                let trimmed = raw.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
                    Value::Null
                } else {
                    Value::String(trimmed.to_owned())
                }
            }
            "threadTitleInstructions"
            | "sourceControlWritingStyle"
            | "sourceControlCustomInstructions"
            | "agentToolListing"
            | "defaultExecutionMachine"
            | "goatBotAlerts"
            | "cursorNameLabel"
            | "browserCaptureRedaction"
            | "directMode"
            | "runningSessionSwitchPolicy"
            | "memoryEpisodicRetention" => Value::String(raw.to_owned()),
            "textGenerationModelSelection"
            | "githubAccountChoices"
            | "pullRequestWatchPolicy"
            | "mcpLazyStartServers"
            | "mcpEagerServers"
            | "disabledGlobalSkills"
            | "disabledBuiltInSkills"
            | "storageCleanup"
            | "worktreeCleanup"
            | "snoozePresets"
            | "providerOrder"
            | "modelFavorites"
            | "memoryDreamModel"
            | "memoryDreamAuthorizedProviders"
            | "blockedBrowserHosts"
            | "mcpServers"
            | "notifications"
            | "proactiveBot"
            | "hubStandbyMachines"
            | "driverDefaultAccounts"
            | "providerAccountOrder"
            | "pausedAccounts"
            | "allowedModelProviders" => {
                serde_json::from_str::<Value>(raw).map_err(|_| invalid_value_error(key))?
            }
            _ => unreachable!("is_known_key checked above"),
        }
    };

    validate_human_value_for_key(key, &parsed)?;
    Ok(parsed)
}
