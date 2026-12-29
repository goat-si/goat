mod common;

#[path = "common/secret_envelope.rs"]
mod secret_envelope;

use goat2_contracts::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeSet;

fn roundtrip<T: DeserializeOwned + Serialize>(value: Value) -> Result<Value, String> {
    let parsed: T = serde_json::from_value(value).map_err(|e| e.to_string())?;
    serde_json::to_value(parsed).map_err(|e| e.to_string())
}

fn decode(root: &str, value: Value) -> Result<Value, String> {
    match root {
        "mesh_cache" => roundtrip::<MeshCache>(value),
        "mesh_cache_entry" => roundtrip::<MeshCacheEntry>(value),
        "thread_start_mcp_input" => roundtrip::<ThreadStartMcpInput>(value),
        "thread_start_mcp_result" => roundtrip::<ThreadStartMcpResult>(value),
        "thread_launch_mcp_input" => roundtrip::<ThreadLaunchMcpInput>(value),
        "thread_launch_mcp_result" => roundtrip::<ThreadLaunchMcpResult>(value),
        "thread_list_mcp_input" => roundtrip::<ThreadListMcpInput>(value),
        "thread_reply_wait" => roundtrip::<ThreadReplyWait>(value),
        "thread_reply_outcome" => roundtrip::<ThreadReplyOutcome>(value),
        "thread_replies_snapshot" => roundtrip::<ThreadRepliesSnapshot>(value),
        "thread_replies_inbox" => roundtrip::<ThreadRepliesInbox>(value),
        "external_job" => roundtrip::<ExternalJob>(value),
        "external_job_list_page" => roundtrip::<ExternalJobListPage>(value),
        "external_job_detail" => roundtrip::<ExternalJobDetail>(value),
        "external_job_action_result" => roundtrip::<ExternalJobActionResult>(value),
        "origin_client" => roundtrip::<OriginClient>(value),
        "thread_group" => roundtrip::<ThreadGroup>(value),
        "thread_group_create_input" => roundtrip::<ThreadGroupCreateInput>(value),
        "thread_group_list_input" => roundtrip::<ThreadGroupListInput>(value),
        "thread_group_read_input" => roundtrip::<ThreadGroupReadInput>(value),
        "thread_group_update_input" => roundtrip::<ThreadGroupUpdateInput>(value),
        "thread_group_delete_input" => roundtrip::<ThreadGroupDeleteInput>(value),
        "thread_group_delete_result" => roundtrip::<ThreadGroupDeleteResult>(value),
        "thread_group_list_result" => roundtrip::<ThreadGroupListResult>(value),
        "thread_group_spawn_input" => roundtrip::<ThreadGroupSpawnInput>(value),
        "thread_group_spawn_result" => roundtrip::<ThreadGroupSpawnResult>(value),
        "thread_force_stop_input" => roundtrip::<ThreadForceStopInput>(value),
        "thread_force_stop_result" => roundtrip::<ThreadForceStopResult>(value),
        "review_findings_record_mcp_input" => roundtrip::<ReviewFindingsRecordMcpInput>(value),
        "review_findings_record_mcp_result" => roundtrip::<ReviewFindingsRecordMcpResult>(value),
        "pull_request_action_mcp_input" => roundtrip::<PullRequestActionMcpInput>(value),
        "pull_request_action_mcp_result" => roundtrip::<PullRequestActionMcpResult>(value),
        "pull_request_create_mcp_input" => roundtrip::<PullRequestCreateMcpInput>(value),
        "pull_request_create_mcp_result" => roundtrip::<PullRequestCreateMcpResult>(value),
        "direct_route" => roundtrip::<DirectRoute>(value),
        "host_engine_group" => roundtrip::<HostEngineGroup>(value),
        "machine_ref" => roundtrip::<MachineRef>(value),
        "machine_decommission_record" => roundtrip::<MachineDecommissionRecord>(value),
        "machine_decommission_options" => roundtrip::<MachineDecommissionOptions>(value),
        "machine_status" => roundtrip::<MachineStatus>(value),
        "host_sample" => roundtrip::<HostSample>(value),
        "fleet_machine_work" => roundtrip::<FleetMachineWork>(value),
        "fleet_agent_work" => roundtrip::<FleetAgentWork>(value),
        "fleet_machine" => roundtrip::<FleetMachine>(value),
        "fleet_snapshot" => roundtrip::<FleetSnapshot>(value),
        "fleet_relay_usage" => roundtrip::<FleetRelayUsage>(value),
        "fleet_alert" => roundtrip::<FleetAlert>(value),
        "automatic_update_window" => roundtrip::<AutomaticUpdateWindow>(value),
        "project_server_ref" => roundtrip::<ProjectServerRef>(value),
        "thread_cleanup_target" => roundtrip::<ThreadCleanupTarget>(value),
        "thread_cleanup_state" => roundtrip::<ThreadCleanupState>(value),
        "thread_cleanup_reason" => roundtrip::<ThreadCleanupReason>(value),
        "thread_cleanup_folder" => roundtrip::<ThreadCleanupFolder>(value),
        "thread_cleanup_item" => roundtrip::<ThreadCleanupItem>(value),
        "thread_cleanup_result" => roundtrip::<ThreadCleanupResult>(value),
        "storage_cleanup_settings" => roundtrip::<StorageCleanupSettings>(value),
        "storage_cleanup_report" => roundtrip::<StorageCleanupReport>(value),
        "storage_cleanup_run" => roundtrip::<StorageCleanupRun>(value),
        "thread_workspace_status" => roundtrip::<ThreadWorkspaceStatus>(value),
        "thread_workspace_restore_result" => roundtrip::<ThreadWorkspaceRestoreResult>(value),
        "worktree_cleanup_preview" => roundtrip::<WorktreeCleanupPreview>(value),
        "worktree_snapshot" => roundtrip::<WorktreeSnapshot>(value),
        "worktree_inventory" => roundtrip::<WorktreeInventory>(value),
        "worktree_inventory_row" => roundtrip::<WorktreeInventoryRow>(value),
        "worktree_inventory_thread" => roundtrip::<WorktreeInventoryThread>(value),
        "worktree_inventory_cleanup" => roundtrip::<WorktreeInventoryCleanup>(value),
        "worktree_snapshot_row" => roundtrip::<WorktreeSnapshotRow>(value),
        "worktree_removal" => roundtrip::<WorktreeRemoval>(value),
        "thread_workspace_restore_failure" => roundtrip::<ThreadWorkspaceRestoreFailure>(value),
        "worktree_cleanup" => roundtrip::<WorktreeCleanup>(value),
        "worktree_cleanup_rules" => roundtrip::<WorktreeCleanupRules>(value),
        "worktree_cleanup_patch" => roundtrip::<WorktreeCleanupPatch>(value),
        "storage_cleanup_settings_patch" => roundtrip::<StorageCleanupSettingsPatch>(value),
        "storage_cleanup_report_entry" => roundtrip::<StorageCleanupReportEntry>(value),
        "phone_row" => roundtrip::<PhoneRow>(value),
        "phone_invite" => roundtrip::<PhoneInvite>(value),
        "phone_trust_level" => roundtrip::<PhoneTrustLevel>(value),
        "temporary_web_session_row" => roundtrip::<TemporaryWebSessionRow>(value),
        "temporary_web_session_alert" => roundtrip::<TemporaryWebSessionAlert>(value),
        "attachment_upload_request" => roundtrip::<AttachmentUploadRequest>(value),
        "attachment_upload_url" => roundtrip::<AttachmentUploadUrl>(value),
        "computer_use_permissions" => roundtrip::<ComputerUsePermissions>(value),
        "fleet_summary" => roundtrip::<FleetSummary>(value),
        "fleet_machine_summary" => roundtrip::<FleetMachineSummary>(value),
        "mesh_hello" => roundtrip::<MeshHello>(value),
        "peer_frame" => roundtrip::<PeerFrame>(value),
        "host_json_file" => roundtrip::<HostJsonFile>(value),
        "server_owner_log_line" => roundtrip::<ServerOwnerLogLine>(value),
        "log_line" => roundtrip::<LogLine>(value),
        "log_event" => roundtrip::<LogEvent>(value),
        "log_header" => roundtrip::<LogHeader>(value),
        "turn_item" => roundtrip::<TurnItem>(value),
        "turn_item_body" => roundtrip::<TurnItemBody>(value),
        "client_frame" => roundtrip::<ClientFrame>(value),
        "host_frame" => roundtrip::<HostFrame>(value),
        "host_pressure_reason" => roundtrip::<HostPressureReason>(value),
        "provider_route_health" => roundtrip::<ProviderRouteHealth>(value),
        "host_pressure" => roundtrip::<HostPressure>(value),
        "host_disk_pressure" => roundtrip::<HostDiskPressure>(value),
        "host_admission" => roundtrip::<HostAdmission>(value),
        "provider_capabilities" => roundtrip::<ProviderCapabilities>(value),
        "thread_card" => roundtrip::<ThreadCard>(value),
        "card_file" => roundtrip::<CardFile>(value),
        "fold" => roundtrip::<Fold>(value),
        "bot_profile" => roundtrip::<BotProfile>(value),
        "bot_proposal" => roundtrip::<BotProposal>(value),
        "channel_attention_event" => roundtrip::<ChannelAttentionEvent>(value),
        "decision_answer_input" => roundtrip::<DecisionAnswerInput>(value),
        "decision_escalate_input" => roundtrip::<DecisionEscalateInput>(value),
        "decision_item" => roundtrip::<DecisionItem>(value),
        "decision_request_input" => roundtrip::<DecisionRequestInput>(value),
        "device_settings" => roundtrip::<DeviceSettings>(value),
        "cloud_agent_request" => roundtrip::<CloudAgentRequest>(value),
        "cloud_agent_result" => roundtrip::<CloudAgentResult>(value),
        "provider_probe_result" => roundtrip::<ProviderProbeResult>(value),
        "server_provider_entry" => roundtrip::<ServerProviderEntry>(value),
        "goat_project_file" => roundtrip::<GoatProjectFile>(value),
        "host_settings_file" => roundtrip::<HostSettingsFile>(value),
        "projects_file" => roundtrip::<ProjectsFile>(value),
        "project" => roundtrip::<Project>(value),
        "project_clone_input" => roundtrip::<ProjectCloneInput>(value),
        "project_clone_result" => roundtrip::<ProjectCloneResult>(value),
        "project_clone_snapshot" => roundtrip::<ProjectCloneSnapshot>(value),
        "project_clone_started" => roundtrip::<ProjectCloneStarted>(value),
        "project_clone_action_result" => roundtrip::<ProjectCloneActionResult>(value),
        "project_create_input" => roundtrip::<ProjectCreateInput>(value),
        "project_create_result" => roundtrip::<ProjectCreateResult>(value),
        "project_delete_input" => roundtrip::<ProjectDeleteInput>(value),
        "project_opened" => roundtrip::<ProjectOpened>(value),
        "project_list_input" => roundtrip::<ProjectListInput>(value),
        "project_list_result" => roundtrip::<ProjectListResult>(value),
        "project_read_input" => roundtrip::<ProjectReadInput>(value),
        "project_read_result" => roundtrip::<ProjectReadResult>(value),
        "project_search_entries_input" => roundtrip::<ProjectSearchEntriesInput>(value),
        "project_search_entries_result" => roundtrip::<ProjectSearchEntriesResult>(value),
        "project_search_contents_input" => roundtrip::<ProjectSearchContentsInput>(value),
        "project_search_contents_result" => roundtrip::<ProjectSearchContentsResult>(value),
        "project_entries_failure" => roundtrip::<ProjectEntriesFailure>(value),
        "project_update_input" => roundtrip::<ProjectUpdateInput>(value),
        "agent_cursor_snapshot" => roundtrip::<AgentCursorSnapshot>(value),
        "host_cursor_frame" => roundtrip::<HostCursorFrame>(value),
        "diff_scope" => roundtrip::<DiffScope>(value),
        "engine_diagnosis" => roundtrip::<EngineDiagnosis>(value),
        "provider_usage_snapshot" => roundtrip::<ProviderUsageSnapshot>(value),
        "usage_ledger_snapshot" => roundtrip::<UsageLedgerSnapshot>(value),
        "pull_request_permissions_result" => roundtrip::<PullRequestPermissionsResult>(value),
        "issue_write_input" => roundtrip::<IssueWriteInput>(value),
        "issue_write_result" => roundtrip::<IssueWriteResult>(value),
        "pull_request_action_input" => roundtrip::<PullRequestActionInput>(value),
        "pull_request_update_input" => roundtrip::<PullRequestUpdateInput>(value),
        "pull_request_comment_input" => roundtrip::<PullRequestCommentInput>(value),
        "pull_request_comment_update_input" => roundtrip::<PullRequestCommentUpdateInput>(value),
        "pull_request_submit_review_input" => roundtrip::<PullRequestSubmitReviewInput>(value),
        "pull_request_thread_reply_input" => roundtrip::<PullRequestThreadReplyInput>(value),
        "pull_request_thread_resolution_input" => {
            roundtrip::<PullRequestThreadResolutionInput>(value)
        }
        "pull_request_reaction_input" => roundtrip::<PullRequestReactionInput>(value),
        "pull_request_file_viewed_input" => roundtrip::<PullRequestFileViewedInput>(value),
        "pull_request_reviewer_candidates_input" => {
            roundtrip::<PullRequestReviewerCandidatesInput>(value)
        }
        "pull_request_reviewer_request_input" => {
            roundtrip::<PullRequestReviewerRequestInput>(value)
        }
        "pull_request_label_change_input" => roundtrip::<PullRequestLabelChangeInput>(value),
        "pull_request_assignee_candidates_input" => {
            roundtrip::<PullRequestAssigneeCandidatesInput>(value)
        }
        "pull_request_assignee_change_input" => roundtrip::<PullRequestAssigneeChangeInput>(value),
        "pull_request_reviewer_candidate_list" => {
            roundtrip::<PullRequestReviewerCandidateList>(value)
        }
        "pull_request_label_candidate_list" => roundtrip::<PullRequestLabelCandidateList>(value),
        "pull_request_assignee_candidate_list" => {
            roundtrip::<PullRequestAssigneeCandidateList>(value)
        }
        "pull_request_milestone_candidates_input" => {
            roundtrip::<PullRequestMilestoneCandidatesInput>(value)
        }
        "pull_request_milestone_change_input" => {
            roundtrip::<PullRequestMilestoneChangeInput>(value)
        }
        "pull_request_milestone_candidate_list" => {
            roundtrip::<PullRequestMilestoneCandidateList>(value)
        }
        "pull_request_detail_tab" => roundtrip::<PullRequestDetailTab>(value),
        "pull_request_list_state" => roundtrip::<PullRequestListState>(value),
        "pull_request_involvement" => roundtrip::<PullRequestInvolvement>(value),
        "pull_request_list_cursor" => roundtrip::<PullRequestListCursor>(value),
        "pull_request_list_result" => roundtrip::<PullRequestListResult>(value),
        "pull_request_summary" => roundtrip::<PullRequestSummary>(value),
        "thread_card_pull_request" => roundtrip::<ThreadCardPullRequest>(value),
        "pull_request_ref" => roundtrip::<PullRequestRef>(value),
        "pull_request_detail" => roundtrip::<PullRequestDetail>(value),
        "issue_detail" => roundtrip::<IssueDetail>(value),
        "issue_comment_page" => roundtrip::<IssueCommentPage>(value),
        "issue_search_page" => roundtrip::<IssueSearchPage>(value),
        "issue_list_item" => roundtrip::<IssueListItem>(value),
        "required_check_policy_state" => roundtrip::<RequiredCheckPolicyState>(value),
        "required_check_context" => roundtrip::<RequiredCheckContext>(value),
        "required_check_app" => roundtrip::<RequiredCheckApp>(value),
        "required_check_policy" => roundtrip::<RequiredCheckPolicy>(value),
        "pull_request_merge_queue_removal" => roundtrip::<PullRequestMergeQueueRemoval>(value),
        "pull_request_merge_queue" => roundtrip::<PullRequestMergeQueue>(value),
        "pull_request_closing_issue" => roundtrip::<PullRequestClosingIssue>(value),
        "pull_request_closing_issues" => roundtrip::<PullRequestClosingIssues>(value),
        "pull_request_check" => roundtrip::<PullRequestCheck>(value),
        "pull_request_reaction_content" => roundtrip::<PullRequestReactionContent>(value),
        "pull_request_comment_kind" => roundtrip::<PullRequestCommentKind>(value),
        "pull_request_diff_side" => roundtrip::<PullRequestDiffSide>(value),
        "pull_request_change_type" => roundtrip::<PullRequestChangeType>(value),
        "pull_request_reaction" => roundtrip::<PullRequestReaction>(value),
        "pull_request_comment" => roundtrip::<PullRequestComment>(value),
        "pull_request_thread_comment" => roundtrip::<PullRequestThreadComment>(value),
        "pull_request_review_thread" => roundtrip::<PullRequestReviewThread>(value),
        "pull_request_overview_thread" => roundtrip::<PullRequestOverviewThread>(value),
        "pull_request_commit" => roundtrip::<PullRequestCommit>(value),
        "pull_request_activity" => roundtrip::<PullRequestActivity>(value),
        "pull_request_diff_revision" => roundtrip::<PullRequestDiffRevision>(value),
        "pull_request_read_args" => roundtrip::<PullRequestReadArgs>(value),
        "pull_request_diff_args" => roundtrip::<PullRequestDiffArgs>(value),
        "git_prepare_pull_request_thread_args" => {
            roundtrip::<GitPreparePullRequestThreadArgs>(value)
        }
        "pull_request_omitted_file_stat" => roundtrip::<PullRequestOmittedFileStat>(value),
        "pull_request_diff_result" => roundtrip::<PullRequestDiffResult>(value),
        "pull_request_diff_file_contents_args" => {
            roundtrip::<PullRequestDiffFileContentsArgs>(value)
        }
        "pull_request_diff_file_contents_result" => {
            roundtrip::<PullRequestDiffFileContentsResult>(value)
        }
        "pull_request_linked_thread" => roundtrip::<PullRequestLinkedThread>(value),
        "pull_request_linked_threads" => roundtrip::<PullRequestLinkedThreads>(value),
        "merge_capabilities" => roundtrip::<MergeCapabilities>(value),
        "forge_provider_status" => roundtrip::<ForgeProviderStatus>(value),
        "provider_auth" => roundtrip::<ProviderAuth>(value),
        "provider_account" => roundtrip::<ProviderAccount>(value),

        "right_panel_kind" => roundtrip::<RightPanelKind>(value),
        "screen_run_request" => roundtrip::<ScreenRunRequest>(value),
        "screen_run_result" => roundtrip::<ScreenRunResult>(value),
        "secret_request" => roundtrip::<SecretRequest>(value),
        "secret_request_answer_input" => roundtrip::<SecretRequestAnswerInput>(value),
        "secret_request_failure_reason" => roundtrip::<SecretRequestFailureReason>(value),
        "mcp_app_request_error_reason" => roundtrip::<McpAppRequestErrorReason>(value),
        "worktrees_directory_status" => roundtrip::<WorktreesDirectoryStatus>(value),
        "worktree_mcp_handoff_input" => roundtrip::<WorktreeMcpHandoffInput>(value),
        "worktree_mcp_handoff_result" => roundtrip::<WorktreeMcpHandoffResult>(value),
        "worktree_mcp_setup_script_status" => roundtrip::<WorktreeMcpSetupScriptStatus>(value),
        "worktree_mcp_continuation_status" => roundtrip::<WorktreeMcpContinuationStatus>(value),
        "worktree_mcp_status_result" => roundtrip::<WorktreeMcpStatusResult>(value),
        "worktree_mcp_failure" => roundtrip::<WorktreeMcpFailure>(value),
        "worktree_mcp_bound_thread" => roundtrip::<WorktreeMcpBoundThread>(value),
        "worktree_mcp_inventory_entry" => roundtrip::<WorktreeMcpInventoryEntry>(value),
        "worktree_mcp_inventory_input" => roundtrip::<WorktreeMcpInventoryInput>(value),
        "worktree_mcp_inventory_result" => roundtrip::<WorktreeMcpInventoryResult>(value),
        "worktree_mcp_remove_input" => roundtrip::<WorktreeMcpRemoveInput>(value),
        "worktree_mcp_remove_result" => roundtrip::<WorktreeMcpRemoveResult>(value),
        "worktree_mcp_cleanup_input" => roundtrip::<WorktreeMcpCleanupInput>(value),
        "worktree_mcp_cleanup_entry" => roundtrip::<WorktreeMcpCleanupEntry>(value),
        "worktree_mcp_cleanup_result" => roundtrip::<WorktreeMcpCleanupResult>(value),
        "thread_organize_input" => roundtrip::<ThreadOrganizeInput>(value),
        "thread_organize_result" => roundtrip::<ThreadOrganizeResult>(value),
        "orchestrator_mcp_thread_search_input" => {
            roundtrip::<OrchestratorMcpThreadSearchInput>(value)
        }
        "orchestrator_mcp_thread_search_match" => {
            roundtrip::<OrchestratorMcpThreadSearchMatch>(value)
        }
        "orchestrator_mcp_thread_search_result" => {
            roundtrip::<OrchestratorMcpThreadSearchResult>(value)
        }
        "request_secret_input" => roundtrip::<RequestSecretInput>(value),
        "request_secret_result" => roundtrip::<RequestSecretResult>(value),
        "global_skills_inventory" => roundtrip::<GlobalSkillsInventory>(value),
        "desktop_apps_listing" => roundtrip::<DesktopAppsListing>(value),
        "mcp_server_config" => roundtrip::<McpServerConfig>(value),
        "mcp_server_input" => roundtrip::<McpServerInput>(value),
        "memory_file_entry" => roundtrip::<MemoryFileEntry>(value),
        "memory_file_document" => roundtrip::<MemoryFileDocument>(value),
        "memory_search_result" => roundtrip::<MemorySearchResult>(value),
        "memory_edit_result" => roundtrip::<MemoryEditResult>(value),
        "memory_remember_result" => roundtrip::<MemoryRememberResult>(value),
        "memory_forget_result" => roundtrip::<MemoryForgetResult>(value),
        "bot_memory_reset_result" => roundtrip::<BotMemoryResetResult>(value),
        "session_clear_reason" => roundtrip::<SessionClearReason>(value),
        "session_cleared" => roundtrip::<SessionCleared>(value),
        "session_cleared_result" => roundtrip::<SessionClearedResult>(value),
        "host_agent_load" => roundtrip::<HostAgentLoad>(value),
        "host_offload_decision" => roundtrip::<HostOffloadDecision>(value),
        "host_offload_recommendation" => roundtrip::<HostOffloadRecommendation>(value),
        "thread_offload_phase" => roundtrip::<ThreadOffloadPhase>(value),
        "thread_offload_result" => roundtrip::<ThreadOffloadResult>(value),
        "branch_execution_mode" => roundtrip::<BranchExecutionMode>(value),
        "pending_branch_carryover" => roundtrip::<PendingBranchCarryover>(value),
        "branch_fold_state" => roundtrip::<BranchFoldState>(value),
        "branch_switched" => roundtrip::<BranchSwitched>(value),
        "branch_switched_result" => roundtrip::<BranchSwitchedResult>(value),
        "memory_source_result" => roundtrip::<MemorySourceResult>(value),
        "memory_budget_snapshot" => roundtrip::<MemoryBudgetSnapshot>(value),
        "memory_status_snapshot" => roundtrip::<MemoryStatusSnapshot>(value),
        "memory_compact_result" => roundtrip::<MemoryCompactResult>(value),
        "memory_rebuild_index_result" => roundtrip::<MemoryRebuildIndexResult>(value),
        "memory_sync_frame" => roundtrip::<MemorySyncFrame>(value),
        "memory_sync_op" => roundtrip::<MemorySyncOp>(value),
        "memory_sync_status_snapshot" => roundtrip::<MemorySyncStatusSnapshot>(value),
        "css_sanitizer_rejection" => roundtrip::<CssSanitizerRejection>(value),
        "client_appearance_settings_file" => roundtrip::<ClientAppearanceSettingsFile>(value),
        "keybindings_file" => roundtrip::<KeybindingsFile>(value),
        "appearance_theme_read_result" => roundtrip::<AppearanceThemeReadResult>(value),
        "appearance_theme_set_input" => roundtrip::<AppearanceThemeSetInput>(value),
        "appearance_theme_set_result" => roundtrip::<AppearanceThemeSetResult>(value),
        "theme_background_upload_result" => roundtrip::<ThemeBackgroundUploadResult>(value),
        "theme_background_delete_result" => roundtrip::<ThemeBackgroundDeleteResult>(value),
        "theme_import_result" => roundtrip::<ThemeImportResult>(value),
        "open_vsx_search_result" => roundtrip::<OpenVsxSearchResult>(value),
        "open_vsx_import_result" => roundtrip::<OpenVsxImportResult>(value),
        "machine_color_set_input" => roundtrip::<MachineColorSetInput>(value),
        "machine_color_set_result" => roundtrip::<MachineColorSetResult>(value),
        "reply_address" => roundtrip::<ReplyAddress>(value),
        "slack_auth_mode" => roundtrip::<SlackAuthMode>(value),
        "slack_bot_binding" => roundtrip::<SlackBotBinding>(value),
        "slack_channel_scope" => roundtrip::<SlackChannelScope>(value),
        "slack_connection_config" => roundtrip::<SlackConnectionConfig>(value),
        "slack_connection_status" => roundtrip::<SlackConnectionStatus>(value),
        "slack_delivery_error" => roundtrip::<SlackDeliveryError>(value),
        "slack_lease_state" => roundtrip::<SlackLeaseState>(value),
        "slack_outbox_entry" => roundtrip::<SlackOutboxEntry>(value),
        "slack_outbox_status" => roundtrip::<SlackOutboxStatus>(value),
        "slack_tool_opt_ins" => roundtrip::<goat2_contracts::SlackToolOptIns>(value),
        "channel_platform" => roundtrip::<ChannelPlatform>(value),
        "channel_connection_mode" => roundtrip::<ChannelConnectionMode>(value),
        "channel_connection_status" => roundtrip::<ChannelConnectionStatus>(value),
        "channel_auth_mode" => roundtrip::<ChannelAuthMode>(value),
        "channel_scope" => roundtrip::<ChannelScope>(value),
        "channel_bot_binding" => roundtrip::<ChannelBotBinding>(value),
        "channel_attachment_capability" => roundtrip::<ChannelAttachmentCapability>(value),
        "channel_connection_config" => roundtrip::<ChannelConnectionConfig>(value),
        "channel_credentials_input" => roundtrip::<ChannelCredentialsInput>(value),
        "channel_linked_user_view" => roundtrip::<ChannelLinkedUserView>(value),
        "channel_link_code_view" => roundtrip::<ChannelLinkCodeView>(value),
        "channel_scope_option" => roundtrip::<ChannelScopeOption>(value),
        "channel_ping_view" => roundtrip::<ChannelPingView>(value),
        "channel_oauth_start_result" => roundtrip::<ChannelOAuthStartResult>(value),
        "channel_oauth_complete_input" => roundtrip::<ChannelOAuthCompleteInput>(value),
        "bot_channel_op" => roundtrip::<BotChannelOp>(value),
        "bot_channel_result" => roundtrip::<BotChannelResult>(value),
        "bot_api_op" => roundtrip::<goat2_contracts::bot_api::BotApiOp>(value),
        "bot_api_result" => roundtrip::<goat2_contracts::bot_api::BotApiResult>(value),
        "bot_api_post_request" => roundtrip::<goat2_contracts::bot_api::BotApiPostRequest>(value),
        "bot_api_message_response" => {
            roundtrip::<goat2_contracts::bot_api::BotApiMessageResponse>(value)
        }
        "owner_profile" => roundtrip::<OwnerProfile>(value),
        "account_state" => roundtrip::<AccountState>(value),
        "entitlement_snapshot" => roundtrip::<EntitlementSnapshot>(value),
        "early_access_state" => roundtrip::<EarlyAccessState>(value),
        "early_access_redeem_request" => roundtrip::<EarlyAccessRedeemRequest>(value),
        "early_access_redeem_result" => roundtrip::<EarlyAccessRedeemResult>(value),
        "connect_status" => roundtrip::<ConnectStatus>(value),
        "connect_invite" => roundtrip::<ConnectInvite>(value),
        "guest_share_record" => roundtrip::<GuestShareRecord>(value),
        "guest_share_create_input" => roundtrip::<GuestShareCreateInput>(value),
        "guest_share_snapshot_view" => roundtrip::<GuestShareSnapshotView>(value),
        "webhook_ingress_config" => roundtrip::<WebhookIngressConfig>(value),
        "webhook_ingress_decision" => roundtrip::<WebhookIngressDecision>(value),
        "memory_dream_report" => roundtrip::<MemoryDreamReport>(value),
        "memory_dream_pending_approval" => roundtrip::<MemoryDreamPendingApproval>(value),
        "turn_memory_receipt" => roundtrip::<TurnMemoryReceipt>(value),
        "bot_note_search_result" => roundtrip::<BotNoteSearchResult>(value),
        "code_run_request" => roundtrip::<CodeRunRequest>(value),
        "code_run_limits_input" => roundtrip::<CodeRunLimitsInput>(value),
        "provider_code_mode" => roundtrip::<ProviderCodeMode>(value),
        "code_cell_approval_meta" => roundtrip::<CodeCellApprovalMeta>(value),
        "sidecar_slot_state" => roundtrip::<SidecarSlotState>(value),
        "sidecar_backpressure_policy" => roundtrip::<SidecarBackpressurePolicy>(value),
        "sidecar_slot_summary" => roundtrip::<SidecarSlotSummary>(value),
        "sidecar_event_envelope" => roundtrip::<SidecarEventEnvelope>(value),
        "sidecar_outbound_message" => roundtrip::<SidecarOutboundMessage>(value),
        "sidecar_health_payload" => roundtrip::<SidecarHealthPayload>(value),
        "dev_import_status" => roundtrip::<DevImportStatus>(value),
        "dev_import_section_status" => roundtrip::<DevImportSectionStatus>(value),
        "dev_import_report" => roundtrip::<DevImportReport>(value),
        "goat1_import_problem" => roundtrip::<Goat1ImportProblem>(value),
        "goat1_import_report" => roundtrip::<Goat1ImportReport>(value),
        "codex_catalog_cursor" => roundtrip::<CodexCatalogCursor>(value),
        "codex_catalog_project" => roundtrip::<CodexCatalogProject>(value),
        "codex_catalog_thread" => roundtrip::<CodexCatalogThread>(value),
        "codex_catalog_left_out" => roundtrip::<CodexCatalogLeftOut>(value),
        "codex_catalog" => roundtrip::<CodexCatalog>(value),
        "codex_import_problem" => roundtrip::<CodexImportProblem>(value),
        "codex_import_problem_reason" => roundtrip::<CodexImportProblemReason>(value),
        "codex_import_report" => roundtrip::<CodexImportReport>(value),
        "git_pull_request" => roundtrip::<GitPullRequest>(value),
        "git_pull_result" => roundtrip::<GitPullResult>(value),
        "mcp_oauth_status_response" => roundtrip::<McpOAuthStatusResponse>(value),
        "mcp_oauth_login_request" => roundtrip::<McpOAuthLoginRequest>(value),
        "mcp_oauth_login_response" => roundtrip::<McpOAuthLoginResponse>(value),
        "mcp_oauth_revoke_request" => roundtrip::<McpOAuthRevokeRequest>(value),
        "mcp_oauth_error_body" => roundtrip::<McpOAuthErrorBody>(value),
        "proactive_bot_settings" => roundtrip::<ProactiveBotSettings>(value),
        "proactive_action" => roundtrip::<ProactiveAction>(value),
        "proactive_action_result" => roundtrip::<ProactiveActionResult>(value),
        "proactive_status_snapshot" => roundtrip::<ProactiveStatusSnapshot>(value),
        "proactive_briefing" => roundtrip::<ProactiveBriefing>(value),
        "proactive_draft" => roundtrip::<ProactiveDraft>(value),
        "proactive_audit_entry" => roundtrip::<ProactiveAuditEntry>(value),
        "live_voice_session_start_request" => roundtrip::<LiveVoiceSessionStartRequest>(value),
        "live_voice_session_start_response" => roundtrip::<LiveVoiceSessionStartResponse>(value),
        "live_voice_barge_in_request" => roundtrip::<LiveVoiceBargeInRequest>(value),
        "live_voice_barge_in_response" => roundtrip::<LiveVoiceBargeInResponse>(value),
        "live_voice_capabilities_snapshot" => roundtrip::<LiveVoiceCapabilitiesSnapshot>(value),
        "live_voice_server_event" => roundtrip::<LiveVoiceServerEvent>(value),
        "live_voice_provider_status" => roundtrip::<LiveVoiceProviderStatus>(value),
        "live_voice_settings" => roundtrip::<LiveVoiceSettings>(value),
        "live_voice_byok_config_snapshot" => roundtrip::<LiveVoiceByokConfigSnapshot>(value),
        "live_voice_key_set_request" => roundtrip::<LiveVoiceKeySetRequest>(value),
        "live_voice_tts_request" => roundtrip::<LiveVoiceTtsRequest>(value),
        "live_v2_capabilities" => roundtrip::<LiveV2Capabilities>(value),
        "live_v2_start" => roundtrip::<LiveV2Start>(value),
        "live_v2_started" => roundtrip::<LiveV2Started>(value),
        "live_v2_client_frame" => roundtrip::<LiveV2ClientFrame>(value),
        "live_v2_server_frame" => roundtrip::<LiveV2ServerFrame>(value),
        "dictation_stealth_handoff_result" => roundtrip::<DictationStealthHandoffResult>(value),
        "skill_modification_proposal" => roundtrip::<SkillModificationProposal>(value),
        "skill_approval_reply" => roundtrip::<SkillApprovalReply>(value),
        "skill_approval_tombstone" => roundtrip::<SkillApprovalTombstone>(value),
        "skill_approval_commit_outcome" => roundtrip::<SkillApprovalCommitOutcome>(value),
        "genui_card_spec" => roundtrip::<GenUiCardSpec>(value),
        "genui_node" => roundtrip::<GenUiNode>(value),
        "genui_state_binding" => roundtrip::<GenUiStateBinding>(value),
        "genui_intent" => roundtrip::<GenUiIntent>(value),
        "codex_hooks_request" => roundtrip::<CodexHooksRequest>(value),
        "codex_hooks_result" => roundtrip::<CodexHooksResult>(value),
        "connector_manifest_record" => roundtrip::<ConnectorManifestRecord>(value),
        "bot_connector_bindings" => roundtrip::<BotConnectorBindings>(value),
        "standing_grant_record" => roundtrip::<StandingGrantRecord>(value),
        "starter_catalog_entry" => roundtrip::<StarterCatalogEntry>(value),
        "google_disconnect_preview" => roundtrip::<GoogleDisconnectPreview>(value),
        "google_disconnect_preview_request" => roundtrip::<GoogleDisconnectPreviewRequest>(value),
        "google_disconnect_purge_request" => roundtrip::<GoogleDisconnectPurgeRequest>(value),
        "google_disconnect_result" => roundtrip::<GoogleDisconnectResult>(value),
        "connector_failure_hint" => roundtrip::<ConnectorFailureHint>(value),
        "connector_approval_preview" => roundtrip::<ConnectorApprovalPreview>(value),
        "connectors_snapshot" => roundtrip::<ConnectorsSnapshot>(value),
        "connector_approval_decision_request" => {
            roundtrip::<ConnectorApprovalDecisionRequest>(value)
        }
        "connector_tool_tier_update_request" => roundtrip::<ConnectorToolTierUpdateRequest>(value),
        "connector_default_write_tier_request" => {
            roundtrip::<ConnectorDefaultWriteTierRequest>(value)
        }
        "google_ai_transfer_policy_state" => roundtrip::<GoogleAiTransferPolicyState>(value),
        "google_ai_transfer_consent_request" => roundtrip::<GoogleAiTransferConsentRequest>(value),
        "google_ai_transfer_paid_key_request" => roundtrip::<GoogleAiTransferPaidKeyRequest>(value),
        "google_workspace_marks" => roundtrip::<GoogleWorkspaceMarks>(value),
        "google_workspace_mark_review" => roundtrip::<GoogleWorkspaceMarkReview>(value),
        "google_workspace_mark_review_request" => {
            roundtrip::<GoogleWorkspaceMarkReviewRequest>(value)
        }
        "bot_read_only_allow_record" => roundtrip::<BotReadOnlyAllowRecord>(value),
        "approval_origin" => roundtrip::<ApprovalOrigin>(value),
        "board_event" => roundtrip::<BoardEvent>(value),
        "board_membership" => roundtrip::<BoardMembership>(value),
        "board_plan" => roundtrip::<BoardPlan>(value),
        "board_summary" => roundtrip::<BoardSummary>(value),
        "board_update" => roundtrip::<BoardUpdate>(value),
        "bot_room" => roundtrip::<BotRoom>(value),
        "bot_rooms" => roundtrip::<BotRooms>(value),
        "board_ws_action" => roundtrip::<BoardWsAction>(value),
        "board_error_body" => roundtrip::<BoardErrorBody>(value),
        "board_read_input" => roundtrip::<BoardReadInput>(value),
        "board_read_result" => roundtrip::<BoardReadResult>(value),
        "board_member_status" => roundtrip::<BoardMemberStatus>(value),
        "board_wait_scope" => roundtrip::<BoardWaitScope>(value),
        "board_channel_op" => roundtrip::<BoardChannelOp>(value),
        "board_channel" => roundtrip::<BoardChannel>(value),
        "board_channel_input" => roundtrip::<BoardChannelInput>(value),
        "board_channel_result" => roundtrip::<BoardChannelResult>(value),
        "board_roster_entry" => roundtrip::<BoardRosterEntry>(value),
        "board_post_input" => roundtrip::<BoardPostInput>(value),
        "board_post_result" => roundtrip::<BoardPostResult>(value),
        "board_wait_input" => roundtrip::<BoardWaitInput>(value),
        "board_wait_result" => roundtrip::<BoardWaitResult>(value),
        "board_ack_input" => roundtrip::<BoardAckInput>(value),
        "board_ack_result" => roundtrip::<BoardAckResult>(value),
        "board_members_input" => roundtrip::<BoardMembersInput>(value),
        "board_members_result" => roundtrip::<BoardMembersResult>(value),
        "board_join_input" => roundtrip::<BoardJoinInput>(value),
        "board_join_result" => roundtrip::<BoardJoinResult>(value),
        "board_leave_input" => roundtrip::<BoardLeaveInput>(value),
        "board_leave_result" => roundtrip::<BoardLeaveResult>(value),
        "board_plan_read_input" => roundtrip::<BoardPlanReadInput>(value),
        "board_plan_read_result" => roundtrip::<BoardPlanReadResult>(value),
        "board_plan_update_input" => roundtrip::<BoardPlanUpdateInput>(value),
        "board_plan_update_result" => roundtrip::<BoardPlanUpdateResult>(value),
        "board_ws_action_result" => roundtrip::<BoardWsActionResult>(value),
        "board_subscription" => roundtrip::<BoardSubscription>(value),
        "board_thread_board" => roundtrip::<BoardThreadBoard>(value),
        "board_thread_boards" => roundtrip::<BoardThreadBoards>(value),
        "board_stall_class" => roundtrip::<BoardStallClass>(value),
        "board_stall_status" => roundtrip::<BoardStallStatus>(value),
        "board_status_member" => roundtrip::<BoardStatusMember>(value),
        "board_status_result" => roundtrip::<BoardStatusResult>(value),
        "board_wake_input" => roundtrip::<BoardWakeInput>(value),
        "board_wake_result" => roundtrip::<BoardWakeResult>(value),
        "bot_waits_snapshot" => roundtrip::<BotWaitsSnapshot>(value),
        "bot_wait_cancel_result" => roundtrip::<BotWaitCancelResult>(value),
        "control_approvals_snapshot" => roundtrip::<ControlApprovalsSnapshot>(value),
        "control_lease_revoke_request" => roundtrip::<ControlLeaseRevokeRequest>(value),
        "control_undo_request" => roundtrip::<ControlUndoRequest>(value),
        "team_routines_list_result" => roundtrip::<TeamRoutinesListResult>(value),
        _ => secret_envelope::decode(root, value),
    }
}

