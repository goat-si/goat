//! Extended host control-plane MCP handlers and validation/dispatch routing:
//! - `environment.settings_schema`
//! - `bot.list`, `bot.read`, `bot.create`, `bot.update`
//! - `mcp_server.list`, `mcp_server.status`
//! - `skill.list`, `skill.set_enabled`
//! - `secret.list`
//! - `channel.list`, `channel.status`

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{
    BotFace, BotId, BotRole, ClientFrame, GOAT_SKILL_NAME_PREFIX, GoatBotAlerts, MachineState,
    McpSecretSlot, McpServerConfig, ModelSelection,
};
use serde_json::{Map, Value, json};

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult, WsHost};
use crate::core::Host;
use crate::mcp_servers::{
    McpSecretKind, McpTransportKind, goat_mcp_provider_name, secret_store_key,
    supported_transports_for_driver_kind,
};
use crate::skills::SkillListOptions;
use crate::skills::builtin::{BUILT_IN_SKILL_REGISTRY, canonical_built_in_skill_name};

const DEFAULT_BOT_FACE_SHAPE: &str = "squircle";
const DEFAULT_BOT_FACE_COLOR: &str = "zinc";
// ------------------------------------------------------------------ Public Router Entrypoints

// `handles` lives in goat2-host-ports (the router and core both route by it).
pub use goat2_host_ports::mcp::control_extended::*;
// The router half (`validate`, `prevalidate`, `dispatch`, `is_write_path`, `write_gate_target`) lives in
// goat2-host-mcp (PART_HOT Wave 2 W2-mcp).
// goat2-host re-exports it beside this half at `goat2_host::mcp::control_extended` (PART_HOT Wave 2 W2-core).

/// Host-dependent pre-authorization validation for extended control-plane write paths.
/// Rejects invalid host state (missing bot, Main Bot face mutation, unknown/disabled provider,
/// invalid built-in skill) BEFORE opening any approval card or reserving an idempotency key.
#[allow(clippy::result_large_err)]
pub(crate) fn precheck_write(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Result<(), SurfaceResult> {
    match path {
        "bot.create" => {
            let decoded: BotCreateArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if !valid_client_request_id(&decoded.client_request_id) {
                return Err(invalid_params("clientRequestId is required"));
            }
            if let Err(msg) = validate_bot_name(&decoded.name) {
                return Err(invalid_params(msg));
            }
            if let Some(ref purpose) = decoded.purpose
                && let Err(msg) = validate_bot_purpose(purpose)
            {
                return Err(invalid_params(msg));
            }
            if let Some(ref instructions) = decoded.instructions
                && let Err(msg) = validate_bot_instructions(instructions)
            {
                return Err(invalid_params(msg));
            }
            if let Some(ref face) = decoded.face {
                validate_bot_face(face, None)?;
            }
            if let Some(ref sel) = decoded.default_model_selection {
                validate_host_model_selection(host, sel)?;
            }
            Ok(())
        }
        "bot.update" => {
            let decoded: BotUpdateArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if !valid_client_request_id(&decoded.client_request_id) {
                return Err(invalid_params("clientRequestId is required"));
            }
            if !valid_id(&decoded.bot_id) {
                return Err(invalid_params("botId must be a non-empty string"));
            }
            check_bot_update_runtime_mode(host, caller, decoded.runtime_mode.as_ref())?;
            if decoded.is_empty_patch() {
                return Err(SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "empty_patch",
                    "bot.update requires at least one field to update.",
                    false,
                ));
            }
            if let Some(ref name) = decoded.name
                && let Err(msg) = validate_bot_name(name)
            {
                return Err(invalid_params(msg));
            }
            if let Some(ref purpose) = decoded.purpose
                && let Err(msg) = validate_bot_purpose(purpose)
            {
                return Err(invalid_params(msg));
            }
            if let Some(ref instructions) = decoded.instructions
                && let Err(msg) = validate_bot_instructions(instructions)
            {
                return Err(invalid_params(msg));
            }
            let bot_id = BotId::new(decoded.bot_id.trim());
            let Some(target) = host.bot(&bot_id) else {
                return Err(SurfaceResult::err(
                    ErrorCode::NotFound,
                    "bot_not_found",
                    format!(
                        "Bot '{}' was not found.",
                        crate::secrets::redact::redact_text(bot_id.as_str())
                    ),
                    false,
                ));
            };
            if let Some(ref face) = decoded.face {
                validate_bot_face(face, None)?;
                if target.role == BotRole::Main
                    && crate::bot::registry::face_for(&target.role, face.clone()) != target.face
                {
                    return Err(SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "not_allowed",
                        "The main bot's face cannot be changed.",
                        false,
                    ));
                }
            }
            if let Some(ref sel) = decoded.default_model_selection {
                validate_host_model_selection(host, sel)?;
            }
            Ok(())
        }
        "skill.set_enabled" => {
            let decoded: SkillSetEnabledArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if !valid_client_request_id(&decoded.client_request_id) {
                return Err(invalid_params("clientRequestId is required"));
            }
            if let Err(msg) = validate_skill_set_enabled(&decoded.name, decoded.scope.as_deref()) {
                return Err(invalid_params(msg));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Real host-backed handlers for all 12 extended control-plane MCP paths.
pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    let caps = crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id);
    if path == "secret.list" && !caps.personal_vaults {
        return Some(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot access personal vaults.",
            false,
        ));
    }
    if path == "skill.set_enabled" && !caps.personal_skills {
        return Some(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot change personal skills.",
            false,
        ));
    }
    match path {
        "environment.settings_schema" => Some(handle_settings_schema(args)),
        "bot.list" => Some(handle_bot_list(host, args)),
        "bot.read" => Some(handle_bot_read(host, args)),
        "bot.create" => Some(handle_bot_create(host, caller, args).await),
        "bot.update" => Some(handle_bot_update(host, caller, args).await),
        "mcp_server.list" => Some(handle_mcp_server_list(host, args)),
        "mcp_server.status" => Some(handle_mcp_server_status(host, args).await),
        "skill.list" => Some(handle_skill_list(host, caller, args).await),
        "skill.set_enabled" => Some(handle_skill_set_enabled(host, caller, args).await),
        "secret.list" => Some(handle_secret_list(host, args).await),
        "channel.list" => Some(handle_channel_list(host, args)),
        "channel.status" => Some(handle_channel_status(host, args)),
        _ => None,
    }
}

