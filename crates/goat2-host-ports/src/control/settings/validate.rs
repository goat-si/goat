//! Fail-closed agent and human settings patch validators.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::catalog::{is_agent_writable, is_known_key, is_person_only, redact_unknown_key};
use super::parse::{
    invalid_value_error, parse_account_defaults, parse_account_lists, parse_agent_tool_listing,
    parse_allowed_model_providers, parse_artifact_storage_limit,
    parse_automatic_git_fetch_interval, parse_blocked_browser_hosts, parse_bool_value,
    parse_browser_capture_redaction, parse_cursor_name_label, parse_direct_mode,
    parse_dream_authorized_providers, parse_goat_bot_alerts, parse_mcp_lazy_servers,
    parse_mcp_servers, parse_memory_dream_model, parse_memory_episodic_retention,
    parse_model_selection, parse_proactive_bot, parse_project_server_limit, parse_provider_order,
    parse_public_webhook_base_url, parse_remote_live_access, parse_snooze_presets,
    parse_standby_machines, parse_storage_cleanup, parse_string_list, parse_switch_policy,
    parse_title_instructions, parse_update_window, parse_worktree_cleanup,
};
use crate::api::{ErrorCode, SurfaceError};

pub fn validate_value_for_key(key: &str, value: &Value) -> Result<(), Box<SurfaceError>> {
    match key {
        "computerUseEnabled"
        | "promptSuggestions"
        | "newWorktreesStartFromOrigin"
        | "snoozeLimitedThreads"
        | "autoResumeLimitedThreads"
        | "sidebarAutoSettleOnMerge"
        | "sidebarAutoSettleKeepPullRequests" => {
            parse_bool_value(key, value)?;
        }
        "sourceControlWritingStyle" => {
            serde_json::from_value::<goat2_contracts::SourceControlWritingStyle>(value.clone())
                .map_err(|_| invalid_value_error(key))?;
        }
        "sourceControlCustomInstructions" => {
            value.as_str().ok_or_else(|| invalid_value_error(key))?;
        }
        "followChangeRequestTemplates" => {
            parse_bool_value(key, value)?;
        }
        "threadTitleInstructions" => {
            parse_title_instructions(key, value)?;
        }
        "mcpLazyStartServers" | "mcpEagerServers" => {
            parse_mcp_lazy_servers(key, value)?;
        }
        "disabledGlobalSkills" | "disabledBuiltInSkills" => {
            parse_string_list(key, value)?;
        }
        "textGenerationModelSelection" => {
            parse_model_selection(key, value)?;
        }
        "agentToolListing" => {
            parse_agent_tool_listing(key, value)?;
        }
        "storageCleanup" => {
            parse_storage_cleanup(key, value)?;
        }
        "worktreeCleanup" => {
            parse_worktree_cleanup(key, value)?;
        }
        "snoozePresets" => {
            parse_snooze_presets(key, value)?;
        }
        "automaticGitFetchInterval" => {
            parse_automatic_git_fetch_interval(key, value)?;
        }
        _ => {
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
    }
    Ok(())
}

/// Validates a settings update patch without ever echoing raw values.
pub fn validate_patch(patch: &Map<String, Value>) -> Result<(), Box<SurfaceError>> {
    if patch.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "empty_patch",
            "Settings patch must contain at least one key.",
            false,
        )));
    }

    // Check ALL keys before validating any values so person-only or unknown keys always fail first.
    let person_only: Vec<&str> = patch
        .keys()
        .map(String::as_str)
        .filter(|key| is_person_only(key))
        .collect();
    if !person_only.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "setting_not_allowed",
            format!(
                "Person-only setting(s) cannot be changed by an agent: {}",
                person_only.join(", ")
            ),
            false,
        )));
    }

    let unknown: Vec<String> = patch
        .keys()
        .filter(|key| !is_agent_writable(key.as_str()))
        .map(|key| redact_unknown_key(key))
        .collect();
    if !unknown.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "setting_not_allowed",
            format!("Unknown setting key(s): {}", unknown.join(", ")),
            false,
        )));
    }

    for (key, value) in patch {
        validate_value_for_key(key, value)?;
        agent_value_refusal(key, value)?;
    }
    Ok(())
}

/// Values an agent may never write even for an agent-writable key (#4146): agents may turn
/// computer use off but only a person turns it on (Settings, or `goat2 computer-use on` at that
/// machine). Checked on every agent path (local and host-targeted `environment.settings_update`).
pub fn agent_value_refusal(key: &str, value: &Value) -> Result<(), Box<SurfaceError>> {
    if key == "computerUseEnabled" && value == &Value::Bool(true) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "setting_person_only_enable",
            "Only a person can turn computer use on; agents may only turn it off.",
            false,
        )));
    }
    Ok(())
}