fn schema(root: &str) -> Value {
    macro_rules! s {
        ($t:ty) => {
            codegen::schema_value::<$t>()
        };
    }
    match root {
        "mesh_cache" => s!(MeshCache),
        "mesh_cache_entry" => s!(MeshCacheEntry),
        "thread_start_mcp_input" => s!(ThreadStartMcpInput),
        "thread_start_mcp_result" => s!(ThreadStartMcpResult),
        "thread_launch_mcp_input" => s!(ThreadLaunchMcpInput),
        "thread_launch_mcp_result" => s!(ThreadLaunchMcpResult),
        "thread_list_mcp_input" => s!(ThreadListMcpInput),
        "thread_reply_wait" => s!(ThreadReplyWait),
        "thread_reply_outcome" => s!(ThreadReplyOutcome),
        "thread_replies_snapshot" => s!(ThreadRepliesSnapshot),
        "thread_replies_inbox" => s!(ThreadRepliesInbox),
        "external_job" => s!(ExternalJob),
        "external_job_list_page" => s!(ExternalJobListPage),
        "external_job_detail" => s!(ExternalJobDetail),
        "external_job_action_result" => s!(ExternalJobActionResult),
        "origin_client" => s!(OriginClient),
        "thread_group" => s!(ThreadGroup),
        "thread_group_create_input" => s!(ThreadGroupCreateInput),
        "thread_group_list_input" => s!(ThreadGroupListInput),
        "thread_group_read_input" => s!(ThreadGroupReadInput),
        "thread_group_update_input" => s!(ThreadGroupUpdateInput),
        "thread_group_delete_input" => s!(ThreadGroupDeleteInput),
        "thread_group_delete_result" => s!(ThreadGroupDeleteResult),
        "thread_group_list_result" => s!(ThreadGroupListResult),
        "thread_group_spawn_input" => s!(ThreadGroupSpawnInput),
        "thread_group_spawn_result" => s!(ThreadGroupSpawnResult),
        "thread_force_stop_input" => s!(ThreadForceStopInput),
        "thread_force_stop_result" => s!(ThreadForceStopResult),
        "review_findings_record_mcp_input" => s!(ReviewFindingsRecordMcpInput),
        "review_findings_record_mcp_result" => s!(ReviewFindingsRecordMcpResult),
        "pull_request_action_mcp_input" => s!(PullRequestActionMcpInput),
        "pull_request_action_mcp_result" => s!(PullRequestActionMcpResult),
        "pull_request_create_mcp_input" => s!(PullRequestCreateMcpInput),
        "pull_request_create_mcp_result" => s!(PullRequestCreateMcpResult),
        "direct_route" => s!(DirectRoute),
        "host_engine_group" => s!(HostEngineGroup),
        "machine_ref" => s!(MachineRef),
        "machine_decommission_record" => s!(MachineDecommissionRecord),
        "machine_decommission_options" => s!(MachineDecommissionOptions),
        "machine_status" => s!(MachineStatus),
        "host_sample" => s!(HostSample),
        "fleet_machine_work" => s!(FleetMachineWork),
        "fleet_agent_work" => s!(FleetAgentWork),
        "fleet_machine" => s!(FleetMachine),
        "fleet_snapshot" => s!(FleetSnapshot),
        "fleet_relay_usage" => s!(FleetRelayUsage),
        "fleet_alert" => s!(FleetAlert),
        "automatic_update_window" => s!(AutomaticUpdateWindow),
        "project_server_ref" => s!(ProjectServerRef),
        "thread_cleanup_target" => s!(ThreadCleanupTarget),
        "thread_cleanup_state" => s!(ThreadCleanupState),
        "thread_cleanup_reason" => s!(ThreadCleanupReason),
        "thread_cleanup_folder" => s!(ThreadCleanupFolder),
        "thread_cleanup_item" => s!(ThreadCleanupItem),
        "thread_cleanup_result" => s!(ThreadCleanupResult),
        "storage_cleanup_settings" => s!(StorageCleanupSettings),
        "storage_cleanup_report" => s!(StorageCleanupReport),
        "storage_cleanup_run" => s!(StorageCleanupRun),
        "thread_workspace_status" => s!(ThreadWorkspaceStatus),
        "thread_workspace_restore_result" => s!(ThreadWorkspaceRestoreResult),
        "worktree_cleanup_preview" => s!(WorktreeCleanupPreview),
        "worktree_snapshot" => s!(WorktreeSnapshot),
        "worktree_inventory" => s!(WorktreeInventory),
        "worktree_inventory_row" => s!(WorktreeInventoryRow),
        "worktree_inventory_thread" => s!(WorktreeInventoryThread),
        "worktree_inventory_cleanup" => s!(WorktreeInventoryCleanup),
        "worktree_snapshot_row" => s!(WorktreeSnapshotRow),
        "worktree_removal" => s!(WorktreeRemoval),
        "thread_workspace_restore_failure" => s!(ThreadWorkspaceRestoreFailure),
        "worktree_cleanup" => s!(WorktreeCleanup),
        "worktree_cleanup_rules" => s!(WorktreeCleanupRules),
        "worktree_cleanup_patch" => s!(WorktreeCleanupPatch),
        "storage_cleanup_settings_patch" => s!(StorageCleanupSettingsPatch),
        "storage_cleanup_report_entry" => s!(StorageCleanupReportEntry),
        "phone_row" => s!(PhoneRow),
        "phone_invite" => s!(PhoneInvite),
        "phone_trust_level" => s!(PhoneTrustLevel),
        "temporary_web_session_row" => s!(TemporaryWebSessionRow),
        "temporary_web_session_alert" => s!(TemporaryWebSessionAlert),
        "attachment_upload_request" => s!(AttachmentUploadRequest),
        "attachment_upload_url" => s!(AttachmentUploadUrl),
        "computer_use_permissions" => s!(ComputerUsePermissions),
        "fleet_summary" => s!(FleetSummary),
        "fleet_machine_summary" => s!(FleetMachineSummary),
        "mesh_hello" => s!(MeshHello),
        "peer_frame" => s!(PeerFrame),
        "host_json_file" => s!(HostJsonFile),
        "server_owner_log_line" => s!(ServerOwnerLogLine),
        "log_line" => s!(LogLine),
        "log_event" => s!(LogEvent),
        "log_header" => s!(LogHeader),
        "turn_item" => s!(TurnItem),
        "turn_item_body" => s!(TurnItemBody),
        "client_frame" => s!(ClientFrame),
        "host_frame" => s!(HostFrame),
        "host_pressure_reason" => s!(HostPressureReason),
        "provider_route_health" => s!(ProviderRouteHealth),
        "host_pressure" => s!(HostPressure),
        "host_disk_pressure" => s!(HostDiskPressure),
        "host_admission" => s!(HostAdmission),
        "provider_capabilities" => s!(ProviderCapabilities),
        "thread_card" => s!(ThreadCard),
        "card_file" => s!(CardFile),
        "fold" => s!(Fold),
        "bot_profile" => s!(BotProfile),
        "bot_proposal" => s!(BotProposal),
        "channel_attention_event" => s!(ChannelAttentionEvent),
        "decision_answer_input" => s!(DecisionAnswerInput),
        "decision_escalate_input" => s!(DecisionEscalateInput),
        "decision_item" => s!(DecisionItem),
        "decision_request_input" => s!(DecisionRequestInput),
        "device_settings" => s!(DeviceSettings),
        "cloud_agent_request" => s!(CloudAgentRequest),
        "cloud_agent_result" => s!(CloudAgentResult),
        "provider_probe_result" => s!(ProviderProbeResult),
        "server_provider_entry" => s!(ServerProviderEntry),
        "goat_project_file" => s!(GoatProjectFile),
        "host_settings_file" => s!(HostSettingsFile),
        "projects_file" => s!(ProjectsFile),
        "project" => s!(Project),
        "project_clone_input" => s!(ProjectCloneInput),
        "project_clone_result" => s!(ProjectCloneResult),
        "project_clone_snapshot" => s!(ProjectCloneSnapshot),
        "project_clone_started" => s!(ProjectCloneStarted),
        "project_clone_action_result" => s!(ProjectCloneActionResult),
        "project_create_input" => s!(ProjectCreateInput),
        "project_create_result" => s!(ProjectCreateResult),
        "project_opened" => s!(ProjectOpened),
        "project_delete_input" => s!(ProjectDeleteInput),
        "project_list_input" => s!(ProjectListInput),
        "project_list_result" => s!(ProjectListResult),
        "project_read_input" => s!(ProjectReadInput),
        "project_read_result" => s!(ProjectReadResult),
        "project_search_entries_input" => s!(ProjectSearchEntriesInput),
        "project_search_entries_result" => s!(ProjectSearchEntriesResult),
        "project_search_contents_input" => s!(ProjectSearchContentsInput),
        "project_search_contents_result" => s!(ProjectSearchContentsResult),
        "project_entries_failure" => s!(ProjectEntriesFailure),
        "project_update_input" => s!(ProjectUpdateInput),
        "agent_cursor_snapshot" => s!(AgentCursorSnapshot),
        "host_cursor_frame" => s!(HostCursorFrame),
        "diff_scope" => s!(DiffScope),
        "engine_diagnosis" => s!(EngineDiagnosis),
        "provider_usage_snapshot" => s!(usage_schema::ProviderUsageSnapshot),
        "usage_ledger_snapshot" => s!(usage_schema::UsageLedgerSnapshot),
        "pull_request_permissions_result" => s!(PullRequestPermissionsResult),
        "issue_write_input" => s!(IssueWriteInput),
        "issue_write_result" => s!(IssueWriteResult),
        "pull_request_action_input" => s!(PullRequestActionInput),
        "pull_request_update_input" => s!(PullRequestUpdateInput),
        "pull_request_comment_input" => s!(PullRequestCommentInput),
        "pull_request_comment_update_input" => s!(PullRequestCommentUpdateInput),
        "pull_request_submit_review_input" => s!(PullRequestSubmitReviewInput),
        "pull_request_thread_reply_input" => s!(PullRequestThreadReplyInput),
        "pull_request_thread_resolution_input" => s!(PullRequestThreadResolutionInput),
        "pull_request_reaction_input" => s!(PullRequestReactionInput),
        "pull_request_file_viewed_input" => s!(PullRequestFileViewedInput),
        "pull_request_reviewer_candidates_input" => s!(PullRequestReviewerCandidatesInput),
        "pull_request_reviewer_request_input" => s!(PullRequestReviewerRequestInput),
        "pull_request_label_change_input" => s!(PullRequestLabelChangeInput),
        "pull_request_assignee_candidates_input" => s!(PullRequestAssigneeCandidatesInput),
        "pull_request_assignee_change_input" => s!(PullRequestAssigneeChangeInput),
        "pull_request_reviewer_candidate_list" => s!(PullRequestReviewerCandidateList),
        "pull_request_label_candidate_list" => s!(PullRequestLabelCandidateList),
        "pull_request_assignee_candidate_list" => s!(PullRequestAssigneeCandidateList),
        "pull_request_milestone_candidates_input" => s!(PullRequestMilestoneCandidatesInput),
        "pull_request_milestone_change_input" => s!(PullRequestMilestoneChangeInput),
        "pull_request_milestone_candidate_list" => s!(PullRequestMilestoneCandidateList),
        "pull_request_detail_tab" => s!(PullRequestDetailTab),
        "pull_request_list_state" => s!(PullRequestListState),
        "pull_request_involvement" => s!(PullRequestInvolvement),
        "pull_request_list_cursor" => s!(PullRequestListCursor),
        "pull_request_list_result" => s!(PullRequestListResult),
        "pull_request_summary" => s!(PullRequestSummary),
        "thread_card_pull_request" => s!(ThreadCardPullRequest),
        "pull_request_ref" => s!(PullRequestRef),
        "pull_request_detail" => s!(PullRequestDetail),
        "issue_detail" => s!(IssueDetail),
        "issue_comment_page" => s!(IssueCommentPage),
        "issue_search_page" => s!(IssueSearchPage),
        "issue_list_item" => s!(IssueListItem),
        "required_check_policy_state" => s!(RequiredCheckPolicyState),
        "required_check_context" => s!(RequiredCheckContext),
        "required_check_app" => s!(RequiredCheckApp),
        "required_check_policy" => s!(RequiredCheckPolicy),
        "pull_request_merge_queue_removal" => s!(PullRequestMergeQueueRemoval),
        "pull_request_merge_queue" => s!(PullRequestMergeQueue),
        "pull_request_closing_issue" => s!(PullRequestClosingIssue),
        "pull_request_closing_issues" => s!(PullRequestClosingIssues),
        "pull_request_check" => s!(PullRequestCheck),
        "pull_request_reaction_content" => s!(PullRequestReactionContent),
        "pull_request_comment_kind" => s!(PullRequestCommentKind),
        "pull_request_diff_side" => s!(PullRequestDiffSide),
        "pull_request_change_type" => s!(PullRequestChangeType),
        "pull_request_reaction" => s!(PullRequestReaction),
        "pull_request_comment" => s!(PullRequestComment),
        "pull_request_thread_comment" => s!(PullRequestThreadComment),
        "pull_request_review_thread" => s!(PullRequestReviewThread),
        "pull_request_overview_thread" => s!(PullRequestOverviewThread),
        "pull_request_commit" => s!(PullRequestCommit),
        "pull_request_activity" => s!(PullRequestActivity),
        "pull_request_diff_revision" => s!(PullRequestDiffRevision),
        "pull_request_read_args" => s!(PullRequestReadArgs),
        "pull_request_diff_args" => s!(PullRequestDiffArgs),
        "git_prepare_pull_request_thread_args" => s!(GitPreparePullRequestThreadArgs),
        "pull_request_omitted_file_stat" => s!(PullRequestOmittedFileStat),
        "pull_request_diff_result" => s!(PullRequestDiffResult),
        "pull_request_diff_file_contents_args" => s!(PullRequestDiffFileContentsArgs),
        "pull_request_diff_file_contents_result" => s!(PullRequestDiffFileContentsResult),
        "pull_request_linked_thread" => s!(PullRequestLinkedThread),
        "pull_request_linked_threads" => s!(PullRequestLinkedThreads),
        "merge_capabilities" => s!(MergeCapabilities),
        "forge_provider_status" => s!(ForgeProviderStatus),
        "provider_auth" => s!(ProviderAuth),
        "provider_account" => s!(ProviderAccount),

        "right_panel_kind" => s!(RightPanelKind),
        "screen_run_request" => s!(ScreenRunRequest),
        "screen_run_result" => s!(ScreenRunResult),
        "secret_request" => s!(SecretRequest),
        "secret_request_answer_input" => s!(SecretRequestAnswerInput),
        "secret_request_failure_reason" => s!(SecretRequestFailureReason),
        "mcp_app_request_error_reason" => s!(McpAppRequestErrorReason),
        "worktrees_directory_status" => s!(WorktreesDirectoryStatus),
        "worktree_mcp_handoff_input" => s!(WorktreeMcpHandoffInput),
        "worktree_mcp_handoff_result" => s!(WorktreeMcpHandoffResult),
        "worktree_mcp_setup_script_status" => s!(WorktreeMcpSetupScriptStatus),
        "worktree_mcp_continuation_status" => s!(WorktreeMcpContinuationStatus),
        "worktree_mcp_status_result" => s!(WorktreeMcpStatusResult),
        "worktree_mcp_failure" => s!(WorktreeMcpFailure),
        "worktree_mcp_bound_thread" => s!(WorktreeMcpBoundThread),
        "worktree_mcp_inventory_entry" => s!(WorktreeMcpInventoryEntry),
        "worktree_mcp_inventory_input" => s!(WorktreeMcpInventoryInput),
        "worktree_mcp_inventory_result" => s!(WorktreeMcpInventoryResult),
        "worktree_mcp_remove_input" => s!(WorktreeMcpRemoveInput),
        "worktree_mcp_remove_result" => s!(WorktreeMcpRemoveResult),
        "worktree_mcp_cleanup_input" => s!(WorktreeMcpCleanupInput),
        "worktree_mcp_cleanup_entry" => s!(WorktreeMcpCleanupEntry),
        "worktree_mcp_cleanup_result" => s!(WorktreeMcpCleanupResult),
        "thread_organize_input" => s!(ThreadOrganizeInput),
        "thread_organize_result" => s!(ThreadOrganizeResult),
        "orchestrator_mcp_thread_search_input" => s!(OrchestratorMcpThreadSearchInput),
        "orchestrator_mcp_thread_search_match" => s!(OrchestratorMcpThreadSearchMatch),
        "orchestrator_mcp_thread_search_result" => s!(OrchestratorMcpThreadSearchResult),
        "request_secret_input" => s!(RequestSecretInput),
        "request_secret_result" => s!(RequestSecretResult),
        "global_skills_inventory" => s!(GlobalSkillsInventory),
        "desktop_apps_listing" => s!(DesktopAppsListing),
        "mcp_server_config" => s!(McpServerConfig),
        "mcp_server_input" => s!(McpServerInput),
        "memory_file_entry" => s!(MemoryFileEntry),
        "memory_file_document" => s!(MemoryFileDocument),
        "memory_search_result" => s!(MemorySearchResult),
        "memory_edit_result" => s!(MemoryEditResult),
        "memory_remember_result" => s!(MemoryRememberResult),
        "memory_forget_result" => s!(MemoryForgetResult),
        "bot_memory_reset_result" => s!(BotMemoryResetResult),
        "session_clear_reason" => s!(SessionClearReason),
        "session_cleared" => s!(SessionCleared),
        "session_cleared_result" => s!(SessionClearedResult),
        "host_agent_load" => s!(HostAgentLoad),
        "host_offload_decision" => s!(HostOffloadDecision),
        "host_offload_recommendation" => s!(HostOffloadRecommendation),
        "thread_offload_phase" => s!(ThreadOffloadPhase),
        "thread_offload_result" => s!(ThreadOffloadResult),
        "branch_execution_mode" => s!(BranchExecutionMode),
        "pending_branch_carryover" => s!(PendingBranchCarryover),
        "branch_fold_state" => s!(BranchFoldState),
        "branch_switched" => s!(BranchSwitched),
        "branch_switched_result" => s!(BranchSwitchedResult),
        "memory_source_result" => s!(MemorySourceResult),
        "memory_budget_snapshot" => s!(MemoryBudgetSnapshot),
        "memory_status_snapshot" => s!(MemoryStatusSnapshot),
        "memory_compact_result" => s!(MemoryCompactResult),
        "memory_rebuild_index_result" => s!(MemoryRebuildIndexResult),
        "memory_sync_frame" => s!(MemorySyncFrame),
        "memory_sync_op" => s!(MemorySyncOp),
        "memory_sync_status_snapshot" => s!(MemorySyncStatusSnapshot),
        "css_sanitizer_rejection" => s!(CssSanitizerRejection),
        "client_appearance_settings_file" => s!(ClientAppearanceSettingsFile),
        "keybindings_file" => s!(KeybindingsFile),
        "appearance_theme_read_result" => s!(AppearanceThemeReadResult),
        "appearance_theme_set_input" => s!(AppearanceThemeSetInput),
        "appearance_theme_set_result" => s!(AppearanceThemeSetResult),
        "theme_background_upload_result" => s!(ThemeBackgroundUploadResult),
        "theme_background_delete_result" => s!(ThemeBackgroundDeleteResult),
        "theme_import_result" => s!(ThemeImportResult),
        "open_vsx_search_result" => s!(OpenVsxSearchResult),
        "open_vsx_import_result" => s!(OpenVsxImportResult),
        "machine_color_set_input" => s!(MachineColorSetInput),
        "machine_color_set_result" => s!(MachineColorSetResult),
        "reply_address" => s!(ReplyAddress),
        "slack_auth_mode" => s!(SlackAuthMode),
        "slack_bot_binding" => s!(SlackBotBinding),
        "slack_channel_scope" => s!(SlackChannelScope),
        "slack_connection_config" => s!(SlackConnectionConfig),
        "slack_connection_status" => s!(SlackConnectionStatus),
        "slack_delivery_error" => s!(SlackDeliveryError),
        "slack_lease_state" => s!(SlackLeaseState),
        "slack_outbox_entry" => s!(SlackOutboxEntry),
        "slack_outbox_status" => s!(SlackOutboxStatus),
        "slack_tool_opt_ins" => s!(goat2_contracts::SlackToolOptIns),
        "channel_platform" => s!(ChannelPlatform),
        "channel_connection_mode" => s!(ChannelConnectionMode),
        "channel_connection_status" => s!(ChannelConnectionStatus),
        "channel_auth_mode" => s!(ChannelAuthMode),
        "channel_scope" => s!(ChannelScope),
        "channel_bot_binding" => s!(ChannelBotBinding),
        "channel_attachment_capability" => s!(ChannelAttachmentCapability),
        "channel_connection_config" => s!(ChannelConnectionConfig),
        "channel_credentials_input" => s!(ChannelCredentialsInput),
        "channel_linked_user_view" => s!(ChannelLinkedUserView),
        "channel_link_code_view" => s!(ChannelLinkCodeView),
        "channel_scope_option" => s!(ChannelScopeOption),
        "channel_ping_view" => s!(ChannelPingView),
        "channel_oauth_start_result" => s!(ChannelOAuthStartResult),
        "channel_oauth_complete_input" => s!(ChannelOAuthCompleteInput),
        "bot_channel_op" => s!(BotChannelOp),
        "bot_channel_result" => s!(BotChannelResult),
        "bot_api_op" => s!(goat2_contracts::bot_api::BotApiOp),
        "bot_api_result" => s!(goat2_contracts::bot_api::BotApiResult),
        "bot_api_post_request" => s!(goat2_contracts::bot_api::BotApiPostRequest),
        "bot_api_message_response" => s!(goat2_contracts::bot_api::BotApiMessageResponse),
        "owner_profile" => s!(OwnerProfile),
        "account_state" => s!(AccountState),
        "entitlement_snapshot" => s!(EntitlementSnapshot),
        "early_access_state" => s!(EarlyAccessState),
        "early_access_redeem_request" => s!(EarlyAccessRedeemRequest),
        "early_access_redeem_result" => s!(EarlyAccessRedeemResult),
        "connect_status" => s!(ConnectStatus),
        "connect_invite" => s!(ConnectInvite),
        "guest_share_record" => s!(GuestShareRecord),
        "guest_share_create_input" => s!(GuestShareCreateInput),
        "guest_share_snapshot_view" => s!(GuestShareSnapshotView),
        "webhook_ingress_config" => s!(WebhookIngressConfig),
        "webhook_ingress_decision" => s!(WebhookIngressDecision),
        "memory_dream_report" => s!(MemoryDreamReport),
        "memory_dream_pending_approval" => s!(MemoryDreamPendingApproval),
        "turn_memory_receipt" => s!(TurnMemoryReceipt),
        "bot_note_search_result" => s!(BotNoteSearchResult),
        "code_run_request" => s!(CodeRunRequest),
        "code_run_limits_input" => s!(CodeRunLimitsInput),
        "provider_code_mode" => s!(ProviderCodeMode),
        "code_cell_approval_meta" => s!(CodeCellApprovalMeta),
        "sidecar_slot_state" => s!(SidecarSlotState),
        "sidecar_backpressure_policy" => s!(SidecarBackpressurePolicy),
        "sidecar_slot_summary" => s!(SidecarSlotSummary),
        "sidecar_event_envelope" => s!(SidecarEventEnvelope),
        "sidecar_outbound_message" => s!(SidecarOutboundMessage),
        "sidecar_health_payload" => s!(SidecarHealthPayload),
        "dev_import_status" => s!(DevImportStatus),
        "dev_import_section_status" => s!(DevImportSectionStatus),
        "dev_import_report" => s!(DevImportReport),
        "goat1_import_problem" => s!(Goat1ImportProblem),
        "goat1_import_report" => s!(Goat1ImportReport),
        "codex_catalog_cursor" => s!(CodexCatalogCursor),
        "codex_catalog_project" => s!(CodexCatalogProject),
        "codex_catalog_thread" => s!(CodexCatalogThread),
        "codex_catalog_left_out" => s!(CodexCatalogLeftOut),
        "codex_catalog" => s!(CodexCatalog),
        "codex_import_problem" => s!(CodexImportProblem),
        "codex_import_problem_reason" => s!(CodexImportProblemReason),
        "codex_import_report" => s!(CodexImportReport),
        "git_pull_request" => s!(GitPullRequest),
        "git_pull_result" => s!(GitPullResult),
        "mcp_oauth_status_response" => s!(McpOAuthStatusResponse),
        "mcp_oauth_login_request" => s!(McpOAuthLoginRequest),
        "mcp_oauth_login_response" => s!(McpOAuthLoginResponse),
        "mcp_oauth_revoke_request" => s!(McpOAuthRevokeRequest),
        "mcp_oauth_error_body" => s!(McpOAuthErrorBody),
        "proactive_bot_settings" => s!(ProactiveBotSettings),
        "proactive_action" => s!(ProactiveAction),
        "proactive_action_result" => s!(ProactiveActionResult),
        "proactive_status_snapshot" => s!(ProactiveStatusSnapshot),
        "proactive_briefing" => s!(ProactiveBriefing),
        "proactive_draft" => s!(ProactiveDraft),
        "proactive_audit_entry" => s!(ProactiveAuditEntry),
        "live_voice_session_start_request" => s!(LiveVoiceSessionStartRequest),
        "live_voice_session_start_response" => s!(LiveVoiceSessionStartResponse),
        "live_voice_barge_in_request" => s!(LiveVoiceBargeInRequest),
        "live_voice_barge_in_response" => s!(LiveVoiceBargeInResponse),
        "live_voice_capabilities_snapshot" => s!(LiveVoiceCapabilitiesSnapshot),
        "live_voice_server_event" => s!(LiveVoiceServerEvent),
        "live_voice_provider_status" => s!(LiveVoiceProviderStatus),
        "live_voice_settings" => s!(LiveVoiceSettings),
        "live_voice_byok_config_snapshot" => s!(LiveVoiceByokConfigSnapshot),
        "live_voice_key_set_request" => s!(LiveVoiceKeySetRequest),
        "live_voice_tts_request" => s!(LiveVoiceTtsRequest),
        "live_v2_capabilities" => s!(LiveV2Capabilities),
        "live_v2_start" => s!(LiveV2Start),
        "live_v2_started" => s!(LiveV2Started),
        "live_v2_client_frame" => s!(LiveV2ClientFrame),
        "live_v2_server_frame" => s!(LiveV2ServerFrame),
        "dictation_stealth_handoff_result" => s!(DictationStealthHandoffResult),
        "skill_modification_proposal" => s!(SkillModificationProposal),
        "skill_approval_reply" => s!(SkillApprovalReply),
        "skill_approval_tombstone" => s!(SkillApprovalTombstone),
        "skill_approval_commit_outcome" => s!(SkillApprovalCommitOutcome),
        "genui_card_spec" => s!(GenUiCardSpec),
        "genui_node" => s!(GenUiNode),
        "genui_state_binding" => s!(GenUiStateBinding),
        "genui_intent" => s!(GenUiIntent),
        "codex_hooks_request" => s!(CodexHooksRequest),
        "codex_hooks_result" => s!(CodexHooksResult),
        "connector_manifest_record" => s!(ConnectorManifestRecord),
        "bot_connector_bindings" => s!(BotConnectorBindings),
        "standing_grant_record" => s!(StandingGrantRecord),
        "starter_catalog_entry" => s!(StarterCatalogEntry),
        "google_disconnect_preview" => s!(GoogleDisconnectPreview),
        "google_disconnect_preview_request" => s!(GoogleDisconnectPreviewRequest),
        "google_disconnect_purge_request" => s!(GoogleDisconnectPurgeRequest),
        "google_disconnect_result" => s!(GoogleDisconnectResult),
        "connector_failure_hint" => s!(ConnectorFailureHint),
        "connector_approval_preview" => s!(ConnectorApprovalPreview),
        "connectors_snapshot" => s!(ConnectorsSnapshot),
        "connector_approval_decision_request" => s!(ConnectorApprovalDecisionRequest),
        "connector_tool_tier_update_request" => s!(ConnectorToolTierUpdateRequest),
        "connector_default_write_tier_request" => s!(ConnectorDefaultWriteTierRequest),
        "google_ai_transfer_policy_state" => s!(GoogleAiTransferPolicyState),
        "google_ai_transfer_consent_request" => s!(GoogleAiTransferConsentRequest),
        "google_ai_transfer_paid_key_request" => s!(GoogleAiTransferPaidKeyRequest),
        "google_workspace_marks" => s!(GoogleWorkspaceMarks),
        "google_workspace_mark_review" => s!(GoogleWorkspaceMarkReview),
        "google_workspace_mark_review_request" => s!(GoogleWorkspaceMarkReviewRequest),
        "bot_read_only_allow_record" => s!(BotReadOnlyAllowRecord),
        "approval_origin" => s!(ApprovalOrigin),
        "board_event" => s!(BoardEvent),
        "board_membership" => s!(BoardMembership),
        "board_plan" => s!(BoardPlan),
        "board_summary" => s!(BoardSummary),
        "board_update" => s!(BoardUpdate),
        "bot_room" => s!(BotRoom),
        "bot_rooms" => s!(BotRooms),
        "board_ws_action" => s!(BoardWsAction),
        "board_error_body" => s!(BoardErrorBody),
        "board_read_input" => s!(BoardReadInput),
        "board_read_result" => s!(BoardReadResult),
        "board_member_status" => s!(BoardMemberStatus),
        "board_wait_scope" => s!(BoardWaitScope),
        "board_channel_op" => s!(BoardChannelOp),
        "board_channel" => s!(BoardChannel),
        "board_channel_input" => s!(BoardChannelInput),
        "board_channel_result" => s!(BoardChannelResult),
        "board_roster_entry" => s!(BoardRosterEntry),
        "board_post_input" => s!(BoardPostInput),
        "board_post_result" => s!(BoardPostResult),
        "board_wait_input" => s!(BoardWaitInput),
        "board_wait_result" => s!(BoardWaitResult),
        "board_ack_input" => s!(BoardAckInput),
        "board_ack_result" => s!(BoardAckResult),
        "board_members_input" => s!(BoardMembersInput),
        "board_members_result" => s!(BoardMembersResult),
        "board_join_input" => s!(BoardJoinInput),
        "board_join_result" => s!(BoardJoinResult),
        "board_leave_input" => s!(BoardLeaveInput),
        "board_leave_result" => s!(BoardLeaveResult),
        "board_plan_read_input" => s!(BoardPlanReadInput),
        "board_plan_read_result" => s!(BoardPlanReadResult),
        "board_plan_update_input" => s!(BoardPlanUpdateInput),
        "board_plan_update_result" => s!(BoardPlanUpdateResult),
        "board_ws_action_result" => s!(BoardWsActionResult),
        "board_subscription" => s!(BoardSubscription),
        "board_thread_board" => s!(BoardThreadBoard),
        "board_thread_boards" => s!(BoardThreadBoards),
        "board_stall_class" => s!(BoardStallClass),
        "board_stall_status" => s!(BoardStallStatus),
        "board_status_member" => s!(BoardStatusMember),
        "board_status_result" => s!(BoardStatusResult),
        "board_wake_input" => s!(BoardWakeInput),
        "board_wake_result" => s!(BoardWakeResult),
        "bot_waits_snapshot" => s!(BotWaitsSnapshot),
        "bot_wait_cancel_result" => s!(BotWaitCancelResult),
        "control_approvals_snapshot" => s!(ControlApprovalsSnapshot),
        "control_lease_revoke_request" => s!(ControlLeaseRevokeRequest),
        "control_undo_request" => s!(ControlUndoRequest),
        "team_routines_list_result" => s!(TeamRoutinesListResult),
        _ => secret_envelope::schema(root),
    }
}
fn validator(root: &str) -> jsonschema::Validator {
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema(root))
        .expect("compile schema")
}

