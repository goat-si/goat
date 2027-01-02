//! Borrowed `HostFrame::HostStatus` serializer to avoid cloning snapshot collections on every push.

use std::collections::HashSet;

use serde::Serialize;

pub(super) const PULL_REQUEST_METHODS: &[&str] = &[
    "pull_request_list",
    "pull_request_search",
    "pull_request_get",
    "thread_pull_request",
    "link_thread_pull_request",
    "unlink_thread_pull_request",
    "subscribe_pull_request",
    "pull_request_capabilities",
    "pull_request_run_action",
    "pull_request_update",
    "pull_request_comment",
    "pull_request_update_comment",
    "pull_request_submit_review",
    "pull_request_reply_thread",
    "pull_request_set_thread_resolution",
    "pull_request_set_reaction",
    "pull_request_set_file_viewed",
    "pull_request_reviewer_candidates",
    "pull_request_request_reviewers",
    "pull_request_assignee_candidates",
    "pull_request_milestone_candidates",
    "pull_request_set_milestone",
    "pull_request_set_assignees",
    "pull_request_label_candidates",
    "pull_request_base_candidates",
    "pull_request_set_labels",
    "pull_request_check_log",
    "pull_request_workflow_runs",
    "pull_request_deployments",
    "issue_get",
    "issue_write",
    "pull_request_timeline",
    "pull_request_viewed_files",
    "pull_request_diff",
    "pull_request_diff_file_contents",
    "pull_request_diff_merge_proof",
    "pull_request_linked_threads",
    "git_prepare_pull_request_thread",
    "pull_request_list_filters",
    "git_create_pr_base",
    "git_repository_parent",
    "git_create_pr_fork",
    "pull_request_list_advanced_filters_v2",
    "pull_request_list_involvement",
    "issue_comments",
    "issue_search",
    "git_create_pr_templates",
];

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn serialize_provider_routes<S: serde::Serializer>(
    value: &[goat2_contracts::ProviderRouteHealth],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if value.len() > goat2_contracts::MAX_PROVIDER_ROUTES {
        return Err(serde::ser::Error::custom("too many provider routes"));
    }
    let mut seen = HashSet::with_capacity(value.len());
    if !value.iter().all(|r| seen.insert(&r.provider_instance_id)) {
        return Err(serde::ser::Error::custom("duplicate provider route"));
    }
    value.serialize(serializer)
}

/// Borrowed wire mirror of `HostFrame::HostStatus` (exact field order and skip rules).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostStatusFrame<'a> {
    #[serde(rename = "type")]
    pub(super) kind: &'static str,
    pub(super) sub_id: &'a str,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub(super) contracts_version: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) git_text_generation: bool,
    pub(super) pressure: &'a goat2_contracts::HostPressure,
    pub(super) disk: &'a goat2_contracts::HostDiskPressure,
    pub(super) admission: &'a goat2_contracts::HostAdmission,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(super) folders_not_responding: &'a [goat2_contracts::HostFolderNotResponding],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) phones: Option<goat2_contracts::PhoneCapacity>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) workspace_files_thread_scope: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_panels: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_mark_read: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) mark_read_many: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) read_attended: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_thread_commands: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_model_policy: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_chat_tabs: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) quoted_reply: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) remote_bot_revision: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_delete_archive: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) multi_folder_threads: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_side_chat_fork: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) checkpoint_restore_plan: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_more_thread_commands: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_thread_workspace: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_remove_worktree: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_worktree_scripts: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_conversation_branching: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) storage_cleanup_background: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_merge_and_receipts: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) soft_delete_receipts: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_settings: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_provider_setup: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_provider_flows: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) secret_intake: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_vault: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) machine_check: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) secret_providers: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) project_servers: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_storage: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_source_control: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_computer_use: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_devices: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_memory: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_bots: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_routines: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) execution_machine_defaults: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_secrets: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) vault_items: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_fleet_routing: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_usage_ledger: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_skills_mcp: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_mcp_edit: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) keybindings: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) appearance_sync: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) appearance_review: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) theme_studio: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) storage_measure: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) storage_compact: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_secret_answers: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) decision_free_text: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) push: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) launch_pages: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) cross_machine_launch_pages: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) descendant_pages: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) zero_idle_bootstrap: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) fleet_thread_pages: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) archived_pages: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_assets: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_skills: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_projects: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) checkpoint_revert_markers: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_preview: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) fleet_usage: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) keep_awake_while_agents_work: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) artifacts: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_artifacts: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) artifact_library: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_artifact_library: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) artifact_shares: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) artifact_ai: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) thread_groups: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) external_jobs: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) codex_hooks: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) board_ws: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) mobile_routine_crud: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) board_ws_v2: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) board_resolve: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_board: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) lan_connections: Option<&'a goat2_contracts::LanConnectionsStatus>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) computer_use_apps: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) desktop_apps: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) computer_use_permissions: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) computer_use_permission_guide: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) screen_relay: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) screen_relay_cap_update: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) screen_relay_owner_metadata: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) screen_relay_refusal_diagnostic: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) screen_relay_ready: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) forge: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) vcs_live_status: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) thread_pr_tracking: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) git_pull: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) secrets: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) slack_channel: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_channels: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) sidecars: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_thread_context: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_stall_alerts: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_stall_stop: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_work_ledger: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) ssh_connect: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_proposals: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) tailnet_peers: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) code_join: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) machine_invite: bool,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(super) code_joins: &'a [goat2_contracts::CodeJoinRequest],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(super) account_join_approvals: &'a [goat2_contracts::AccountJoinApprovalRequest],
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) phone_account_admits_push: bool,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(super) phone_account_admits: &'a [goat2_contracts::PhoneAccountAdmitRequest],
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) phone_sign_key_binds_push: bool,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(super) phone_sign_key_binds: &'a [goat2_contracts::PendingPhoneSignKeyBind],
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_tools: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_skills_denylist: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_turn_economy: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) bot_cache_keepwarm: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pool_owner: Option<&'a goat2_contracts::PoolOwner>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pool_main: Option<&'a goat2_contracts::PoolMainBot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pool_brain: Option<&'a goat2_contracts::PoolBrainStatus>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) machine_identity: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) thread_find: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) conversation_branching: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) multi_account_settings: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) cloud_agents: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) dev_import: Option<&'a goat2_contracts::DevImportStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) vault_fence: Option<&'a goat2_contracts::VaultFenceHostStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) vault_lock: Option<goat2_contracts::VaultLockStatus>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(super) pull_request_methods: &'static [&'static str],
    #[serde(
        skip_serializing_if = "<[_]>::is_empty",
        serialize_with = "serialize_provider_routes"
    )]
    pub(super) provider_routes: &'a [goat2_contracts::ProviderRouteHealth],
}