// ------------------------------------------------------------------ 1. environment.settings_schema

fn schema_spec_to_json(spec: &SettingSchemaSpec) -> Value {
    let mut map = Map::new();
    map.insert("key".into(), json!(spec.key));
    map.insert("type".into(), json!(spec.value_type));
    map.insert("description".into(), json!(spec.description));
    map.insert("writableBy".into(), json!(spec.writable_by));
    map.insert("readableByAgent".into(), json!(spec.readable_by_agent));
    if let Some(allowed) = spec.allowed_values {
        map.insert("allowedValues".into(), json!(allowed));
    }
    if let Some(reason) = spec.reason {
        map.insert("reason".into(), json!(reason));
    }
    Value::Object(map)
}

fn handle_settings_schema(args: Value) -> SurfaceResult {
    let args: EnvironmentSettingsSchemaArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Some(ref writable_by) = args.writable_by
        && !matches!(writable_by.as_str(), "agent" | "person_only")
    {
        return invalid_params("writableBy must be 'agent' or 'person_only'");
    }

    let selected: Vec<&'static SettingSchemaSpec> = match args.keys {
        Some(keys) => {
            if let Err(res) = validate_schema_keys(&keys) {
                return res;
            }
            let mut seen = HashSet::new();
            keys.into_iter()
                .filter(|k| seen.insert(k.clone()))
                .filter_map(|k| find_schema_spec(&k))
                .collect()
        }
        None => SETTINGS_SCHEMA.iter().collect(),
    };

    let filtered: Vec<&'static SettingSchemaSpec> = selected
        .into_iter()
        .filter(|spec| {
            args.writable_by
                .as_deref()
                .is_none_or(|filter| spec.writable_by == filter)
        })
        .collect();

    let agent_writable_count = filtered
        .iter()
        .filter(|spec| spec.writable_by == "agent")
        .count();
    let person_only_count = filtered
        .iter()
        .filter(|spec| spec.writable_by == "person_only")
        .count();
    let entries: Vec<Value> = filtered.into_iter().map(schema_spec_to_json).collect();

    SurfaceResult::ok(json!({
        "settings": entries,
        "total": entries.len(),
        "agentWritableCount": agent_writable_count,
        "personOnlyCount": person_only_count,
    }))
}

// ------------------------------------------------------------------ 2. bot.*

fn handle_bot_list(host: &Host, args: Value) -> SurfaceResult {
    let args: BotListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let role_filter = match args.role.as_deref() {
        None => None,
        Some("main") => Some(BotRole::Main),
        Some("member") => Some(BotRole::Member),
        Some(_) => return invalid_params("role must be 'main' or 'member'"),
    };

    let bots: Vec<_> = host
        .bots_snapshot()
        .into_iter()
        .filter(|bot| role_filter.is_none_or(|role| bot.role == role))
        .collect();
    let total = bots.len();
    let mut out = json!({
        "bots": bots,
        "total": total,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

fn handle_bot_read(host: &Host, args: Value) -> SurfaceResult {
    let args: BotReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !valid_id(&args.bot_id) {
        return invalid_params("botId must be a non-empty string");
    }
    let bot_id = BotId::new(args.bot_id.trim());
    let Some(bot) = host.bot(&bot_id) else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "bot_not_found",
            format!(
                "Bot '{}' was not found.",
                crate::secrets::redact::redact_text(bot_id.as_str())
            ),
            false,
        );
    };
    let mut out = json!({ "bot": bot });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

#[allow(clippy::result_large_err)]
fn validate_host_model_selection(
    host: &Host,
    selection: &ModelSelection,
) -> Result<(), SurfaceResult> {
    if let Err(msg) = validate_model_selection_syntax(selection) {
        return Err(invalid_params(msg));
    }
    let instance_id = selection.instance_id.as_str();
    match host.inner.providers.instance(instance_id) {
        None => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_model_selection",
                format!(
                    "Provider instance '{}' was not found.",
                    crate::secrets::redact::redact_text(instance_id)
                ),
                false,
            ));
        }
        Some(instance) if !instance.enabled => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_model_selection",
                format!("Provider instance '{instance_id}' is disabled."),
                false,
            ));
        }
        Some(_) => {}
    }
    if let Some(other) = host
        .inner
        .providers
        .model_elsewhere(instance_id, &selection.model)
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_model_selection",
            format!(
                "Model '{}' belongs to provider '{}'; choose a model for '{}'.",
                crate::secrets::redact::redact_text(&selection.model),
                other,
                instance_id
            ),
            false,
        ));
    }
    Ok(())
}