#[test]
fn request_secret_input_schema_and_serde_reject_the_same_inputs() {
    use serde_json::json;
    let schema = validator("request_secret_input");
    for bad in [
        json!({"reason": "r"}),
        json!({"label": " ", "reason": "r"}),
        json!({"label": "l", "reason": ""}),
        json!({"label": "l", "reason": "r", "placeholder": "  "}),
        json!({"label": "l", "reason": "r", "timeoutMs": 999}),
        json!({"label": "l", "reason": "r", "timeoutMs": 3_600_001}),
        json!({"label": "l", "reason": "r", "origin": "a".repeat(2049)}),
        json!({"label": "l", "reason": "r", "origin": " "}),
        json!({"label": "l", "reason": "r", "clientRequestId": "a".repeat(257)}),
        json!({"label": "l", "reason": "r", "kind": "future"}),
        json!({"label": "l", "reason": "r", "delivery": "env"}),
    ] {
        assert!(!schema.is_valid(&bad), "schema accepts {bad}");
        assert!(
            serde_json::from_value::<RequestSecretInput>(bad.clone()).is_err(),
            "serde accepts {bad}"
        );
    }
    for good in [
        json!({"label": "l", "reason": "r", "timeoutMs": 1000}),
        json!({"label": "l", "reason": "r", "timeoutMs": 3_600_000}),
        json!({"label": "l", "reason": "r", "origin": "a".repeat(2048),
            "clientRequestId": "a".repeat(256), "kind": "secret", "delivery": "secretRef"}),
        // Characters outside the BMP count once in the schema and in serde alike.
        json!({"label": "l", "reason": "r", "clientRequestId": "\u{1F600}".repeat(256)}),
        json!({"label": "l", "reason": "r", "origin": "\u{1F600}".repeat(2048)}),
    ] {
        assert!(schema.is_valid(&good), "schema rejects {good}");
        assert!(serde_json::from_value::<RequestSecretInput>(good).is_ok());
    }
    for bad in [
        json!({"label": "l", "reason": "r", "clientRequestId": "\u{1F600}".repeat(257)}),
        json!({"label": "l", "reason": "r", "origin": "\u{1F600}".repeat(2049)}),
    ] {
        assert!(!schema.is_valid(&bad), "schema accepts {bad}");
        assert!(serde_json::from_value::<RequestSecretInput>(bad).is_err());
    }
    // Padded input: the schema checks the untrimmed text, serde the trimmed one, so the schema is
    // the stricter side and never accepts what serde refuses.
    let padded =
        json!({"label": "l", "reason": "r", "clientRequestId": format!(" {} ", "a".repeat(256))});
    assert!(!schema.is_valid(&padded));
    assert!(serde_json::from_value::<RequestSecretInput>(padded).is_ok());
    // Numbers as an agent may spell them: raw JSON text, so 1e3 and 1000.0 stay floats.
    let raw = |ms: &str| -> serde_json::Value {
        serde_json::from_str(&format!(
            r#"{{"label": "l", "reason": "r", "timeoutMs": {ms}}}"#
        ))
        .unwrap()
    };
    for ms in ["1000.0", "1e3", "3.6e6", "600000.0"] {
        let value = raw(ms);
        assert!(schema.is_valid(&value), "schema rejects {ms}");
        let input: RequestSecretInput = serde_json::from_value(value).unwrap();
        assert!(input.timeout_ms.is_some(), "{ms}");
    }
    for ms in ["1000.5", "999.0", "3600001.0", "-1000", "1e300"] {
        let value = raw(ms);
        assert!(!schema.is_valid(&value), "schema accepts {ms}");
        assert!(
            serde_json::from_value::<RequestSecretInput>(value).is_err(),
            "serde accepts {ms}"
        );
    }
}

