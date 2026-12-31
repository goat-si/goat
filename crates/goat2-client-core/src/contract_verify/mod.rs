//! Real-contract verification harness for GOAT 2 mobile test suites (`P0-26`).
//!
//! Validates mobile outbound WebSocket `ClientFrame` requests, Pen HTTP routes, and `PenHttpMedia`
//! FFI requests against the real Rust host enforcement layers (`phone_policy.rs`,
//! `phone_policy_routines.rs`, `ws/phone.rs`, `pen_http_media_ffi/requests.rs`, `rpc/host_ws.rs`,
//! and ID-space separation).

use crate::indexes::js_trim;
use crate::routing::{is_valid_host_environment_id, is_valid_pen_node_id, parse_remote_thread_id};

mod http;
mod tables;
#[cfg(test)]
mod tests;

pub use http::{validate_pen_http_request, validate_phone_http_route};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tables::{
    FILESYSTEM_READ_METHODS, LOCAL_ONLY_WITH_MACHINE_METHODS, MEMORY_READ_METHODS,
    MEMORY_WRITE_METHODS, ORCHESTRATION_OPERATE_METHODS, ORCHESTRATION_READ_METHODS,
    SOURCE_CONTROL_WRITE_METHODS, STRICTLY_LOCAL_UI_ONLY_METHODS, TERMINAL_OPERATE_METHODS,
};

pub const MAX_PEN_HTTP_REQUEST_JSON_BYTES: usize = 256 * 1024;
pub const MAX_PEN_HTTP_TIMEOUT_MS: u64 = 120_000;
pub const MAX_PEN_REQUEST_ID_LEN: usize = 128;
pub const MAX_PEN_RELAYS: usize = 32;
pub const MAX_PEN_DIRECT_ENDPOINTS: usize = 64;
pub const RESERVED_ENVELOPE_KEYS: &[&str] = &["type", "reqId", "clientRequestId", "subId"];

pub const PHONE_SAFE_SETTINGS_KEYS: &[&str] = &[
    "goatBotAlerts",
    "notifications",
    "proactiveBot",
    "defaultExecutionMachine",
    "promptSuggestions",
    "setModelFavorites",
    "memoryEnabled",
    "memoryEpisodicRetention",
    "memoryDreamEnabled",
    "memoryDreamRequireL1Approval",
    "memoryDreamAuthorizedProviders",
];

/// Structured result of a contract validation check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContractValidationResult {
    pub valid: bool,
    pub error_code: Option<String>,
    pub reason: Option<String>,
    pub required_scopes: Vec<String>,
}

impl ContractValidationResult {
    pub fn ok(scopes: &[&str]) -> Self {
        Self {
            valid: true,
            error_code: None,
            reason: None,
            required_scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    pub fn fail(code: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            valid: false,
            error_code: Some(code.into()),
            reason: Some(reason.into()),
            required_scopes: Vec::new(),
        }
    }
}

pub(super) fn ok(scopes: &[&str]) -> ContractValidationResult {
    ContractValidationResult::ok(scopes)
}

pub(super) fn fail(code: &str, reason: impl Into<String>) -> ContractValidationResult {
    ContractValidationResult::fail(code, reason)
}

pub(super) fn opt_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn nested_op<'a>(obj: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    let sub = obj.get(field).and_then(Value::as_object)?;
    sub.get("action")
        .or_else(|| sub.get("op"))
        .or_else(|| sub.get("type"))
        .and_then(Value::as_str)
}

fn is_local_ui_only_routine_prompt(prompt: &str) -> bool {
    let trimmed = prompt.trim();
    trimmed.starts_with("goat-team-routine/v1\n")
        || trimmed.starts_with("team-routine:")
        || trimmed == "[team routine definition available on desktop]"
}

pub(super) fn non_null(obj: &Map<String, Value>, key: &str) -> bool {
    obj.get(key).is_some_and(|v| !v.is_null())
}