async fn handle_bot_create(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    const PATH: &str = "bot.create";

    let args: BotCreateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !valid_client_request_id(&args.client_request_id) {
        return invalid_params("clientRequestId is required");
    }
    if let Err(msg) = validate_bot_name(&args.name) {
        return invalid_params(msg);
    }
    if let Some(ref purpose) = args.purpose
        && let Err(msg) = validate_bot_purpose(purpose)
    {
        return invalid_params(msg);
    }
    if let Some(ref instructions) = args.instructions
        && let Err(msg) = validate_bot_instructions(instructions)
    {
        return invalid_params(msg);
    }

    let gate_target = bot_create_gate_target(&args);

    let face = match args.face {
        Some(face) => {
            if let Err(res) = validate_bot_face(&face, None) {
                return res;
            }
            face
        }
        None => BotFace {
            shape: DEFAULT_BOT_FACE_SHAPE.to_owned(),
            color: DEFAULT_BOT_FACE_COLOR.to_owned(),
            goat: false,
        },
    };

    let model_selection = match args.default_model_selection {
        Some(sel) => {
            if let Err(res) = validate_host_model_selection(host, &sel) {
                return res;
            }
            sel
        }
        None => crate::bot::registry::initial_main_bot_selection(host),
    };

    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(gate_target.as_str()),
    )
    .await
    {
        Ok(guard) => guard,
        Err(res) => return res,
    };

    let frame = ClientFrame::CreateBot {
        runtime_mode: None,
        machine: None,
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        name: args.name.trim().to_owned(),
        purpose: args.purpose.unwrap_or_default(),
        face,
        model_selection,
        approved_fallbacks: None,
    };

    let created = match WsHost::command(host, frame).await {
        Ok(val) => val,
        Err(error) => return crate::control::command_error_to_surface(host, error),
    };

    let Some(bot_id) = created.bot_id else {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "bot_create_failed",
            "Host did not return a bot identifier after creating the bot.",
            false,
        );
    };

    let profile = if let Some(instructions) = args.instructions
        && !instructions.trim().is_empty()
    {
        match crate::bot::registry::update_bot(host, &bot_id, |b| {
            b.instructions = Some(instructions);
        }) {
            Ok(Some(updated)) => updated,
            Ok(None) => {
                return SurfaceError::new(
                    ErrorCode::NotFound,
                    "bot_not_found",
                    format!(
                        "Created bot '{bot_id}' could not be reloaded to apply instructions; reconcile with bot.read or bot.update."
                    ),
                    false,
                )
                .with_details(json!({
                    "botId": bot_id,
                    "created": true,
                    "instructionsApplied": false,
                }))
                .into();
            }
            Err(err) => {
                return SurfaceError::new(
                    ErrorCode::Internal,
                    "bot_update_failed",
                    format!(
                        "Created bot '{bot_id}', but persisting instructions failed: {}. Use bot.update with this botId instead of retrying bot.create.",
                        crate::control::redact_host_text(host, &err.to_string())
                    ),
                    false,
                )
                .with_details(json!({
                    "botId": bot_id,
                    "created": true,
                    "instructionsApplied": false,
                }))
                .into();
            }
        }
    } else {
        match host.bot(&bot_id) {
            Some(bot) => bot,
            None => {
                return SurfaceError::new(
                    ErrorCode::NotFound,
                    "bot_not_found",
                    format!("Created bot '{bot_id}' could not be reloaded."),
                    false,
                )
                .with_details(json!({
                    "botId": bot_id,
                    "created": true,
                    "instructionsApplied": false,
                }))
                .into();
            }
        }
    };

    let mut out = json!({
        "bot": profile,
        "instructionsApplied": true,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// A runtime mode is approval UX, never a way up: an agent may give a bot at most the mode its own
/// thread runs with (as `task.create` refuses a broader child), and an unknown one never (#4407).
/// Runs before the bot.write approval card opens and again in the handler.
#[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
fn check_bot_update_runtime_mode(
    host: &Host,
    caller: &Caller,
    mode: Option<&goat2_contracts::RuntimeMode>,
) -> Result<(), SurfaceResult> {
    let Some(mode) = mode else {
        return Ok(());
    };
    if matches!(mode, goat2_contracts::RuntimeMode::Unknown(_)) {
        return Err(invalid_params(format!(
            "unknown runtimeMode {}",
            mode.as_str()
        )));
    }
    let caller_mode = host
        .store()
        .card(&caller.thread_id)
        .map(|card| card.engine.runtime_mode);
    if caller_mode
        .as_ref()
        .is_none_or(|limit| crate::bot::routing::exceeds(limit, mode))
    {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "runtime_mode_escalation_denied",
            format!(
                "Bot runtime mode {} is broader than this thread's mode {}.",
                mode.as_str(),
                caller_mode
                    .as_ref()
                    .map_or("unknown", goat2_contracts::RuntimeMode::as_str)
            ),
            false,
        ));
    }
    Ok(())
}