#[test]
fn pull_request_create_rejects_missing_null_and_extra_arguments() {
    use serde_json::json;
    let root = "pull_request_create_mcp_input";
    let schema = validator(root);
    let minimal = json!({"title": "Fix paging", "clientRequestId": "create-1"});
    assert_eq!(decode(root, minimal.clone()).unwrap(), minimal);
    assert!(schema.is_valid(&minimal));
    let reject = |value: Value| {
        assert!(!schema.is_valid(&value), "schema accepted {value}");
        assert!(
            decode(root, value.clone()).is_err(),
            "serde accepted {value}"
        );
    };
    for required in ["title", "clientRequestId"] {
        let mut missing = minimal.clone();
        missing.as_object_mut().unwrap().remove(required);
        reject(missing);
    }
    for field in [
        "threadId",
        "body",
        "base",
        "head",
        "expectedHeadSha",
        "draft",
        "link",
    ] {
        let mut null = minimal.clone();
        null[field] = Value::Null;
        reject(null);
    }
    for field in ["host", "repository", "url", "token"] {
        let mut extra = minimal.clone();
        extra[field] = json!("unexpected");
        reject(extra);
    }
    for (field, value) in [
        ("title", " ".to_owned()),
        ("title", "one\ntwo".to_owned()),
        ("title", "x".repeat(257)),
        ("clientRequestId", " ".to_owned()),
        ("clientRequestId", "x".repeat(257)),
        ("head", "x".repeat(256)),
        ("base", String::new()),
        ("body", "x".repeat(65537)),
        ("expectedHeadSha", "x".repeat(40)),
        ("expectedHeadSha", "a".repeat(64)),
    ] {
        let mut bad = minimal.clone();
        bad[field] = json!(value);
        assert!(!schema.is_valid(&bad), "schema accepted invalid {field}");
    }
}

