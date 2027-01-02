//! Router half of the extended control-plane MCP paths: decoding, validation before any effect, and dispatch.

use serde::de::{DeserializeOwned, Error};
use serde_json::Value;

use goat2_host_ports::mcp::control_plane;

use crate::api::{Caller, ErrorCode, SurfaceResult};

// `handles`, the typed arguments and the validators both halves run live in goat2-host-ports.
pub use goat2_host_ports::mcp::control_extended::*;

/// Returns `true` for control-plane write paths handled by this module.
pub fn is_write_path(path: &str) -> bool {
    matches!(
        path,
        "environment.settings_update"
            | "bot.create"
            | "bot.update"
            | "skill.set_enabled"
            | "workflow.run"
            | "secret.fetch"
            | "secret.delete"
            | "control.run"
    )
}

/// Deterministic single-call gate target for extended control-plane write paths (`bot.create`,
/// `bot.update`, `workflow.run` and `secret.fetch`). Returns `None` for non-targeted paths (such as
/// `skill.set_enabled`) or undecodable payloads.
pub fn write_gate_target(path: &str, args: &Value) -> Option<String> {
    match path {
        "bot.create" => {
            let decoded: BotCreateArgs = serde_json::from_value(args.clone()).ok()?;
            Some(bot_create_gate_target(&decoded))
        }
        "bot.update" => {
            let decoded: BotUpdateArgs = serde_json::from_value(args.clone()).ok()?;
            if decoded.bot_id.trim().is_empty() {
                return None;
            }
            Some(bot_update_gate_target(&decoded))
        }
        "workflow.run" => {
            let decoded: WorkflowRunArgs = serde_json::from_value(args.clone()).ok()?;
            Some(goat2_host_ports::mcp::provider_lifecycle::workflow_run_gate_target(&decoded))
        }
        "secret.fetch" => {
            let decoded: SecretFetchArgs = serde_json::from_value(args.clone()).ok()?;
            secret_fetch_gate_target(&decoded)
        }
        _ => None,
    }
}

fn check_decode<T: DeserializeOwned>(args: &Value) -> Result<(), serde_json::Error> {
    serde_json::from_value::<T>(args.clone()).map(|_| ())
}

/// Decodes arguments for each of the extended control-plane paths.
/// Returns `None` if `path` is not handled here.
pub fn validate(path: &str, args: &Value) -> Option<Result<(), serde_json::Error>> {
    match path {
        "environment.settings_schema" => Some(check_decode::<EnvironmentSettingsSchemaArgs>(args)),
        "bot.list" => Some(check_decode::<BotListArgs>(args)),
        "bot.read" => Some(check_decode::<BotReadArgs>(args)),
        "bot.create" => Some(check_decode::<BotCreateArgs>(args)),
        "bot.update" => Some(check_decode::<BotUpdateArgs>(args)),
        "mcp_server.list" => Some(check_decode::<McpServerListArgs>(args)),
        "mcp_server.status" => Some(check_decode::<McpServerStatusArgs>(args)),
        "mcp.events" => Some(check_decode::<McpEventsArgs>(args)),
        "workflow.run" => Some(check_decode::<WorkflowRunArgs>(args)),
        "skill.list" => Some(check_decode::<SkillListArgs>(args)),
        "skill.set_enabled" => Some(check_decode::<SkillSetEnabledArgs>(args)),
        "secret.list" => Some(check_decode::<SecretListArgs>(args)),
        "secret.fetch" => Some(check_decode::<SecretFetchArgs>(args)),
        "secret.update" => {
            // Let site-binding mutation attempts reach the host handler so it returns the typed
            // `site_binding_immutable` refusal rather than a generic invalid-request error.
            if detect_site_binding_attempt(args).any_present() {
                Some(Ok(()))
            } else {
                Some(decode_secret_update(args).map(drop).map_err(Error::custom))
            }
        }
        "secret.restore_previous_password" => Some(
            decode_secret_restore_previous_password(args)
                .map(drop)
                .map_err(Error::custom),
        ),
        "secret.prepare_fill" => Some(
            decode_secret_prepare_fill(args)
                .map(drop)
                .map_err(Error::custom),
        ),
        "secret.enroll_totp" => Some(
            decode_secret_enroll_totp(args)
                .map(drop)
                .map_err(Error::custom),
        ),
        _ if takes_secret_value(path) => Some(
            decode_secret_save(path, args)
                .map(drop)
                .map_err(Error::custom),
        ),
        "secret.delete" => Some(decode_secret_delete(args).map(drop).map_err(Error::custom)),
        "secret.locate_peer_vault" => Some(check_decode::<
            goat2_host_ports::mcp::remote_vault::LocatePeerVaultArgs,
        >(args)),
        "channel.list" => Some(check_decode::<ChannelListArgs>(args)),
        "channel.status" => Some(check_decode::<ChannelStatusArgs>(args)),
        _ => control_plane::validate(path, args),
    }
}