async fn handle_bot_update(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    const PATH: &str = "bot.update";

    let args: BotUpdateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !valid_client_request_id(&args.client_request_id) {
        return invalid_params("clientRequestId is required");
    }
    if !valid_id(&args.bot_id) {
        return invalid_params("botId must be a non-empty string");
    }
    if args.is_empty_patch() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "empty_patch",
            "bot.update requires at least one field to update.",
            false,
        );
    }
    if let Some(ref name) = args.name
        && let Err(msg) = validate_bot_name(name)
    {
        return invalid_params(msg);
    }
    if let Some(ref purpose) = args.purpose
        && let Err(msg) = validate_bot_purpose(purpose)
    {
        return invalid_params(msg);
    }
    if let Some(ref instructions) = args.instructions
        && let Err(msg) = validate_bot_instructions(instructions)
    {
        return invalid_params(msg);
    }

    let bot_id = BotId::new(args.bot_id.trim());
    let Some(target) = host.bot(&bot_id) else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "bot_not_found",
            format!(
                "Bot '{}' was not found.",
                crate::secrets::redact::redact_text(bot_id.as_str())
            ),
            false,
        );
    };

    // Protect Main Bot and face allowlist invariants before mutating host state.
    if let Some(ref face) = args.face {
        if let Err(res) = validate_bot_face(face, None) {
            return res;
        }
        if target.role == BotRole::Main
            && crate::bot::registry::face_for(&target.role, face.clone()) != target.face
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "The main bot's face cannot be changed.",
                false,
            );
        }
    }

    if let Some(ref sel) = args.default_model_selection
        && let Err(res) = validate_host_model_selection(host, sel)
    {
        return res;
    }
    let gate_target = bot_update_gate_target(&args);

    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(gate_target.as_str()),
    )
    .await
    {
        Ok(guard) => guard,
        Err(res) => return res,
    };
    // Checked again once the person approved (the card names the mode) and right before the
    // change: the caller's own mode may have been lowered meanwhile.
    if let Err(refused) = check_bot_update_runtime_mode(host, caller, args.runtime_mode.as_ref()) {
        return refused;
    }

    let frame = ClientFrame::UpdateBot {
        machine: None,
        tools: None,
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        bot_id: bot_id.clone(),
        name: args.name.map(|n| n.trim().to_owned()),
        purpose: args.purpose,
        face: args.face,
        default_model_selection: args.default_model_selection,
        instructions: args.instructions,
        exclude_shared_memory: None,
        capabilities: None,
        approved_fallbacks: None,
        runtime_mode: args.runtime_mode,
    };

    let updated = match WsHost::command(host, frame).await {
        Ok(val) => val,
        Err(error) => return crate::control::command_error_to_surface(host, error),
    };

    let Some(profile) = updated.bot.map(|b| *b).or_else(|| host.bot(&bot_id)) else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "bot_not_found",
            format!("Bot '{bot_id}' was not found after update."),
            false,
        );
    };

    let mut out = json!({ "bot": profile });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

// ------------------------------------------------------------------ 3. mcp_server.*

/// Returns ONLY `scheme://host[:port]` for an HTTP MCP server URL.
/// Strips userinfo, path, query, and fragment so path/query tokens can never leak.
fn sanitize_http_url_origin(raw: &str) -> String {
    let Ok(parsed) = url::Url::parse(raw) else {
        return "[REDACTED_URL]".to_owned();
    };
    let Some(host) = parsed.host_str() else {
        return "[REDACTED_URL]".to_owned();
    };
    match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    }
}

/// Returns ONLY the redacted executable basename for a stdio MCP server command.
fn sanitize_stdio_command_basename(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "[REDACTED]".to_owned();
    }
    let basename = Path::new(trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty());
    match basename {
        Some(name) => crate::secrets::redact::redact_text(name),
        None => "[REDACTED]".to_owned(),
    }
}

fn secret_slot_metadata_json(key: &str, slot: &McpSecretSlot) -> Value {
    let mut map = Map::new();
    map.insert("key".into(), json!(key));
    map.insert("hasValue".into(), json!(slot.has_value));
    map.insert("source".into(), json!(slot.source));
    if let Some(ref provider) = slot.reference_provider {
        map.insert("referenceProvider".into(), json!(provider));
    }
    Value::Object(map)
}

fn engine_compatibility_for_transport(host: &Host, transport: McpTransportKind) -> Vec<Value> {
    host.inner
        .providers
        .current()
        .unwrap_or_default()
        .into_iter()
        .map(|provider| {
            let supported =
                supported_transports_for_driver_kind(&provider.driver).contains(&transport);
            json!({
                "instanceId": provider.instance_id,
                "driver": provider.driver,
                "enabled": provider.enabled,
                "supported": supported,
            })
        })
        .collect()
}

fn mcp_server_entry_json(host: &Host, name: &str, config: &McpServerConfig) -> Value {
    match config {
        McpServerConfig::Stdio {
            enabled,
            command,
            args,
            env,
        } => {
            let env_keys: Vec<Value> = env
                .iter()
                .map(|(k, slot)| secret_slot_metadata_json(k, slot))
                .collect();
            json!({
                "name": name,
                "providerName": goat_mcp_provider_name(name),
                "transport": "stdio",
                "enabled": enabled,
                "command": crate::control::redact_host_text(host, &sanitize_stdio_command_basename(command)),
                "argsCount": args.len(),
                "envKeys": env_keys,
                "envCount": env.len(),
                "engineCompatibility": engine_compatibility_for_transport(host, McpTransportKind::Stdio),
            })
        }
        McpServerConfig::Http {
            enabled,
            url,
            headers,
        } => {
            let header_keys: Vec<Value> = headers
                .iter()
                .map(|(k, slot)| secret_slot_metadata_json(k, slot))
                .collect();
            json!({
                "name": name,
                "providerName": goat_mcp_provider_name(name),
                "transport": "http",
                "enabled": enabled,
                "url": crate::control::redact_host_text(host, &sanitize_http_url_origin(url)),
                "headerKeys": header_keys,
                "headerCount": headers.len(),
                "engineCompatibility": engine_compatibility_for_transport(host, McpTransportKind::Http),
            })
        }
    }
}

