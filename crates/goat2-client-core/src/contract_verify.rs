//! Real-contract verification harness for GOAT 2 mobile test suites (`P0-26`).
//!
//! Validates mobile outbound WebSocket `ClientFrame` requests, Pen HTTP routes, and `PenHttpMedia`
//! FFI requests against the real Rust host enforcement layers (`phone_policy.rs`,
//! `phone_policy_routines.rs`, `ws/phone.rs`, `pen_http_media_ffi/requests.rs`, `rpc/host_ws.rs`,
//! and ID-space separation).

use crate::indexes::{decode_uri_component, js_trim};
use crate::routing::{
    HostEnvironmentId, PenNodeId, is_valid_host_environment_id, is_valid_pen_node_id,
    parse_remote_thread_id, route_supports_machine_proxy,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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

const STRICTLY_LOCAL_UI_ONLY_METHODS: &[&str] = &[
    "device_settings",
    "fleet_routing",
    "artifact_save_to_workspace",
    "live_view_remote_guard",
    "import_goat1_threads",
    "desktop_screen_attach",
    "set_machine_enabled",
    "retry_machine",
    "screen_tab_reply",
    "permission_guide_reply",
    "screen_tab_event",
    "screen_tab_favicon",
    "subscribe_phones",
    "create_phone_invite",
    "answer_phone_pairing",
    "cancel_phone_invite",
    "remove_phones",
    "native_app_icon_url",
    "client_settings_get",
    "client_settings_update",
    "keybindings_get",
    "measure_storage",
    "compact_storage",
    "keybindings_save",
    "upsert_mcp_server",
    "patch_mcp_server",
    "remove_mcp_server",
    "remove_global_skill",
    "list_secrets",
    "create_secret",
    "rotate_secret",
    "revoke_secret",
    "provider_install_start",
    "provider_install_cancel",
    "provider_auth_start",
    "provider_auth_respond",
    "provider_auth_cancel",
    "provider_auth_logout",
    "provider_auth_complete",
    "update_provider",
    "provider_install_remove",
    "uninstall_acp_registry_managed_binary",
    "accept_acp_registry_url_auth",
    "search_acp_registry",
    "prepare_acp_registry_agent",
    "list_acp_registry_sessions",
    "set_provider_instance",
    "delete_provider_instance",
    "run_storage_cleanup",
    "respond_worktree_cleanup_preview",
    "clean_worktree_build_artifacts",
    "subscribe_storage_cleanup",
    "artifact_create",
    "artifact_promote",
    "forget_machine",
    "trust_machine",
    "revoke_computer_use_app",
    "computer_use_install_driver",
    "resume_computer_use",
    "memory_sync_now",
    "memory_compact",
    "memory_rebuild_index",
    "memory_external_source_add",
    "memory_external_source_refresh",
    "memory_external_source_remove",
    "memory_dream_now",
    "memory_cancel_dream",
    "memory_dream_pending",
    "memory_dream_resolve",
    "memory_turn_receipt",
    "memory_approve_pending_l1",
    "memory_reject_pending_l1",
    "memory_revert_run",
    "memory_semantic_action",
    "git_delete_branch",
    "revert_checkpoint",
    "checkpoint_restore",
    "checkpoint_redo",
    "list_webhook_deliveries",
    "test_webhook_task",
    "replay_webhook_delivery",
    "rotate_webhook_token",
    "list_app_event_catalog",
    "test_app_event_task",
    "list_app_event_attempts",
    "list_bot_waits",
    "cancel_bot_wait",
    "list_team_routines",
    "delete_bot",
    "ssh_host_prepare",
    "ssh_hosts_list",
    "ssh_connect",
    "ssh_forget",
    "identity_read",
    "identity_set",
    "tailnet_peers_list",
    "code_join_start",
    "code_join_finish",
    "code_join_answer",
    "account_join_answer",
    "machine_invite_create",
    "machine_join_invite",
    "lan_lease",
    "fleet_update_apply",
    "subscribe_project_clones",
    "clone_project",
    "cancel_project_clone",
    "opencodex_sync",
    "link_thread_pull_request",
    "unlink_thread_pull_request",
    "forge_github_app",
    "locate_thread",
    "approve_worktree_script",
];

const LOCAL_ONLY_WITH_MACHINE_METHODS: &[&str] = &[
    "subscribe_artifacts",
    "artifact_list",
    "artifact_get",
    "artifact_read_text",
    "artifact_render_open",
    "artifact_set_pinned",
    "artifact_delete",
    "artifact_rename",
    "artifact_restore",
    "artifact_update",
    "artifact_set_starred",
    "subscribe_projects",
    "mcp_app_request",
    "subscribe_memory",
    "memory_list_files",
    "memory_read_file",
    "memory_write_file",
    "memory_search",
    "memory_forget",
    "memory_remove_file",
    "memory_external_sources",
    "memory_list_history_runs",
    "memory_effective_prompt",
    "bot_chat_tab",
    "create_bot",
    "archive_bot",
    "restore_bot",
    "reset_bot_memory",
    "clear_session",
    "rewind_branch",
    "switch_branch",
    "slack_channel",
    "bot_channel",
    "subscribe_providers",
    "refresh_providers",
    "subscribe_settings",
    "browse_directory",
    "create_project",
    "create_directory",
    "open_project_folder",
    "computer_use_permissions",
    "list_computer_use_apps",
    "codex_hooks",
];

const ORCHESTRATION_READ_METHODS: &[&str] = &[
    "read_appearance",
    "subscribe_board",
    "subscribe_artifacts",
    "artifact_list",
    "artifact_get",
    "artifact_read_text",
    "artifact_render_open",
    "subscribe_thread",
    "read_page",
    "find_in_thread",
    "resync_item",
    "subscribe_cards",
    "subscribe_projects",
    "subscribe_thread_groups",
    "subscribe_inbox",
    "subscribe_attention",
    "subscribe_host_status",
    "subscribe_fleet",
    "subscribe_fleet_summary",
    "subscribe_fleet_usage",
    "open_machine",
    "get_machine_new_thread_options",
    "set_machine_interest",
    "computer_use_permissions",
    "list_computer_use_apps",
    "list_desktop_apps",
    "subscribe_preview_frames",
    "get_turn_item",
    "vcs_commits",
    "vcs_diff",
    "vcs_patch",
    "list_refs",
    "git_status",
    "vcs_refresh_upstream",
    "pull_request_list",
    "pull_request_get",
    "pull_request_capabilities",
    "pull_request_reviewer_candidates",
    "pull_request_label_candidates",
    "pull_request_base_candidates",
    "pull_request_milestone_candidates",
    "pull_request_assignee_candidates",
    "pull_request_check_log",
    "issue_get",
    "issue_comments",
    "issue_search",
    "pull_request_workflow_runs",
    "pull_request_deployments",
    "pull_request_timeline",
    "pull_request_viewed_files",
    "pull_request_diff",
    "pull_request_diff_file_contents",
    "pull_request_linked_threads",
    "thread_pull_request",
    "subscribe_pull_request",
    "subscribe_vcs_status",
    "subscribe_vcs_branch",
    "subscribe_pull_request_refreshes",
    "search_threads",
    "list_worktrees",
    "get_thread_workspace_status",
    "list_scheduled_tasks",
    "list_bot_proposals",
    "list_bot_work",
    "list_queued",
    "surface_icon_url",
    "subscribe_providers",
    "refresh_providers",
    "subscribe_settings",
];

const ORCHESTRATION_OPERATE_METHODS: &[&str] = &[
    "artifact_set_pinned",
    "artifact_delete",
    "artifact_rename",
    "artifact_restore",
    "artifact_update",
    "artifact_set_starred",
    "send_input",
    "start_thread",
    "stop_thread",
    "orchestration_change",
    "work_stall_wait",
    "work_stall_stop",
    "stop_held_turn",
    "persistence_control",
    "goal_control",
    "resolve_request",
    "send_chat_approval",
    "stop_agents",
    "resume_queue",
    "hold_queue",
    "create_side_chat",
    "pre_compact_fork",
    "retry_thread",
    "clear_session",
    "switch_branch",
    "fork_thread",
    "merge_back",
    "archive_thread",
    "rename_thread",
    "regenerate_thread_title",
    "change_thread",
    "handoff_worktree",
    "handoff_take_over",
    "settle_thread",
    "unsettle_thread",
    "snooze_thread",
    "unsnooze_thread",
    "set_auto_settle",
    "set_thread_parent",
    "pin_thread",
    "unpin_thread",
    "reorder_pinned_thread",
    "delete_thread",
    "list_delete_receipts",
    "restore_deleted_thread",
    "purge_delete_receipt",
    "edit_queued",
    "cancel_queued",
    "reorder_queued",
    "promote_to_steer",
    "mark_read",
    "create_bot",
    "resolve_bot_proposal",
    "archive_bot",
    "restore_bot",
    "bot_chat_tab",
    "create_asset_url",
    "create_attachment_upload_url",
    "answer_secret_request",
    "update_project",
    "delete_project",
    "remove_worktree",
    "restore_thread_workspace",
    "mcp_app_request",
    "watch_thread_pull_request",
    "run_scheduled_task",
    "stop_computer_use",
    "live_view_take_control",
    "live_view_release_control",
    "live_view_input",
    "live_view_navigate",
    "live_view_close_tab",
    "create_project",
    "open_project_folder",
];

const SOURCE_CONTROL_WRITE_METHODS: &[&str] = &[
    "git_prepare_pull_request_thread",
    "git_run_action",
    "git_pull",
    "git_init",
    "git_apply_patch",
    "publish_repository",
    "git_create_branch",
    "git_checkout_branch",
    "change_thread_workspace",
    "issue_write",
    "pull_request_update",
    "pull_request_comment",
    "pull_request_update_comment",
    "pull_request_submit_review",
    "pull_request_reply_thread",
    "pull_request_set_thread_resolution",
    "pull_request_set_reaction",
    "pull_request_set_file_viewed",
    "pull_request_request_reviewers",
    "pull_request_set_milestone",
    "pull_request_set_assignees",
    "pull_request_set_labels",
];

const FILESYSTEM_READ_METHODS: &[&str] = &[
    "workspace_list_entries",
    "workspace_read_file",
    "workspace_asset_url",
    "workspace_git_status",
    "workspace_search_entries",
    "workspace_search_contents",
    "subscribe_workspace",
    "browse_directory",
];

const MEMORY_READ_METHODS: &[&str] = &[
    "subscribe_memory",
    "memory_list_files",
    "memory_external_sources",
    "memory_read_file",
    "memory_search",
    "memory_list_history_runs",
    "memory_effective_prompt",
    "list_bot_notes",
];

const MEMORY_WRITE_METHODS: &[&str] = &[
    "memory_write_file",
    "memory_forget",
    "memory_remove_file",
    "reset_bot_memory",
    "write_bot_notes",
];

const TERMINAL_OPERATE_METHODS: &[&str] = &[
    "terminal_open",
    "terminal_open_tui",
    "terminal_close",
    "terminal_clear",
    "terminal_restart",
    "terminal_input",
    "terminal_resize",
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

fn ok(scopes: &[&str]) -> ContractValidationResult {
    ContractValidationResult::ok(scopes)
}

fn fail(code: &str, reason: impl Into<String>) -> ContractValidationResult {
    ContractValidationResult::fail(code, reason)
}

fn opt_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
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

fn non_null(obj: &Map<String, Value>, key: &str) -> bool {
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
fn is_valid_pen_service(raw: &str) -> bool {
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
fn is_valid_owner_name(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 128 && raw.bytes().all(|b| b > b' ' && b < 0x7f)
}

fn is_single_non_empty_line(s: &str) -> bool {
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
        "pong" | "unsubscribe" | "unsubscribe_board" | "set_push" | "set_client_presence" => {
            ok(&[])
        }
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
            if non_null(obj, "restoreCheckpointTurn") {
                fail(
                    "local_ui_only",
                    "rewind_branch with restoreCheckpointTurn is LocalUiOnly",
                )
            } else {
                ok(&["orchestration:operate"])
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
        "proactive_action" => match nested_op(obj, "action") {
            Some("get_status" | "list_briefings" | "list_audit") => ok(&["orchestration:read"]),
            Some("prepare_draft_send" | "send_draft" | "update_discord_token") => {
                ok(&["settings:write"])
            }
            _ => ok(&["orchestration:operate"]),
        },
        "subscribe_usage" | "query_usage" => ok(&["diagnostics:read"]),
        "workspace_create_directory" | "create_directory" => ok(&["filesystem:write"]),
        "terminal_list" | "subscribe_terminal" => ok(&["terminal:read"]),
        "import_from_dev" | "dismiss_dev_import_offer" => ok(&["settings:write"]),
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

/// Validate a phone HTTP `(method, path)` against the exact routes mounted on
/// `phone_router_with_services_and_mode` (+ Pen pairing service routes) (`P0-13`, `P0-26`).
pub fn validate_phone_http_route(method: &str, path: &str) -> ContractValidationResult {
    let verb = method.trim().to_ascii_uppercase();
    if !matches!(
        verb.as_str(),
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
    ) {
        return fail("invalid_method", "unsupported HTTP method");
    }
    if !path.starts_with('/')
        || path.contains("://")
        || path.chars().any(char::is_control)
        || path.contains("..")
    {
        return fail("invalid_path", "HTTP path is malformed");
    }

    let (path_only, query_opt) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q.split('#').next().unwrap_or(q))),
        None => (path.split('#').next().unwrap_or(path), None),
    };
    if let Some(query) = query_opt {
        let mut machine_count = 0usize;
        for pair in query.split('&') {
            if let Some(("machine", v)) = pair.split_once('=') {
                machine_count += 1;
                if machine_count > 1 {
                    return fail(
                        "duplicate_machine_query",
                        "duplicate ?machine= query parameter is rejected",
                    );
                }
                let Some(mid) = decode_uri_component(v) else {
                    return fail(
                        "invalid_machine_query",
                        "malformed percent encoding in ?machine=",
                    );
                };
                if is_valid_pen_node_id(&mid) {
                    return fail(
                        "conflated_pen_node_id",
                        "?machine= must be host environmentId, never Pen nodeId",
                    );
                }
                if !is_valid_host_environment_id(&mid) {
                    return fail(
                        "invalid_machine_query",
                        "?machine= is not a valid host environmentId",
                    );
                }
                if !route_supports_machine_proxy(path_only) {
                    return fail(
                        "route_not_proxyable",
                        format!(
                            "'{path_only}' does not support ?machine= proxying on phone_router"
                        ),
                    );
                }
            }
        }
    }

    let segs: Vec<&str> = path_only.split('/').filter(|s| !s.is_empty()).collect();
    if matches!(
        segs.as_slice(),
        ["api", "device", ..] | ["api", "device-hub", ..]
    ) {
        return fail(
            "route_not_mounted",
            format!("'{path_only}' is NOT mounted on phone_router"),
        );
    }

    let matched: Option<&[&str]> = match (verb.as_str(), segs.as_slice()) {
        ("GET", ["ws"])
        | ("POST", ["api", "pen", "pair"])
        | ("GET", ["api", "pen", "pair", "result"]) => Some(&[]),
        ("GET", ["ws", "speech", _])
        | ("GET", ["ws", "speech", "live", _])
        | ("GET", ["ws", "speech", "live", "v2", _])
        | ("POST", ["api", "voice", "prewarm" | "transcribe"])
        | ("GET", ["api", "speech", "live", "capabilities"])
        | ("POST", ["api", "speech", "live", "sessions"])
        | ("POST", ["api", "speech", "live", "sessions", _, "barge-in" | "stop"])
        | ("GET", ["api", "speech", "live", "v2", "capabilities"])
        | ("POST", ["api", "speech", "live", "v2", "sessions"]) => Some(&["orchestration:operate"]),
        ("GET" | "HEAD" | "OPTIONS", ["api", "assets", _, _])
        | ("PUT" | "POST" | "OPTIONS", ["api", "attachments", "upload", _])
        | ("GET" | "HEAD", ["api", "artifacts", "render", _, _])
        | ("POST" | "OPTIONS", ["api", "artifacts", "storage", _]) => Some(&[]),
        ("GET", ["api", "bots", "avatars", _])
        | ("POST", ["api", "bots", "avatars"])
        | ("POST", ["api", "bots", "avatars", "from-media"])
        | ("GET", ["api", "media-gen", "capabilities" | "library"])
        | ("GET", ["api", "media-gen", "file", _])
        | ("PATCH", ["api", "media-gen", "providers", _])
        | ("PUT" | "DELETE", ["api", "media-gen", "providers", _, "key"])
        | ("POST", ["api", "media-gen", "providers", _, "key", "delete"])
        | (
            "POST",
            [
                "api",
                "media-gen",
                "generate-image" | "edit-image" | "generate-video" | "save-output" | "inputs",
            ],
        )
        | ("PATCH" | "DELETE", ["api", "media-gen", "library", _])
        | ("POST", ["api", "media-gen", "library", _, "delete"]) => {
            Some(&["orchestration:operate"])
        }
        ("GET", ["api", "account", "status" | "room-key" | "web-sessions"])
        | ("POST", ["api", "account", "logout" | "unbind" | "delete"])
        | ("POST", ["api", "account", "phone", "bind-sign-key"])
        | ("POST", ["api", "account", "qr", "mesh-join", "inspect" | "approve"])
        | ("POST", ["api", "account", "devices", "revoke"])
        | ("POST", ["api", "account", "web-sessions", "revoke"])
        | ("GET", ["api", "connectors", "snapshot" | "bots"])
        | (
            "POST",
            [
                "api",
                "connectors",
                "bot-scope" | "update" | "tool-tiers" | "default-write-tier" | "vault-secret",
            ],
        )
        | ("POST", ["api", "connectors", "standing-grants", "revoke"])
        | ("POST", ["api", "connectors", "approvals", "approve"])
        | ("POST", ["api", "connectors", "bot-readonly-allows", "revoke"])
        | (
            "POST",
            [
                "api",
                "connectors",
                "oauth",
                "login" | "complete" | "revoke",
            ],
        ) => Some(&["settings:write", "orchestration:operate"]),
        _ => None,
    };

    match matched {
        Some(scopes) => ok(scopes),
        None => fail(
            "route_not_mounted",
            format!("{verb} '{path_only}' is not mounted on phone_router"),
        ),
    }
}

/// Validate a `PenHttpMedia` FFI request JSON (`requests.rs` rules + `P0-13` / `P0-14` / `P0-26`).
pub fn validate_pen_http_request(request_json: &str) -> ContractValidationResult {
    if request_json.len() > MAX_PEN_HTTP_REQUEST_JSON_BYTES {
        return fail(
            "request_too_large",
            format!("request exceeds {MAX_PEN_HTTP_REQUEST_JSON_BYTES} bytes"),
        );
    }
    let parsed: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => {
            return fail(
                "invalid_json",
                format!("malformed Pen HTTP request JSON: {e}"),
            );
        }
    };
    let Some(obj) = parsed.as_object() else {
        return fail("invalid_request", "Pen HTTP request must be a JSON object");
    };
    for key in RESERVED_ENVELOPE_KEYS {
        if obj.contains_key(*key) {
            return fail(
                "reserved_envelope_key",
                format!("Pen HTTP request must not contain '{key}'"),
            );
        }
    }
    if !opt_str(obj, "requestId").is_some_and(|id| {
        !id.is_empty() && id.len() <= MAX_PEN_REQUEST_ID_LEN && !id.chars().any(char::is_control)
    }) {
        return fail(
            "invalid_request_id",
            "requestId must be 1..=128 printable characters",
        );
    }
    match opt_str(obj, "nodeId") {
        Some(nid) if PenNodeId::parse(nid).is_ok() => {}
        Some(nid) if HostEnvironmentId::parse(nid).is_ok() => {
            return fail(
                "conflated_host_env_id",
                "Pen HTTP nodeId must be 26-char base32 Pen nodeId, not host environmentId",
            );
        }
        _ => {
            return fail(
                "invalid_pen_node_id",
                "nodeId must be a valid 26-char lowercase base32 Pen nodeId",
            );
        }
    }
    if !opt_str(obj, "service").is_some_and(is_valid_pen_service) {
        return fail("invalid_service", "invalid Pen service name");
    }
    if !obj
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .is_some_and(|ms| (1..=MAX_PEN_HTTP_TIMEOUT_MS).contains(&ms))
    {
        return fail(
            "invalid_timeout_ms",
            format!("timeoutMs must be 1..={MAX_PEN_HTTP_TIMEOUT_MS}"),
        );
    }
    let check_lines = |key: &str, max: usize, code_max: &str, code_bad: &str| match obj.get(key) {
        None => Ok(0usize),
        Some(Value::Array(arr)) => {
            if arr.len() > max {
                return Err(fail(
                    code_max,
                    format!("at most {max} {key} entries allowed"),
                ));
            }
            if !arr
                .iter()
                .all(|item| item.as_str().is_some_and(is_single_non_empty_line))
            {
                return Err(fail(
                    code_bad,
                    format!("each {key} entry must be one non-empty line"),
                ));
            }
            Ok(arr.len())
        }
        Some(_) => Err(fail(code_bad, format!("{key} must be an array"))),
    };
    let relay_count =
        match check_lines("relays", MAX_PEN_RELAYS, "too_many_relays", "invalid_relay") {
            Ok(n) => n,
            Err(e) => return e,
        };
    let direct_count = match check_lines(
        "direct",
        MAX_PEN_DIRECT_ENDPOINTS,
        "too_many_direct",
        "invalid_direct",
    ) {
        Ok(n) => n,
        Err(e) => return e,
    };
    if relay_count == 0 && direct_count == 0 {
        return fail(
            "missing_dial_endpoints",
            "at least one relay or direct address is required",
        );
    }
    match (obj.get("owner"), obj.get("ownerGen")) {
        (None, None) | (Some(Value::Null), Some(Value::Null)) => {}
        (Some(Value::String(o)), Some(g))
            if is_valid_owner_name(o) && g.as_u64().is_some_and(|n| n >= 1) => {}
        _ => {
            return fail(
                "invalid_owner_fence",
                "owner (1..=128 printable ASCII, no spaces) and ownerGen (>= 1) must be provided together",
            );
        }
    }
    if non_null(obj, "sinkPath")
        && (non_null(obj, "bodyText") || non_null(obj, "bodyBase64") || non_null(obj, "sourcePath"))
    {
        return fail(
            "fetch_drops_body",
            "fetchToSink (sinkPath) drops POST bodyText/bodyBase64/sourcePath",
        );
    }
    if let Some(path) = opt_str(obj, "path") {
        let route_check = validate_phone_http_route(opt_str(obj, "method").unwrap_or("GET"), path);
        if !route_check.valid {
            return route_check;
        }
    }
    ok(&[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed_projection::{
        project_board_update, project_inbox_item, project_thread_caught_up,
    };
    use crate::routing::{HostEnvironmentId, PenNodeId};
    use serde_json::json;
    use std::path::{Path, PathBuf};

    const REAL_UUID_ENV: &str = "550e8400-e29b-41d4-a716-446655440000";
    const REAL_PEN_NODE: &str = "gr2q7gf5lh6pzfdnurnkvputhm";

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates")
            .parent()
            .expect("root")
            .to_path_buf()
    }

    #[test]
    fn p0_26_validates_phone_client_frames_against_real_policy_and_envelope_rules() {
        let ok_res = validate_phone_client_frame(
            "send_input",
            &json!({
                "threadId": "thr_1", "text": "hello", "mode": "followup",
                "machine": { "nodeId": REAL_UUID_ENV, "name": "Studio" },
                "expectedPoolOwner": {
                    "clusterId": "cluster-1", "nodeId": REAL_UUID_ENV, "generation": "2", "rosterRevision": "5"
                }
            }).to_string(),
        );
        assert!(ok_res.valid, "expected valid: {ok_res:?}");
        assert_eq!(
            validate_phone_client_frame(
                "send_input",
                r#"{"type":"send_input","threadId":"thr_1"}"#
            )
            .error_code
            .as_deref(),
            Some("reserved_envelope_key")
        );
        assert_eq!(
            validate_phone_client_frame(
                "send_input",
                &json!({"threadId":"thr_1","machine":{"nodeId":REAL_PEN_NODE,"name":"Bad"}})
                    .to_string()
            )
            .error_code
            .as_deref(),
            Some("conflated_pen_node_id")
        );
        assert_eq!(
            validate_phone_client_frame("list_bots", "{}")
                .error_code
                .as_deref(),
            Some("local_ui_only")
        );
        assert!(
            validate_phone_client_frame(
                "list_bots",
                &json!({"machine":{"nodeId":REAL_UUID_ENV,"name":"Hub"}}).to_string()
            )
            .valid
        );
        for m in [
            "bot_chat_tab",
            "reset_bot_memory",
            "clear_session",
            "subscribe_providers",
        ] {
            assert_eq!(
                validate_phone_client_frame(
                    m,
                    &json!({"machine":{"nodeId":REAL_UUID_ENV,"name":"Hub"}}).to_string()
                )
                .error_code
                .as_deref(),
                Some("local_ui_only"),
                "{m} with machine must fail"
            );
        }
        assert_eq!(
            validate_phone_client_frame("update_settings", r#"{"goatBotHome":"a"}"#)
                .error_code
                .as_deref(),
            Some("local_ui_only")
        );
        assert!(
            validate_phone_client_frame("update_settings", r#"{"promptSuggestions":true}"#).valid
        );
        assert_eq!(
            validate_phone_client_frame(
                "update_scheduled_task",
                r#"{"scheduledTaskId":"st-1","projectId":"p1"}"#
            )
            .error_code
            .as_deref(),
            Some("closed_frame_unknown_field")
        );
        assert!(!validate_phone_client_frame("fleet_update_check", "{}").valid);
        assert!(validate_phone_client_frame("fleet_update_check", r#"{"hosts":["local"]}"#).valid);
        assert_eq!(
            validate_phone_client_frame("workspace_list_entries", r#"{"cwd":"."}"#)
                .error_code
                .as_deref(),
            Some("relative_cwd_rejected")
        );
        assert_eq!(
            validate_phone_client_frame(
                "vcs_diff_file_contents",
                r#"{"cwd":"/repo","from":"HEAD","to":"main"}"#
            )
            .error_code
            .as_deref(),
            Some("invalid_commit_oid")
        );
        assert_eq!(
            validate_phone_client_frame("pull_request_search", r#"{"relation":"all"}"#)
                .error_code
                .as_deref(),
            Some("invalid_pr_search")
        );
        assert_eq!(
            validate_phone_client_frame(
                "pull_request_run_action",
                r#"{"input":{"action":"merge","mergeMethod":"fast_forward"}}"#
            )
            .error_code
            .as_deref(),
            Some("invalid_merge_method")
        );
        assert_eq!(
            validate_phone_client_frame(
                "pull_request_run_action",
                r#"{"input":{"action":"approve"}}"#
            )
            .error_code
            .as_deref(),
            Some("invalid_pr_action")
        );
        assert_eq!(
            validate_phone_client_frame(
                "terminal_list",
                &json!({"threadId":format!("goat2-remote:{REAL_UUID_ENV}:thr_1")}).to_string()
            )
            .error_code
            .as_deref(),
            Some("unparsed_remote_thread_id")
        );
        // C-Gate regressions: Option<Option<...>> null clear patches & team-routine prompts
        assert_eq!(
            validate_phone_client_frame(
                "update_scheduled_task",
                r#"{"scheduledTaskId":"st-1","gateScript":null}"#
            )
            .error_code
            .as_deref(),
            Some("local_ui_only")
        );
        assert_eq!(
            validate_phone_client_frame(
                "update_scheduled_task",
                r#"{"scheduledTaskId":"st-1","boundThreadId":null}"#
            )
            .error_code
            .as_deref(),
            Some("local_ui_only")
        );
        assert_eq!(
            validate_phone_client_frame(
                "create_scheduled_task",
                r#"{"prompt":"team-routine:abc"}"#
            )
            .error_code
            .as_deref(),
            Some("local_ui_only")
        );
        assert_eq!(
            validate_phone_client_frame(
                "update_scheduled_task",
                r#"{"scheduledTaskId":"st-1","enabled":false}"#
            )
            .required_scopes,
            vec!["orchestration:operate"]
        );
        assert_eq!(
            validate_phone_client_frame(
                "update_settings",
                r#"{"promptSuggestions":true,"worktreeCleanup":null}"#
            )
            .error_code
            .as_deref(),
            Some("local_ui_only")
        );
        assert_eq!(
            validate_phone_client_frame("update_bot", &json!({
                "botId":"goat","machine":{"nodeId":REAL_UUID_ENV,"name":"Hub"},
                "expectedPoolOwner":{"clusterId":"c1","nodeId":REAL_UUID_ENV,"generation":"1","rosterRevision":"1"},
                "defaultModelSelection":{"providerInstanceId":"p","model":"m"},"defaultWorkMachineId":null
            }).to_string()).error_code.as_deref(),
            Some("local_ui_only")
        );
        // C-Gate regressions: board_action & proactive_action `tag = "action"` scopes + workspace_write_file omitted expectedVersion
        assert_eq!(
            validate_phone_client_frame(
                "board_action",
                r#"{"action":{"action":"read","input":{}}}"#
            )
            .required_scopes,
            vec!["orchestration:read"]
        );
        assert_eq!(
            validate_phone_client_frame(
                "board_action",
                r#"{"action":{"action":"channel","input":{"op":"list"}}}"#
            )
            .required_scopes,
            vec!["orchestration:read"]
        );
        assert_eq!(
            validate_phone_client_frame(
                "board_action",
                r#"{"action":{"action":"post","input":{}}}"#
            )
            .required_scopes,
            vec!["orchestration:operate"]
        );
        assert_eq!(
            validate_phone_client_frame(
                "proactive_action",
                r#"{"action":{"action":"get_status"}}"#
            )
            .required_scopes,
            vec!["orchestration:read"]
        );
        assert_eq!(
            validate_phone_client_frame(
                "proactive_action",
                r#"{"action":{"action":"send_draft"}}"#
            )
            .required_scopes,
            vec!["settings:write"]
        );
        assert!(
            validate_phone_client_frame(
                "workspace_write_file",
                r#"{"threadId":"thr-1","cwd":"/repo"}"#
            )
            .valid
        );
        assert_eq!(
            validate_phone_client_frame(
                "workspace_write_file",
                r#"{"threadId":"thr-1","cwd":"/repo","expectedVersion":""}"#
            )
            .error_code
            .as_deref(),
            Some("invalid_expected_version")
        );
    }

    #[test]
    fn p0_26_validates_phone_http_routes_and_pen_http_requests() {
        assert!(validate_phone_http_route("GET", "/api/assets/tok123/photo.png").valid);
        assert!(
            validate_phone_http_route(
                "GET",
                &format!("/api/bots/avatars/goat.png?machine={REAL_UUID_ENV}")
            )
            .valid
        );
        assert!(validate_phone_http_route("POST", "/api/media-gen/generate-image").valid);
        assert!(validate_phone_http_route("GET", "/api/account/room-key").valid);
        assert!(validate_phone_http_route("GET", "/api/connectors/snapshot").valid);
        assert_eq!(
            validate_phone_http_route("GET", "/api/device/list")
                .error_code
                .as_deref(),
            Some("route_not_mounted")
        );
        assert_eq!(
            validate_phone_http_route("POST", "/api/device-hub/connect")
                .error_code
                .as_deref(),
            Some("route_not_mounted")
        );
        assert_eq!(
            validate_phone_http_route("GET", "/api/assets/single-seg")
                .error_code
                .as_deref(),
            Some("route_not_mounted")
        );
        assert_eq!(
            validate_phone_http_route("GET", "/api/media-gen/thumb/1")
                .error_code
                .as_deref(),
            Some("route_not_mounted")
        );
        assert_eq!(
            validate_phone_http_route(
                "GET",
                &format!("/api/bots/avatars/a.png?machine={REAL_PEN_NODE}")
            )
            .error_code
            .as_deref(),
            Some("conflated_pen_node_id")
        );
        // C-Gate regressions: ?machine= rejected on non-proxyable routes and duplicate ?machine=
        assert_eq!(
            validate_phone_http_route(
                "GET",
                &format!("/api/connectors/snapshot?machine={REAL_UUID_ENV}")
            )
            .error_code
            .as_deref(),
            Some("route_not_proxyable")
        );
        assert_eq!(
            validate_phone_http_route(
                "PUT",
                &format!("/api/media-gen/providers/openai/key?machine={REAL_UUID_ENV}")
            )
            .error_code
            .as_deref(),
            Some("route_not_proxyable")
        );
        assert_eq!(
            validate_phone_http_route(
                "GET",
                &format!("/api/bots/avatars/a.png?machine={REAL_UUID_ENV}&machine={REAL_UUID_ENV}")
            )
            .error_code
            .as_deref(),
            Some("duplicate_machine_query")
        );

        let base = json!({
            "requestId": "req-1", "nodeId": REAL_PEN_NODE, "service": "goat2",
            "timeoutMs": 30_000, "relays": [], "direct": ["192.168.1.5:4433"],
            "method": "POST", "path": "/api/media-gen/generate-image"
        });
        assert!(validate_pen_http_request(&base.to_string()).valid);
        let mut bad_svc = base.clone();
        bad_svc["service"] = json!("pen");
        assert_eq!(
            validate_pen_http_request(&bad_svc.to_string())
                .error_code
                .as_deref(),
            Some("invalid_service")
        );
        let mut bad_owner = base.clone();
        bad_owner["owner"] = json!("has space");
        bad_owner["ownerGen"] = json!(1);
        assert_eq!(
            validate_pen_http_request(&bad_owner.to_string())
                .error_code
                .as_deref(),
            Some("invalid_owner_fence")
        );
        let mut bad = base.clone();
        bad["timeoutMs"] = json!(180_000);
        assert_eq!(
            validate_pen_http_request(&bad.to_string())
                .error_code
                .as_deref(),
            Some("invalid_timeout_ms")
        );
        let mut fetch_body = base.clone();
        fetch_body["sinkPath"] = json!("/tmp/out.json");
        fetch_body["bodyText"] = json!("{\"prompt\":\"cat\"}");
        assert_eq!(
            validate_pen_http_request(&fetch_body.to_string())
                .error_code
                .as_deref(),
            Some("fetch_drops_body")
        );
        let mut bad_node = base;
        bad_node["nodeId"] = json!(REAL_UUID_ENV);
        assert_eq!(
            validate_pen_http_request(&bad_node.to_string())
                .error_code
                .as_deref(),
            Some("conflated_host_env_id")
        );
    }

    #[test]
    fn golden_pen_node_id_and_phone_hello_fixtures_match_contracts_and_id_space() {
        let root = workspace_root();
        let pen_doc: Value = serde_json::from_str(
            &std::fs::read_to_string(
                root.join("packages/goat2-client/fixtures/golden/pen-node-id.json"),
            )
            .expect("read"),
        )
        .expect("parse");
        for vec in pen_doc["vectors"].as_array().expect("vectors") {
            let value = vec["value"].as_str().expect("value");
            let expected = vec["valid"].as_bool().expect("valid");
            assert_eq!(
                PenNodeId::parse(value).is_ok(),
                expected,
                "vector {value:?}"
            );
            if expected {
                assert!(
                    HostEnvironmentId::parse(value).is_err(),
                    "PenNodeId must not parse as HostEnvironmentId"
                );
            }
        }
        let hello_doc: Value = serde_json::from_str(
            &std::fs::read_to_string(
                root.join("packages/goat2-client/fixtures/golden/phone-hello.json"),
            )
            .expect("read"),
        )
        .expect("parse");
        for vec in hello_doc["vectors"].as_array().expect("vectors") {
            let name = vec["name"].as_str().unwrap_or("unnamed");
            let accept = vec["accept"].as_bool().expect("accept");
            let frame_val = &vec["frame"];
            let parsed = serde_json::from_value::<goat2_contracts::HostFrame>(frame_val.clone());
            if name == "another frame type" {
                assert!(!matches!(
                    parsed,
                    Ok(goat2_contracts::HostFrame::PhoneHello { .. })
                ));
                continue;
            }
            assert_eq!(
                matches!(parsed, Ok(goat2_contracts::HostFrame::PhoneHello { .. })),
                accept,
                "phone-hello '{name}'"
            );
            if accept {
                let env_id = frame_val["environmentId"].as_str().expect("environmentId");
                let phone_id = frame_val["phoneId"].as_str().expect("phoneId");
                assert!(HostEnvironmentId::parse(env_id).is_ok());
                assert!(PenNodeId::parse(phone_id).is_ok());
                assert_ne!(env_id, phone_id);
            }
        }
    }

    #[test]
    fn golden_contract_fixtures_client_frame_and_host_frame_all_parse_and_classify() {
        let root = workspace_root();
        let mut client_count = 0usize;
        for entry in
            std::fs::read_dir(root.join("crates/goat2-contracts/tests/fixtures/client_frame"))
                .expect("dir")
        {
            let path = entry.expect("entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let raw = std::fs::read_to_string(&path).expect("read");
            let val: Value = serde_json::from_str(&raw).expect("parse");
            let _frame: goat2_contracts::ClientFrame = serde_json::from_value(val.clone())
                .unwrap_or_else(|e| panic!("ClientFrame failed on {}: {e}", path.display()));
            if let Some(mut map) = val.as_object().cloned() {
                let method = map
                    .remove("type")
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .expect("type");
                for reserved in RESERVED_ENVELOPE_KEYS {
                    map.remove(*reserved);
                }
                let params = serde_json::to_string(&Value::Object(map)).expect("params");
                assert_ne!(
                    validate_phone_client_frame(&method, &params)
                        .error_code
                        .as_deref(),
                    Some("unknown_method"),
                    "fixture {} ({method}) returned unknown_method",
                    path.display()
                );
            }
            client_count += 1;
        }
        assert!(client_count >= 100);

        let (mut host_count, mut board_updates, mut caught_ups) = (0usize, 0usize, 0usize);
        for entry in
            std::fs::read_dir(root.join("crates/goat2-contracts/tests/fixtures/host_frame"))
                .expect("dir")
        {
            let path = entry.expect("entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let raw = std::fs::read_to_string(&path).expect("read");
            let val: Value = serde_json::from_str(&raw).expect("parse");
            let _frame: goat2_contracts::HostFrame = serde_json::from_value(val.clone())
                .unwrap_or_else(|e| panic!("HostFrame failed on {}: {e}", path.display()));
            match val.get("type").and_then(Value::as_str) {
                Some("board_update") => {
                    let p = project_board_update(&raw).expect("board_update");
                    assert!(
                        p.board_id.is_some(),
                        "board_update must preserve top-level boardId"
                    );
                    if path.file_name().and_then(|n| n.to_str()) == Some("board_update_remote.json")
                    {
                        assert!(p.machine.is_some());
                    }
                    board_updates += 1;
                }
                Some("inbox") => {
                    if let Some(items) = val.get("items").and_then(Value::as_array) {
                        for item in items {
                            let proj =
                                project_inbox_item(&item.to_string()).expect("project inbox item");
                            assert!(
                                proj.thread_id.is_some(),
                                "golden inbox item must have thread_id"
                            );
                            assert!(
                                !proj.summary.is_empty(),
                                "golden inbox item must have title/summary"
                            );
                        }
                    }
                }
                Some("thread_caught_up") => {
                    let _ = project_thread_caught_up(&raw).expect("thread_caught_up");
                    caught_ups += 1;
                }
                _ => {}
            }
            host_count += 1;
        }
        assert!(host_count >= 100 && board_updates >= 2 && caught_ups >= 1);
    }
}