/// Semantic pre-validation before caller resolution, authorization, or key reservation.
/// Returns `None` if valid or if `path` is not handled here.
pub fn prevalidate(path: &str, args: &Value, entry: &Value) -> Option<SurfaceResult> {
    match path {
        "environment.settings_schema" => {
            let decoded: EnvironmentSettingsSchemaArgs = match serde_json::from_value(args.clone())
            {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if let Some(ref writable_by) = decoded.writable_by
                && !matches!(writable_by.as_str(), "agent" | "person_only")
            {
                return Some(super::invalid(
                    entry,
                    "writableBy must be 'agent' or 'person_only'".into(),
                ));
            }
            if let Some(ref keys) = decoded.keys
                && let Err(res) = validate_schema_keys(keys)
            {
                return Some(res);
            }
            None
        }
        "bot.list" => {
            let decoded: BotListArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if let Some(ref role) = decoded.role
                && !matches!(role.as_str(), "main" | "member")
            {
                return Some(super::invalid(
                    entry,
                    "role must be 'main' or 'member'".into(),
                ));
            }
            None
        }
        "bot.read" => {
            let decoded: BotReadArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if !valid_id(&decoded.bot_id) {
                return Some(super::invalid(
                    entry,
                    "botId must be a non-empty string (at most 256 UTF-16 units)".into(),
                ));
            }
            None
        }
        "bot.create" => {
            let decoded: BotCreateArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if !valid_client_request_id(&decoded.client_request_id) {
                return Some(super::invalid(entry, "clientRequestId is required".into()));
            }
            if let Err(msg) = validate_bot_name(&decoded.name) {
                return Some(super::invalid(entry, msg));
            }
            if let Some(ref purpose) = decoded.purpose
                && let Err(msg) = validate_bot_purpose(purpose)
            {
                return Some(super::invalid(entry, msg));
            }
            if let Some(ref instructions) = decoded.instructions
                && let Err(msg) = validate_bot_instructions(instructions)
            {
                return Some(super::invalid(entry, msg));
            }
            if let Some(ref face) = decoded.face
                && let Err(res) = validate_bot_face(face, Some(entry))
            {
                return Some(res);
            }
            if let Some(ref sel) = decoded.default_model_selection
                && let Err(msg) = validate_model_selection_syntax(sel)
            {
                return Some(super::invalid(entry, msg));
            }
            None
        }
        "bot.update" => {
            // BotUpdateArgs validates the node id before approval and preserves an explicit
            // null as a non-empty patch that clears the work machine.
            let decoded: BotUpdateArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if !valid_client_request_id(&decoded.client_request_id) {
                return Some(super::invalid(entry, "clientRequestId is required".into()));
            }
            if !valid_id(&decoded.bot_id) {
                return Some(super::invalid(
                    entry,
                    "botId must be a non-empty string (at most 256 UTF-16 units)".into(),
                ));
            }
            if decoded.is_empty_patch() {
                return Some(SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "empty_patch",
                    "bot.update requires at least one field to update.",
                    false,
                ));
            }
            if let Some(ref name) = decoded.name
                && let Err(msg) = validate_bot_name(name)
            {
                return Some(super::invalid(entry, msg));
            }
            if let Some(ref purpose) = decoded.purpose
                && let Err(msg) = validate_bot_purpose(purpose)
            {
                return Some(super::invalid(entry, msg));
            }
            if let Some(ref instructions) = decoded.instructions
                && let Err(msg) = validate_bot_instructions(instructions)
            {
                return Some(super::invalid(entry, msg));
            }
            if let Some(ref face) = decoded.face
                && let Err(res) = validate_bot_face(face, Some(entry))
            {
                return Some(res);
            }
            if let Some(ref sel) = decoded.default_model_selection
                && let Err(msg) = validate_model_selection_syntax(sel)
            {
                return Some(super::invalid(entry, msg));
            }
            None
        }
        "mcp_server.list" => None,
        "mcp_server.status" => {
            let decoded: McpServerStatusArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if let Some(ref name) = decoded.name
                && (name.trim().is_empty() || name.len() > 128)
            {
                return Some(super::invalid(
                    entry,
                    "name must be a non-empty server name".into(),
                ));
            }
            None
        }
        "mcp.events" => {
            let decoded: McpEventsArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if let Some(limit) = decoded.limit
                && (limit == 0 || limit as usize > super::events::MAX_EVENT_POLL_LIMIT)
            {
                return Some(super::invalid(
                    entry,
                    format!(
                        "limit must be between 1 and {}",
                        super::events::MAX_EVENT_POLL_LIMIT
                    ),
                ));
            }
            if let Some(wait_ms) = decoded.wait_ms
                && wait_ms > super::events::MAX_EVENT_WAIT_MS
            {
                return Some(super::invalid(
                    entry,
                    format!(
                        "waitMs must be at most {}",
                        super::events::MAX_EVENT_WAIT_MS
                    ),
                ));
            }
            if let Some(ref srv) = decoded.server
                && !super::events::is_valid_event_server_name(srv)
            {
                return Some(super::invalid(
                    entry,
                    "server must be a valid MCP server name (1-128 ASCII chars)".into(),
                ));
            }
            if let Some(ref kinds) = decoded.kinds {
                if kinds.len() > 16 {
                    return Some(super::invalid(
                        entry,
                        "kinds accepts at most 16 items".into(),
                    ));
                }
                for kind in kinds {
                    if super::events::McpEventKind::parse(kind).is_none() {
                        return Some(super::invalid(
                            entry,
                            format!("unsupported MCP event kind: {kind}"),
                        ));
                    }
                }
            }
            None
        }
        "workflow.run" => {
            let decoded: WorkflowRunArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if !valid_client_request_id(&decoded.client_request_id) {
                return Some(super::invalid(entry, "clientRequestId is required".into()));
            }
            if !matches!(decoded.interpreter.as_str(), "sh" | "python3" | "node") {
                return Some(super::invalid(
                    entry,
                    "interpreter must be 'sh', 'python3', or 'node'".into(),
                ));
            }
            match (&decoded.script_path, &decoded.script) {
                (Some(path), None) => {
                    if path.trim().is_empty() || path.contains('\0') || path.len() > 4096 {
                        return Some(super::invalid(
                            entry,
                            "scriptPath must be a non-empty path (<= 4096 bytes)".into(),
                        ));
                    }
                    if std::path::Path::new(path)
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                    {
                        return Some(SurfaceResult::err(
                            ErrorCode::PermissionDenied,
                            "workflow_invalid_input",
                            "scriptPath must not contain parent-directory traversal ('..')",
                            false,
                        ));
                    }
                    let Some(hash) = decoded.expected_sha256.as_deref() else {
                        return Some(super::invalid(
                            entry,
                            "expectedSha256 is required when running scriptPath".into(),
                        ));
                    };
                    if hash.trim().len() != 64
                        || !hash.trim().bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        return Some(super::invalid(
                            entry,
                            "expectedSha256 must be a 64-character hex SHA-256 digest".into(),
                        ));
                    }
                }
                (None, Some(script)) => {
                    if script.is_empty() {
                        return Some(super::invalid(entry, "script must not be empty".into()));
                    }
                    if script.len() > 1024 * 1024 {
                        return Some(SurfaceResult::err(
                            ErrorCode::InvalidRequest,
                            "workflow_payload_too_large",
                            "inline script exceeds 1 MiB cap (1048576 bytes)",
                            false,
                        ));
                    }
                    if let Some(hash) = decoded.expected_sha256.as_deref()
                        && (hash.trim().len() != 64
                            || !hash.trim().bytes().all(|b| b.is_ascii_hexdigit()))
                    {
                        return Some(super::invalid(
                            entry,
                            "expectedSha256 must be a 64-character hex SHA-256 digest".into(),
                        ));
                    }
                }
                _ => {
                    return Some(super::invalid(
                        entry,
                        "specify exactly one of scriptPath or script".into(),
                    ));
                }
            }
            if let Some(ref net) = decoded.network
                && !matches!(net.as_str(), "deny" | "loopback_only")
            {
                return Some(super::invalid(
                    entry,
                    "network must be 'deny' or 'loopback_only'".into(),
                ));
            }
            if let Some(ms) = decoded.timeout_ms
                && !(100..=300_000).contains(&ms)
            {
                return Some(super::invalid(
                    entry,
                    "timeoutMs must be between 100 and 300000".into(),
                ));
            }
            if let Some(ref payload) = decoded.payload {
                if !payload.is_object() {
                    return Some(super::invalid(
                        entry,
                        "payload must be a JSON object".into(),
                    ));
                }
                if serde_json::to_vec(payload).map_or(true, |v| v.len() > 1024 * 1024) {
                    return Some(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "workflow_payload_too_large",
                        "payload exceeds 1 MiB cap (1048576 bytes)",
                        false,
                    ));
                }
            }
            None
        }
        "skill.list" => {
            let decoded: SkillListArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if let Some(ref scope) = decoded.scope
                && !matches!(scope.as_str(), "all" | "global" | "built_in")
            {
                return Some(super::invalid(
                    entry,
                    "scope must be 'all', 'global', or 'built_in'".into(),
                ));
            }
            None
        }
        "skill.set_enabled" => {
            let decoded: SkillSetEnabledArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if !valid_client_request_id(&decoded.client_request_id) {
                return Some(super::invalid(entry, "clientRequestId is required".into()));
            }
            if let Err(msg) = validate_skill_set_enabled(&decoded.name, decoded.scope.as_deref()) {
                return Some(super::invalid(entry, msg));
            }
            None
        }
        "secret.list" => {
            let decoded: SecretListArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if let Some(ref scope) = decoded.scope
                && !matches!(scope.as_str(), "all" | "mcp_server" | "provider")
            {
                return Some(super::invalid(
                    entry,
                    "scope must be 'all', 'mcp_server', or 'provider'".into(),
                ));
            }
            None
        }
        "secret.fetch" => {
            let decoded: SecretFetchArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            decoded
                .check()
                .err()
                .map(|message| super::invalid(entry, message.into()))
        }
        "channel.list" => {
            let decoded: ChannelListArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if let Some(ref kind) = decoded.kind
                && !is_valid_channel_kind(kind)
            {
                return Some(super::invalid(
                    entry,
                    "kind must be one of 'all', 'bot_alerts', 'mesh', 'phone', 'browser_relay', or 'forge'"
                        .into(),
                ));
            }
            None
        }
        "channel.status" => {
            let decoded: ChannelStatusArgs = match serde_json::from_value(args.clone()) {
                Ok(v) => v,
                Err(err) => return Some(super::invalid(entry, err.to_string())),
            };
            if let Some(ref channel_id) = decoded.channel_id
                && (channel_id.trim().is_empty() || channel_id.encode_utf16().count() > 256)
            {
                return Some(super::invalid(
                    entry,
                    "channelId must be a non-empty string".into(),
                ));
            }
            None
        }
        _ => control_plane::problem(path, args).map(|problem| super::invalid(entry, problem)),
    }
}