#[test]
fn pull_request_create_link_failure_preserves_the_created_summary() {
    let root = "pull_request_create_mcp_result";
    let schema = validator(root);
    let mut result: Value = serde_json::from_str(include_str!(
        "fixtures/pull_request_create_mcp_result/linked.json"
    ))
    .unwrap();
    result["linked"] = Value::Bool(false);
    result["linkError"] = Value::from("Could not link the pull request.");
    assert!(schema.is_valid(&result));
    assert_eq!(decode(root, result.clone()).unwrap(), result);
    result["linkError"] = Value::Null;
    assert!(!schema.is_valid(&result));
    assert!(decode(root, result).is_err());
}

#[test]
fn canonical_and_derived_round_trip_and_validate() {
    let fixtures = common::fixtures();
    let roots: BTreeSet<_> = fixtures.iter().map(|f| f.root.as_str()).collect();
    assert_eq!(roots.len(), codegen::ROOTS.len());
    for fixture in fixtures {
        let label = format!("{}/{}", fixture.root, fixture.name);
        let result =
            decode(&fixture.root, fixture.value.clone()).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(result, fixture.value, "{label}");
        assert!(
            validator(&fixture.root).is_valid(&fixture.value),
            "{label}: {:?}",
            validator(&fixture.root)
                .iter_errors(&fixture.value)
                .collect::<Vec<_>>()
        );
    }
}

