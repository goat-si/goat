//! The command check the WebSocket router and core share (moved from goat2-host `core/commands.rs`,
//! PART_HOT Wave 2 W2-ports).

use crate::api::{Command, CommandError, Reason, WsHost, command_error};

/// Refuse filesystem and process operations addressed to a thread owned by another host.
/// Cwd-only requests deliberately remain local project operations.
#[allow(clippy::result_large_err)]
pub fn require_local_thread_for_command(
    host: &dyn WsHost,
    frame: &Command,
) -> Result<(), CommandError> {
    let machine = crate::ws::remote_panel::panel_machine(frame);
    let thread_id = match frame {
        Command::WorkspaceListEntries { thread_id, .. }
        | Command::WorkspaceReadFile { thread_id, .. }
        | Command::WorkspaceAssetUrl { thread_id, .. }
        | Command::WorkspaceGitStatus { thread_id, .. }
        | Command::WorkspaceSearchEntries { thread_id, .. }
        | Command::WorkspaceSearchContents { thread_id, .. }
        | Command::SubscribeWorkspace { thread_id, .. }
        | Command::TerminalClose { thread_id, .. }
        | Command::TerminalClear { thread_id, .. }
        | Command::TerminalRestart { thread_id, .. }
        | Command::SubscribeTerminal { thread_id, .. }
        | Command::TerminalInput { thread_id, .. }
        | Command::TerminalResize { thread_id, .. }
        | Command::ListRefs { thread_id, .. }
        | Command::ForgeProviders { thread_id, .. }
        | Command::PullRequestList { thread_id, .. }
        | Command::PullRequestSearch { thread_id, .. }
        | Command::PullRequestGet { thread_id, .. }
        | Command::IssueWrite { thread_id, .. }
        | Command::PullRequestRunAction { thread_id, .. }
        | Command::PullRequestUpdate { thread_id, .. }
        | Command::PullRequestComment { thread_id, .. }
        | Command::PullRequestUpdateComment { thread_id, .. }
        | Command::PullRequestSubmitReview { thread_id, .. }
        | Command::PullRequestReplyThread { thread_id, .. }
        | Command::PullRequestSetThreadResolution { thread_id, .. }
        | Command::PullRequestSetReaction { thread_id, .. }
        | Command::PullRequestSetFileViewed { thread_id, .. }
        | Command::PullRequestRequestReviewers { thread_id, .. }
        | Command::PullRequestSetLabels { thread_id, .. }
        | Command::PullRequestSetMilestone { thread_id, .. }
        | Command::PullRequestSetAssignees { thread_id, .. }
        | Command::PullRequestReviewerCandidates { thread_id, .. }
        | Command::PullRequestLabelCandidates { thread_id, .. }
        | Command::PullRequestBaseCandidates { thread_id, .. }
        | Command::PullRequestMilestoneCandidates { thread_id, .. }
        | Command::PullRequestAssigneeCandidates { thread_id, .. }
        | Command::PullRequestCapabilities { thread_id, .. }
        | Command::PullRequestCheckLog { thread_id, .. }
        | Command::IssueGet { thread_id, .. }
        | Command::IssueComments { thread_id, .. }
        | Command::IssueSearch { thread_id, .. }
        | Command::PullRequestWorkflowRuns { thread_id, .. }
        | Command::PullRequestDeployments { thread_id, .. }
        | Command::PullRequestTimeline { thread_id, .. }
        | Command::PullRequestViewedFiles { thread_id, .. }
        | Command::PullRequestDiff { thread_id, .. }
        | Command::PullRequestDiffFileContents { thread_id, .. }
        | Command::PullRequestLinkedThreads { thread_id, .. } => thread_id.as_ref(),
        Command::GitStatus { thread_id, .. }
        | Command::GitPull { thread_id, .. }
        | Command::GitRunAction { thread_id, .. }
        | Command::GitCreateBranch { thread_id, .. }
        | Command::GitCheckoutBranch { thread_id, .. }
        | Command::GitPreparePullRequestThread { thread_id, .. }
        | Command::GitInit { thread_id, .. }
        | Command::GitApplyPatch { thread_id, .. }
        | Command::PublishRepository { thread_id, .. }
        | Command::GitDeleteBranch { thread_id, .. }
        | Command::RemoveWorktree { thread_id, .. }
        | Command::SubscribePullRequest { thread_id, .. }
        | Command::SubscribeVcsStatus { thread_id, .. }
        | Command::SubscribeVcsBranch { thread_id, .. }
        | Command::VcsRefreshUpstream { thread_id, .. }
        | Command::RescanGlobalSkills { thread_id, .. } => thread_id.as_ref(),
        Command::WorkspaceWriteFile { thread_id, .. }
        | Command::WorkspaceCreateDirectory { thread_id, .. }
        | Command::TerminalOpen { thread_id, .. }
        | Command::TerminalOpenTui { thread_id, .. }
        | Command::TerminalList { thread_id, .. }
        | Command::VcsDiff { thread_id, .. }
        | Command::VcsPatch { thread_id, .. }
        | Command::VcsDiffFileContents { thread_id, .. }
        | Command::RestoreThreadWorkspace { thread_id, .. }
        | Command::RevertCheckpoint { thread_id, .. }
        | Command::CheckpointRestore { thread_id, .. }
        | Command::CheckpointRedo { thread_id, .. }
        | Command::ChangeThreadWorkspace { thread_id, .. }
        | Command::HandoffWorktree { thread_id, .. }
        | Command::OffloadThread { thread_id, .. }
        | Command::DeleteFinishedThreads { thread_id, .. }
        | Command::ThreadPullRequest { thread_id, .. }
        | Command::LinkThreadPullRequest { thread_id, .. }
        | Command::UnlinkThreadPullRequest { thread_id, .. }
        | Command::WatchThreadPullRequest { thread_id, .. }
        | Command::LiveViewNavigate { thread_id, .. }
        | Command::LiveViewCloseTab { thread_id, .. } => Some(thread_id),
        _ => None,
    };
    if thread_id.is_some_and(|id| host.store().card(id).is_none())
        || machine.is_some_and(|target| {
            host.this_machine()
                .is_none_or(|local| local.node_id != target.node_id)
        })
    {
        // thread_not_found keeps the existing contract for an unknown thread; the message says why it matters.
        return Err(command_error(
            Reason::ThreadNotFound,
            "This thread is not on this machine (it may run on another one); open it there to use files, terminal and Git",
        ));
    }
    Ok(())
}

