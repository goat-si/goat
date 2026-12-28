//! Extended host control-plane MCP handlers and validation/dispatch routing:
//! - `environment.settings_schema`
//! - `bot.list`, `bot.read`, `bot.create`, `bot.update`
//! - `mcp_server.list`, `mcp_server.status`
//! - `skill.list`, `skill.set_enabled`
//! - `secret.list`
//! - `secret.fetch`
//! - `secret.locate_peer_vault`
//! - `channel.list`, `channel.status`
//! - `control.*` (routed to control_plane.rs)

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

mod bots;
mod channel_status;
mod mcp_servers;
mod peer_vault;
mod skills_secrets;
mod workflow;
use bots::*;
use channel_status::*;
use mcp_servers::*;
use skills_secrets::*;
#[cfg(test)]
pub(crate) use skills_secrets::{fit_secret_fetch_reply, handle_secret_fetch_when, run_ended};
use workflow::*;

// ------------------------------------------------------------------ Public Router Entrypoints

// `handles` lives in goat2-host-ports (the router and core both route by it).
pub use goat2_host_ports::mcp::control_extended::*;
pub use mcp_servers::{
    ExternalMcpApprovalContext, ExternalMcpDispatchVerdict, evaluate_external_mcp_tool_approval,
    overlay_supervisor_status,
};
// The router half (`validate`, `prevalidate`, `dispatch`, `is_write_path`, `write_gate_target`) lives in
// goat2-host-mcp (PART_HOT Wave 2 W2-mcp).
// goat2-host re-exports it beside this half at `goat2_host::mcp::control_extended` (PART_HOT Wave 2 W2-core).

/// Host-dependent pre-authorization validation for extended control-plane write paths.
/// Rejects invalid host state (missing bot, Main Bot face mutation, unknown/disabled provider,
/// invalid built-in skill) BEFORE opening any approval card or reserving an idempotency key.
// discipline-allow: suppression-reason moved unchanged from goat2-host-core mcp/control_extended.rs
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
            let Some(target) = host.roster_bot(&bot_id) else {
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
        "workflow.run" => precheck_workflow_run(host, caller, args).map_err(|e| *e),
        "secret.fetch" => precheck_secret_fetch(host, caller, args),
        _ => Ok(()),
    }
}