fn schema_tags(root: &str) -> BTreeSet<String> {
    let schema = schema(root);
    schema[if root == "turn_item_body" {
        "anyOf"
    } else {
        "oneOf"
    }]
    .as_array()
    .unwrap()
    .iter()
    .filter_map(|v| v["properties"]["type"]["const"].as_str().map(str::to_owned))
    .collect()
}
#[test]
fn inventory_covers_all_tags() {
    let fixtures = common::fixtures();
    for root in ["log_event", "turn_item_body", "client_frame", "host_frame"] {
        let actual: BTreeSet<_> = fixtures
            .iter()
            .filter(|f| f.root == root)
            .map(|f| f.value["type"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(actual, schema_tags(root), "{root}");
        if root == "log_event" {
            assert_eq!(
                actual,
                LogEvent::TYPE_TAGS.iter().map(|s| s.to_string()).collect()
            );
        }
    }
}

#[test]
fn normalize_reader_inputs() {
    for (path, text) in common::files("normalize") {
        let value: Value = serde_json::from_str(&text).unwrap();
        let root = value["root"].as_str().unwrap();
        assert!(validator(root).is_valid(&value["input"]), "{path}");
        assert_eq!(
            decode(root, value["input"].clone()).unwrap(),
            value["output"],
            "{path}"
        );
    }
}

#[test]
fn invalid_inputs_are_rejected() {
    for (path, text) in common::files("invalid") {
        let root = path.split('/').nth(1).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        // JSON Schema cannot compare normalized IDs across separate list entries.
        if path == "invalid/thread_start_mcp_input/duplicate_option_ids.json" {
            assert!(
                validator(root).is_valid(&value),
                "serde-only residual changed: {path}"
            );
        } else {
            assert!(!validator(root).is_valid(&value), "schema accepted {path}");
        }
        assert!(decode(root, value).is_err(), "serde accepted {path}");
    }
}

#[test]
fn inbox_item_fields_round_trip_and_default_counted() {
    let mut value = common::fixtures()
        .into_iter()
        .find(|f| f.root == "decision_item" && f.name == "pending_request")
        .unwrap()
        .value;
    value["kind"] = serde_json::json!("resend");
    value["botId"] = serde_json::json!("bot-1");
    value["dock"] = serde_json::json!({"threadId":"thread-1", "requestId":"request-1"});
    value["counted"] = serde_json::json!(true);
    assert_eq!(decode("decision_item", value.clone()).unwrap(), value);
    assert!(validator("decision_item").is_valid(&value));
    value.as_object_mut().unwrap().remove("counted");
    assert_eq!(decode("decision_item", value).unwrap()["counted"], false);
}

#[test]
fn max_safe_integer_survives_wire_round_trip() {
    let mut value = common::fixtures()
        .into_iter()
        .find(|f| f.root == "log_line" && f.name == "run_started")
        .unwrap()
        .value;
    value["seq"] = limits::MAX_SAFE_WIRE_INTEGER.into();
    let line: LogLine = serde_json::from_value(value.clone()).unwrap();
    let serialized = serde_json::to_value(&line).unwrap();
    assert_eq!(serialized["seq"], serde_json::json!(9007199254740991_u64));
    assert!(validator("log_line").is_valid(&serialized));
    assert_eq!(serde_json::from_value::<LogLine>(serialized).unwrap(), line);
}

/// v1 limits a decision reason to 2000 UTF-16 code units (JavaScript `length`). Serde enforces
/// exactly that; JSON Schema `maxLength` counts code points, so the schema bound is the same for
/// BMP text and looser outside it.
#[test]
fn decision_reason_counts_utf16_units_like_v1() {
    let answer =
        |reason: String| serde_json::json!({"id": "decision:1", "optionId": "a", "reason": reason});
    let escalate = |reason: String| serde_json::json!({"id": "decision:1", "reason": reason});
    let emoji = |n: usize| "\u{1F600}".repeat(n);
    let bmp = |n: usize| "é".repeat(n);
    for (make, root) in [
        (&answer as &dyn Fn(String) -> Value, "decision_answer_input"),
        (&escalate, "decision_escalate_input"),
    ] {
        // At the limit: both accept.
        for reason in [emoji(1000), bmp(DECISION_REASON_MAX_UTF16)] {
            let value = make(reason);
            assert!(decode(root, value.clone()).is_ok(), "{root}");
            assert!(validator(root).is_valid(&value), "{root}");
        }
        // One BMP character over: both reject.
        let value = make(bmp(DECISION_REASON_MAX_UTF16 + 1));
        assert!(decode(root, value.clone()).is_err(), "{root}");
        assert!(!validator(root).is_valid(&value), "{root}");
        // 1001 emoji = 1001 code points but 2002 UTF-16 units: v1 and serde reject; the
        // code-point schema bound cannot see it.
        let value = make(emoji(1001));
        assert!(decode(root, value.clone()).is_err(), "{root}");
        assert!(validator(root).is_valid(&value), "{root}");
        // v1 trims before counting: padding around a reason at the limit is accepted and
        // removed (the untrimming schema sees 2002 characters).
        let padded = format!(" {}\u{3000}", bmp(DECISION_REASON_MAX_UTF16));
        let decoded = decode(root, make(padded)).unwrap();
        assert_eq!(
            decoded["reason"],
            Value::from(bmp(DECISION_REASON_MAX_UTF16)),
            "{root}"
        );
        assert!(
            decode(
                root,
                make(format!(" {} ", bmp(DECISION_REASON_MAX_UTF16 + 1)))
            )
            .is_err()
        );
    }
}

#[test]
fn bot_instructions_limit_agrees_in_serde_and_schema() {
    let mut value = common::fixtures()
        .into_iter()
        .find(|f| f.root == "bot_profile")
        .unwrap()
        .value;
    for (text, ok) in [
        ("\u{e9}".repeat(limits::BOT_INSTRUCTIONS_MAX_CHARS), true),
        ("a".repeat(limits::BOT_INSTRUCTIONS_MAX_CHARS + 1), false),
        (
            "\u{e9}".repeat(limits::BOT_INSTRUCTIONS_MAX_CHARS + 1),
            false,
        ),
    ] {
        value["instructions"] = serde_json::json!(text);
        assert_eq!(
            serde_json::from_value::<BotProfile>(value.clone()).is_ok(),
            ok
        );
        assert_eq!(validator("bot_profile").is_valid(&value), ok);
    }
}

#[test]
fn sign_in_urls_are_http_only_in_serde_and_schema() {
    let probe = common::fixtures()
        .into_iter()
        .find(|f| f.root == "provider_probe_result" && f.name == "registry_signin")
        .unwrap()
        .value;
    for (url, ok) in [
        ("https://auth.example.invalid/x", true),
        ("HTTP://auth.example.invalid/x", true),
        ("https://auth.example.invalid/a b", true),
        ("javascript:alert(1)", false),
        ("vscode://auth/cb", false),
        (" https://padded.invalid", false),
        ("https://padded.invalid ", false),
        ("https://padded.invalid\t", false),
        ("https://padded.invalid\n", false),
        ("https://padded.invalid\u{3000}", false),
        ("https://padded.invalid\u{feff}", false),
    ] {
        let mut value = probe.clone();
        value["auth"]["action"]["url"] = serde_json::json!(url);
        assert_eq!(
            serde_json::from_value::<ProviderProbeResult>(value.clone()).is_ok(),
            ok,
            "serde {url:?}"
        );
        assert_eq!(
            validator("provider_probe_result").is_valid(&value),
            ok,
            "schema {url:?}"
        );
    }
}

#[test]
fn required_nullable_keys_must_be_present() {
    let install = serde_json::json!({
        "driver": "codex", "operationId": null, "phase": "idle", "downloadedBytes": 0,
        "totalBytes": null, "version": null, "installedVersion": null, "canRemove": false,
        "message": null
    });
    assert!(serde_json::from_value::<ProviderInstallState>(install.clone()).is_ok());
    for key in [
        "operationId",
        "totalBytes",
        "version",
        "installedVersion",
        "message",
    ] {
        let mut missing = install.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<ProviderInstallState>(missing).is_err(),
            "{key} may not be omitted"
        );
    }
    let note = serde_json::json!({"index": 0, "date": null, "text": "x"});
    assert!(serde_json::from_value::<ChannelBotNote>(note.clone()).is_ok());
    let mut missing = note;
    missing.as_object_mut().unwrap().remove("date");
    assert!(serde_json::from_value::<ChannelBotNote>(missing).is_err());
}

#[test]
fn provider_auth_response_debug_redacts_secrets() {
    let secret = "sentinel-secret-325";
    for response in [
        serde_json::json!({"type":"credentials", "values":{"password":secret}}),
        serde_json::json!({"type":"terminal", "data":secret}),
    ] {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({
            "type":"provider_auth_respond", "reqId":"r", "clientRequestId":"c",
            "instanceId":"codex", "flowId":"flow", "interactionId":"i", "response":response
        }))
        .unwrap();
        assert!(!format!("{frame:?}").contains(secret));
        assert!(!format!("{frame:#?}").contains(secret));
    }
}

/// Lane P3-F (lane C rule 1): a refused workspace file frame never echoes its path, contents or
/// version; contents are bounded by [limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES] (too large for a
/// fixture file), and the path bound counts UTF-16 units as v1 does.
#[test]
fn workspace_file_frames_refuse_without_echoing_and_bound_their_sizes() {
    let sentinel = "SENTINEL_WS_FILE_7731";
    let refused = [
        serde_json::json!({"type":"workspace_read_file", "reqId":"r", "clientRequestId":"c",
            "cwd":"/w", "relativePath": format!("{sentinel}\u{0}"), "extra": sentinel}),
        serde_json::json!({"type":"workspace_write_file", "threadId":"thread-1", "reqId":"r", "clientRequestId":"c",
            "cwd":"/w", "relativePath":"a.txt", "contents": sentinel, "expectedVersion": ""}),
        serde_json::json!({"type":"workspace_write_file", "threadId":"thread-1", "reqId":"r", "clientRequestId":"c",
            "cwd":"/w", "relativePath":"a.txt", "contents":"x",
            "expectedVersion": format!("{sentinel}{}", "v".repeat(200))}),
        serde_json::json!({"type":"workspace_asset_url", "reqId":"r", "clientRequestId":"c",
            "cwd":"/w", "relativePath": sentinel, "extra": sentinel}),
        serde_json::json!({"type":"workspace_git_status", "reqId":"r", "clientRequestId":"c",
            "cwd":"/w", "directoryPath": sentinel}),
        serde_json::json!({"type":"workspace_search_entries", "reqId":"r", "clientRequestId":"c",
            "input": {"cwd":"/w", "query": format!("{sentinel}{}", "q".repeat(256)), "limit": 5}}),
        serde_json::json!({"type":"workspace_search_entries", "reqId":"r", "clientRequestId":"c",
            "input": {"cwd":"/w", "query": sentinel, "limit": 5, "extra": sentinel}}),
        serde_json::json!({"type":"workspace_search_contents", "reqId":"r", "clientRequestId":"c",
            "input": {"cwd":"/w", "query": sentinel, "limit": 501, "caseSensitive": false,
            "wholeWord": false, "useRegex": false}}),
        serde_json::json!({"type":"workspace_search_contents", "reqId":"r", "clientRequestId":"c",
            "query": sentinel, "input": {"cwd":"/w", "query": sentinel, "limit": 5,
            "caseSensitive": false, "wholeWord": false, "useRegex": false}}),
    ];
    for frame in refused {
        let error = serde_json::from_value::<ClientFrame>(frame)
            .unwrap_err()
            .to_string();
        assert!(!error.contains(sentinel), "{error}");
    }
    let write = |contents: String| {
        serde_json::from_value::<ClientFrame>(
            serde_json::json!({"type":"workspace_write_file", "threadId":"thread-1",
            "reqId":"r", "clientRequestId":"c", "cwd":"/w", "relativePath":"a.txt",
            "contents": contents}),
        )
    };
    let max = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES;
    assert!(write("x".repeat(max)).is_ok());
    assert!(write("x".repeat(max + 1)).is_err());
    let read = |path: String| {
        serde_json::from_value::<ClientFrame>(serde_json::json!({"type":"workspace_read_file",
            "reqId":"r", "clientRequestId":"c", "cwd":"/w", "relativePath": path}))
    };
    let units = limits::WORKSPACE_FILE_PATH_MAX_UTF16;
    // "é" is one UTF-16 unit and two UTF-8 bytes; "😀" is two UTF-16 units.
    assert!(read("é".repeat(units)).is_ok());
    assert!(read("é".repeat(units + 1)).is_err());
    assert!(read("😀".repeat(units / 2)).is_ok());
    assert!(read(format!("{}a", "😀".repeat(units / 2))).is_err());
}

#[test]
fn workspace_file_thread_scope_roundtrips_and_rejects_null_and_unknown_fields() {
    let frames = [
        serde_json::json!({"type":"workspace_list_entries", "cwd":"/w", "directoryPath":""}),
        serde_json::json!({"type":"workspace_read_file", "cwd":"/w", "relativePath":"a"}),
        serde_json::json!({"type":"workspace_write_file", "cwd":"/w", "relativePath":"a", "contents":"x"}),
        serde_json::json!({"type":"workspace_asset_url", "cwd":"/w", "relativePath":"a"}),
        serde_json::json!({"type":"workspace_search_entries", "input":{"cwd":"/w", "query":"a", "limit":5}}),
        serde_json::json!({"type":"workspace_search_contents", "input":{"cwd":"/w", "query":"a", "limit":5, "caseSensitive":false, "wholeWord":false, "useRegex":false}}),
    ];
    let schema = validator("client_frame");
    for mut frame in frames {
        frame["reqId"] = "r".into();
        frame["clientRequestId"] = "c".into();
        frame["threadId"] = "thread-1".into();
        frame["machine"] = serde_json::json!({"nodeId":"node-1", "name":"Remote"});
        assert!(schema.is_valid(&frame), "{frame}");
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
        frame["threadId"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_err());
        frame["threadId"] = "thread-1".into();
        frame["extra"] = true.into();
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }
}

#[test]
fn workspace_write_requires_thread_and_closes_machine() {
    let frame = serde_json::json!({"type":"workspace_write_file", "threadId":"thread-1", "reqId":"r", "clientRequestId":"c",
        "cwd":"/project", "machine":{"nodeId":"node-1", "name":"Node"},
        "relativePath":"a.txt", "contents":"text"});
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    for (field, value) in [
        ("threadId", serde_json::Value::Null),
        ("machine", serde_json::Value::Null),
        (
            "machine",
            serde_json::json!({"nodeId":"node-1", "name":"Node", "extra":true}),
        ),
    ] {
        let mut invalid = frame.clone();
        invalid[field] = value;
        assert!(serde_json::from_value::<ClientFrame>(invalid).is_err());
    }
    let mut no_thread = frame;
    no_thread.as_object_mut().unwrap().remove("threadId");
    assert!(!validator("client_frame").is_valid(&no_thread));
    assert!(serde_json::from_value::<ClientFrame>(no_thread).is_err());
}

/// Lane C review on 2c8a37e (accepted residual, as C5-1/C5-2b/host_status): JSON Schema
/// `maxLength` counts code points, serde counts what v1 counts (UTF-16 units for a path, UTF-8
/// bytes for a version) and is authoritative. These non-ASCII values pass the schema and are
/// refused by serde.
#[test]
fn workspace_file_lengths_schema_counts_code_points_serde_counts_v1_units() {
    let schema = validator("client_frame");
    let astral_count = limits::WORKSPACE_FILE_PATH_MAX_UTF16 / 2 + 1;
    let read = serde_json::json!({"type":"workspace_read_file", "reqId":"r", "clientRequestId":"c",
        "cwd":"/w", "relativePath": "😀".repeat(astral_count)});
    assert!(
        schema.is_valid(&read),
        "{astral_count} code points <= {}",
        limits::WORKSPACE_FILE_PATH_MAX_UTF16
    );
    assert!(
        serde_json::from_value::<ClientFrame>(read).is_err(),
        "{} UTF-16 units > {}",
        astral_count * 2,
        limits::WORKSPACE_FILE_PATH_MAX_UTF16
    );
    let write = serde_json::json!({"type":"workspace_write_file", "threadId":"thread-1", "reqId":"r", "clientRequestId":"c",
        "cwd":"/w", "relativePath":"a.txt", "contents":"x", "expectedVersion": "é".repeat(65)});
    assert!(schema.is_valid(&write), "65 code points <= 128");
    assert!(
        serde_json::from_value::<ClientFrame>(write).is_err(),
        "130 UTF-8 bytes > 128"
    );
}

/// Lane C review on 887b576: the largest write frame and read answer, all control characters (six
/// bytes each in JSON), still fit [limits::WS_MAX_CLIENT_MESSAGE_BYTES].
#[test]
fn the_largest_workspace_file_frames_fit_a_websocket_message() {
    let worst = "\u{1}".repeat(limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES);
    let path = "é".repeat(limits::WORKSPACE_FILE_PATH_MAX_UTF16);
    let write: ClientFrame = serde_json::from_value(
        serde_json::json!({"type":"workspace_write_file", "threadId":"thread-1",
        "reqId":"r".repeat(64), "clientRequestId":"c".repeat(64), "cwd":"/w", "relativePath": path,
        "contents": worst, "expectedVersion": "v".repeat(limits::WORKSPACE_FILE_VERSION_MAX_BYTES),
        "textFormat":{"encoding":"utf-8","bom":true,"lineEnding":"crlf"}}),
    )
    .unwrap();
    let wire = serde_json::to_string(&write).unwrap();
    assert!(
        wire.len() <= limits::WS_MAX_CLIENT_MESSAGE_BYTES,
        "{}",
        wire.len()
    );
    let read = serde_json::json!({"type":"command_result","reqId":"r".repeat(64),"ok":true,
        "value":{"workspaceFile":{"relativePath": path, "contents": worst,
        "byteLength": limits::MAX_SAFE_WIRE_INTEGER, "truncated": true,
        "version": "v".repeat(limits::WORKSPACE_FILE_VERSION_MAX_BYTES),
        "textFormat":{"encoding":"utf-8","bom":true,"lineEnding":"mixed"}, "exists": true,
        "offset": limits::MAX_SAFE_WIRE_INTEGER, "nextOffset": limits::MAX_SAFE_WIRE_INTEGER}}});
    let frame: HostFrame = serde_json::from_value(read).unwrap();
    let wire = serde_json::to_string(&frame).unwrap();
    assert!(
        wire.len() <= limits::WS_MAX_CLIENT_MESSAGE_BYTES,
        "{}",
        wire.len()
    );
}

