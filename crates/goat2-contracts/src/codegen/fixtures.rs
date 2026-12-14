//! Canonical fixture loading and TypeScript rendering.

use super::*;

/// Generated compile-time TypeScript checks for canonical and derived fixtures.
pub const FIXTURE_TS: &str = "packages/contracts-rs/test/fixtures.gen.ts";

/// A named JSON fixture. Names are snake_case and unique within each root.
#[derive(Debug, Clone)]
pub struct Fixture {
    pub root: String,
    pub name: String,
    pub value: serde_json::Value,
}

/// Load canonical fixtures and derive the nested root fixtures in a deterministic order.
pub fn load_fixtures() -> Result<Vec<Fixture>, String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut files = Files::new();
    for root in [
        "mesh_cache",
        "mesh_cache_entry",
        "thread_start_mcp_input",
        "thread_start_mcp_result",
        "thread_launch_mcp_input",
        "thread_launch_mcp_result",
        "thread_reply_wait",
        "thread_reply_outcome",
        "thread_replies_snapshot",
        "thread_replies_inbox",
        "thread_group",
        "thread_group_create_input",
        "thread_group_list_input",
        "thread_group_read_input",
        "thread_group_update_input",
        "thread_group_delete_input",
        "thread_group_delete_result",
        "thread_group_list_result",
        "thread_group_spawn_input",
        "thread_group_spawn_result",
        "thread_force_stop_input",
        "thread_force_stop_result",
        "review_findings_record_mcp_input",
        "review_findings_record_mcp_result",
        "pull_request_action_mcp_input",
        "pull_request_action_mcp_result",
        "pull_request_create_mcp_input",
        "pull_request_create_mcp_result",
        "machine_ref",
        "machine_decommission_record",
        "machine_decommission_options",
        "direct_route",
        "host_engine_group",
        "server_owner_log_line",
        "machine_status",
        "host_sample",
        "fleet_machine_work",
        "fleet_agent_work",
        "fleet_machine",
        "fleet_snapshot",
        "fleet_relay_usage",
        "fleet_alert",
        "fleet_summary",
        "fleet_machine_summary",
        "storage_cleanup_settings",
        "storage_cleanup_report",
        "storage_cleanup_run",
        "thread_workspace_status",
        "thread_workspace_restore_result",
        "worktree_cleanup_preview",
        "worktree_snapshot",
        "worktree_inventory",
        "worktree_inventory_row",
        "worktree_inventory_thread",
        "worktree_inventory_cleanup",
        "worktree_snapshot_row",
        "worktree_removal",
        "thread_workspace_restore_failure",
        "worktree_cleanup",
        "worktree_cleanup_rules",
        "worktree_cleanup_patch",
        "storage_cleanup_settings_patch",
        "storage_cleanup_report_entry",
        "phone_row",
        "phone_invite",
        "phone_trust_level",
        "temporary_web_session_row",
        "temporary_web_session_alert",
        "attachment_upload_request",
        "attachment_upload_url",
        "computer_use_permissions",
        "mesh_hello",
        "peer_frame",
        "host_json_file",
        "log_line",
        "log_header",
        "client_frame",
        "host_frame",
        "host_pressure_reason",
        "provider_route_health",
        "host_pressure",
        "host_disk_pressure",
        "host_admission",
        "provider_capabilities",
        "thread_card",
        "card_file",
        "bot_profile",
        "bot_proposal",
        "channel_attention_event",
        "decision_answer_input",
        "decision_escalate_input",
        "decision_item",
        "decision_request_input",
        "provider_probe_result",
        "server_provider_entry",
        "goat_project_file",
        "projects_file",
        "project",
        "project_clone_input",
        "project_clone_result",
        "project_clone_snapshot",
        "project_clone_started",
        "project_clone_action_result",
        "project_create_input",
        "project_create_result",
        "project_opened",
        "project_delete_input",
        "project_list_input",
        "project_list_result",
        "project_read_input",
        "project_read_result",
        "project_search_entries_input",
        "project_search_entries_result",
        "project_search_contents_input",
        "project_search_contents_result",
        "project_entries_failure",
        "project_update_input",
        "device_settings",
        "host_settings_file",
        "agent_cursor_snapshot",
        "host_cursor_frame",
        "diff_scope",
        "engine_diagnosis",
        "provider_usage_snapshot",
        "usage_ledger_snapshot",
        "pull_request_permissions_result",
        "issue_write_input",
        "issue_write_result",
        "pull_request_action_input",
        "pull_request_update_input",
        "pull_request_comment_input",
        "pull_request_comment_update_input",
        "pull_request_submit_review_input",
        "pull_request_thread_reply_input",
        "pull_request_thread_resolution_input",
        "pull_request_reaction_input",
        "pull_request_file_viewed_input",
        "pull_request_reviewer_candidates_input",
        "pull_request_assignee_candidates_input",
        "pull_request_reviewer_request_input",
        "pull_request_label_change_input",
        "pull_request_assignee_change_input",
        "pull_request_reviewer_candidate_list",
        "pull_request_label_candidate_list",
        "pull_request_assignee_candidate_list",
        "pull_request_milestone_candidates_input",
        "pull_request_milestone_change_input",
        "pull_request_milestone_candidate_list",
        "pull_request_detail_tab",
        "pull_request_list_state",
        "pull_request_involvement",
        "pull_request_list_cursor",
        "pull_request_list_result",
        "pull_request_summary",
        "pull_request_ref",
        "pull_request_detail",
        "issue_detail",
        "issue_comment_page",
        "issue_search_page",
        "issue_list_item",
        "required_check_policy_state",
        "required_check_context",
        "required_check_app",
        "required_check_policy",
        "pull_request_merge_queue_removal",
        "pull_request_merge_queue",
        "pull_request_closing_issue",
        "pull_request_closing_issues",
        "pull_request_check",
        "pull_request_reaction_content",
        "pull_request_comment_kind",
        "pull_request_diff_side",
        "pull_request_change_type",
        "pull_request_reaction",
        "pull_request_comment",
        "pull_request_thread_comment",
        "pull_request_review_thread",
        "pull_request_overview_thread",
        "pull_request_commit",
        "pull_request_activity",
        "pull_request_diff_revision",
        "pull_request_read_args",
        "pull_request_diff_args",
        "git_prepare_pull_request_thread_args",
        "pull_request_omitted_file_stat",
        "pull_request_diff_result",
        "pull_request_diff_file_contents_args",
        "pull_request_diff_file_contents_result",
        "pull_request_linked_thread",
        "pull_request_linked_threads",
        "merge_capabilities",
        "forge_provider_status",
        "provider_auth",
        "provider_account",
        "right_panel_kind",
        "screen_run_request",
        "screen_run_result",
        "secret_request",
        "secret_request_answer_input",
        "secret_request_failure_reason",
        "mcp_app_request_error_reason",
        "worktrees_directory_status",
        "worktree_mcp_handoff_input",
        "worktree_mcp_handoff_result",
        "worktree_mcp_setup_script_status",
        "worktree_mcp_continuation_status",
        "worktree_mcp_status_result",
        "worktree_mcp_failure",
        "worktree_mcp_bound_thread",
        "worktree_mcp_inventory_entry",
        "worktree_mcp_inventory_input",
        "worktree_mcp_inventory_result",
        "worktree_mcp_remove_input",
        "worktree_mcp_remove_result",
        "worktree_mcp_cleanup_input",
        "worktree_mcp_cleanup_entry",
        "worktree_mcp_cleanup_result",
        "thread_organize_input",
        "thread_organize_result",
        "orchestrator_mcp_thread_search_input",
        "orchestrator_mcp_thread_search_match",
        "orchestrator_mcp_thread_search_result",
        "request_secret_input",
        "request_secret_result",
        "global_skills_inventory",
        "desktop_apps_listing",
        "mcp_server_config",
        "mcp_server_input",
        "memory_file_entry",
        "memory_file_document",
        "memory_search_result",
        "memory_edit_result",
        "memory_remember_result",
        "memory_forget_result",
        "bot_memory_reset_result",
        "session_clear_reason",
        "session_cleared",
        "session_cleared_result",
        "memory_source_result",
        "memory_budget_snapshot",
        "memory_status_snapshot",
        "memory_compact_result",
        "memory_rebuild_index_result",
        "memory_sync_frame",
        "memory_sync_op",
        "memory_sync_status_snapshot",
        "css_sanitizer_rejection",
        "client_appearance_settings_file",
        "keybindings_file",
        "appearance_theme_read_result",
        "appearance_theme_set_input",
        "appearance_theme_set_result",
        "machine_color_set_input",
        "machine_color_set_result",
        "reply_address",
        "slack_auth_mode",
        "slack_bot_binding",
        "slack_channel_scope",
        "slack_connection_config",
        "slack_connection_status",
        "slack_delivery_error",
        "slack_lease_state",
        "slack_outbox_entry",
        "slack_outbox_status",
        "slack_tool_opt_ins",
        "channel_platform",
        "channel_connection_mode",
        "channel_connection_status",
        "channel_auth_mode",
        "channel_scope",
        "channel_bot_binding",
        "channel_attachment_capability",
        "channel_connection_config",
        "channel_credentials_input",
        "channel_linked_user_view",
        "channel_link_code_view",
        "channel_scope_option",
        "channel_ping_view",
        "channel_oauth_start_result",
        "channel_oauth_complete_input",
        "bot_channel_op",
        "bot_channel_result",
        "owner_profile",
        "account_state",
        "entitlement_snapshot",
        "early_access_state",
        "early_access_redeem_request",
        "early_access_redeem_result",
        "connect_status",
        "connect_invite",
        "guest_share_record",
        "guest_share_create_input",
        "guest_share_snapshot_view",
        "webhook_ingress_config",
        "webhook_ingress_decision",
        "memory_dream_report",
        "memory_dream_pending_approval",
        "turn_memory_receipt",
        "bot_note_search_result",
        "code_run_request",
        "code_run_limits_input",
        "provider_code_mode",
        "code_cell_approval_meta",
        "sidecar_slot_state",
        "sidecar_backpressure_policy",
        "sidecar_slot_summary",
        "sidecar_event_envelope",
        "sidecar_outbound_message",
        "sidecar_health_payload",
        "dev_import_status",
        "dev_import_section_status",
        "dev_import_report",
        "goat1_import_problem",
        "goat1_import_report",
        "git_pull_request",
        "git_pull_result",
        "mcp_oauth_status_response",
        "mcp_oauth_login_request",
        "mcp_oauth_login_response",
        "mcp_oauth_revoke_request",
        "mcp_oauth_error_body",
        "thread_card_pull_request",
        "proactive_bot_settings",
        "proactive_action",
        "proactive_action_result",
        "proactive_status_snapshot",
        "proactive_briefing",
        "proactive_draft",
        "proactive_audit_entry",
        "live_voice_session_start_request",
        "live_voice_session_start_response",
        "live_voice_barge_in_request",
        "live_voice_barge_in_response",
        "live_voice_capabilities_snapshot",
        "live_voice_server_event",
        "dictation_stealth_handoff_result",
        "skill_modification_proposal",
        "skill_approval_reply",
        "skill_approval_tombstone",
        "skill_approval_commit_outcome",
        "genui_card_spec",
        "genui_node",
        "genui_state_binding",
        "genui_intent",
        "codex_hooks_request",
        "codex_hooks_result",
        "connector_manifest_record",
        "bot_connector_bindings",
        "standing_grant_record",
        "starter_catalog_entry",
        "connector_failure_hint",
        "connector_approval_preview",
        "connectors_snapshot",
        "connector_approval_decision_request",
        "approval_origin",
    ] {
        read_tree(&base, &base.join(root), &mut files)?;
    }
    let mut fixtures = Vec::new();
    for (path, text) in files {
        let (root, file) = path
            .split_once('/')
            .ok_or_else(|| format!("invalid fixture path: {path}"))?;
        let name = file
            .strip_suffix(".json")
            .ok_or_else(|| format!("invalid fixture path: {path}"))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
        fixtures.push(Fixture {
            root: root.into(),
            name: name.into(),
            value: value.clone(),
        });
        if root == "log_line" {
            let mut event = value.clone();
            for key in ["v", "seq", "at"] {
                event
                    .as_object_mut()
                    .ok_or("line is not an object")?
                    .remove(key);
            }
            fixtures.push(Fixture {
                root: "log_event".into(),
                name: name.into(),
                value: event,
            });
            if value["type"] == "item.completed" {
                let item = value["item"].clone();
                let mut body = item.clone();
                for key in [
                    "id",
                    "threadId",
                    "runId",
                    "providerThreadId",
                    "providerTurnId",
                    "nativeItemRef",
                    "parentItemId",
                    "ordinal",
                    "status",
                    "title",
                    "startedAt",
                    "completedAt",
                    "updatedAt",
                ] {
                    body.as_object_mut()
                        .ok_or("item is not an object")?
                        .remove(key);
                }
                fixtures.push(Fixture {
                    root: "turn_item".into(),
                    name: name.into(),
                    value: item,
                });
                fixtures.push(Fixture {
                    root: "turn_item_body".into(),
                    name: name.into(),
                    value: body,
                });
            }
            if value["type"] == "checkpoint" {
                for root in ["fold", "thread_card"] {
                    let key = if root == "fold" { "fold" } else { "card" };
                    fixtures.push(Fixture {
                        root: root.into(),
                        name: format!("checkpoint_{name}"),
                        value: value[key].clone(),
                    });
                }
            }
        }
    }
    fixtures.sort_by(|a, b| (&a.root, &a.name).cmp(&(&b.root, &b.name)));
    Ok(fixtures)
}