/// Real host-backed handlers for the extended control-plane MCP paths.
pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    let caps = crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id);
    if matches!(
        path,
        "secret.list" | "secret.fetch" | "secret.locate_peer_vault"
    ) && !caps.personal_vaults
    {
        return Some(personal_vaults_denied());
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
        "mcp.events" => Some(handle_mcp_events(host, args).await),
        "workflow.run" => Some(handle_workflow_run(host, caller, args).await),
        "skill.list" => Some(handle_skill_list(host, caller, args).await),
        "skill.set_enabled" => Some(handle_skill_set_enabled(host, caller, args).await),
        "secret.list" => Some(handle_secret_list(host, args).await),
        "secret.fetch" => Some(Box::pin(handle_secret_fetch(host, caller, args)).await),
        "secret.locate_peer_vault" => Some(Box::pin(peer_vault::handle_locate(host, args)).await),
        "channel.list" => Some(handle_channel_list(host, args)),
        "channel.status" => Some(handle_channel_status(host, args)),
        _ => super::control_plane::handle_host(host, caller, path, args).await,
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
            public_webhook_base_url: Some("https://hooks.example.com".to_owned()),
            direct_mode: Some(goat2_contracts::DirectMode::Off),
            automatic_update_window: goat2_contracts::AutomaticUpdateWindow::new(240, 300),
            // Left out of the JSON while rust (its default).
            memory_dream_authorized_providers: vec!["codex".to_owned()],
            // Left out of the JSON while true (its default).
            enable_computer_screen_capture: false,
            // Left out of the JSON while false (their default).
            keep_awake_display: true,
            vault_fence_enabled: true,
            enforce_workspace_transfer_in_full_access: true,
            artifact_storage_limit_gib: 20,
            project_server_idle_minutes: 45,
            project_server_max_per_project: 2,
            project_server_max_global: 5,
            project_server_memory_cap_mib: 1024,
            // Left out of the JSON while off and empty (their defaults).
            hub_standby_replication: true,
            hub_standby_machines: vec!["m2".to_owned()],
            driver_default_accounts: [("codex".to_owned(), "codex_work".to_owned())].into(),
            provider_account_order: [("codex".to_owned(), vec!["codex_work".to_owned()])].into(),
            paused_accounts: [("codex".to_owned(), vec!["codex_old".to_owned()])].into(),
            // Left out of the JSON while true (its default).
            automatic_account_switching: false,
            exclude_api_keys_from_auto_switch: false,
            codex_allow_extra_credits: true,
            running_session_switch_policy: Some(goat2_contracts::RunningSessionSwitchPolicy::Keep),
            claude_oauth_usage_checks: true,
            allowed_model_providers: vec!["codex".to_owned()],
            model_favorites: vec![goat2_contracts::ModelFavorite {
                provider: "codex".to_owned(),
                model: "gpt-6-luna".to_owned(),
            }],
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

    #[test]
    fn dispatch_approval_ignores_persisted_write_grant_and_enforces_safety_ceiling() {
        use goat2_host_mcp::tool_approval_policy::{
            ERR_SAFETY_CLASSIFIER_BLOCKED, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED, McpApprovalPolicy,
            McpGrantFingerprints, McpToolAnnotations, McpToolApprovalStore, PreToolUseHookDecision,
            SafetyClassifierVerdict,
        };

        let dir = tempfile::tempdir().unwrap();
        let store = McpToolApprovalStore::new();
        let write_ann = McpToolAnnotations {
            read_only_hint: Some(false),
            destructive_hint: Some(true),
            ..Default::default()
        };
        let ro_ann = McpToolAnnotations {
            read_only_hint: Some(true),
            destructive_hint: Some(false),
            ..Default::default()
        };

        let fps = McpGrantFingerprints {
            server_config: "cfg-prod-db-v1",
            tool_schema: "schema-v1",
        };

        // Persisted write grant created under a relaxed policy MUST be ignored under strict policy.
        store
            .grant_always_allow(
                McpApprovalPolicy {
                    mcp_write_tools_always_allow: true,
                },
                dir.path(),
                "prod-db",
                "delete_rows",
                &write_ann,
                fps.clone(),
            )
            .unwrap();

        assert_eq!(
            evaluate_external_mcp_tool_approval(
                &store,
                &ExternalMcpApprovalContext {
                    policy: McpApprovalPolicy::strict(),
                    workspace_root: dir.path(),
                    server_id: "prod-db",
                    tool_name: "delete_rows",
                    live_annotations: &write_ann,
                    fingerprints: fps.clone(),
                    safety_verdict: &SafetyClassifierVerdict::Allow,
                    pre_tool_use_hook: Some(PreToolUseHookDecision::Allow),
                },
            ),
            ExternalMcpDispatchVerdict::RequireExplicitApproval {
                ignored_grant_reason: Some(ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED),
            }
        );

        // Read-only grant succeeds unless safety classifier blocks (which PreToolUse::Allow cannot override).
        store
            .grant_always_allow(
                McpApprovalPolicy::strict(),
                dir.path(),
                "prod-db",
                "list_tables",
                &ro_ann,
                fps.clone(),
            )
            .unwrap();
        assert_eq!(
            evaluate_external_mcp_tool_approval(
                &store,
                &ExternalMcpApprovalContext {
                    policy: McpApprovalPolicy::strict(),
                    workspace_root: dir.path(),
                    server_id: "prod-db",
                    tool_name: "list_tables",
                    live_annotations: &ro_ann,
                    fingerprints: fps.clone(),
                    safety_verdict: &SafetyClassifierVerdict::Allow,
                    pre_tool_use_hook: Some(PreToolUseHookDecision::Allow),
                },
            ),
            ExternalMcpDispatchVerdict::AutoApproved
        );
        assert_eq!(
            evaluate_external_mcp_tool_approval(
                &store,
                &ExternalMcpApprovalContext {
                    policy: McpApprovalPolicy::strict(),
                    workspace_root: dir.path(),
                    server_id: "prod-db",
                    tool_name: "list_tables",
                    live_annotations: &ro_ann,
                    fingerprints: fps,
                    safety_verdict: &SafetyClassifierVerdict::Block {
                        category: "secret_path_access".into(),
                        reason: "Blocked secret path".into(),
                    },
                    pre_tool_use_hook: Some(PreToolUseHookDecision::Allow),
                },
            ),
            ExternalMcpDispatchVerdict::Blocked {
                code: ERR_SAFETY_CLASSIFIER_BLOCKED,
                category: "secret_path_access".into(),
                reason: "Blocked secret path".into(),
            }
        );
    }

    #[test]
    fn overlay_supervisor_status_surfaces_quarantine_and_recovers_after_manual_restart() {
        use goat2_host_mcp::process_supervisor::{McpProcessSupervisor, SupervisorState};
        use std::time::{Duration, Instant};

        let sup = McpProcessSupervisor::with_default_config();
        let t0 = Instant::now();
        for i in 0..5 {
            let now = t0 + Duration::from_secs(i * 30);
            let permit = sup.admit_start_at("flaky-stdio", now).unwrap();
            sup.record_crash_at(
                "flaky-stdio",
                Some(permit.generation),
                "exit 137",
                now + Duration::from_secs(1),
            );
        }
        let snap = sup
            .status_at("flaky-stdio", t0 + Duration::from_secs(200))
            .unwrap();
        assert_eq!(snap.state, SupervisorState::Quarantined);

        let mut entry = json!({ "name": "flaky-stdio", "status": "ready" });
        overlay_supervisor_status(&mut entry, &snap);
        assert_eq!(entry["status"], "quarantined");
        assert_eq!(entry["supervisor"]["state"], "quarantined");
        assert!(
            entry["supervisor"]["diagnostic"]
                .as_str()
                .unwrap_or_default()
                .contains("quarantined")
        );

        // Explicit manual restart clears quarantine back to ready
        let reset = sup
            .manual_restart_at("flaky-stdio", t0 + Duration::from_secs(201))
            .unwrap();
        assert!(sup.mark_initialized_at(
            "flaky-stdio",
            reset.generation,
            Some(77),
            t0 + Duration::from_secs(202)
        ));
        let healthy = sup
            .status_at("flaky-stdio", t0 + Duration::from_secs(203))
            .unwrap();
        let mut entry_after = json!({ "name": "flaky-stdio", "status": "ready" });
        overlay_supervisor_status(&mut entry_after, &healthy);
        assert_eq!(entry_after["status"], "ready");
        assert_eq!(entry_after["supervisor"]["state"], "running");
    }
}
