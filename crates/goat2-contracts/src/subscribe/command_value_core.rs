//! `CommandValue` fields, part 1 of 2: artifacts, storage, device/fleet, bots, thread location, project clones,
//! worktrees, storage cleanup, checkpoint revert, providers, phones, attachments, computer use, handoff take-over,
//! thread/turn ids, terminals, git, forge reads, thread search, MCP/skills, workspace files, projects, stops and goals.
//! Each part appends its fields and passes them on; the last part calls `command_value_struct!` in `subscribe.rs`.

macro_rules! command_value_core {
    ($($fields:tt)*) => {
        command_value_ops! {
            $($fields)*
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactListValue")]
            pub artifact_list: Option<Box<crate::ArtifactListValue>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactQueryValue")]
            pub artifact_query: Option<Box<crate::ArtifactQueryValue>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactFacetsValue")]
            pub artifact_facets: Option<Box<crate::ArtifactFacetsValue>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactPreviewsValue")]
            pub artifact_previews: Option<Box<crate::ArtifactPreviewsValue>>,
            /// `artifact_share`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactSharesValue")]
            pub artifact_shares: Option<Box<crate::ArtifactSharesValue>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactDetailValue")]
            pub artifact_detail: Option<Box<crate::ArtifactDetailValue>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactTextValue")]
            // Boxed to keep `CommandValue` small on the debug command stack.
            pub artifact_text: Option<Box<crate::ArtifactTextValue>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactWriteValue")]
            pub artifact_write: Option<Box<crate::ArtifactWriteValue>>,
            /// `artifact_delete`: the record as it was.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactDeletedValue")]
            pub artifact_deleted: Option<Box<crate::ArtifactDeletedValue>>,
            /// `artifact_save_to_workspace`: the written file.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ArtifactSavedValue")]
            pub artifact_saved: Option<Box<crate::ArtifactSavedValue>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "StorageMeasurement")]
            pub storage_measurement: Option<Box<StorageMeasurement>>,
            /// `compact_storage`: what the pass did.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "StorageCompaction")]
            pub storage_compaction: Option<Box<StorageCompaction>>,
            /// `device_settings`: the device service's JSON for that step.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional, type = "unknown")]
            #[schemars(with = "serde_json::Value")]
            pub device_settings: Option<Box<serde_json::Value>>,
            /// `fleet_routing`: that machine's Remote MCP Connect JSON for that step.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional, type = "unknown")]
            #[schemars(with = "serde_json::Value")]
            pub fleet_routing: Option<Box<serde_json::Value>>,
            /// `list_bots`: that machine's bots, archived ones included.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional, as = "Option<Vec<BotProfile>>")]
            #[schemars(with = "Vec<BotProfile>")]
            pub bots: Option<Box<Vec<BotProfile>>>,
            /// `pool_primary_set`: the primary computer the Pool's record now names.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional, as = "Option<crate::PoolPrimaryResult>")]
            #[schemars(with = "crate::PoolPrimaryResult")]
            pub pool_primary: Option<Box<crate::PoolPrimaryResult>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "ThreadLocation")]
            pub thread_location: Option<Box<ThreadLocation>>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub project_clone_started: Option<Box<crate::ProjectCloneStarted>>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub project_clone_action: Option<crate::ProjectCloneActionResult>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "MachineNewThreadOptions")]
            pub machine_new_thread_options: Option<Box<MachineNewThreadOptions>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::WorktreeInventory")]
            pub worktree_inventory: Option<Box<crate::WorktreeInventory>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::WorktreeRemoval")]
            pub worktree_removal: Option<Box<crate::WorktreeRemoval>>,
            /// `clean_worktree_build_artifacts` (P5-09).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::WorktreeBuildArtifactsCleanup")]
            pub worktree_build_artifacts_cleanup: Option<Box<crate::WorktreeBuildArtifactsCleanup>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::storage_cleanup::StorageCleanupReport")]
            pub storage_cleanup_report: Option<Box<crate::storage_cleanup::StorageCleanupReport>>,
            /// `run_storage_cleanup` / `respond_worktree_cleanup_preview`: the run this request started
            /// or joined (lane WC). Absent when the request started nothing.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::storage_cleanup::StorageCleanupRun")]
            pub storage_cleanup_run: Option<Box<crate::storage_cleanup::StorageCleanupRun>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::storage_cleanup::ThreadWorkspaceStatus")]
            pub thread_workspace_status: Option<Box<crate::storage_cleanup::ThreadWorkspaceStatus>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::storage_cleanup::ThreadWorkspaceRestoreResult")]
            pub thread_workspace_restore: Option<Box<crate::storage_cleanup::ThreadWorkspaceRestoreResult>>,
            /// Result of revert_checkpoint.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::vcs::CheckpointRevertResult")]
            pub checkpoint_revert: Option<Box<crate::vcs::CheckpointRevertResult>>,
            /// Result of handoff_worktree.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub worktree_handoff: Option<Box<crate::WorktreeMcpHandoffResult>>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub install_state: Option<Box<ProviderInstallState>>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub auth_state: Option<Box<ProviderAuthState>>,
            /// True when `provider_auth_start` started a brand-new flow; false when returning an
            /// already-running flow on that instance.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub auth_flow_created: Option<bool>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub accepted: Option<bool>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub registry_search: Option<AcpRegistrySearchResult>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub registry_prepare: Option<Box<AcpRegistryPrepareResult>>,
            /// Result of `uninstall_acp_registry_managed_binary`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub registry_uninstall: Option<AcpRegistryManagedBinaryUninstallResult>,
            /// Result of `list_acp_registry_sessions`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub acp_sessions: Option<Box<crate::AcpRegistryListSessionsResult>>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub notes: Option<Box<ChannelListBotNotesResult>>,
            /// Result of `list_bot_work`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub bot_work: Option<Vec<crate::bot::BotWorkRow>>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub turn_item: Option<Box<TurnItem>>,
            /// Reply-only get_turn_item detail; absent unless a subagent transcript can be read. Never logged or live.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::SubagentActivity")]
            pub subagent_activity: Option<crate::SubagentActivity>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            #[schemars(with = "Option<BotProfile>")]
            pub bot: Option<Box<BotProfile>>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub bot_proposals: Option<Vec<crate::BotProposal>>,
            /// Result of create_phone_invite (R-D). Holds the invite secret: local UI socket only, never logged. Absent-only.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PhoneInvite")]
            pub phone_invite: Option<Box<crate::PhoneInvite>>,
            /// `create_attachment_upload_url` (C5-36): where to POST the bytes. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::AttachmentUploadUrl")]
            pub attachment_upload: Option<Box<crate::AttachmentUploadUrl>>,
            /// Result of listing or revoking always-allowed apps; absent-only.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ComputerUseApps")]
            pub computer_use_apps: Option<Box<crate::ComputerUseApps>>,
            /// Result of zero-prompt `list_desktop_apps` for the `@` picker; absent-only.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::DesktopAppsListing")]
            pub desktop_apps: Option<Box<crate::DesktopAppsListing>>,
            /// `computer_use_permissions` (C5-38). Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ComputerUsePermissions")]
            pub computer_use_permissions: Option<Box<crate::ComputerUsePermissions>>,
            /// `computer_use_install_driver`: the verified driver now in place. Absent-only; null is
            /// invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ComputerUseDriverInstall")]
            pub computer_use_driver_install: Option<Box<crate::ComputerUseDriverInstall>>,
            /// Result of `stop_computer_use` and `resume_computer_use`. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ComputerUseControlState")]
            pub computer_use_state: Option<Box<crate::ComputerUseControlState>>,
            /// Result of `handoff_take_over`. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "HandoffTakeOverResult")]
            pub handoff_take_over: Option<Box<HandoffTakeOverResult>>,

            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub thread_id: Option<ThreadId>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub bot_id: Option<BotId>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub input_id: Option<InputId>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub run_id: Option<RunId>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub request_id: Option<RequestId>,
            /// True when this `clientRequestId` was already applied and the earlier result is returned. A
            /// refusal of a passing condition is not kept this way: its retry runs again ([ClientFrame]).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub deduped: Option<bool>,
            /// `terminal_open` / `terminal_open_tui`: the terminal started.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub terminal: Option<Box<crate::terminal::TerminalSummary>>,
            /// `terminal_list`: the thread's terminals.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub terminals: Option<Vec<crate::terminal::TerminalSummary>>,
            /// Result of list_refs.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub list_refs: Option<Box<crate::VcsListRefsResult>>,
            /// Result of `git_status` (P3-G). Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitStatusResult")]
            pub git_status: Option<Box<crate::GitStatusResult>>,
            /// Result of `git_run_action` (P3-G). Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitActionResult")]
            pub git_action: Option<Box<crate::GitActionResult>>,
            /// Result of `git_pull`.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitPullResult")]
            pub git_pull: Option<Box<crate::GitPullResult>>,
            /// Result of `git_create_branch`. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitCreateBranchResult")]
            pub git_create_branch: Option<Box<crate::GitCreateBranchResult>>,
            /// Result of `git_checkout_branch`. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitCheckoutBranchResult")]
            pub git_checkout_branch: Option<Box<crate::GitCheckoutBranchResult>>,
            /// Result of `git_init`. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitPreparePullRequestThreadResult")]
            pub git_prepare_pull_request_thread: Option<Box<crate::GitPreparePullRequestThreadResult>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitInitResult")]
            pub git_init: Option<crate::GitInitResult>,
            /// Result of `git_apply_patch`. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitApplyPatchResult")]
            pub git_apply_patch: Option<Box<crate::GitApplyPatchResult>>,
            /// Result of `publish_repository`. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PublishRepositoryResult")]
            pub publish_repository: Option<Box<crate::PublishRepositoryResult>>,
            /// Result of `git_delete_branch`. Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GitDeleteBranchResult")]
            pub git_delete_branch: Option<Box<crate::GitDeleteBranchResult>>,
            /// Result of `forge_providers` (P3-G). Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "Vec<crate::ForgeProviderStatus>")]
            pub forge_providers: Option<Vec<crate::ForgeProviderStatus>>,
            /// Result of `forge_github_app` (forge lane L2). Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ForgeGithubAppStatus")]
            pub forge_github_app: Option<Box<crate::ForgeGithubAppStatus>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestListResult")]
            pub pull_request_list: Option<Box<crate::PullRequestListResult>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestSearchResult")]
            pub pull_request_search: Option<Box<crate::PullRequestSearchResult>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::IssueDetail")]
            pub issue: Option<Box<crate::IssueDetail>>,
            /// Result of `pull_request_get` (P3-G). Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestSummary")]
            // Boxed to keep `CommandValue` small on the debug command stack.
            pub pull_request: Option<Box<crate::PullRequestSummary>>,
            /// Result of `pull_request_get` when `includeDetail` is true (P3-G). Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::PullRequestDetail")]
            pub pull_request_detail: Option<Box<crate::PullRequestDetail>>,
            /// Result of `thread_pull_request` (P3-G). Absent-only; null is invalid.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ThreadPullRequestStatus")]
            pub thread_pull_request: Option<Box<crate::ThreadPullRequestStatus>>,
            /// Result of search_threads (P5-S).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            pub search_threads: Option<Box<crate::ThreadSearchResults>>,
            /// `create_asset_url`: the minted URL.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub asset_url: Option<Box<crate::mcp_app::AssetUrl>>,
            /// `artifact_render_open` (GOAT Artifacts P1-C): the frame URL and any bridge handle.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub artifact_render: Option<Box<crate::ArtifactRender>>,
            /// `mcp_app_request` `call_tool`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub mcp_call_tool: Option<Box<crate::mcp_app::McpAppCallToolResult>>,
            /// Result of `rescan_global_skills` and `remove_global_skill` (W4-3).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub global_skills: Option<Box<crate::skills_mcp::GlobalSkillsInventory>>,
            /// Redacted external MCP server config saved by `upsert_mcp_server` (W4-3).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub mcp_server: Option<Box<crate::skills_mcp::McpServerConfig>>,
            /// `mcp_app_request` `tool_info`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub mcp_tool_info: Option<Box<crate::mcp_app::McpAppToolInfo>>,
            /// `mcp_app_request` `read_resource`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub mcp_read_resource: Option<crate::mcp_app::McpAppReadResourceResult>,
            /// `workspace_list_entries`: the folder's children.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[ts(optional)]
            pub workspace_listing: Option<crate::workspace_files::WorkspaceListing>,
            /// `browse_directory`: the folder listed and its matching child folders (C5-23).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::browse::DirectoryBrowse")]
            pub directory_browse: Option<Box<crate::browse::DirectoryBrowse>>,
            /// `workspace_read_file`: the file's text (or one page of it).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::workspace_files::WorkspaceFile")]
            pub workspace_file: Option<Box<crate::workspace_files::WorkspaceFile>>,
            /// `workspace_write_file`: the file was saved.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::workspace_files::WorkspaceFileWritten")]
            pub workspace_file_written: Option<Box<crate::workspace_files::WorkspaceFileWritten>>,
            /// `workspace_create_directory`: the folder was made.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::workspace_files::WorkspaceDirectoryCreated")]
            pub workspace_directory_created: Option<crate::workspace_files::WorkspaceDirectoryCreated>,
            /// `create_directory`: the folder that was made, by name and full path.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::browse::DirectoryBrowseEntry")]
            pub directory_created: Option<Box<crate::browse::DirectoryBrowseEntry>>,
            /// `workspace_git_status`: the workspace's changed paths.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::workspace_files::WorkspaceGitStatusList")]
            pub workspace_git_status: Option<crate::workspace_files::WorkspaceGitStatusList>,
            /// `workspace_search_entries`: matching file and folder names, best first.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::project_search::ProjectSearchEntriesResult")]
            pub workspace_search_entries: Option<crate::project_search::ProjectSearchEntriesResult>,
            /// `workspace_search_contents`: matching lines.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::project_search::ProjectSearchContentsResult")]
            pub workspace_search_contents: Option<Box<crate::project_search::ProjectSearchContentsResult>>,
            /// `create_project`: the new project (`commitError` when the first commit of a title-only
            /// creation failed; the project exists either way).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ProjectCreateResult")]
            pub project_created: Option<Box<crate::ProjectCreateResult>>,
            /// `update_project`: the updated project; `delete_project`: the deleted one.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::Project")]
            pub project: Option<Box<crate::Project>>,
            /// `open_project_folder`: the folder's project and whether this command created it.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::ProjectOpened")]
            pub project_opened: Option<Box<crate::ProjectOpened>>,
            /// `stop_agents`: one result per target, in request order. Absent for every other command;
            /// never null.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "crate::stop_agents::results"
            )]
            #[ts(optional, as = "Option<Vec<crate::StopAgentResult>>")]
            #[schemars(with = "Vec<crate::StopAgentResult>", length(max = 256))]
            pub stop_agents: Option<Vec<crate::StopAgentResult>>,
            /// Result of `stop_held_turn` (GOAT 1 `OrchestrationV2StopHeldTurnResult.outcome`).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "StopHeldTurnOutcome")]
            pub stop_held_turn_outcome: Option<StopHeldTurnOutcome>,
            // Boxed like the other struct payloads here: `CommandValue` is held by value in many debug
            // async frames on the command path, so every inline byte costs stack ~180 times over.
            /// Result of `goal_control`: updated native thread goal and clear flag.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            #[ts(optional)]
            #[schemars(with = "crate::GoalControlResult")]
            pub goal_control: Option<Box<crate::GoalControlResult>>,
        }
    };
}