/// v1 trims credential field names (SetupOperationId) before use; two names that trim to the same
/// field are refused by serde (a JSON Schema cannot express this, so it is not an invalid fixture).
#[test]
fn credential_names_that_trim_to_one_field_are_refused() {
    let frame = |values: Value| {
        serde_json::json!({"type":"provider_auth_respond", "reqId":"r", "clientRequestId":"c",
            "instanceId":"codex", "flowId":"flow", "interactionId":"i",
            "response":{"type":"credentials", "values":values}})
    };
    let err = decode(
        "client_frame",
        frame(serde_json::json!({"apiKey":"a", " apiKey\t":"b"})),
    )
    .unwrap_err();
    assert!(err.contains("duplicate credential field name"), "{err}");
    let ok = decode(
        "client_frame",
        frame(serde_json::json!({" apiKey ":"a", "org":"b"})),
    )
    .unwrap();
    assert_eq!(
        ok["response"]["values"],
        serde_json::json!({"apiKey":"a", "org":"b"})
    );
}

/// Two environment entries naming the same variable (after trimming) are refused by serde (a
/// JSON Schema cannot express it); values and config paths never show in Debug.
#[test]
fn provider_instance_environment_is_unique_and_redacted() {
    let frame = |environment: Value| {
        serde_json::json!({"type":"set_provider_instance", "reqId":"r", "clientRequestId":"c",
            "instanceId":"codex", "driver":"codex", "enabled":true,
            "config":{"homePath":"/Users/SECRET_SENTINEL_path/.codex"}, "environment":environment})
    };
    let err = decode(
        "client_frame",
        frame(serde_json::json!([{"name":"KEY","value":"a"},{"name":" KEY ","value":null}])),
    )
    .unwrap_err();
    assert!(err.contains("duplicate environment variable name"), "{err}");
    let parsed: ClientFrame = serde_json::from_value(frame(
        serde_json::json!([{"name":"OPENAI_API_KEY","value":"SECRET_SENTINEL_env","sensitive":true}]),
    ))
    .unwrap();
    for text in [format!("{parsed:?}"), format!("{parsed:#?}")] {
        assert!(!text.contains("SECRET_SENTINEL"), "{text}");
        assert!(
            text.contains("OPENAI_API_KEY") && text.contains("homePath"),
            "{text}"
        );
    }
}

#[test]
fn auth_response_lengths_count_utf16() {
    let mut frame = serde_json::json!({"type":"provider_auth_respond", "reqId":"r", "clientRequestId":"c", "instanceId":"codex", "flowId":"flow", "interactionId":"i", "response":{"type":"terminal", "data":""}});
    for (count, valid) in [(2048, true), (2049, false)] {
        frame["response"]["data"] = "😀".repeat(count).into();
        assert_eq!(decode("client_frame", frame.clone()).is_ok(), valid);
    }
    frame["response"] =
        serde_json::json!({"type":"credentials", "values":{"key":"😀".repeat(8192)}});
    assert!(decode("client_frame", frame.clone()).is_ok());
    frame["response"]["values"]["key"] = "😀".repeat(8193).into();
    assert!(decode("client_frame", frame).is_err());
}

#[test]
fn client_command_future_enums_are_rejected() {
    let cases = [
        ("start_thread", "kind"),
        ("start_thread", "runtimeMode"),
        ("change_thread", "runtimeMode"),
        ("change_thread", "followUpMode"),
        ("resolve_request", "outcome"),
        ("send_input", "mode"),
        ("send_input", "attachments"),
    ];
    for (fixture, field) in cases {
        let path = format!(
            "{}/tests/fixtures/client_frame/{fixture}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut value: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        value[field] = if field == "attachments" {
            serde_json::json!([{ "type": "future", "id": "i", "name": "n", "mimeType": "text/plain", "sizeBytes": 1 }])
        } else {
            serde_json::json!("future")
        };
        assert!(
            decode("client_frame", value.clone()).is_err(),
            "serde accepted {fixture}.{field}"
        );
        assert!(
            !validator("client_frame").is_valid(&value),
            "schema accepted {fixture}.{field}"
        );
    }
}

#[test]
fn issue_recheck_schema_and_serde_reject_unpaired_or_mixed_filters() {
    let mut frame: Value =
        serde_json::from_str(include_str!("fixtures/client_frame/issue_search.json")).unwrap();
    frame["input"] = serde_json::json!({"state":"open","query":"","labels":[],"assignedToMe":false,"page":1,"createdSince":"2026-12-08T12:00:00Z","expectedAccountId":"viewer-1","expectedHost":"github.com","expectedRepository":"owner/repo"});
    assert!(decode("client_frame", frame.clone()).is_ok());
    assert!(validator("client_frame").is_valid(&frame));
    for (field, value) in [
        ("query", serde_json::json!("extra")),
        ("page", serde_json::json!(2)),
        ("offset", serde_json::json!(0)),
        ("expectedAccountId", serde_json::json!(" ")),
    ] {
        let mut invalid = frame.clone();
        invalid["input"][field] = value;
        assert!(
            decode("client_frame", invalid.clone()).is_err(),
            "serde accepted {field}"
        );
        assert!(
            !validator("client_frame").is_valid(&invalid),
            "schema accepted {field}"
        );
    }
    for field in [
        "createdSince",
        "expectedAccountId",
        "expectedHost",
        "expectedRepository",
    ] {
        let mut invalid = frame.clone();
        invalid["input"].as_object_mut().unwrap().remove(field);
        assert!(
            decode("client_frame", invalid.clone()).is_err(),
            "serde accepted missing {field}"
        );
        assert!(
            !validator("client_frame").is_valid(&invalid),
            "schema accepted missing {field}"
        );
    }
}

/// `RequestOpened.expiresAt`: the schema pattern checks the RFC 3339 shape; calendar ranges
/// (month lengths, leap years) are serde's alone, like the UTF-16 bound above. The store's append
/// check uses the same validator as serde.
#[test]
fn expires_at_calendar_dates_are_checked_by_serde() {
    let line = |expires: &str| {
        serde_json::json!({"at":"2026-11-28T10:00:00Z","itemId":null,"requestId":"example","runId":null,
            "seq":1,"summary":"example","type":"request.opened","v":1,"kind":"question","expiresAt":expires})
    };
    for ok in ["2028-02-29T00:00:00Z", "2026-11-30T09:00:00.000+09:00"] {
        assert!(decode("log_line", line(ok)).is_ok(), "{ok}");
        assert!(validator("log_line").is_valid(&line(ok)), "{ok}");
    }
    for impossible in [
        "2026-02-31T12:00:00Z",
        "2026-04-31T12:00:00Z",
        "2026-02-29T00:00:00Z",
    ] {
        assert!(
            decode("log_line", line(impossible)).is_err(),
            "{impossible}"
        );
        assert!(
            validator("log_line").is_valid(&line(impossible)),
            "{impossible}"
        );
    }
}

#[test]
fn project_results_reject_null_optional_fields() {
    for (root, field) in [
        ("project_list_result", "host"),
        ("project_read_result", "host"),
        ("project_create_result", "commitError"),
    ] {
        let mut value = common::fixtures()
            .into_iter()
            .find(|f| f.root == root)
            .unwrap()
            .value;
        value[field] = Value::Null;
        assert!(decode(root, value.clone()).is_err(), "serde {root}.{field}");
        assert!(!validator(root).is_valid(&value), "schema {root}.{field}");
    }
}

#[test]
fn projects_file_receipts_are_bounded_on_write() {
    let value = common::fixtures()
        .into_iter()
        .find(|f| f.root == "projects_file" && f.name == "receipts")
        .unwrap()
        .value;
    let mut file: ProjectsFile = serde_json::from_value(value).unwrap();
    file.receipts = vec![file.receipts[0].clone(); 200];
    let mut value = serde_json::to_value(&file).unwrap();
    assert!(serde_json::from_value::<ProjectsFile>(value.clone()).is_ok());
    let extra = value["receipts"][0].clone();
    value["receipts"].as_array_mut().unwrap().push(extra);
    assert!(serde_json::from_value::<ProjectsFile>(value).is_err());
    file.receipts.push(file.receipts[0].clone());
    assert!(serde_json::to_value(&file).is_err());
}

#[test]
fn project_receipts_require_digest_and_accepted_result() {
    let mut value = common::fixtures()
        .into_iter()
        .find(|f| f.root == "projects_file" && f.name == "receipts")
        .unwrap()
        .value;
    value["receipts"][0]["argsDigest"] = serde_json::json!("bad");
    value["receipts"][0]["result"] = Value::Null;
    assert!(decode("projects_file", value.clone()).is_err());
    assert!(!validator("projects_file").is_valid(&value));
}

#[test]
fn project_model_options_null_is_rejected() {
    let value = serde_json::json!({"title":"x","defaultModelSelection":{"instanceId":"p","model":"m","options":null}});
    assert!(decode("project_create_input", value.clone()).is_err());
    assert!(!validator("project_create_input").is_valid(&value));
}

#[test]
fn project_model_selection_normalizes_digest() {
    let padded = serde_json::json!({"title":"x","defaultModelSelection":{"instanceId":"p","model":" m ","options":[{"id":" i ","value":" v "}]}});
    let clean = serde_json::json!({"title":"x","defaultModelSelection":{"instanceId":"p","model":"m","options":[{"id":"i","value":"v"}]}});
    let a: ProjectCreateInput = serde_json::from_value(padded).unwrap();
    let b: ProjectCreateInput = serde_json::from_value(clean).unwrap();
    assert_eq!(
        project_args_digest(&a).unwrap(),
        project_args_digest(&b).unwrap()
    );
}

#[test]
fn project_model_selection_rejects_blank_without_echo() {
    for selection in [
        serde_json::json!({"instanceId":"p","model":" \u{feff} "}),
        serde_json::json!({"instanceId":"p","model":"m","options":[{"id":" \u{feff} ","value":true}]}),
        serde_json::json!({"instanceId":"p","model":"m","options":[{"id":"i","value":" \u{feff} "}]}),
    ] {
        for (kind, base) in [
            ("project_create_input", serde_json::json!({"title":"x"})),
            ("project_update_input", serde_json::json!({"projectId":"p"})),
        ] {
            let mut value = base;
            value["defaultModelSelection"] = selection.clone();
            let error = decode(kind, value.clone()).unwrap_err().to_string();
            assert!(!error.contains('\u{feff}'));
            assert!(!validator(kind).is_valid(&value));
        }
    }
}