// Compile-time exhaustiveness guard: adding or renaming any field on HostFrame::HostStatus
// fails compilation here until HostStatusFrame above is updated to match.
const _: fn(&goat2_contracts::HostFrame) = |frame| {
    if let goat2_contracts::HostFrame::HostStatus {
        sub_id: _,
        contracts_version: _,
        git_text_generation: _,
        pressure: _,
        disk: _,
        admission: _,
        folders_not_responding: _,
        phones: _,
        workspace_files_thread_scope: _,
        remote_panels: _,
        remote_mark_read: _,
        mark_read_many: _,
        read_attended: _,
        remote_thread_commands: _,
        bot_model_policy: _,
        bot_chat_tabs: _,
        quoted_reply: _,
        remote_bot_revision: _,
        remote_delete_archive: _,
        multi_folder_threads: _,
        remote_side_chat_fork: _,
        checkpoint_restore_plan: _,
        remote_more_thread_commands: _,
        remote_thread_workspace: _,
        remote_remove_worktree: _,
        remote_worktree_scripts: _,
        remote_conversation_branching: _,
        storage_cleanup_background: _,
        remote_merge_and_receipts: _,
        soft_delete_receipts: _,
        remote_settings: _,
        remote_provider_setup: _,
        remote_provider_flows: _,
        secret_intake: _,
        remote_vault: _,
        machine_check: _,
        secret_providers: _,
        project_servers: _,
        remote_storage: _,
        remote_source_control: _,
        remote_computer_use: _,
        remote_devices: _,
        remote_memory: _,
        remote_bots: _,
        remote_routines: _,
        execution_machine_defaults: _,
        remote_secrets: _,
        vault_items: _,
        remote_fleet_routing: _,
        remote_usage_ledger: _,
        remote_skills_mcp: _,
        remote_mcp_edit: _,
        keybindings: _,
        appearance_sync: _,
        appearance_review: _,
        theme_studio: _,
        storage_measure: _,
        storage_compact: _,
        remote_secret_answers: _,
        decision_free_text: _,
        push: _,
        launch_pages: _,
        cross_machine_launch_pages: _,
        descendant_pages: _,
        zero_idle_bootstrap: _,
        fleet_thread_pages: _,
        archived_pages: _,
        remote_assets: _,
        remote_skills: _,
        remote_projects: _,
        checkpoint_revert_markers: _,
        remote_preview: _,
        fleet_usage: _,
        keep_awake_while_agents_work: _,
        artifacts: _,
        remote_artifacts: _,
        artifact_library: _,
        remote_artifact_library: _,
        artifact_shares: _,
        artifact_ai: _,
        thread_groups: _,
        external_jobs: _,
        codex_hooks: _,
        board_ws: _,
        mobile_routine_crud: _,
        board_ws_v2: _,
        board_resolve: _,
        remote_board: _,
        lan_connections: _,
        computer_use_apps: _,
        desktop_apps: _,
        computer_use_permissions: _,
        computer_use_permission_guide: _,
        screen_relay: _,
        screen_relay_cap_update: _,
        screen_relay_owner_metadata: _,
        screen_relay_refusal_diagnostic: _,
        screen_relay_ready: _,
        forge: _,
        vcs_live_status: _,
        thread_pr_tracking: _,
        git_pull: _,
        secrets: _,
        slack_channel: _,
        bot_channels: _,
        sidecars: _,
        remote_thread_context: _,
        bot_stall_alerts: _,
        bot_stall_stop: _,
        bot_work_ledger: _,
        ssh_connect: _,
        bot_proposals: _,
        tailnet_peers: _,
        code_join: _,
        machine_invite: _,
        code_joins: _,
        account_join_approvals: _,
        phone_account_admits_push: _,
        phone_account_admits: _,
        phone_sign_key_binds_push: _,
        phone_sign_key_binds: _,
        bot_tools: _,
        bot_skills_denylist: _,
        bot_turn_economy: _,
        bot_cache_keepwarm: _,
        pool_owner: _,
        pool_main: _,
        pool_brain: _,
        machine_identity: _,
        thread_find: _,
        conversation_branching: _,
        multi_account_settings: _,
        cloud_agents: _,
        dev_import: _,
        vault_fence: _,
        vault_lock: _,
        pull_request_methods: _,
        provider_routes: _,
    } = frame
    {}
};