/// Exhaustive dispatch partition for the host command handlers.
pub fn execute_part(frame: &Command) -> u8 {
    match frame {
        Command::ForgetMachine { .. }
        | Command::ForkThread { .. }
        | Command::TrustMachine { .. }
        | Command::WorkspaceWriteFile { .. }
        | Command::WorkspaceCreateDirectory { .. }
        | Command::CreateDirectory { .. } => 0,
        Command::OpenMachine { .. }
        | Command::RetryMachine { .. }
        | Command::LocateThread { .. }
        | Command::GetMachineNewThreadOptions { .. }
        | Command::SetMachineInterest { .. }
        | Command::SetMachineEnabled { .. }
        | Command::StartThread { .. } => 1,
        Command::AnswerPhonePairing { .. }
        | Command::BrowseDirectory { .. }
        | Command::CancelPhoneInvite { .. }
        | Command::ComputerUsePermissions { .. }
        | Command::ListComputerUseApps { .. }
        | Command::DeviceSettings { .. }
        | Command::CloudAgent { .. }
        | Command::FleetRouting { .. }
        | Command::ListBots { .. }
        | Command::ListDesktopApps { .. }
        | Command::RevokeComputerUseApp { .. }
        | Command::StopComputerUse { .. }
        | Command::ResumeComputerUse { .. }
        | Command::ComputerUseInstallDriver { .. }
        | Command::CreateAttachmentUploadUrl { .. }
        | Command::DeleteAttachmentUpload { .. }
        | Command::CreatePhoneInvite { .. }
        | Command::GetThreadWorkspaceStatus { .. }
        | Command::ListWorktrees { .. }
        | Command::RemoveWorktree { .. }
        | Command::CleanWorktreeBuildArtifacts { .. }
        | Command::RemovePhones { .. }
        | Command::RespondWorktreeCleanupPreview { .. }
        | Command::RestoreThreadWorkspace { .. }
        | Command::RevertCheckpoint { .. }
        | Command::RunStorageCleanup { .. }
        | Command::TerminalOpenTui { .. } => 2,
        Command::ResumeQueue { .. }
        | Command::SendInput { .. }
        | Command::StopAgents { .. }
        | Command::StopThread { .. }
        | Command::StopHeldTurn { .. }
        | Command::PersistenceControl { .. }
        | Command::GoalControl { .. } => 3,
        Command::ArchiveThread { .. }
        | Command::DeleteThread { .. }
        | Command::ListDeleteReceipts { .. }
        | Command::RestoreDeletedThread { .. }
        | Command::PurgeDeleteReceipt { .. }
        | Command::SetThreadParent { .. }
        | Command::SetThreadProject { .. }
        | Command::PinThread { .. }
        | Command::RegenerateThreadTitle { .. }
        | Command::ReorderPinnedThread { .. }
        | Command::ResolveRequest { .. }
        | Command::SendChatApproval { .. }
        | Command::SetAutoSettle { .. }
        | Command::SettleThread { .. }
        | Command::SnoozeThread { .. }
        | Command::UnpinThread { .. }
        | Command::UnsettleThread { .. }
        | Command::UnsnoozeThread { .. } => 4,
        Command::CancelQueued { .. }
        | Command::ChangeThread { .. }
        | Command::EditQueued { .. }
        | Command::HoldQueue { .. }
        | Command::ListQueued { .. }
        | Command::CreateSideChat { .. }
        | Command::PreCompactFork { .. }
        | Command::PromoteToSteer { .. }
        | Command::RenameThread { .. }
        | Command::ReorderQueued { .. } => 5,
        Command::ArchiveBot { .. }
        | Command::CreateBot { .. }
        | Command::DeleteBot { .. }
        | Command::ResetBotMemory { .. }
        | Command::DeleteProviderInstance { .. }
        | Command::ListBotNotes { .. }
        | Command::ListBotProposals { .. }
        | Command::ResolveBotProposal { .. }
        | Command::RefreshProviders { .. }
        | Command::RestoreBot { .. }
        | Command::BotChatTab { .. }
        | Command::SetProviderInstance { .. }
        | Command::UpdateBot { .. }
        | Command::WorkStallWait { .. }
        | Command::WorkStallStop { .. }
        | Command::ListBotWork { .. }
        | Command::WriteBotNotes { .. } => 6,
        Command::AcceptAcpRegistryUrlAuth { .. }
        | Command::PrepareAcpRegistryAgent { .. }
        | Command::ListAcpRegistrySessions { .. }
        | Command::ProviderAuthCancel { .. }
        | Command::ProviderAuthLogout { .. }
        | Command::ProviderAuthRespond { .. }
        | Command::ProviderAuthStart { .. }
        | Command::ProviderInstallCancel { .. }
        | Command::ProviderInstallStart { .. }
        | Command::ProviderAuthComplete { .. }
        | Command::ProviderInstallRemove { .. }
        | Command::UpdateProvider { .. }
        | Command::UninstallAcpRegistryManagedBinary { .. }
        | Command::SearchAcpRegistry { .. } => 7,
        Command::ChangeThreadWorkspace { .. }
        | Command::CreateAssetUrl { .. }
        | Command::ArtifactList { .. }
        | Command::ArtifactGet { .. }
        | Command::ArtifactQuery { .. }
        | Command::ArtifactFacets { .. }
        | Command::ArtifactPreviews { .. }
        | Command::ArtifactSetArchived { .. }
        | Command::ArtifactSetPurpose { .. }
        | Command::ArtifactMarkOpened { .. }
        | Command::ArtifactShare { .. }
        | Command::ArtifactReadText { .. }
        | Command::ArtifactCreate { .. }
        | Command::ArtifactPromote { .. }
        | Command::ArtifactRestore { .. }
        | Command::ArtifactDelete { .. }
        | Command::ArtifactRename { .. }
        | Command::ArtifactUpdate { .. }
        | Command::ArtifactSetStarred { .. }
        | Command::ArtifactSaveToWorkspace { .. }
        | Command::ArtifactSetPinned { .. }
        | Command::ArtifactRenderOpen { .. }
        | Command::NativeAppIconUrl { .. }
        | Command::SurfaceIconUrl { .. }
        | Command::CreateProject { .. }
        | Command::CloneProject { .. }
        | Command::CancelProjectClone { .. }
        | Command::DeleteProject { .. }
        | Command::GetTurnItem { .. }
        | Command::HandoffWorktree { .. }
        | Command::OffloadThread { .. }
        | Command::DeleteFinishedThreads { .. }
        | Command::MarkRead { .. }
        | Command::MarkReadMany { .. }
        | Command::OpenProjectFolder { .. }
        | Command::RetryThread { .. }
        | Command::ClearSession { .. }
        | Command::RewindBranch { .. }
        | Command::SwitchBranch { .. }
        | Command::ApproveWorktreeScript { .. }
        | Command::UpdateProject { .. } => 8,
        Command::ClientSettingsUpdate { .. }
        | Command::RemoveMcpServer { .. }
        | Command::PatchMcpServer { .. }
        | Command::PatchProviderAccounts { .. }
        | Command::ProviderConsumeResetCredit { .. }
        | Command::RescanGlobalSkills { .. }
        | Command::UpdateSettings { .. }
        | Command::UpsertMcpServer { .. } => 9,
        Command::GitRunAction { .. } => 14,
        Command::IssueWrite { .. }
        | Command::PullRequestRunAction { .. }
        | Command::PullRequestUpdate { .. }
        | Command::PullRequestComment { .. }
        | Command::PullRequestUpdateComment { .. }
        | Command::PullRequestSubmitReview { .. }
        | Command::PullRequestReplyThread { .. }
        | Command::PullRequestSetThreadResolution { .. }
        | Command::PullRequestSetReaction { .. }
        | Command::PullRequestSetFileViewed { .. }
        | Command::PullRequestRequestReviewers { .. }
        | Command::PullRequestSetMilestone { .. }
        | Command::PullRequestSetAssignees { .. }
        | Command::PullRequestSetLabels { .. } => 15,
        Command::RemoveGlobalSkill { .. }
        | Command::SubscribeFleet { .. }
        | Command::SubscribeFleetSummary { .. }
        | Command::SubscribeFleetUsage { .. }
        | Command::SubscribePhones { .. }
        | Command::SubscribeStorageCleanup { .. }
        | Command::SubscribeArtifacts { .. }
        | Command::SubscribeProviders { .. }
        | Command::SubscribeInbox { .. }
        | Command::SubscribeAttention { .. }
        | Command::SubscribeSettings { .. }
        | Command::SubscribeUsage { .. }
        | Command::SubscribePreviewFrames { .. }
        | Command::LiveViewTakeControl { .. }
        | Command::LiveViewReleaseControl { .. }
        | Command::LiveViewInput { .. }
        | Command::LiveViewNavigate { .. }
        | Command::LiveViewCloseTab { .. }
        | Command::LiveViewRemoteGuard { .. }
        | Command::QueryUsage { .. }
        | Command::ClientSettingsGet { .. }
        | Command::KeybindingsGet { .. }
        | Command::MeasureStorage { .. }
        | Command::CompactStorage { .. }
        | Command::KeybindingsSave { .. }
        | Command::ReadAppearance { .. }
        | Command::UpdateAppearance { .. }
        | Command::SubscribeProjectClones { .. }
        | Command::SubscribeProjects { .. }
        | Command::SubscribeHostStatus { .. }
        | Command::SubscribeMemory { .. }
        | Command::AnswerSecretRequest { .. }
        | Command::OpenSecretIntake { .. }
        | Command::AnswerSecretEnvelope { .. }
        | Command::RemoteVault { .. }
        | Command::MachineCheck { .. }
        | Command::SecretProviders { .. }
        | Command::ProjectServerList { .. }
        | Command::ProjectServerLogs { .. }
        | Command::ProjectServerAction { .. }
        | Command::ProjectServerSetKeepRunning { .. }
        | Command::ProjectServerStopAll { .. }
        | Command::ListSecrets { .. }
        | Command::CreateSecret { .. }
        | Command::RotateSecret { .. }
        | Command::RevokeSecret { .. }
        | Command::SlackChannel { .. }
        | Command::BotChannel { .. }
        | Command::BotApi { .. }
        | Command::ProactiveAction { .. }
        | Command::McpAppRequest { .. }
        | Command::SubscribeCards { .. }
        // answered by the connection (goat2-host-ws project_pages_rollups), never run as a command
        | Command::MarkGroupRead { .. }
        | Command::SetPush { .. }
        | Command::SubscribeThread { .. }
        | Command::Unsubscribe { .. }
        | Command::ReadPage { .. }
        | Command::PushSealKey { .. }
        | Command::HistoryBackfill { .. }
        | Command::FindInThread { .. }
        | Command::ResyncItem { .. }
        | Command::VcsCommits { .. }
        | Command::VcsDiff { .. }
        | Command::VcsPatch { .. }
        | Command::VcsDiffFileContents { .. }
        | Command::CheckpointRestore { .. }
        | Command::CheckpointRedo { .. }
        | Command::TerminalOpen { .. }
        | Command::TerminalList { .. }
        | Command::TerminalClose { .. }
        | Command::TerminalClear { .. }
        | Command::TerminalRestart { .. }
        | Command::ListRefs { .. }
        | Command::GitStatus { .. }
        | Command::GitPull { .. }
        | Command::GitCreateBranch { .. }
        | Command::GitCheckoutBranch { .. }
        | Command::GitPreparePullRequestThread { .. }
        | Command::GitInit { .. }
        | Command::GitApplyPatch { .. }
        | Command::PublishRepository { .. }
        | Command::GitDeleteBranch { .. }
        | Command::ForgeProviders { .. }
        | Command::ForgeGithubApp { .. }
        | Command::PullRequestList { .. }
        | Command::PullRequestSearch { .. }
        | Command::PullRequestGet { .. }
        | Command::PullRequestCapabilities { .. }
        | Command::PullRequestReviewerCandidates { .. }
        | Command::PullRequestLabelCandidates { .. }
        | Command::PullRequestBaseCandidates { .. }
        | Command::PullRequestMilestoneCandidates { .. }
        | Command::PullRequestAssigneeCandidates { .. }
        | Command::PullRequestCheckLog { .. }
        | Command::IssueGet { .. }
        | Command::IssueComments { .. }
        | Command::IssueSearch { .. }
        | Command::PullRequestWorkflowRuns { .. }
        | Command::PullRequestDeployments { .. }
        | Command::PullRequestTimeline { .. }
        | Command::PullRequestViewedFiles { .. }
        | Command::PullRequestDiff { .. }
        | Command::PullRequestDiffFileContents { .. }
        | Command::PullRequestLinkedThreads { .. }
        | Command::ThreadPullRequest { .. }
        | Command::SubscribePullRequestRefreshes { .. }
        | Command::SubscribePullRequest { .. }
        | Command::SubscribeVcsStatus { .. }
        | Command::SubscribeVcsBranch { .. }
        | Command::VcsRefreshUpstream { .. }
        | Command::SearchThreads { .. }
        | Command::SubscribeTerminal { .. }
        | Command::TerminalInput { .. }
        | Command::TerminalResize { .. }
        | Command::WorkspaceListEntries { .. }
        | Command::WorkspaceReadFile { .. }
        | Command::WorkspaceAssetUrl { .. }
        | Command::WorkspaceGitStatus { .. }
        | Command::WorkspaceSearchEntries { .. }
        | Command::WorkspaceSearchContents { .. }
        | Command::SubscribeWorkspace { .. }
        | Command::Pong { .. }
        | Command::ClientPing { .. }
        | Command::MergeBack { .. }
        | Command::HandoffTakeOver { .. }
        | Command::DesktopScreenAttach { .. }
        | Command::ScreenTabReply { .. }
        | Command::PermissionGuideReply { .. }
        | Command::ScreenTabEvent { .. }
        | Command::ScreenTabFavicon { .. }
        | Command::SubscribeThreadGroups { .. }
        | Command::OrchestrationChange { .. }
        | Command::SubscribeExternalJobs { .. }
        | Command::ExternalJobList { .. }
        | Command::ExternalJobDetail { .. }
        | Command::ExternalJobMarkRead { .. }
        | Command::ExternalJobStopRunning { .. }
        | Command::ExternalJobArchive { .. }
        | Command::CodexHooks { .. }
        | Command::SubscribeBoard { .. }
        | Command::UnsubscribeBoard { .. }
        | Command::BoardAction { .. } => 10,
        Command::MemoryListFiles { .. }
        | Command::MemoryReadFile { .. }
        | Command::MemoryWriteFile { .. }
        | Command::MemorySearch { .. }
        | Command::MemoryForget { .. }
        | Command::MemorySyncNow { .. }
        | Command::MemoryCompact { .. }
        | Command::MemoryRebuildIndex { .. }
        | Command::MemoryExternalSources { .. }
        | Command::MemoryExternalSourceAdd { .. }
        | Command::MemoryExternalSourceRefresh { .. }
        | Command::MemoryExternalSourceRemove { .. }
        | Command::MemoryDreamNow { .. }
        | Command::MemoryCancelDream { .. }
        | Command::MemoryDreamPending { .. }
        | Command::MemoryDreamResolve { .. }
        | Command::MemoryTurnReceipt { .. }
        | Command::MemoryApprovePendingL1 { .. }
        | Command::MemoryRejectPendingL1 { .. }
        | Command::MemoryListHistoryRuns { .. }
        | Command::MemoryRevertRun { .. }
        | Command::MemoryRemoveFile { .. }
        | Command::MemorySemanticAction { .. }
        | Command::MemoryEffectivePrompt { .. } => 11,
        Command::ListScheduledTasks { .. }
        | Command::CreateScheduledTask { .. }
        | Command::UpdateScheduledTask { .. }
        | Command::DeleteScheduledTask { .. }
        | Command::RunScheduledTask { .. }
        | Command::RotateScheduledTaskWebhookToken { .. }
        | Command::ListWebhookDeliveries { .. }
        | Command::TestWebhookTask { .. }
        | Command::ReplayWebhookDelivery { .. }
        | Command::TestGateScript { .. }
        | Command::PauseThreadAutomations { .. }
        | Command::RotateWebhookToken { .. }
        | Command::ListAppEventCatalog { .. }
        | Command::TestAppEventTask { .. }
        | Command::ListAppEventAttempts { .. }
        | Command::ListBotWaits { .. }
        | Command::CancelBotWait { .. }
        | Command::ListTeamRoutines { .. } => 12,
        Command::SshHostPrepare { .. }
        | Command::SshHostsList { .. }
        | Command::SshConnect { .. }
        | Command::SshForget { .. }
        | Command::CodeJoinStart { .. }
        | Command::CodeJoinFinish { .. }
        | Command::CodeJoinAnswer { .. }
        | Command::AccountJoinAnswer { .. }
        | Command::MachineInviteCreate { .. }
        | Command::MachineJoinInvite { .. }
        | Command::LanLease { .. }
        | Command::TailnetPeersList { .. }
        | Command::IdentityRead { .. }
        | Command::IdentitySet { .. }
        | Command::PoolPrimarySet { .. }
        | Command::FleetUpdateCheck { .. }
        | Command::FleetUpdateApply { .. }
        | Command::OpencodexSync { .. }
        | Command::ImportFromDev { .. }
        | Command::ImportGoat1Threads { .. }
        | Command::ListCodexThreads { .. }
        | Command::ImportCodexThreads { .. }
        | Command::DismissDevImportOffer { .. } => 13,
        Command::LinkThreadPullRequest { .. }
        | Command::UnlinkThreadPullRequest { .. }
        | Command::WatchThreadPullRequest { .. }
        | Command::SetClientPresence { .. } => 16,
    }
}
