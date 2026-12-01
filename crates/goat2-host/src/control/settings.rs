//! Settings allowlist, validation, CLI value parsing, and handlers for
//! `environment.settings_read` and `environment.settings_update`.

use std::collections::HashSet;

use goat2_contracts::{
    AgentToolListing, ClientFrame, HostSettings, ModelSelection, SnoozePresetInput,
    StorageCleanupSettingsPatch, THREAD_TITLE_INSTRUCTIONS_MAX_UTF16, WorktreeCleanupPatch,
    is_ecmascript_whitespace, limits::MAX_SNOOZE_PRESETS,
};
use serde_json::{Map, Value, json};

use crate::api::{
    Caller, EnvironmentSettingsReadArgs, EnvironmentSettingsUpdateArgs, ErrorCode, SurfaceError,
    SurfaceResult, WsHost,
};
use crate::core::Host;

const MAX_READ_KEYS: usize = 64;

const AGENT_WRITABLE_KEYS: [&str; 12] = [
    "computerUseEnabled",
    "newWorktreesStartFromOrigin",
    "textGenerationModelSelection",
    "threadTitleInstructions",
    "disabledGlobalSkills",
    "disabledBuiltInSkills",
    "agentToolListing",
    "storageCleanup",
    "worktreeCleanup",
    "snoozePresets",
    "snoozeLimitedThreads",
    "autoResumeLimitedThreads",
];

const PERSON_ONLY_KEYS: [&str; 4] = [
    "mcpServers",
    "goatBotAlerts",
    "keepAwakeWhileAgentsWork",
    "enableAgentThemeWrites",
];

const ALL_KNOWN_KEYS: [&str; 16] = [
    "computerUseEnabled",
    "newWorktreesStartFromOrigin",
    "textGenerationModelSelection",
    "threadTitleInstructions",
    "disabledGlobalSkills",
    "disabledBuiltInSkills",
    "agentToolListing",
    "storageCleanup",
    "worktreeCleanup",
    "snoozePresets",
    "snoozeLimitedThreads",
    "autoResumeLimitedThreads",
    "mcpServers",
    "goatBotAlerts",
    "keepAwakeWhileAgentsWork",
    "enableAgentThemeWrites",
];

/// Returns `true` if `key` is a known `HostSettings` field name (camelCase).
pub(crate) fn is_known_key(key: &str) -> bool {
    AGENT_WRITABLE_KEYS.contains(&key) || PERSON_ONLY_KEYS.contains(&key)
}

/// Returns `true` if `key` is in the 12-key agent-writable allowlist.
pub(crate) fn is_agent_writable(key: &str) -> bool {
    AGENT_WRITABLE_KEYS.contains(&key)
}

fn is_person_only(key: &str) -> bool {
    PERSON_ONLY_KEYS.contains(&key)
}

fn person_only_reason(key: &str) -> &'static str {
    match key {
        "mcpServers" => "External MCP server configuration is person-only.",
        "goatBotAlerts" => "Bot notification routing is person-only.",
        "keepAwakeWhileAgentsWork" => "Machine sleep policy is person-only.",
        "enableAgentThemeWrites" => "Agent theme write permission is person-only.",
        _ => "This setting can only be changed by a person.",
    }
}

/// Validates requested keys for `environment.settings_read` (max 64 keys, all known).
pub(crate) fn validate_read_keys(keys: &[String]) -> Result<(), Box<SurfaceError>> {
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
        .map(|key| crate::secrets::redact::redact_text(key))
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

fn invalid_value_error(key: &str) -> Box<SurfaceError> {
    Box::new(SurfaceError::new(
        ErrorCode::InvalidRequest,
        "invalid_setting_value",
        format!("Invalid value for setting '{key}'."),
        false,
    ))
}

fn parse_bool_value(key: &str, value: &Value) -> Result<bool, Box<SurfaceError>> {
    value.as_bool().ok_or_else(|| invalid_value_error(key))
}

fn parse_title_instructions(key: &str, value: &Value) -> Result<String, Box<SurfaceError>> {
    let raw = value.as_str().ok_or_else(|| invalid_value_error(key))?;
    let trimmed = raw.trim_matches(is_ecmascript_whitespace);
    if trimmed.encode_utf16().count() > THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 {
        return Err(invalid_value_error(key));
    }
    Ok(trimmed.to_owned())
}

fn parse_string_list(key: &str, value: &Value) -> Result<Vec<String>, Box<SurfaceError>> {
    let items = value.as_array().ok_or_else(|| invalid_value_error(key))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = item.as_str().ok_or_else(|| invalid_value_error(key))?;
        out.push(text.to_owned());
    }
    Ok(out)
}