/// Lists stored secret filenames via `SecretStore::names()` ONLY.
/// NEVER calls `SecretStore::get()` and NEVER returns raw filenames to callers.
async fn list_secret_store_names(host: &Host) -> Result<HashSet<String>, String> {
    let store = match host.inner.mcp.mcp_servers() {
        Ok(store) => Arc::clone(store),
        Err(err) => return Err(err.clone()),
    };
    tokio::task::spawn_blocking(move || {
        store
            .secret_store()
            .names()
            .map(|names| names.into_iter().collect())
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|_| "Secret store listing task failed.".to_owned())?
}

fn handle_mcp_server_list(host: &Host, args: Value) -> SurfaceResult {
    let args: McpServerListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let enabled_only = args.enabled_only.unwrap_or(false);
    let settings = host.inner.settings.get();

    let servers: Vec<Value> = settings
        .mcp_servers
        .iter()
        .filter(|(_, config)| {
            if !enabled_only {
                return true;
            }
            match config {
                McpServerConfig::Stdio { enabled, .. } | McpServerConfig::Http { enabled, .. } => {
                    *enabled
                }
            }
        })
        .map(|(name, config)| mcp_server_entry_json(host, name, config))
        .collect();

    let mut out = json!({
        "servers": servers,
        "total": servers.len(),
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

fn mcp_server_status_json(
    host: &Host,
    name: &str,
    config: &McpServerConfig,
    secret_names: Option<&HashSet<String>>,
) -> Value {
    let (enabled, kind, slots) = match config {
        McpServerConfig::Stdio { enabled, env, .. } => (*enabled, McpSecretKind::Env, env),
        McpServerConfig::Http {
            enabled, headers, ..
        } => (*enabled, McpSecretKind::Header, headers),
    };

    let expected_secret_count = slots.len();
    let secret_store_ready = secret_names.is_some();
    let mut present_secret_count = 0usize;
    let mut missing_secret_keys: Vec<String> = Vec::new();

    for (key, slot) in slots {
        let store_key = secret_store_key(name, kind, key);
        let present =
            slot.has_value && secret_names.is_some_and(|names| names.contains(&store_key));
        if present {
            present_secret_count += 1;
        } else {
            missing_secret_keys.push(key.clone());
        }
    }

    // W4-5: an HTTP server's OAuth state; a refused session asks the person to sign in again.
    let oauth = match (config, host.inner.mcp.oauth()) {
        (McpServerConfig::Http { .. }, Some(broker)) => {
            Some(broker.connection(&host.inner.settings.get(), name))
        }
        _ => None,
    };
    let needs_sign_in = oauth
        .as_ref()
        .is_some_and(|c| c.state == goat2_contracts::McpOAuthState::NeedsSignIn);
    let status = if !enabled {
        "disabled"
    } else if !secret_store_ready && expected_secret_count > 0 {
        "store_unavailable"
    } else if !missing_secret_keys.is_empty() {
        "missing_secrets"
    } else if needs_sign_in {
        "needs_sign_in"
    } else {
        "ready"
    };

    let mut base = mcp_server_entry_json(host, name, config);
    if let Some(obj) = base.as_object_mut() {
        obj.insert("status".into(), json!(status));
        obj.insert("expectedSecretCount".into(), json!(expected_secret_count));
        obj.insert("presentSecretCount".into(), json!(present_secret_count));
        obj.insert("missingSecretKeys".into(), json!(missing_secret_keys));
        obj.insert("secretStoreReady".into(), json!(secret_store_ready));
        if let Some(oauth) = oauth {
            obj.insert("oauth".into(), json!(oauth));
        }
    }
    base
}

async fn handle_mcp_server_status(host: &Host, args: Value) -> SurfaceResult {
    let args: McpServerStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let settings = host.inner.settings.get();
    let secret_names = list_secret_store_names(host).await.ok();
    let secret_store_ready = secret_names.is_some();

    if let Some(raw_name) = args.name {
        let name = raw_name.trim();
        if name.is_empty() {
            return invalid_params("name must not be blank");
        }
        let Some(config) = settings.mcp_servers.get(name) else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "mcp_server_not_found",
                format!(
                    "MCP server '{}' was not found.",
                    crate::secrets::redact::redact_text(name)
                ),
                false,
            );
        };
        let server = mcp_server_status_json(host, name, config, secret_names.as_ref());
        let mut out = json!({
            "server": server,
            "secretStoreReady": secret_store_ready,
        });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
    }

    let mut ready_count = 0usize;
    let mut disabled_count = 0usize;
    let mut missing_secrets_count = 0usize;
    let mut servers = Vec::with_capacity(settings.mcp_servers.len());

    for (name, config) in &settings.mcp_servers {
        let entry = mcp_server_status_json(host, name, config, secret_names.as_ref());
        match entry["status"].as_str() {
            Some("ready") => ready_count += 1,
            Some("disabled") => disabled_count += 1,
            Some("missing_secrets" | "store_unavailable") => missing_secrets_count += 1,
            _ => {}
        }
        servers.push(entry);
    }

    let mut out = json!({
        "servers": servers,
        "total": servers.len(),
        "readyCount": ready_count,
        "disabledCount": disabled_count,
        "missingSecretsCount": missing_secrets_count,
        "secretStoreReady": secret_store_ready,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

// ------------------------------------------------------------------ 4. skill.*

async fn handle_skill_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: SkillListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let scope = args.scope.as_deref().unwrap_or("all");
    if matches!(scope, "all" | "global")
        && !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
            .personal_skills
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot list personal skills; built-in skills remain available with scope built_in.",
            false,
        );
    }
    if !matches!(scope, "all" | "global" | "built_in") {
        return invalid_params("scope must be 'all', 'global', or 'built_in'");
    }
    let include_built_in = args.include_built_in.unwrap_or(true);
    let enabled_only = args.enabled_only.unwrap_or(false);

    let settings = host.inner.settings.get();
    let disabled_global_skills = settings.disabled_global_skills.clone();
    let disabled_built_in_skills = settings.disabled_built_in_skills.clone();

    let caller_cwd = match host.store().card(&caller.thread_id) {
        Some(card) => crate::worktree::wiring::resolve_thread_cwd(&card)
            .await
            .ok()
            .filter(|p| !p.trim().is_empty())
            .map(PathBuf::from),
        None => None,
    };
    let skills = host.inner.skills.clone();
    let home_dir = host.inner.opts.skills_home_dir.clone();
    let global_skills_dir = skills.dir().to_string_lossy().into_owned();

    let global_skills = if matches!(scope, "all" | "global") {
        let disabled_global = disabled_global_skills.clone();
        let disabled_builtin = disabled_built_in_skills.clone();
        let inventory = match tokio::task::spawn_blocking(move || {
            skills.list_unified(&SkillListOptions {
                disabled_global_skills: &disabled_global,
                disabled_built_in_skills: &disabled_builtin,
                cwd: caller_cwd.as_deref(),
                home_dir: home_dir.as_deref(),
                include_built_in: false,
            })
        })
        .await
        {
            Ok(inv) => inv,
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "skill_list_failed",
                    err.to_string(),
                    false,
                );
            }
        };
        inventory
            .skills
            .into_iter()
            .filter(|entry| !enabled_only || entry.enabled)
            .collect()
    } else {
        Vec::new()
    };

    let built_in_skills: Vec<Value> = if include_built_in && matches!(scope, "all" | "built_in") {
        let disabled_set: HashSet<&str> = disabled_built_in_skills
            .iter()
            .map(String::as_str)
            .collect();
        BUILT_IN_SKILL_REGISTRY
            .iter()
            .filter_map(|entry| {
                let name = entry.slug;
                let enabled = !disabled_set.contains(name);
                if enabled_only && !enabled {
                    return None;
                }
                Some(json!({
                    "name": name,
                    "scope": "built_in",
                    "enabled": enabled,
                    "kind": entry.kind.as_str(),
                    "description": entry.description,
                }))
            })
            .collect()
    } else {
        Vec::new()
    };

    let total = global_skills.len() + built_in_skills.len();
    let mut out = json!({
        "globalSkillsDir": global_skills_dir,
        "globalSkills": global_skills,
        "builtInSkills": built_in_skills,
        "disabledGlobalSkills": disabled_global_skills,
        "disabledBuiltInSkills": disabled_built_in_skills,
        "total": total,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

fn dedup_strings(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item.clone());
        }
    }
    out
}