pub fn validate_human_value_for_key(key: &str, value: &Value) -> Result<(), Box<SurfaceError>> {
    match key {
        "defaultExecutionMachine" => value
            .as_str()
            .filter(|id| goat2_contracts::execution_machine::is_default_execution_machine(id))
            .map(|_| ())
            .ok_or_else(|| invalid_value_error(key)),
        "pullRequestWatchPolicy" => {
            serde_json::from_value::<goat2_contracts::PullRequestWatchPolicy>(value.clone())
                .map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "githubAccountChoices" => {
            serde_json::from_value::<BTreeMap<String, String>>(value.clone())
                .map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "computerUseEnabled"
        | "promptSuggestions"
        | "newWorktreesStartFromOrigin"
        | "snoozeLimitedThreads"
        | "autoResumeLimitedThreads"
        | "sidebarAutoSettleOnMerge"
        | "sidebarAutoSettleKeepPullRequests"
        | "threadTitleInstructions"
        | "sourceControlWritingStyle"
        | "sourceControlCustomInstructions"
        | "followChangeRequestTemplates"
        | "mcpLazyStartServers"
        | "mcpEagerServers"
        | "disabledGlobalSkills"
        | "disabledBuiltInSkills"
        | "textGenerationModelSelection"
        | "agentToolListing"
        | "storageCleanup"
        | "worktreeCleanup"
        | "snoozePresets"
        | "automaticGitFetchInterval" => validate_value_for_key(key, value),
        "goatBotAlerts" => parse_goat_bot_alerts(key, value).map(drop),
        "artifactStorageLimitGiB" => parse_artifact_storage_limit(key, value).map(drop),
        "projectServerIdleMinutes"
        | "projectServerMaxPerProject"
        | "projectServerMaxGlobal"
        | "projectServerMemoryCapMiB" => parse_project_server_limit(key, value).map(drop),
        "keepAwakeWhileAgentsWork"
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
        | "cliProxyEnabled" => parse_bool_value(key, value).map(drop),
        "automaticUpdateWindow" => parse_update_window(key, value).map(drop),
        "publicWebhookBaseUrl" => parse_public_webhook_base_url(key, value).map(drop),
        "cliProxyEndpoint" => match value {
            Value::Null => Ok(()),
            Value::String(s) if s.trim().len() <= 256 && !s.chars().any(char::is_control) => Ok(()),
            _ => Err(invalid_value_error(key)),
        },
        "providerOrder" => parse_provider_order(key, value).map(drop),
        "modelFavorites" => {
            serde_json::from_value::<Vec<goat2_contracts::ModelFavorite>>(value.clone())
                .map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "memoryDreamAuthorizedProviders" => parse_dream_authorized_providers(key, value).map(drop),
        "memoryDreamModel" => parse_memory_dream_model(key, value).map(drop),
        "blockedBrowserHosts" => parse_blocked_browser_hosts(key, value).map(drop),
        "browserCaptureRedaction" => parse_browser_capture_redaction(key, value).map(drop),
        "remoteLiveAccess" => parse_remote_live_access(key, value).map(drop),
        "notifications" => {
            let _: goat2_contracts::HostNotificationSettings =
                serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "proactiveBot" => parse_proactive_bot(key, value).map(drop),
        "hubStandbyMachines" => parse_standby_machines(key, value).map(drop),
        "driverDefaultAccounts" => parse_account_defaults(key, value).map(drop),
        "providerAccountOrder" | "pausedAccounts" => parse_account_lists(key, value).map(drop),
        "runningSessionSwitchPolicy" => parse_switch_policy(key, value).map(drop),
        "allowedModelProviders" => parse_allowed_model_providers(key, value).map(drop),
        "cursorNameLabel" => parse_cursor_name_label(key, value).map(drop),
        "directMode" => parse_direct_mode(key, value).map(drop),
        "memoryEpisodicRetention" => parse_memory_episodic_retention(key, value).map(drop),
        "mcpServers" => parse_mcp_servers(key, value).map(drop),
        _ => Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key: {}", redact_unknown_key(key)),
            false,
        ))),
    }
}

/// Validates a human-privileged settings update patch across all `HostSettings` fields
/// without ever echoing raw values.
pub fn validate_human_patch(patch: &Map<String, Value>) -> Result<(), Box<SurfaceError>> {
    if patch.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "empty_patch",
            "Settings patch must contain at least one key.",
            false,
        )));
    }

    let unknown: Vec<String> = patch
        .keys()
        .filter(|key| !is_known_key(key.as_str()))
        .map(|key| redact_unknown_key(key))
        .collect();
    if !unknown.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key(s): {}", unknown.join(", ")),
            false,
        )));
    }

    for (key, value) in patch {
        validate_human_value_for_key(key, value)?;
    }
    Ok(())
}