fn is_absolute_path(path: &str) -> bool {
    if path.starts_with('/') {
        return true;
    }
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

fn is_valid_commit_oid(raw: &str) -> bool {
    raw.len() == 40 && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_decimal_counter(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 20
        && raw.as_bytes()[0] != b'0'
        && raw.bytes().all(|b| b.is_ascii_digit())
}

/// Matches `crates/goat2-pen-proto/src/pen/identity.rs::valid_service_name`:
/// 1..=32 chars of `[a-z0-9-]`, starting with `[a-z]`, never `"pen"`.
pub(super) fn is_valid_pen_service(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 32
        && raw != "pen"
        && raw.bytes().enumerate().all(|(i, b)| {
            if i == 0 {
                b.is_ascii_lowercase()
            } else {
                b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
            }
        })
}

/// Matches `crates/goat2-mobile-transport/src/svc/owner_gen.rs::valid_owner_name`:
/// 1..=128 bytes of printable ASCII without spaces (`0x21..=0x7e`).
pub(super) fn is_valid_owner_name(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 128 && raw.bytes().all(|b| b > b' ' && b < 0x7f)
}

pub(super) fn is_single_non_empty_line(s: &str) -> bool {
    !js_trim(s).is_empty() && !s.contains(['\n', '\r', '\0'])
}

fn validate_common_fields(
    method: &str,
    obj: &Map<String, Value>,
) -> Option<ContractValidationResult> {
    for key in RESERVED_ENVELOPE_KEYS {
        if obj.contains_key(*key) {
            return Some(fail(
                "reserved_envelope_key",
                format!("params must not override '{key}'"),
            ));
        }
    }
    if let Some(tid) = opt_str(obj, "threadId")
        && parse_remote_thread_id(tid).is_some()
    {
        return Some(fail(
            "unparsed_remote_thread_id",
            "wire threadId must not carry 'goat2-remote:'",
        ));
    }
    if let Some(machine_val) = obj.get("machine").filter(|v| !v.is_null()) {
        let Some(m_obj) = machine_val.as_object() else {
            return Some(fail(
                "invalid_machine_ref",
                "machine must be { nodeId, name }",
            ));
        };
        let Some(node_id) = opt_str(m_obj, "nodeId") else {
            return Some(fail(
                "invalid_machine_ref",
                "machine.nodeId must be a string",
            ));
        };
        if is_valid_pen_node_id(node_id) {
            return Some(fail(
                "conflated_pen_node_id",
                "machine.nodeId must be host environmentId, never Pen nodeId",
            ));
        }
        if !is_valid_host_environment_id(node_id) {
            return Some(fail(
                "invalid_machine_ref",
                "machine.nodeId is not a valid host environmentId",
            ));
        }
    }
    if let Some(owner_val) = obj.get("expectedPoolOwner").filter(|v| !v.is_null()) {
        let Some(o) = owner_val.as_object() else {
            return Some(fail(
                "invalid_expected_pool_owner",
                "expectedPoolOwner must be an object",
            ));
        };
        for k in ["nodeId", "clusterId"] {
            let Some(val) = opt_str(o, k) else {
                return Some(fail(
                    "invalid_expected_pool_owner",
                    format!("expectedPoolOwner.{k} must be a string"),
                ));
            };
            if is_valid_pen_node_id(val) {
                return Some(fail(
                    "conflated_pen_node_id",
                    format!("expectedPoolOwner.{k} must not be Pen nodeId"),
                ));
            }
            if !is_valid_host_environment_id(val) {
                return Some(fail(
                    "invalid_expected_pool_owner",
                    format!("expectedPoolOwner.{k} is invalid"),
                ));
            }
        }
        for k in ["generation", "rosterRevision"] {
            if !opt_str(o, k).is_some_and(is_valid_decimal_counter) {
                return Some(fail(
                    "invalid_expected_pool_owner",
                    format!("expectedPoolOwner.{k} must be decimal string >= 1"),
                ));
            }
        }
    }
    if let Some(cwd) = opt_str(obj, "cwd")
        && !is_absolute_path(cwd)
    {
        return Some(fail(
            "relative_cwd_rejected",
            format!("{method}.cwd must be an absolute path"),
        ));
    }
    for k in ["pullRequest", "pr", "ref"] {
        if let Some(pr) = obj.get(k).and_then(Value::as_object)
            && pr.get("number").and_then(Value::as_u64) == Some(0)
        {
            return Some(fail(
                "invalid_pr_number",
                "pull request number must be >= 1",
            ));
        }
    }
    None
}

fn validate_update_settings(obj: &Map<String, Value>) -> ContractValidationResult {
    if obj.contains_key("machine") && non_null(obj, "machine") {
        return fail(
            "local_ui_only",
            "update_settings with machine is LocalUiOnly",
        );
    }
    let mut has_patch = false;
    for (key, val) in obj {
        // NEVER skip `val.is_null()` for disallowed keys: `Option<Option<...>>` fields such as
        // `worktreeCleanup: null` deserialize as `Some(None)` and are strictly `LocalUiOnly`!
        if !PHONE_SAFE_SETTINGS_KEYS.contains(&key.as_str()) {
            return fail(
                "local_ui_only",
                format!("update_settings field '{key}' is not phone-allowed"),
            );
        }
        if key == "defaultExecutionMachine"
            && let Some(id) = val.as_str().filter(|s| !s.is_empty())
            && is_valid_pen_node_id(id)
        {
            return fail(
                "conflated_pen_node_id",
                "defaultExecutionMachine must not be Pen nodeId",
            );
        }
        if !val.is_null() || key == "defaultExecutionMachine" {
            has_patch = true;
        }
    }
    if has_patch {
        ok(&["settings:write"])
    } else {
        fail(
            "local_ui_only",
            "update_settings requires a phone-safe field",
        )
    }
}

fn validate_update_bot(obj: &Map<String, Value>) -> ContractValidationResult {
    let remote = non_null(obj, "machine");
    let has_owner = non_null(obj, "expectedPoolOwner");
    if !remote {
        return if has_owner {
            fail(
                "stray_expected_owner",
                "expectedPoolOwner is only for remote Hub bot model changes",
            )
        } else {
            ok(&["orchestration:operate"])
        };
    }
    if !has_owner || !non_null(obj, "defaultModelSelection") {
        return fail(
            "local_ui_only",
            "remote update_bot requires expectedPoolOwner and defaultModelSelection",
        );
    }
    for key in obj.keys() {
        // NEVER skip `null` values here: `defaultWorkMachineId: null` is `Some(None)` (`LocalUiOnly`).
        if !matches!(
            key.as_str(),
            "botId" | "machine" | "expectedPoolOwner" | "defaultModelSelection"
        ) {
            return fail(
                "local_ui_only",
                format!("remote update_bot cannot modify '{key}'"),
            );
        }
    }
    ok(&[
        "orchestration:read",
        "orchestration:operate",
        "settings:write",
    ])
}

fn validate_scheduled_task_write(
    method: &str,
    obj: &Map<String, Value>,
) -> ContractValidationResult {
    if method == "update_scheduled_task" && obj.contains_key("projectId") {
        return fail(
            "closed_frame_unknown_field",
            "update_scheduled_task has no 'projectId' field",
        );
    }
    // Check `contains_key` (not `non_null`): `gateScript: null`, `gateTimeoutMs: null`, and
    // `boundThreadId: null` deserialize as `Some(None)` and are strictly `LocalUiOnly`.
    if obj.contains_key("gateScript")
        || obj.contains_key("gateTimeoutMs")
        || (method == "update_scheduled_task" && obj.contains_key("boundThreadId"))
        || opt_str(obj, "prompt").is_some_and(is_local_ui_only_routine_prompt)
        || nested_op(obj, "schedule") == Some("webhook")
        || obj
            .get("schedule")
            .and_then(Value::as_object)
            .and_then(|s| opt_str(s, "kind"))
            == Some("webhook")
    {
        return fail(
            "local_ui_only",
            "gateScript, gateTimeoutMs, boundThreadId, team-routine prompts, and webhook schedules are LocalUiOnly",
        );
    }
    if method == "update_scheduled_task"
        && non_null(obj, "enabled")
        && !non_null(obj, "title")
        && !non_null(obj, "prompt")
        && !non_null(obj, "schedule")
        && !non_null(obj, "notificationPolicy")
        && !non_null(obj, "freshSession")
    {
        return ok(&["orchestration:operate"]);
    }
    ok(&["orchestration:operate", "settings:write"])
}

/// Validate an outbound phone WebSocket `ClientFrame` (`method`, `params_json`) against
/// real `goat2-contracts` wire rules and `phone_policy.rs` (`P0-26`).
pub fn validate_phone_client_frame(method: &str, params_json: &str) -> ContractValidationResult {
    let parsed: Value = match serde_json::from_str(params_json) {
        Ok(v) => v,
        Err(e) => {
            return fail(
                "invalid_json",
                format!("params_json is not valid JSON: {e}"),
            );
        }
    };
    let Some(obj) = parsed.as_object() else {
        return fail("invalid_params", "params_json must be a JSON object");
    };
    if let Some(err) = validate_common_fields(method, obj) {
        return err;
    }
    if STRICTLY_LOCAL_UI_ONLY_METHODS.contains(&method) {
        return fail(
            "local_ui_only",
            format!("'{method}' is strictly LocalUiOnly"),
        );
    }
    if LOCAL_ONLY_WITH_MACHINE_METHODS.contains(&method) && non_null(obj, "machine") {
        return fail(
            "local_ui_only",
            format!("'{method}' with machine is LocalUiOnly (1-hop rule)"),
        );
    }

    match method {
        "pong"
        | "client_ping"
        | "unsubscribe"
        | "unsubscribe_board"
        | "set_push"
        | "set_client_presence" => ok(&[]),
        "push_seal_key" => ok(&["orchestration:read"]),
        "list_bots" => {
            if non_null(obj, "machine") {
                ok(&["orchestration:read"])
            } else {
                fail(
                    "local_ui_only",
                    "local list_bots {} is LocalUiOnly on paired phones",
                )
            }
        }
        "update_bot" => validate_update_bot(obj),
        "update_settings" => validate_update_settings(obj),
        "update_scheduled_task" | "create_scheduled_task" => {
            validate_scheduled_task_write(method, obj)
        }
        "delete_scheduled_task" | "rotate_scheduled_task_webhook_token" => {
            ok(&["orchestration:operate", "settings:write"])
        }
        "fleet_update_check" => {
            let local = obj
                .get("hosts")
                .and_then(Value::as_array)
                .is_some_and(|h| h.len() == 1 && h[0].as_str() == Some("local"));
            if local {
                ok(&["orchestration:read"])
            } else {
                fail(
                    "local_ui_only",
                    "fleet_update_check requires hosts: [\"local\"]",
                )
            }
        }
        "update_appearance" => {
            if non_null(obj, "themeAction")
                && !non_null(obj, "themeMode")
                && !non_null(obj, "themeId")
                && !non_null(obj, "customThemes")
            {
                ok(&["settings:write"])
            } else {
                fail(
                    "local_ui_only",
                    "update_appearance allows only themeAction on phones",
                )
            }
        }
        "pool_primary_set" => {
            if let Some(primary) = opt_str(obj, "primary") {
                if is_valid_pen_node_id(primary) {
                    return fail(
                        "conflated_pen_node_id",
                        "pool_primary_set.primary must not be Pen nodeId",
                    );
                }
                if !is_valid_host_environment_id(primary) {
                    return fail(
                        "invalid_host_environment_id",
                        "pool_primary_set.primary is invalid",
                    );
                }
            }
            ok(&["settings:write"])
        }
        "rewind_branch" => {
            if !non_null(obj, "restoreCheckpointTurn") {
                ok(&["orchestration:operate"])
            } else if non_null(obj, "expectedPlanHash") {
                ok(&["orchestration:operate", "filesystem:write"])
            } else {
                fail(
                    "missing_plan_hash",
                    "rewind_branch with restoreCheckpointTurn needs expectedPlanHash",
                )
            }
        }
        "checkpoint_restore" => {
            if obj.get("dryRun").and_then(Value::as_bool) == Some(true) {
                ok(&["orchestration:operate", "filesystem:read"])
            } else {
                fail(
                    "local_ui_only",
                    "checkpoint_restore is LocalUiOnly unless it is a dry run",
                )
            }
        }
        "codex_hooks" => {
            let has_cwd = obj
                .get("request")
                .and_then(Value::as_object)
                .is_some_and(|r| non_null(r, "cwd"));
            if nested_op(obj, "request") == Some("update") || has_cwd {
                fail(
                    "local_ui_only",
                    "codex_hooks update or cwd probe is LocalUiOnly",
                )
            } else {
                ok(&["orchestration:read"])
            }
        }
        "forge_providers" | "rescan_global_skills" => {
            if non_null(obj, "machine") && !non_null(obj, "threadId") {
                fail(
                    "local_ui_only",
                    format!("{method} with machine and no threadId is LocalUiOnly"),
                )
            } else if method == "rescan_global_skills" {
                ok(&["settings:write"])
            } else {
                ok(&["orchestration:read"])
            }
        }
        "slack_channel" => match nested_op(obj, "request") {
            Some("configure" | "set_search_token" | "disconnect") => fail(
                "local_ui_only",
                "slack_channel configure/disconnect is LocalUiOnly",
            ),
            Some("get_settings" | "list_channels") => ok(&["orchestration:read"]),
            _ => ok(&["settings:write"]),
        },
        "bot_channel" => match nested_op(obj, "request") {
            Some(
                "disconnect"
                | "remove_connection"
                | "upsert_sidecar_slot"
                | "stop_and_restart_sidecar_slot"
                | "remove_sidecar_slot",
            ) => fail(
                "local_ui_only",
                "destructive or secret-bearing bot_channel op is LocalUiOnly",
            ),
            Some("list_connections" | "get_connection" | "list_scopes" | "list_sidecar_slots") => {
                ok(&["orchestration:read"])
            }
            _ => ok(&["settings:write"]),
        },
        "bot_api" => match nested_op(obj, "request") {
            Some("status" | "list_attempts") => ok(&["orchestration:read"]),
            _ => fail("local_ui_only", "bot_api mutation op is LocalUiOnly"),
        },
        "workspace_write_file" => {
            if opt_str(obj, "threadId").is_none_or(|s| js_trim(s).is_empty()) {
                return fail(
                    "invalid_thread_id",
                    "workspace_write_file requires non-empty threadId",
                );
            }
            // `expectedVersion` is `Option<String>` (omitted when creating a new file), but an
            // explicit empty/blank string is rejected by closed-workspace validation.
            if let Some(v) = obj.get("expectedVersion").filter(|v| !v.is_null())
                && v.as_str().is_none_or(|s| js_trim(s).is_empty())
            {
                return fail(
                    "invalid_expected_version",
                    "workspace_write_file expectedVersion must be non-empty when present",
                );
            }
            ok(&["filesystem:write"])
        }
        "vcs_diff_file_contents" => {
            for k in [
                "from",
                "to",
                "base",
                "head",
                "baseOid",
                "headOid",
                "fromCommit",
                "toCommit",
            ] {
                if let Some(raw) = opt_str(obj, k)
                    && !is_valid_commit_oid(raw)
                {
                    return fail(
                        "invalid_commit_oid",
                        format!("vcs_diff_file_contents.{k} must be 40-hex OID"),
                    );
                }
            }
            ok(&["orchestration:read"])
        }
        "pull_request_search" => {
            if opt_str(obj, "author") == Some("") {
                return fail(
                    "invalid_pr_search",
                    "pull_request_search.author must not be empty",
                );
            }
            if opt_str(obj, "relation") == Some("all")
                && obj
                    .get("repositories")
                    .and_then(Value::as_array)
                    .is_none_or(|a| a.is_empty())
                && obj
                    .get("organizations")
                    .and_then(Value::as_array)
                    .is_none_or(|a| a.is_empty())
            {
                return fail(
                    "invalid_pr_search",
                    "relation='all' requires repositories or organizations",
                );
            }
            ok(&["orchestration:read"])
        }
        "pull_request_run_action" => {
            let input = obj.get("input").and_then(Value::as_object);
            let action = input
                .and_then(|i| opt_str(i, "action"))
                .or_else(|| opt_str(obj, "action"));
            let merge_method = input
                .and_then(|i| opt_str(i, "mergeMethod"))
                .or_else(|| opt_str(obj, "mergeMethod"));
            if matches!(action, Some("approve" | "request_changes")) {
                return fail(
                    "invalid_pr_action",
                    "use pull_request_submit_review for approve/request_changes",
                );
            }
            if merge_method == Some("fast_forward") {
                return fail(
                    "invalid_merge_method",
                    "mergeMethod must be kebab-case 'fast-forward'",
                );
            }
            ok(&["source-control:write"])
        }
        "update_project" => {
            if non_null(obj, "scripts") || non_null(obj, "memberRoots") || non_null(obj, "secrets")
            {
                ok(&["orchestration:operate", "settings:write"])
            } else {
                ok(&["orchestration:operate"])
            }
        }
        "create_project" => {
            if non_null(obj, "scripts") {
                ok(&["orchestration:operate", "settings:write"])
            } else {
                ok(&["orchestration:operate"])
            }
        }
        "git_prepare_pull_request_thread" => {
            if opt_str(obj, "mode") == Some("worktree") && non_null(obj, "threadId") {
                ok(&["source-control:write", "orchestration:operate"])
            } else {
                ok(&["source-control:write"])
            }
        }
        "board_action" => {
            let op = nested_op(obj, "action");
            let is_channel_list = op == Some("channel")
                && obj
                    .get("action")
                    .and_then(Value::as_object)
                    .and_then(|a| a.get("input"))
                    .and_then(Value::as_object)
                    .and_then(|i| opt_str(i, "op"))
                    == Some("list");
            let read = is_channel_list
                || matches!(
                    op,
                    Some(
                        "read" | "members" | "plan_read" | "summary" | "list_for_thread" | "status"
                    )
                );
            ok(if read {
                &["orchestration:read"]
            } else {
                &["orchestration:operate"]
            })
        }
        // An owner phone only, which the host checks: every answer names accounts and repositories.
        "cloud_agent" => {
            let request = obj.get("request").and_then(Value::as_object);
            match request.and_then(|request| opt_str(request, "kind")) {
                Some("spawn" | "control" | "invalidatePreflight") => ok(&["orchestration:operate"]),
                _ => ok(&["orchestration:read"]),
            }
        }
        // An owner phone only, which the host checks.
        "project_server_list" | "project_server_logs" => ok(&["orchestration:read"]),
        "project_server_action" | "project_server_stop_all" => ok(&["orchestration:operate"]),
        "project_server_set_keep_running" => ok(&["orchestration:operate", "settings:write"]),
        "proactive_action" => match nested_op(obj, "action") {
            Some("get_status" | "list_briefings" | "list_audit") => ok(&["orchestration:read"]),
            Some(
                "prepare_draft_send"
                | "send_draft"
                | "update_discord_token"
                | "add_watch"
                | "set_watch_muted"
                | "remove_watch",
            ) => ok(&["settings:write"]),
            _ => ok(&["orchestration:operate"]),
        },
        "subscribe_usage" | "query_usage" => ok(&["diagnostics:read"]),
        "workspace_create_directory" | "create_directory" => ok(&["filesystem:write"]),
        "terminal_list" | "subscribe_terminal" => ok(&["terminal:read"]),
        "import_from_dev" | "dismiss_dev_import_offer" => ok(&["settings:write"]),
        "update_secret_metadata"
        | "list_vault_audit"
        | "lock_vault"
        | "create_vault_item"
        | "change_vault_password" => ok(&["settings:write"]),
        m if ORCHESTRATION_READ_METHODS.contains(&m) => ok(&["orchestration:read"]),
        m if ORCHESTRATION_OPERATE_METHODS.contains(&m) => ok(&["orchestration:operate"]),
        m if FILESYSTEM_READ_METHODS.contains(&m) => ok(&["filesystem:read"]),
        m if TERMINAL_OPERATE_METHODS.contains(&m) => ok(&["terminal:operate"]),
        m if SOURCE_CONTROL_WRITE_METHODS.contains(&m) => ok(&["source-control:write"]),
        m if MEMORY_READ_METHODS.contains(&m) => ok(&["memory:read"]),
        m if MEMORY_WRITE_METHODS.contains(&m) => ok(&["memory:write"]),
        _ => fail(
            "unknown_method",
            format!("unknown or unmapped ClientFrame method '{method}'"),
        ),
    }
}