fn parse_model_selection(key: &str, value: &Value) -> Result<ModelSelection, Box<SurfaceError>> {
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

fn parse_agent_tool_listing(
    key: &str,
    value: &Value,
) -> Result<AgentToolListing, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

fn parse_storage_cleanup(
    key: &str,
    value: &Value,
) -> Result<StorageCleanupSettingsPatch, Box<SurfaceError>> {
    if !value.is_object() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

fn parse_worktree_cleanup(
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

fn parse_snooze_presets(
    key: &str,
    value: &Value,
) -> Result<Vec<SnoozePresetInput>, Box<SurfaceError>> {
    let items = value.as_array().ok_or_else(|| invalid_value_error(key))?;
    if items.len() > MAX_SNOOZE_PRESETS {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

fn validate_value_for_key(key: &str, value: &Value) -> Result<(), Box<SurfaceError>> {
    match key {
        "computerUseEnabled"
        | "newWorktreesStartFromOrigin"
        | "snoozeLimitedThreads"
        | "autoResumeLimitedThreads" => {
            parse_bool_value(key, value)?;
        }
        "threadTitleInstructions" => {
            parse_title_instructions(key, value)?;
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
        _ => {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::InvalidRequest,
                "setting_not_allowed",
                format!(
                    "Unknown setting '{}' cannot be updated.",
                    crate::secrets::redact::redact_text(key)
                ),
                false,
            )));
        }
    }
    Ok(())
}

/// Validates a settings update patch without ever echoing raw values.
pub(crate) fn validate_patch(patch: &Map<String, Value>) -> Result<(), Box<SurfaceError>> {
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
        .map(|key| crate::secrets::redact::redact_text(key))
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
    }
    Ok(())
}

/// Validates `patch` and builds a `ClientFrame::UpdateSettings` containing only the 12
/// agent-writable fields.
pub(crate) fn build_update_frame(
    req_id: String,
    client_request_id: String,
    patch: &Map<String, Value>,
) -> Result<ClientFrame, Box<SurfaceError>> {
    validate_patch(patch)?;

    let mut computer_use_enabled = None;
    let mut new_worktrees_start_from_origin = None;
    let mut text_generation_model_selection = None;
    let mut thread_title_instructions = None;
    let mut disabled_global_skills = None;
    let mut disabled_built_in_skills = None;
    let mut agent_tool_listing = None;
    let mut storage_cleanup = None;
    let mut worktree_cleanup = None;
    let mut snooze_presets = None;
    let mut snooze_limited_threads = None;
    let mut auto_resume_limited_threads = None;

    for (key, value) in patch {
        match key.as_str() {
            "computerUseEnabled" => {
                computer_use_enabled = Some(parse_bool_value(key, value)?);
            }
            "newWorktreesStartFromOrigin" => {
                new_worktrees_start_from_origin = Some(parse_bool_value(key, value)?);
            }
            "textGenerationModelSelection" => {
                text_generation_model_selection = Some(parse_model_selection(key, value)?);
            }
            "threadTitleInstructions" => {
                thread_title_instructions = Some(parse_title_instructions(key, value)?);
            }
            "disabledGlobalSkills" => {
                disabled_global_skills = Some(parse_string_list(key, value)?);
            }
            "disabledBuiltInSkills" => {
                disabled_built_in_skills = Some(parse_string_list(key, value)?);
            }
            "agentToolListing" => {
                agent_tool_listing = Some(parse_agent_tool_listing(key, value)?);
            }
            "storageCleanup" => {
                storage_cleanup = Some(parse_storage_cleanup(key, value)?);
            }
            "worktreeCleanup" => {
                worktree_cleanup = Some(parse_worktree_cleanup(key, value)?);
            }
            "snoozePresets" => {
                snooze_presets = Some(parse_snooze_presets(key, value)?);
            }
            "snoozeLimitedThreads" => {
                snooze_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "autoResumeLimitedThreads" => {
                auto_resume_limited_threads = Some(parse_bool_value(key, value)?);
            }
            _ => unreachable!("validate_patch enforces agent-writable allowlist"),
        }
    }

    Ok(ClientFrame::UpdateSettings {
        req_id,
        client_request_id,
        goat_bot_alerts: None,
        storage_cleanup,
        worktree_cleanup,
        snooze_presets,
        snooze_limited_threads,
        auto_resume_limited_threads,
        keep_awake_while_agents_work: None,
        computer_use_enabled,
        show_agent_cursor: None,
        cursor_name_label: None,
        cursor_window_border: None,
        new_worktrees_start_from_origin,
        text_generation_model_selection,
        thread_title_instructions,
        disabled_global_skills,
        agent_tool_listing,
        enable_agent_theme_writes: None,
        disabled_built_in_skills,
        memory_enabled: None,
        memory_sync_enabled: None,
    })
}

/// Parses a CLI string value for setting `key` into a validated `serde_json::Value`.
pub(crate) fn parse_cli_value(key: &str, raw: &str) -> Result<Value, Box<SurfaceError>> {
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
                crate::secrets::redact::redact_text(key)
            ),
            false,
        )));
    }

    let parsed = match key {
        "computerUseEnabled"
        | "newWorktreesStartFromOrigin"
        | "snoozeLimitedThreads"
        | "autoResumeLimitedThreads" => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "on" | "1" => Value::Bool(true),
            "false" | "off" | "0" => Value::Bool(false),
            _ => return Err(invalid_value_error(key)),
        },
        "threadTitleInstructions" | "agentToolListing" => Value::String(raw.to_owned()),
        "textGenerationModelSelection"
        | "disabledGlobalSkills"
        | "disabledBuiltInSkills"
        | "storageCleanup"
        | "worktreeCleanup"
        | "snoozePresets" => {
            serde_json::from_str::<Value>(raw).map_err(|_| invalid_value_error(key))?
        }
        _ => unreachable!("is_agent_writable checked above"),
    };

    validate_value_for_key(key, &parsed)?;
    Ok(parsed)
}

