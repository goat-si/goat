//! Settings access classification, key redaction, and agent readback.

use goat2_contracts::{ControlAccess, HostSettings};
use serde_json::{Value, json};

use super::MAX_READ_KEYS;
use crate::api::{ErrorCode, SurfaceError};

/// Every setting somebody may write, in the order `environment.settings_read` lists them.
pub fn known_setting_keys() -> impl Iterator<Item = &'static str> {
    goat2_contracts::setting_controls().map(|control| control.id)
}

fn setting_access(key: &str) -> Option<ControlAccess> {
    goat2_contracts::control(key)
        .filter(|control| control.is_setting())
        .map(|control| control.access)
}

/// Returns `true` if `key` is a known `HostSettings` field name (camelCase).
pub fn is_known_key(key: &str) -> bool {
    is_agent_writable(key) || is_person_only(key)
}

/// Returns `true` if `key` is in the agent-writable allowlist.
pub fn is_agent_writable(key: &str) -> bool {
    setting_access(key) == Some(ControlAccess::Agent)
}

pub fn is_person_only(key: &str) -> bool {
    setting_access(key) == Some(ControlAccess::Person)
}

pub fn redact_unknown_key(key: &str) -> String {
    let redacted = crate::secrets::redact::redact_text(key);
    let seg_redacted = redacted
        .split('_')
        .map(crate::secrets::redact::redact_text)
        .collect::<Vec<_>>()
        .join("_");
    if seg_redacted.len() > 64 {
        "[REDACTED]".to_owned()
    } else {
        seg_redacted
    }
}

/// Validates requested keys for `environment.settings_read` (max 64 keys, all known).
pub fn validate_read_keys(keys: &[String]) -> Result<(), Box<SurfaceError>> {
    if keys.len() > MAX_READ_KEYS {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_request",
            format!("At most {MAX_READ_KEYS} setting keys may be requested at once."),
            false,
        )));
    }
    let unknown: Vec<String> = keys
        .iter()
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
    Ok(())
}

/// The value of any setting. The file leaves some out at their defaults, and those are found by reading each empty value
/// back. None for one nobody has decided yet.
pub fn setting_value(settings: &HostSettings, key: &str) -> Option<Value> {
    match key {
        "computerUseEnabled" => Some(json!(settings.computer_use_enabled)),
        "defaultExecutionMachine" => Some(json!(settings.default_execution_machine)),
        "promptSuggestions" => Some(json!(settings.prompt_suggestions)),
        "newWorktreesStartFromOrigin" => Some(json!(settings.new_worktrees_start_from_origin)),
        "textGenerationModelSelection" => Some(json!(settings.text_generation_model_selection)),
        "sourceControlWritingStyle" => Some(json!(settings.source_control_writing_style)),
        "githubAccountChoices" => Some(json!(settings.github_account_choices)),
        "pullRequestWatchPolicy" => Some(json!(settings.pull_request_watch_policy)),
        "sourceControlCustomInstructions" => {
            Some(json!(settings.source_control_custom_instructions))
        }
        "followChangeRequestTemplates" => Some(json!(settings.follow_change_request_templates)),
        "threadTitleInstructions" => Some(json!(settings.thread_title_instructions)),
        "mcpLazyStartServers" => Some(json!(settings.mcp_lazy_start_servers)),
        "mcpEagerServers" => Some(json!(settings.mcp_eager_servers)),
        "disabledGlobalSkills" => Some(json!(settings.disabled_global_skills)),
        "disabledBuiltInSkills" => Some(json!(settings.disabled_built_in_skills)),
        "agentToolListing" => Some(json!(settings.agent_tool_listing)),
        "storageCleanup" => Some(settings.storage_cleanup.shown()),
        "worktreeCleanup" => Some(json!(settings.worktree_cleanup)),
        "snoozePresets" => Some(json!(settings.snooze_presets)),
        "snoozeLimitedThreads" => Some(json!(settings.snooze_limited_threads)),
        "autoResumeLimitedThreads" => Some(json!(settings.auto_resume_limited_threads)),
        "automaticGitFetchInterval" => Some(json!(settings.automatic_git_fetch_interval)),
        "sidebarAutoSettleOnMerge" => Some(json!(settings.sidebar_auto_settle_on_merge)),
        "sidebarAutoSettleKeepPullRequests" => {
            Some(json!(settings.sidebar_auto_settle_keep_pull_requests))
        }
        "artifactStorageLimitGiB" => Some(json!(settings.artifact_storage_limit_gib)),
        "projectServerIdleMinutes" => Some(json!(settings.project_server_idle_minutes)),
        "projectServerMaxPerProject" => Some(json!(settings.project_server_max_per_project)),
        "projectServerMaxGlobal" => Some(json!(settings.project_server_max_global)),
        "projectServerMemoryCapMiB" => Some(json!(settings.project_server_memory_cap_mib)),
        _ => {
            if let Some(value) = json!(settings).get(key) {
                return Some(value.clone());
            }
            let empty = [json!(null), json!(true), json!(false), json!([]), json!({})];
            empty.into_iter().find(|value| {
                serde_json::from_value::<HostSettings>(json!({ key: value }))
                    .is_ok_and(|read| json!(read).get(key).is_none())
            })
        }
    }
}