#[test]
fn project_args_digest_is_canonical_and_normalized() {
    let a: ProjectCreateInput =
        serde_json::from_value(serde_json::json!({"title":" goat ","clientRequestId":"first"}))
            .unwrap();
    let b: ProjectCreateInput =
        serde_json::from_value(serde_json::json!({"clientRequestId":"second","title":"goat"}))
            .unwrap();
    assert_eq!(
        project_args_digest(&a).unwrap(),
        project_args_digest(&b).unwrap()
    );
    let a: serde_json::Value = serde_json::from_str(r#"{"nested":{"z":1,"a":2},"x":3}"#).unwrap();
    let b: serde_json::Value = serde_json::from_str(r#"{"x":3,"nested":{"a":2,"z":1}}"#).unwrap();
    assert_eq!(
        project_args_digest(&a).unwrap(),
        project_args_digest(&b).unwrap()
    );
}

#[test]
fn project_receipt_write_refuses_missing_accepted_result() {
    let value = common::fixtures()
        .into_iter()
        .find(|f| f.root == "projects_file" && f.name == "receipts")
        .unwrap()
        .value;
    let mut file: ProjectsFile = serde_json::from_value(value).unwrap();
    file.receipts[0].result = None;
    assert!(serde_json::to_value(file).is_err());
}

#[test]
fn mcp_inputs_reject_unknown_fields_without_echoing_them() {
    for (root, value) in [
        (
            "worktree_mcp_handoff_input",
            serde_json::json!({"branch":"x","SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "worktree_mcp_inventory_input",
            serde_json::json!({"SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "worktree_mcp_remove_input",
            serde_json::json!({"SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "worktree_mcp_cleanup_input",
            serde_json::json!({"SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "thread_organize_input",
            serde_json::json!({"action":"pin","SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "orchestrator_mcp_thread_search_input",
            serde_json::json!({"query":"hello","SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
    ] {
        let error = decode(root, value.clone()).unwrap_err();
        assert!(
            !error.contains("SENTINEL_FIELD") && !error.contains("SENTINEL_VALUE"),
            "{root}: {error}"
        );
        assert!(
            !validator(root).is_valid(&value),
            "{root}: schema accepted unknown field"
        );
    }
}

#[test]
fn project_inputs_reject_unknown_fields_without_echoing_them() {
    let cases = [
        (
            "project_list_input",
            serde_json::json!({"SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "project_read_input",
            serde_json::json!({"projectId":"p","SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "project_create_input",
            serde_json::json!({"title":"x","SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "project_update_input",
            serde_json::json!({"projectId":"p","SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "project_delete_input",
            serde_json::json!({"projectId":"p","SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "project_clone_input",
            serde_json::json!({"destinationPath":"x","SENTINEL_FIELD":"SENTINEL_VALUE"}),
        ),
        (
            "project_create_input",
            serde_json::json!({"title":"x","defaultModelSelection":{"instanceId":"codex","model":"x","SENTINEL_FIELD":"SENTINEL_VALUE"}}),
        ),
        (
            "project_create_input",
            serde_json::json!({"title":"x","defaultModelSelection":{"instanceId":"codex","model":"x","options":[{"id":"x","value":true,"SENTINEL_FIELD":"SENTINEL_VALUE"}]}}),
        ),
        (
            "project_create_input",
            serde_json::json!({"title":"x","scripts":[{"id":"a","name":"a","command":"a","icon":"play","runOnWorktreeCreate":false,"SENTINEL_FIELD":"SENTINEL_VALUE"}]}),
        ),
        (
            "project_update_input",
            serde_json::json!({"projectId":"p","projectIcon":{"kind":"emoji","emoji":"x","SENTINEL_FIELD":"SENTINEL_VALUE"}}),
        ),
    ];
    let mut failures = Vec::new();
    for (root, value) in cases {
        let result = decode(root, value.clone());
        match result {
            Ok(_) => failures.push(format!("{root}: serde accepted unknown field")),
            Err(e) if e.contains("SENTINEL_FIELD") || e.contains("SENTINEL_VALUE") => {
                failures.push(format!("{root}: error exposed sentinel"))
            }
            Err(_) => {}
        }
        if validator(root).is_valid(&value) {
            failures.push(format!("{root}: schema accepted unknown field"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("; "));
}

#[test]
fn project_closed_enums_do_not_echo_unknown_values() {
    for (root, value) in [
        (
            "project_clone_input",
            serde_json::json!({"destinationPath":"x","protocol":"SENTINEL_VALUE"}),
        ),
        (
            "project_update_input",
            serde_json::json!({"projectId":"p","defaultThreadEnvMode":"SENTINEL_VALUE"}),
        ),
        (
            "project_update_input",
            serde_json::json!({"projectId":"p","projectIcon":{"kind":"SENTINEL_VALUE"}}),
        ),
    ] {
        let error = decode(root, value).unwrap_err();
        assert!(
            !error.contains("SENTINEL_VALUE"),
            "{root}: error exposed sentinel"
        );
    }
}

#[test]
fn project_closed_types_never_echo_bad_values_and_reject_duplicate_keys() {
    let sentinel = "SENTINEL_VALUE";
    for error in [
        serde_json::from_str::<SourceControlCloneProtocol>(&format!("\"{sentinel}\""))
            .unwrap_err()
            .to_string(),
        serde_json::from_str::<ThreadEnvModeKnown>(&format!("\"{sentinel}\""))
            .unwrap_err()
            .to_string(),
        serde_json::from_str::<KnownProjectIcon>(&format!("{{\"kind\":\"{sentinel}\"}}"))
            .unwrap_err()
            .to_string(),
        serde_json::from_str::<ProjectCreateInput>(r#"{"title":"a","title":"b"}"#)
            .unwrap_err()
            .to_string(),
    ] {
        assert!(!error.contains(sentinel));
    }
}

#[test]
fn stopped_by_null_is_refused_by_serde() {
    let value: Value = serde_json::from_str(include_str!(
        "fixtures/invalid/log_line/run_finished_stopped_by_null.json"
    ))
    .unwrap();
    let error = serde_json::from_value::<LogLine>(value)
        .unwrap_err()
        .to_string();
    assert_eq!(error, "invalid type: null, expected a string");
}

#[test]
fn stopped_by_null_is_refused_by_schema() {
    let value: Value = serde_json::from_str(include_str!(
        "fixtures/invalid/log_line/run_finished_stopped_by_null.json"
    ))
    .unwrap();
    assert!(!validator("log_line").is_valid(&value));
}

#[test]
fn stopped_by_absence_and_card_null_follow_the_wire_contract() {
    use ts_rs::TS;
    let line: Value =
        serde_json::from_str(include_str!("fixtures/log_line/run_finished.json")).unwrap();
    let parsed: LogLine = serde_json::from_value(line.clone()).unwrap();
    let LogEvent::RunFinished(ref end) = parsed.event else {
        panic!("expected run.finished")
    };
    assert!(end.stopped_by.is_none());
    assert_eq!(serde_json::to_value(parsed).unwrap(), line);
    assert!(validator("log_line").is_valid(&line));
    let mut card: Value =
        serde_json::from_str(include_str!("fixtures/thread_card/example.json")).unwrap();
    assert!(validator("thread_card").is_valid(&card));
    let absent: ThreadCard = serde_json::from_value(card.clone()).unwrap();
    assert!(absent.latest_run_outcome.is_none());
    card["latestRunOutcome"] = Value::Null;
    assert!(validator("thread_card").is_valid(&card));
    let null: ThreadCard = serde_json::from_value(card).unwrap();
    assert!(null.latest_run_outcome.is_none());
    assert!(
        ThreadCard::decl(&ts_rs::Config::default())
            .contains("latestRunOutcome?: LatestRunOutcome | null")
    );
}

#[test]
fn subscribe_thread_window_and_thread_event_batch_follow_the_wire_contract() {
    let base = serde_json::json!({
        "type": "subscribe_thread",
        "subId": "sub-1",
        "threadId": "t-1",
        "after": null,
    });
    assert_eq!(decode("client_frame", base.clone()).unwrap(), base);
    assert!(validator("client_frame").is_valid(&base));

    let compact = serde_json::json!({
        "type": "subscribe_thread",
        "subId": "sub-1",
        "threadId": "t-1",
        "after": null,
        "compactWindow": true,
        "maxTurns": 3,
        "maxBytes": 131072,
        "acceptBatches": true,
    });
    assert_eq!(decode("client_frame", compact.clone()).unwrap(), compact);
    assert!(validator("client_frame").is_valid(&compact));

    // All new optional fields are absent-only: null is rejected by both serde and JSON Schema.
    for key in ["compactWindow", "maxTurns", "maxBytes", "acceptBatches"] {
        let mut bad = base.clone();
        bad[key] = Value::Null;
        assert!(
            decode("client_frame", bad.clone()).is_err(),
            "serde accepted {key}: null"
        );
        assert!(
            !validator("client_frame").is_valid(&bad),
            "schema accepted {key}: null"
        );
    }

    let mut batch: Value =
        serde_json::from_str(include_str!("fixtures/host_frame/thread_event_batch.json")).unwrap();
    assert_eq!(decode("host_frame", batch.clone()).unwrap(), batch);
    assert!(validator("host_frame").is_valid(&batch));
    batch["machine"] = serde_json::json!({"nodeId": "remote", "name": "Remote"});
    assert_eq!(decode("host_frame", batch.clone()).unwrap(), batch);
    assert!(validator("host_frame").is_valid(&batch));
    batch["machine"] = Value::Null;
    assert!(decode("host_frame", batch.clone()).is_err());
    assert!(!validator("host_frame").is_valid(&batch));
}

#[test]
fn project_clone_frames_are_closed_and_roundtrip() {
    let frames = [
        serde_json::json!({"type":"subscribe_project_clones","subId":"s"}),
        serde_json::json!({"type":"clone_project","reqId":"r","clientRequestId":"c","remoteUrl":"owner/repo","destinationPath":"/tmp/repo","title":"Repo","protocol":"ssh"}),
        serde_json::json!({"type":"cancel_project_clone","reqId":"r","clientRequestId":"c","cloneId":"id"}),
    ];
    for frame in frames {
        assert_eq!(decode("client_frame", frame.clone()).unwrap(), frame);
        assert!(validator("client_frame").is_valid(&frame));
        let mut bad = frame.clone();
        bad["unexpected"] = true.into();
        assert!(decode("client_frame", bad.clone()).is_err());
        assert!(!validator("client_frame").is_valid(&bad));
    }
    for field in ["title", "protocol"] {
        let mut bad = serde_json::json!({"type":"clone_project","reqId":"r","clientRequestId":"c","remoteUrl":"owner/repo","destinationPath":"/tmp/repo"});
        bad[field] = Value::Null;
        assert!(decode("client_frame", bad.clone()).is_err());
        assert!(!validator("client_frame").is_valid(&bad));
    }
    let snapshot = serde_json::json!({"cloneId":"id","projectId":null,"remoteUrl":"https://example.com/o/r","destinationPath":"/tmp/r","phase":"running","stage":"receiving","percent":12,"detail":null,"stalled":false,"error":null,"errorReason":null,"startedAt":"now","endedAt":null,"sequence":1});
    let host = serde_json::json!({"type":"project_clones","subId":"s","clones":[snapshot.clone()]});
    assert_eq!(decode("host_frame", host.clone()).unwrap(), host);
    assert!(validator("host_frame").is_valid(&host));
    let started: goat2_contracts::ProjectCloneStarted =
        serde_json::from_value(serde_json::json!({"cloneId":"id","snapshot":snapshot})).unwrap();
    assert_eq!(started.snapshot.percent, Some(12));
    let action: goat2_contracts::ProjectCloneActionResult =
        serde_json::from_value(serde_json::json!({"applied":true})).unwrap();
    assert!(action.applied);
}

#[test]
fn remote_thread_reads_require_a_valid_machine_when_present() {
    for mut frame in [
        serde_json::json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":null}),
        serde_json::json!({"type":"read_page","reqId":"r","threadId":"t","before":10,"limit":5}),
    ] {
        assert_eq!(decode("client_frame", frame.clone()).unwrap(), frame);
        frame["machine"] = serde_json::json!({"nodeId":"remote","name":"Remote"});
        assert_eq!(decode("client_frame", frame.clone()).unwrap(), frame);
        assert!(validator("client_frame").is_valid(&frame));
        for invalid in [
            Value::Null,
            serde_json::json!({"nodeId":"remote","name":"Remote","extra":true}),
        ] {
            frame["machine"] = invalid;
            assert!(decode("client_frame", frame.clone()).is_err());
            assert!(!validator("client_frame").is_valid(&frame));
        }
    }
}

#[test]
fn thread_card_start_hold_and_run_stop_roundtrip_and_reject_null() {
    let base: Value =
        serde_json::from_str(include_str!("fixtures/thread_card/example.json")).unwrap();
    let mut held = base.clone();
    held["startHold"] = serde_json::json!({
        "runId": "run-1",
        "reason": "unowned_turn",
        "nativeTurnId": "turn-9",
    });
    held["runStop"] = serde_json::json!({
        "runId": "run-1",
        "requestedAt": "2026-12-04T10:00:00Z",
        "unresponsiveAt": "2026-12-04T10:00:05Z",
        "background": false,
    });
    assert_eq!(decode("thread_card", held.clone()).unwrap(), held);
    assert!(validator("thread_card").is_valid(&held));

    let parsed: ThreadCard = serde_json::from_value(held.clone()).unwrap();
    assert_eq!(
        parsed.start_hold,
        Some(goat2_contracts::RunStartHold {
            run_id: goat2_contracts::RunId::new("run-1"),
            reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
            native_turn_id: Some("turn-9".to_owned()),
        })
    );
    assert_eq!(
        parsed.run_stop,
        Some(goat2_contracts::RunStopState {
            run_id: goat2_contracts::RunId::new("run-1"),
            requested_at: goat2_contracts::IsoDateTime("2026-12-04T10:00:00Z".to_owned()),
            unresponsive_at: Some(goat2_contracts::IsoDateTime(
                "2026-12-04T10:00:05Z".to_owned()
            )),
            background: false,
        })
    );

    let mut survivor = held.clone();
    survivor["startHold"] = serde_json::json!({
        "runId": "run-2",
        "reason": "restart_survivor",
    });
    assert_eq!(decode("thread_card", survivor.clone()).unwrap(), survivor);
    assert!(validator("thread_card").is_valid(&survivor));

    for key in ["startHold", "runStop"] {
        let mut bad = base.clone();
        bad[key] = Value::Null;
        assert!(decode("thread_card", bad.clone()).is_err(), "{key}: null");
        assert!(
            !validator("thread_card").is_valid(&bad),
            "schema accepted {key}: null"
        );
    }

    let mut bad_hold = held.clone();
    bad_hold["startHold"]["nativeTurnId"] = Value::Null;
    assert!(decode("thread_card", bad_hold.clone()).is_err());
    assert!(!validator("thread_card").is_valid(&bad_hold));

    let mut bad_stop = held.clone();
    bad_stop["runStop"]["unresponsiveAt"] = Value::Null;
    assert!(decode("thread_card", bad_stop.clone()).is_err());
    assert!(!validator("thread_card").is_valid(&bad_stop));

    let decl = <ThreadCard as ts_rs::TS>::decl(&ts_rs::Config::default());
    assert!(decl.contains("startHold?: RunStartHold"), "{decl}");
    assert!(decl.contains("runStop?: RunStopState"), "{decl}");
}

#[test]
fn stop_held_turn_frame_and_outcome_roundtrip_and_reject_unknown() {
    let frame = serde_json::json!({
        "type": "stop_held_turn",
        "reqId": "req-hold-1",
        "clientRequestId": "cid-hold-1",
        "threadId": "thr-hold-1",
        "nativeTurnId": "turn-foreign-1",
    });
    assert_eq!(decode("client_frame", frame.clone()).unwrap(), frame);
    assert!(validator("client_frame").is_valid(&frame));

    let mut null_turn = frame.clone();
    null_turn["nativeTurnId"] = Value::Null;
    assert!(decode("client_frame", null_turn.clone()).is_err());
    assert!(!validator("client_frame").is_valid(&null_turn));

    let mut extra_field = frame.clone();
    extra_field["unexpected"] = Value::Bool(true);
    assert!(decode("client_frame", extra_field.clone()).is_err());
    assert!(!validator("client_frame").is_valid(&extra_field));

    for outcome in ["stopped", "stopping", "none"] {
        let result = serde_json::json!({
            "type": "command_result",
            "reqId": "req-hold-1",
            "ok": true,
            "value": {
                "threadId": "thr-hold-1",
                "stopHeldTurnOutcome": outcome,
            },
        });
        assert_eq!(decode("host_frame", result.clone()).unwrap(), result);
        assert!(validator("host_frame").is_valid(&result));
    }

    let bad_outcome = serde_json::json!({
        "type": "command_result",
        "reqId": "req-hold-1",
        "ok": true,
        "value": {
            "threadId": "thr-hold-1",
            "stopHeldTurnOutcome": "maybe",
        },
    });
    assert!(decode("host_frame", bad_outcome.clone()).is_err());
    assert!(!validator("host_frame").is_valid(&bad_outcome));
}

#[test]
fn goal_control_frame_and_result_roundtrip_and_reject_unknown() {
    for action in ["resume", "pause", "clear"] {
        let frame = serde_json::json!({
            "type": "goal_control",
            "reqId": "req-goal-1",
            "clientRequestId": "cid-goal-1",
            "threadId": "thr-goal-1",
            "action": action,
        });
        assert_eq!(decode("client_frame", frame.clone()).unwrap(), frame);
        assert!(validator("client_frame").is_valid(&frame));
    }

    let bad_action = serde_json::json!({
        "type": "goal_control",
        "reqId": "req-goal-1",
        "clientRequestId": "cid-goal-1",
        "threadId": "thr-goal-1",
        "action": "stop",
    });
    assert!(decode("client_frame", bad_action.clone()).is_err());
    assert!(!validator("client_frame").is_valid(&bad_action));

    let extra_field = serde_json::json!({
        "type": "goal_control",
        "reqId": "req-goal-1",
        "clientRequestId": "cid-goal-1",
        "threadId": "thr-goal-1",
        "action": "pause",
        "unexpected": true,
    });
    assert!(decode("client_frame", extra_field.clone()).is_err());
    assert!(!validator("client_frame").is_valid(&extra_field));

    let paused = serde_json::json!({
        "type": "command_result",
        "reqId": "req-goal-1",
        "ok": true,
        "value": {
            "threadId": "thr-goal-1",
            "goalControl": {
                "goal": {
                    "objective": "Ship 1-click goal control",
                    "status": "paused",
                },
                "cleared": false,
            },
        },
    });
    assert_eq!(decode("host_frame", paused.clone()).unwrap(), paused);
    assert!(validator("host_frame").is_valid(&paused));

    let cleared = serde_json::json!({
        "type": "command_result",
        "reqId": "req-goal-2",
        "ok": true,
        "value": {
            "threadId": "thr-goal-1",
            "goalControl": {
                "cleared": true,
            },
        },
    });
    assert_eq!(decode("host_frame", cleared.clone()).unwrap(), cleared);
    assert!(validator("host_frame").is_valid(&cleared));
}

#[test]
fn review_comment_optional_hunk_roundtrip_and_older_payload() {
    let base = serde_json::json!({"id":"c","author":null,"body":"suggestion","createdAt":"2026-01-01T00:00:00Z","url":null});
    let old: goat2_contracts::PullRequestThreadComment =
        serde_json::from_value(base.clone()).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap(), base);
    let mut with_hunk = base;
    with_hunk["diffHunk"] = serde_json::json!("@@ -1 +1 @@\n-old\n+new");
    with_hunk["originalStartLine"] = serde_json::json!(1);
    with_hunk["originalLine"] = serde_json::json!(1);
    let parsed: goat2_contracts::PullRequestThreadComment =
        serde_json::from_value(with_hunk.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), with_hunk);
    let mut oversized = with_hunk.clone();
    oversized["diffHunk"] = serde_json::json!("é".repeat(4097));
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestThreadComment>(oversized).is_err()
    );
    with_hunk["originalLine"] = serde_json::json!(0);
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestThreadComment>(with_hunk).is_err()
    );
}

#[test]
fn persistence_control_is_closed_and_fenced_by_run() {
    for action in ["pause", "resume"] {
        let frame = serde_json::json!({
            "type": "persistence_control", "reqId": "req", "clientRequestId": "cmd",
            "threadId": "thread", "action": action, "expectedRunId": "run"
        });
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(decoded.client_request_id(), Some("cmd"));
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
        let schema = validator("client_frame");
        assert!(schema.is_valid(&frame));
        for (field, value) in [
            ("action", Value::from("stop")),
            ("unexpected", Value::from(true)),
            ("expectedRunId", Value::from("")),
            ("expectedRunId", Value::Null),
            ("threadId", Value::from("")),
            ("machine", Value::Null),
        ] {
            let mut bad = frame.clone();
            bad[field] = value;
            assert!(decode("client_frame", bad.clone()).is_err(), "{bad}");
            assert!(!schema.is_valid(&bad), "{bad}");
        }
    }
}

#[test]
fn persistence_is_explicit_and_stripped_only_for_new_threads() {
    for (option, expected) in [
        (
            serde_json::json!({"id":"persistenceMode","value":true}),
            Some(true),
        ),
        (
            serde_json::json!({"id":"persistenceMode","value":false}),
            Some(false),
        ),
        (
            serde_json::json!({"id":"reasoningEffort","value":"persistent"}),
            Some(true),
        ),
        (
            serde_json::json!({"id":"persistenceMode","value":"true"}),
            None,
        ),
    ] {
        let selected: ModelSelection = serde_json::from_value(serde_json::json!({
            "model":"m", "instanceId":"i",
            "options":[{"id":"serviceTier","value":"default"}, option]
        }))
        .unwrap();
        assert_eq!(selected.persistence_mode(), expected);
        let inherited = selected.without_persistence();
        assert_eq!(inherited.persistence_mode(), None);
        assert_eq!(
            inherited.options.unwrap(),
            vec![ProviderOptionSelection {
                id: "serviceTier".into(),
                value: ProviderOptionSelectionValue::Text("default".into())
            }]
        );
    }
}