fn agent_setting_value(settings: &HostSettings, key: &str) -> Option<Value> {
    match key {
        "computerUseEnabled" => Some(json!(settings.computer_use_enabled)),
        "newWorktreesStartFromOrigin" => Some(json!(settings.new_worktrees_start_from_origin)),
        "textGenerationModelSelection" => Some(json!(settings.text_generation_model_selection)),
        "threadTitleInstructions" => Some(json!(settings.thread_title_instructions)),
        "disabledGlobalSkills" => Some(json!(settings.disabled_global_skills)),
        "disabledBuiltInSkills" => Some(json!(settings.disabled_built_in_skills)),
        "agentToolListing" => Some(json!(settings.agent_tool_listing)),
        "storageCleanup" => Some(json!(settings.storage_cleanup)),
        "worktreeCleanup" => Some(json!(settings.worktree_cleanup)),
        "snoozePresets" => Some(json!(settings.snooze_presets)),
        "snoozeLimitedThreads" => Some(json!(settings.snooze_limited_threads)),
        "autoResumeLimitedThreads" => Some(json!(settings.auto_resume_limited_threads)),
        _ => None,
    }
}

fn setting_entry_json(host: &Host, settings: &HostSettings, key: &str) -> Value {
    if is_person_only(key) {
        return json!({
            "key": key,
            "access": "person",
            "reason": person_only_reason(key),
        });
    }
    let mut value = agent_setting_value(settings, key).unwrap_or(Value::Null);
    crate::control::redact_host_value(host, &mut value);
    json!({
        "key": key,
        "access": "agent",
        "value": value,
    })
}

/// `environment.settings_read` handler (read-only; no approval prompt).
pub(crate) async fn read(
    host: &Host,
    _caller: &Caller,
    args: EnvironmentSettingsReadArgs,
) -> SurfaceResult {
    let selected_keys: Vec<String> = match args.keys {
        Some(keys) => {
            if let Err(err) = validate_read_keys(&keys) {
                return (*err).into();
            }
            let mut seen = HashSet::new();
            keys.into_iter()
                .filter(|k| seen.insert(k.clone()))
                .collect()
        }
        None => ALL_KNOWN_KEYS.iter().map(|k| (*k).to_owned()).collect(),
    };

    let current = host.inner.settings.get();
    let entries: Vec<Value> = selected_keys
        .iter()
        .map(|key| setting_entry_json(host, &current, key))
        .collect();
    SurfaceResult::ok(json!({ "settings": entries }))
}

/// `environment.settings_update` handler (gated by `settings.write` outside `full-access`).
pub(crate) async fn update(
    host: &Host,
    caller: &Caller,
    args: EnvironmentSettingsUpdateArgs,
) -> SurfaceResult {
    const PATH: &str = "environment.settings_update";

    let client_request_id = crate::control::command_key(caller, PATH, &args.client_request_id);
    let frame = match build_update_frame("mcp".to_owned(), client_request_id, &args.patch) {
        Ok(frame) => frame,
        Err(err) => return (*err).into(),
    };

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let current = host.inner.settings.get();
    let updated_keys: Vec<&str> = args.patch.keys().map(String::as_str).collect();
    let entries: Vec<Value> = updated_keys
        .iter()
        .map(|key| setting_entry_json(host, &current, key))
        .collect();
    SurfaceResult::ok(json!({
        "updated": updated_keys,
        "settings": entries,
    }))
}