async fn handle_skill_set_enabled(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    const PATH: &str = "skill.set_enabled";

    let args: SkillSetEnabledArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !valid_client_request_id(&args.client_request_id) {
        return invalid_params("clientRequestId is required");
    }
    if let Err(msg) = validate_skill_set_enabled(&args.name, args.scope.as_deref()) {
        return invalid_params(msg);
    }

    let trimmed = args.name.trim();
    let resolved_scope = match args.scope.as_deref() {
        Some("built_in") => "built_in",
        Some("global") => "global",
        None => {
            if canonical_built_in_skill_name(trimmed).is_some() {
                "built_in"
            } else {
                "global"
            }
        }
        Some(_) => return invalid_params("scope must be 'global' or 'built_in'"),
    };

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let (canonical_name, alias) = if resolved_scope == "built_in" {
        let Some(built_in) = canonical_built_in_skill_name(trimmed) else {
            return invalid_params(format!(
                "Unknown built-in skill '{}'.",
                crate::secrets::redact::redact_text(trimmed)
            ));
        };
        (built_in.to_owned(), None)
    } else {
        let canonical = trimmed.to_owned();
        let alias = if let Some(folder) = trimmed.strip_prefix(GOAT_SKILL_NAME_PREFIX) {
            Some(folder.to_owned())
        } else if !trimmed.contains(':') {
            Some(format!("{GOAT_SKILL_NAME_PREFIX}{trimmed}"))
        } else {
            None
        };
        (canonical, alias)
    };

    // Perform the read-modify-write atomically inside SettingsStore::update (holds its internal
    // write lock, persists atomically, and publishes to all subscribers) so concurrent UI or
    // agent updates to disabled skill lists are never clobbered.
    let host_for_update = host.clone();
    let canonical_for_update = canonical_name.clone();
    let enabled = args.enabled;
    let is_built_in = resolved_scope == "built_in";
    let updated = match tokio::task::spawn_blocking(move || {
        host_for_update.inner.settings.update(|s| {
            if is_built_in {
                let mut next = dedup_strings(&s.disabled_built_in_skills);
                if enabled {
                    next.retain(|item| item != &canonical_for_update);
                } else if !next.iter().any(|item| item == &canonical_for_update) {
                    next.push(canonical_for_update.clone());
                }
                s.disabled_built_in_skills = next;
            } else {
                let mut next = dedup_strings(&s.disabled_global_skills);
                if enabled {
                    next.retain(|item| {
                        item != &canonical_for_update && alias.as_deref() != Some(item.as_str())
                    });
                } else {
                    if let Some(ref alias_name) = alias {
                        next.retain(|item| item != alias_name);
                    }
                    if !next.iter().any(|item| item == &canonical_for_update) {
                        next.push(canonical_for_update.clone());
                    }
                }
                s.disabled_global_skills = next;
            }
        })
    })
    .await
    {
        Ok(Ok(settings)) => settings,
        Ok(Err(message)) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "settings_update_failed",
                crate::control::redact_host_text(host, &message),
                false,
            );
        }
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "settings_update_failed",
                "Settings update task failed.",
                false,
            );
        }
    };

    let mut out = json!({
        "name": canonical_name,
        "scope": resolved_scope,
        "enabled": args.enabled,
        "disabledGlobalSkills": updated.disabled_global_skills,
        "disabledBuiltInSkills": updated.disabled_built_in_skills,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

// ------------------------------------------------------------------ 5. secret.list

async fn handle_secret_list(host: &Host, args: Value) -> SurfaceResult {
    let args: SecretListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let scope = args.scope.as_deref().unwrap_or("all");
    if !matches!(scope, "all" | "mcp_server" | "provider") {
        return invalid_params("scope must be 'all', 'mcp_server', or 'provider'");
    }

    let secret_names = list_secret_store_names(host).await.ok();
    let secret_store_available = secret_names.is_some();
    let mut secrets: Vec<Value> = Vec::new();

    if matches!(scope, "all" | "mcp_server") {
        let settings = host.inner.settings.get();
        for (server_name, config) in &settings.mcp_servers {
            let (kind, kind_str, slots) = match config {
                McpServerConfig::Stdio { env, .. } => (McpSecretKind::Env, "env", env),
                McpServerConfig::Http { headers, .. } => (McpSecretKind::Header, "header", headers),
            };
            for (key, slot) in slots {
                let store_key = secret_store_key(server_name, kind, key);
                let present = slot.has_value
                    && secret_names
                        .as_ref()
                        .is_some_and(|names| names.contains(&store_key));
                let mut item = Map::new();
                item.insert("scope".into(), json!("mcp_server"));
                item.insert("owner".into(), json!(server_name));
                item.insert("kind".into(), json!(kind_str));
                item.insert("name".into(), json!(key));
                item.insert("present".into(), json!(present));
                item.insert("source".into(), json!(slot.source));
                if let Some(ref provider) = slot.reference_provider {
                    item.insert("referenceProvider".into(), json!(provider));
                }
                secrets.push(Value::Object(item));
            }
        }
    }

    if matches!(scope, "all" | "provider") {
        let providers = host.inner.providers.current().unwrap_or_default();
        for entry in providers {
            let Some(instance) = host.inner.providers.instance(entry.instance_id.as_str()) else {
                continue;
            };
            for key in &instance.secret_config {
                secrets.push(json!({
                    "scope": "provider",
                    "owner": instance.instance_id,
                    "driver": instance.driver,
                    "kind": "config",
                    "name": key,
                    "present": true,
                    "source": "stored",
                }));
            }
            for key in &instance.environment {
                let is_sign_in = instance.sign_in_environment.contains(key);
                secrets.push(json!({
                    "scope": "provider",
                    "owner": instance.instance_id,
                    "driver": instance.driver,
                    "kind": if is_sign_in { "sign_in_env" } else { "env" },
                    "name": key,
                    "present": true,
                    "source": "stored",
                }));
            }
        }
    }

    let mut out = json!({
        "secrets": secrets,
        "total": secrets.len(),
        "secretStoreAvailable": secret_store_available,
        "guidance": "Secret values are never returned to agents. Use handoff.create to request a secret from the person when needed.",
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

// ------------------------------------------------------------------ 6. channel.*

fn build_channels(host: &Host) -> Vec<Value> {
    let settings = host.inner.settings.get();

    // 1. bot_alerts
    let alerts_mode = settings.goat_bot_alerts;
    let muted = matches!(alerts_mode, GoatBotAlerts::Off);
    let cards = host.store().cards();
    let unread_threads = cards.iter().filter(|c| c.unread).count();
    let needs_you_threads = cards.iter().filter(|c| c.needs_you.is_some()).count();
    let open_inbox_items = host
        .inner
        .bot
        .inbox_feed()
        .watch()
        .and_then(|rx| rx.borrow().as_ref().ok().map(|list| list.items.len()))
        .unwrap_or(0);
    let latest_alert_seq = *host.inner.bot.state().alerts_seq.borrow();
    let bot_alerts = json!({
        "channelId": "bot_alerts",
        "kind": "bot_alerts",
        "name": "Bot Alerts",
        "configured": true,
        "connected": true,
        "status": if muted { "muted" } else { "active" },
        "details": {
            "mode": alerts_mode,
            "unreadThreads": unread_threads,
            "needsYouThreads": needs_you_threads,
            "openInboxItems": open_inbox_items,
            "latestAlertSeq": latest_alert_seq,
        },
    });

    // 2. mesh
    let pen_links = host.inner.mesh.pen_links_expect();
    let identity_alerts = host.inner.mesh.identity_alerts().list().len();
    let (mesh_configured, mesh_connected, mesh_status, bound_members, connected_members) =
        match pen_links {
            Some(links) => {
                let bound = links.bound_members().len();
                let online = links
                    .fleet_machines()
                    .into_iter()
                    .filter(|m| m.status.state == MachineState::Online)
                    .count();
                let status = if identity_alerts > 0 {
                    "degraded"
                } else if online > 0 {
                    "connected"
                } else {
                    "idle"
                };
                (true, online > 0, status, bound, online)
            }
            None => {
                let status = if identity_alerts > 0 {
                    "degraded"
                } else {
                    "unconfigured"
                };
                (false, false, status, 0, 0)
            }
        };
    let mesh = json!({
        "channelId": "mesh",
        "kind": "mesh",
        "name": "Pen Mesh",
        "configured": mesh_configured,
        "connected": mesh_connected,
        "status": mesh_status,
        "details": {
            "boundMembers": bound_members,
            "connectedMembers": connected_members,
            "openIdentityAlerts": identity_alerts,
        },
    });

    // 3. phone (strictly counts/safe metadata — never noise_pub, invite codes, or PSKs)
    let (
        phone_configured,
        phone_connected,
        phone_status,
        paired_count,
        connected_phones,
        pending_pairings,
    ) = match host.inner.mesh.phones().get() {
        Some(phones) => {
            let rows = phones.rows();
            let paired = rows.len();
            let connected = rows.iter().filter(|r| r.connected).count();
            let pending = phones.waiting().len();
            let configured = paired > 0 || pending > 0;
            let status = if connected > 0 {
                "connected"
            } else if configured {
                "idle"
            } else {
                "unconfigured"
            };
            (
                configured,
                connected > 0,
                status,
                paired,
                connected,
                pending,
            )
        }
        None => (false, false, "unconfigured", 0, 0, 0),
    };
    let phone = json!({
        "channelId": "phone",
        "kind": "phone",
        "name": "Paired Phones",
        "configured": phone_configured,
        "connected": phone_connected,
        "status": phone_status,
        "details": {
            "pairedCount": paired_count,
            "connectedCount": connected_phones,
            "pendingPairingCount": pending_pairings,
        },
    });

    // 4. browser_relay (never exposes relay credential)
    let relay_serves = host.inner.screen.screen_relay().serves();
    let relay_attached = host.inner.screen.screen_relay().is_attached();
    let headless_ready = host.inner.screen.tab_port().helper_ready();
    let browser_relay = json!({
        "channelId": "browser_relay",
        "kind": "browser_relay",
        "name": "Browser Tab Relay",
        "configured": relay_serves || headless_ready,
        "connected": (relay_serves && relay_attached) || headless_ready,
        "status": if relay_serves && relay_attached {
            "connected"
        } else if headless_ready {
            "headless_fallback"
        } else if !relay_serves {
            "disabled"
        } else {
            "idle"
        },
        "details": {
            "serves": relay_serves,
            "attached": relay_attached,
            "headlessFallbackReady": headless_ready,
        },
    });

    // 5. forge
    let forge_serves = host.forge().serves_forge();
    let active_surfaces = host.forge().active_surface_count();
    let forge = json!({
        "channelId": "forge",
        "kind": "forge",
        "name": "Git Forge",
        "configured": true,
        "connected": forge_serves,
        "status": if forge_serves { "active" } else { "idle" },
        "details": {
            "serves": forge_serves,
            "activeSurfaces": active_surfaces,
        },
    });

    vec![bot_alerts, mesh, phone, browser_relay, forge]
}

fn handle_channel_list(host: &Host, args: Value) -> SurfaceResult {
    let args: ChannelListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Some(ref kind) = args.kind
        && !is_valid_channel_kind(kind)
    {
        return invalid_params(
            "kind must be one of 'all', 'bot_alerts', 'mesh', 'phone', 'browser_relay', or 'forge'",
        );
    }

    let channels: Vec<Value> = build_channels(host)
        .into_iter()
        .filter(|ch| match args.kind.as_deref() {
            None | Some("all") => true,
            Some(kind) => ch["kind"].as_str() == Some(kind),
        })
        .collect();

    let mut out = json!({
        "channels": channels,
        "total": channels.len(),
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

fn handle_channel_status(host: &Host, args: Value) -> SurfaceResult {
    let args: ChannelStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let channels = build_channels(host);

    if let Some(raw_id) = args.channel_id {
        let id = raw_id.trim();
        if id.is_empty() {
            return invalid_params("channelId must not be blank");
        }
        let Some(channel) = channels
            .into_iter()
            .find(|ch| ch["channelId"].as_str() == Some(id))
        else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "channel_not_found",
                format!(
                    "Channel '{}' was not found.",
                    crate::secrets::redact::redact_text(id)
                ),
                false,
            );
        };
        let mut out = json!({ "channel": channel });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
    }

    let connected_count = channels
        .iter()
        .filter(|ch| ch["connected"].as_bool() == Some(true))
        .count();
    let degraded_count = channels
        .iter()
        .filter(|ch| ch["status"].as_str() == Some("degraded"))
        .count();

    let mut out = json!({
        "channels": channels,
        "total": channels.len(),
        "connectedCount": connected_count,
        "degradedCount": degraded_count,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn settings_schema_matches_host_settings_and_control_allowlist() {
        // worktreeCleanup, cliProxyEndpoint, lanConnections and directMode use
        // skip_serializing_if = "Option::is_none", so populate them so serde_json::to_value
        // emits every HostSettings field name.
        let settings = goat2_contracts::HostSettings {
            worktree_cleanup: Some(goat2_contracts::WorktreeCleanup::Off),
            cli_proxy_endpoint: Some("http://127.0.0.1:8317".to_owned()),
            lan_connections: Some(false),
            direct_mode: Some(goat2_contracts::DirectMode::Off),
            ..goat2_contracts::HostSettings::default()
        };
        let serialized = serde_json::to_value(&settings).expect("serialize HostSettings");
        let contract_keys: BTreeSet<String> = serialized
            .as_object()
            .expect("HostSettings JSON object")
            .keys()
            .cloned()
            .collect();
        let schema_keys: BTreeSet<String> = SETTINGS_SCHEMA
            .iter()
            .map(|spec| spec.key.to_owned())
            .collect();
        assert_eq!(
            schema_keys, contract_keys,
            "SETTINGS_SCHEMA must match every field of HostSettings"
        );

        for spec in &SETTINGS_SCHEMA {
            let expected_agent = crate::control::settings::is_agent_writable(spec.key);
            assert_eq!(
                spec.writable_by == "agent",
                expected_agent,
                "writableBy mismatch for '{}'",
                spec.key
            );
            assert_eq!(
                spec.readable_by_agent, expected_agent,
                "readableByAgent mismatch for '{}'",
                spec.key
            );
        }
    }

    #[test]
    fn sanitize_http_url_origin_strips_userinfo_path_query_and_fragment() {
        assert_eq!(
            sanitize_http_url_origin(
                "https://user:S3cr3tPassw0rd@mcp.example.com:8443/api/mcp/s/tok_secret_path/mcp?key=q_secret#frag"
            ),
            "https://mcp.example.com:8443"
        );
        assert_eq!(
            sanitize_http_url_origin("https://mcp.example.com/v2/endpoint"),
            "https://mcp.example.com"
        );
        assert_eq!(
            sanitize_http_url_origin("not-a-valid-url"),
            "[REDACTED_URL]"
        );
    }

    #[test]
    fn sanitize_stdio_command_basename_returns_only_executable_name() {
        assert_eq!(sanitize_stdio_command_basename("/usr/bin/env"), "env");
        assert_eq!(
            sanitize_stdio_command_basename("/opt/tools/mcp-postgres"),
            "mcp-postgres"
        );
        assert_eq!(sanitize_stdio_command_basename("   "), "[REDACTED]");
    }
}
