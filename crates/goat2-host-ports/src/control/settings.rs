//! The settings allowlist, descriptors, validation and CLI value parsing (moved from goat2-host
//! `control/settings.rs`, PART_HOT Wave 2 W2-ports). The `environment.settings_read` /
//! `environment.settings_update` handlers stay in goat2-host.

mod catalog;
mod frames;
mod parse;
mod validate;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use crate::api::{CommandError, ErrorCode, Reason, SurfaceResult, command_error};

pub use catalog::{
    ALL_SETTING_DESCRIPTORS, SettingDescriptor, agent_setting_value, all_setting_descriptors,
    is_agent_writable, is_known_key, is_person_only, known_setting_keys, person_only_reason,
    redact_unknown_key, validate_read_keys,
};
pub use frames::{
    build_human_update_frame, build_human_update_frames, build_update_frame,
    text_generation_update_frame,
};
#[cfg(any(test, feature = "test-support"))]
pub use parse::parse_cli_value;
pub use parse::{
    StrictMcpSecretSlot, StrictMcpServerEntry, default_true, invalid_value_error,
    parse_agent_tool_listing, parse_blocked_browser_hosts, parse_bool_value,
    parse_browser_capture_redaction, parse_cursor_name_label, parse_direct_mode,
    parse_dream_authorized_providers, parse_goat_bot_alerts, parse_human_cli_value,
    parse_mcp_secret_entry, parse_mcp_server_entry, parse_mcp_servers,
    parse_memory_episodic_retention, parse_model_selection, parse_provider_order,
    parse_remote_live_access, parse_snooze_presets, parse_storage_cleanup, parse_string_list,
    parse_title_instructions, parse_worktree_cleanup, read_setting_json_file,
};
pub use validate::{
    agent_value_refusal, validate_human_patch, validate_human_value_for_key, validate_patch,
    validate_value_for_key,
};

pub const MAX_READ_KEYS: usize = 64;
pub const MAX_SETTING_FILE_BYTES: u64 = 1024 * 1024;

/// Enforce `allowedModelProviders` and map policy violations to a [`CommandError`].
#[allow(clippy::result_large_err)] // discipline-allow: suppression-reason matches host command CommandError boundary
pub fn check_provider_allowed_cmd(
    providers: &goat2_host_engines::providers::Providers,
    instance_id: &str,
) -> Result<(), CommandError> {
    providers
        .check_model_provider_allowed(instance_id)
        .map_err(|v| command_error(Reason::NotAllowed, v.message))
}

/// Validate that `instance_id` exists, is enabled, and is allowed by `allowedModelProviders`.
#[allow(clippy::result_large_err)] // discipline-allow: suppression-reason matches host command CommandError boundary
pub fn validate_provider_enabled_and_allowed_cmd(
    providers: &goat2_host_engines::providers::Providers,
    instance_id: &str,
) -> Result<(), CommandError> {
    providers
        .validate_instance_enabled_and_allowed(instance_id)
        .map_err(|(denied, msg)| {
            command_error(
                if denied {
                    Reason::NotAllowed
                } else {
                    Reason::InvalidRequest
                },
                msg,
            )
        })
}

/// Enforce `allowedModelProviders` and map policy violations to a typed MCP [`SurfaceResult`].
pub fn check_provider_allowed_surface(
    providers: &goat2_host_engines::providers::Providers,
    instance_id: &str,
) -> Result<(), Box<SurfaceResult>> {
    providers
        .check_model_provider_allowed(instance_id)
        .map_err(|v| {
            Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                goat2_host_engines::providers::ERR_MODEL_PROVIDER_NOT_ALLOWED,
                v.message,
                false,
            ))
        })
}

/// Normalized `(github_account_choice_patch, github_account_choices)` validated for `UpdateSettings`.
pub type NormalizedGithubAccountSettings = (
    Option<(String, Option<String>)>,
    Option<BTreeMap<String, String>>,
);

/// Validate and normalize `githubAccountChoicePatch` / `githubAccountChoices` and optional
/// `proactiveBot` fields for `ClientFrame::UpdateSettings`.
#[allow(clippy::result_large_err)] // discipline-allow: suppression-reason matches host command CommandError boundary
pub fn validate_update_settings_extras(
    github_account_choices: Option<BTreeMap<String, String>>,
    github_account_choice_patch: Option<BTreeMap<String, Option<String>>>,
    proactive_bot: Option<&goat2_contracts::ProactiveBotSettings>,
    normalize_host: impl Fn(&str) -> Option<String>,
) -> Result<NormalizedGithubAccountSettings, CommandError> {
    if github_account_choices.is_some() && github_account_choice_patch.is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "Choose one GitHub account update form.",
        ));
    }
    let patch = if let Some(patch) = github_account_choice_patch {
        if patch.len() != 1 {
            return Err(command_error(
                Reason::InvalidRequest,
                "Choose exactly one GitHub account host.",
            ));
        }
        let Some((host, login)) = patch.into_iter().next() else {
            return Err(command_error(
                Reason::InvalidRequest,
                "Choose exactly one GitHub account host.",
            ));
        };
        let host = normalize_host(&host)
            .ok_or_else(|| command_error(Reason::InvalidRequest, "Invalid GitHub account host."))?;
        Some((host, login))
    } else {
        None
    };
    let choices = if let Some(choices) = github_account_choices {
        let mut normalized = BTreeMap::new();
        for (host, login) in choices {
            let host = normalize_host(&host).ok_or_else(|| {
                command_error(Reason::InvalidRequest, "Invalid GitHub account host.")
            })?;
            if normalized.insert(host, login).is_some() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "Duplicate GitHub account host.",
                ));
            }
        }
        Some(normalized)
    } else {
        None
    };
    if let Some(err) = proactive_bot.and_then(|p| p.validate().err()) {
        return Err(command_error(Reason::InvalidRequest, err));
    }
    Ok((patch, choices))
}
