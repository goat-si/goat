//! Shared validators, limits, and gate-target digests for extended control-plane MCP paths.

use goat2_contracts::{BotFace, ModelSelection, limits::BOT_INSTRUCTIONS_MAX_BYTES};
use serde_json::Value;

use super::args::{BotCreateArgs, BotUpdateArgs};
use crate::api::{ErrorCode, SurfaceResult};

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

fn optional_present_flag(value: Option<&str>) -> &'static str {
    if value.is_some() { "1" } else { "0" }
}

fn encode_optional_json<T: serde::Serialize>(value: Option<&T>) -> String {
    value
        .and_then(|item| serde_json::to_string(item).ok())
        .unwrap_or_default()
}

pub fn bot_create_gate_target(args: &BotCreateArgs) -> String {
    let face_json = encode_optional_json(args.face.as_ref());
    let model_json = encode_optional_json(args.default_model_selection.as_ref());
    let purpose_present = optional_present_flag(args.purpose.as_deref());
    let instructions_present = optional_present_flag(args.instructions.as_deref());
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
    let name_present = optional_present_flag(name_trimmed);
    let purpose_present = optional_present_flag(args.purpose.as_deref());
    let face_json = encode_optional_json(args.face.as_ref());
    let model_json = encode_optional_json(args.default_model_selection.as_ref());
    let instructions_present = optional_present_flag(args.instructions.as_deref());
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

pub fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

pub fn valid_client_request_id(id: &str) -> bool {
    !id.trim().is_empty() && id.encode_utf16().count() <= MAX_CLIENT_REQUEST_ID_UTF16
}

pub fn valid_id(id: &str) -> bool {
    valid_client_request_id(id)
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

fn invalid_bot_face(entry: Option<&Value>, msg: String) -> SurfaceResult {
    match entry {
        Some(e) => super::super::invalid(e, msg),
        None => invalid_params(msg),
    }
}

#[allow(clippy::result_large_err)] // reason: returns SurfaceResult directly for MCP dispatch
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
        return Err(invalid_bot_face(
            entry,
            format!(
                "Invalid face.shape. Expected one of: {}.",
                VALID_BOT_SHAPES.join(", ")
            ),
        ));
    }
    if !VALID_BOT_COLORS.contains(&face.color.as_str()) {
        return Err(invalid_bot_face(
            entry,
            format!(
                "Invalid face.color. Expected one of: {}.",
                VALID_BOT_COLORS.join(", ")
            ),
        ));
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

pub fn is_valid_channel_kind(kind: &str) -> bool {
    matches!(
        kind,
        "all" | "bot_alerts" | "mesh" | "phone" | "browser_relay" | "forge"
    )
}