fn fixture_type(root: &str) -> String {
    root.split('_')
        .map(|part| match part {
            // Acronyms the generated type names keep in their own casing (McpOAuthLoginRequest, GenUiCardSpec).
            "oauth" => "OAuth".to_owned(),
            "genui" => "GenUi".to_owned(),
            _ => {
                let mut c = part.chars();
                c.next()
                    .map(|first| first.to_ascii_uppercase().to_string() + c.as_str())
                    .unwrap_or_default()
            }
        })
        .collect()
}

/// Render named fixture constants with TypeScript compile-time wire shape checks.
pub fn render_fixture_module(fixtures: &[Fixture]) -> String {
    let mut roots = std::collections::BTreeSet::new();
    for fixture in fixtures {
        roots.insert(fixture_type(&fixture.root));
    }
    let mut out = String::from(HEADER);
    out.push_str(&format!(
        "import type {{ {} }} from \"../src/index.ts\";\n\n",
        roots.into_iter().collect::<Vec<_>>().join(", ")
    ));
    for fixture in fixtures {
        out.push_str(&format!(
            "export const {}__{} = {} satisfies {};\n\n",
            fixture.root,
            fixture.name,
            // Sorted: serde_json key order depends on workspace features (agent-client-protocol
            // enables preserve_order), and the committed module must not.
            serde_json::to_string_pretty(&sorted(fixture.value.clone())).expect("fixture JSON"),
            fixture_type(&fixture.root)
        ));
    }
    out
}
