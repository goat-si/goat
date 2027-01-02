//! The extended control-plane MCP paths (moved from goat2-host `mcp/control_extended.rs`, PART_HOT
//! Wave 2 W2-ports): the router and core both route by them. W2-mcp added what the router half
//! (goat2-host-mcp) and the host half (goat2-host `mcp/control_extended.rs`) both run: the typed
//! arguments, the shared validators, the gate-target digests and the settings schema.

use crate::skills::builtin::{built_in_skill_names_for_display, canonical_built_in_skill_name};

mod args;
mod settings_schema;
mod validation;

pub use super::secret_fetch::*;
pub use super::secret_save::*;
pub use args::{
    BotCreateArgs, BotListArgs, BotReadArgs, BotUpdateArgs, ChannelListArgs, ChannelStatusArgs,
    EnvironmentSettingsSchemaArgs, McpEventsArgs, McpServerListArgs, McpServerStatusArgs,
    SecretListArgs, SkillListArgs, SkillSetEnabledArgs, WorkflowRunArgs,
};
pub use settings_schema::{
    SETTINGS_SCHEMA, SettingSchemaSpec, find_schema_spec, validate_schema_keys,
};
pub use validation::{
    MAX_BOT_INSTRUCTIONS_CHARS, MAX_BOT_NAME_CHARS, MAX_BOT_PURPOSE_CHARS,
    MAX_CLIENT_REQUEST_ID_UTF16, MAX_SCHEMA_KEYS, MAX_SKILL_NAME_LEN, VALID_BOT_COLORS,
    VALID_BOT_SHAPES, bot_create_gate_target, bot_update_gate_target, invalid_params,
    is_valid_channel_kind, valid_client_request_id, valid_id, validate_bot_face,
    validate_bot_instructions, validate_bot_name, validate_bot_purpose,
    validate_model_selection_syntax,
};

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
            | "secret.set"
            | "secret.create"
            | "secret.rotate"
            | "secret.update"
            | "secret.restore_previous_password"
            | "secret.prepare_fill"
            | "secret.enroll_totp"
            | "secret.delete"
            | "secret.locate_peer_vault"
            | "channel.list"
            | "channel.status"
    ) || super::control_plane::handles(path)
}

// Kept directly in `control_extended.rs`: `scripts/lib/unwired-seams.ts` checks this body for
// built-in skill core wiring (`SKILL_SET_ENABLED`).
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
        serde_json::Value::Null,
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