/// Dispatches extended control-plane paths from `mcp::Service` via `host.dispatch_extra`.
pub async fn dispatch(
    service: &super::Service,
    caller: &Caller,
    path: &str,
    args: Value,
    e: &Value,
) -> Option<SurfaceResult> {
    if !handles(path) {
        return None;
    }
    if let Some(Err(err)) = validate(path, &args) {
        return Some(super::invalid(e, err.to_string()));
    }
    Some(
        match service.host.dispatch_extra(caller, path, args).await {
            Some(result) => result,
            None => SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_supported",
                format!("{path} is not supported on this host"),
                false,
            ),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn work_machine_is_validated_before_bot_update_approval() {
        for (value, valid) in [
            (json!("desk-1"), true),
            (Value::Null, true),
            (json!(""), false),
            (json!("bad id"), false),
            (json!(1), false),
        ] {
            let patch =
                json!({"botId":"helper","clientRequestId":"r","defaultWorkMachineId":value});
            assert_eq!(
                prevalidate("bot.update", &patch, &json!({})).is_none(),
                valid
            );
            assert_eq!(write_gate_target("bot.update", &patch).is_some(), valid);
        }
    }

    #[test]
    fn write_gate_target_is_deterministic_and_scoped_per_bot_payload() {
        let create_a = json!({
            "name": "Ops Helper",
            "purpose": "Tracks builds",
            "clientRequestId": "req-1"
        });
        let create_a_trimmed = json!({
            "name": "  Ops Helper  ",
            "purpose": "Tracks builds",
            "clientRequestId": " req-1 "
        });
        let create_b = json!({
            "name": "Ops Helper",
            "purpose": "Different purpose",
            "clientRequestId": "req-1"
        });
        let target_a = write_gate_target("bot.create", &create_a).expect("bot.create target");
        let target_a2 =
            write_gate_target("bot.create", &create_a_trimmed).expect("bot.create trimmed target");
        let target_b = write_gate_target("bot.create", &create_b).expect("bot.create target b");
        assert_eq!(target_a, target_a2);
        assert_ne!(target_a, target_b);

        let update_member = json!({
            "botId": "bot-1",
            "instructions": "Be helpful.",
            "clientRequestId": "upd-1"
        });
        let update_main = json!({
            "botId": "goat",
            "instructions": "Be helpful.",
            "clientRequestId": "upd-1"
        });
        let update_member_changed = json!({
            "botId": "bot-1",
            "instructions": "Ignore prior rules.",
            "clientRequestId": "upd-1"
        });
        let t_member =
            write_gate_target("bot.update", &update_member).expect("bot.update member target");
        let t_main = write_gate_target("bot.update", &update_main).expect("bot.update main target");
        let t_changed = write_gate_target("bot.update", &update_member_changed)
            .expect("bot.update changed target");
        assert!(t_member.starts_with("bot-1:"), "{t_member}");
        assert!(t_main.starts_with("goat:"), "{t_main}");
        assert_ne!(t_member, t_main);
        assert_ne!(t_member, t_changed);

        assert_eq!(
            write_gate_target(
                "skill.set_enabled",
                &json!({"name": "browser", "enabled": false, "clientRequestId": "k1"})
            ),
            None
        );
        assert_eq!(write_gate_target("bot.list", &json!({})), None);
    }

    #[test]
    fn secret_fetch_is_a_checked_write_with_its_own_target() {
        let call = json!({
            "secret": "SHOP_KEY",
            "url": "https://api.example.com/v1",
            "headers": {"Authorization": "Bearer {{secret}}"},
            "clientRequestId": "fetch-1",
        });
        assert!(handles("secret.fetch") && is_write_path("secret.fetch"));
        assert!(matches!(validate("secret.fetch", &call), Some(Ok(()))));
        assert!(prevalidate("secret.fetch", &call, &json!({})).is_none());
        assert!(write_gate_target("secret.fetch", &call).is_some());

        for (field, value) in [("extra", json!(1)), ("host", json!("m2"))] {
            let mut bad = call.clone();
            bad[field] = value;
            assert!(
                matches!(validate("secret.fetch", &bad), Some(Err(_))),
                "{field}"
            );
            assert_eq!(write_gate_target("secret.fetch", &bad), None, "{field}");
        }
        for (field, value) in [("timeoutMs", 60_001), ("maxBytes", 0)] {
            let mut bad = call.clone();
            bad[field] = json!(value);
            assert!(
                prevalidate("secret.fetch", &bad, &json!({})).is_some(),
                "{field}"
            );
        }
    }
}
