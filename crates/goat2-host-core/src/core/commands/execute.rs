//! Running one command: the boxed part functions and their partition.

use super::*;

/// Runs one command. The arms live in part functions (execute_0 to execute_10), each built in its own frame and
/// boxed ([execute_part]): a debug build keeps every temporary of a function in its stack frame, so the
/// single match these arms were (about 860 KiB of frame, measured) pushed 2 MiB test threads near
/// their limit; now a command pays only its own part's frame. A new Command needs an arm in one
/// execute_N and the same N in [execute_part], which lists every variant (no wildcard), so a new
/// variant is a compile error there until it is placed.
pub(super) async fn execute(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> Executed {
    let part = execute_part(&frame);
    execute_boxed(
        part,
        host,
        frame,
        arrived,
        conn_id,
        conn_alive,
        restrict_workspace,
    )
    .await
}

/// The part of [execute] that holds this command's arms.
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
        | Command::FleetRouting { .. }
        | Command::ListBots { .. }
        | Command::ListDesktopApps { .. }
        | Command::RevokeComputerUseApp { .. }
        | Command::StopComputerUse { .. }
        | Command::ResumeComputerUse { .. }
        | Command::ComputerUseInstallDriver { .. }
        | Command::CreateAttachmentUploadUrl { .. }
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
        | Command::GoalControl { .. } => 3,
        Command::ArchiveThread { .. }
        | Command::DeleteThread { .. }
        | Command::ListDeleteReceipts { .. }
        | Command::RestoreDeletedThread { .. }
        | Command::PurgeDeleteReceipt { .. }
        | Command::PinThread { .. }
        | Command::RegenerateThreadTitle { .. }
        | Command::ReorderPinnedThread { .. }
        | Command::ResolveRequest { .. }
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
        | Command::MarkRead { .. }
        | Command::OpenProjectFolder { .. }
        | Command::RetryThread { .. }
        | Command::ClearSession { .. }
        | Command::ApproveWorktreeScript { .. }
        | Command::UpdateProject { .. } => 8,
        Command::ClientSettingsUpdate { .. }
        | Command::RemoveMcpServer { .. }
        | Command::PatchMcpServer { .. }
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
        | Command::LiveViewRemoteGuard { .. }
        | Command::QueryUsage { .. }
        | Command::ClientSettingsGet { .. }
        | Command::KeybindingsGet { .. }
        | Command::MeasureStorage { .. }
        | Command::KeybindingsSave { .. }
        | Command::ReadAppearance { .. }
        | Command::UpdateAppearance { .. }
        | Command::SubscribeProjectClones { .. }
        | Command::SubscribeProjects { .. }
        | Command::SubscribeHostStatus { .. }
        | Command::SubscribeMemory { .. }
        | Command::AnswerSecretRequest { .. }
        | Command::ListSecrets { .. }
        | Command::CreateSecret { .. }
        | Command::RotateSecret { .. }
        | Command::RevokeSecret { .. }
        | Command::SlackChannel { .. }
        | Command::BotChannel { .. }
        | Command::ProactiveAction { .. }
        | Command::McpAppRequest { .. }
        | Command::SubscribeCards { .. }
        | Command::SetPush { .. }
        | Command::SubscribeThread { .. }
        | Command::Unsubscribe { .. }
        | Command::ReadPage { .. }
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
        | Command::MergeBack { .. }
        | Command::HandoffTakeOver { .. }
        | Command::DesktopScreenAttach { .. }
        | Command::ScreenTabReply { .. }
        | Command::PermissionGuideReply { .. }
        | Command::ScreenTabEvent { .. }
        | Command::ScreenTabFavicon { .. }
        | Command::SubscribeThreadGroups { .. }
        | Command::OrchestrationChange { .. }
        | Command::CodexHooks { .. } => 10,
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
        | Command::RunScheduledTask { .. } => 12,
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
        | Command::DismissDevImportOffer { .. } => 13,
        Command::LinkThreadPullRequest { .. }
        | Command::UnlinkThreadPullRequest { .. }
        | Command::WatchThreadPullRequest { .. }
        | Command::SetClientPresence { .. } => 16,
    }
}

/// One part of [execute], built in its own frame and boxed.
#[inline(never)]
fn execute_boxed<'a>(
    part: u8,
    host: &'a Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&'a Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    match part {
        0 => Box::pin(execute_0(host, frame, arrived)),
        1 => Box::pin(execute_1(host, frame, arrived, conn_id, conn_alive)),
        2 => Box::pin(execute_2(host, frame, arrived)),
        3 => Box::pin(execute_3(host, frame, arrived)),
        4 => Box::pin(execute_4(
            host,
            frame,
            arrived,
            conn_id != 0 && conn_alive.is_some() && !restrict_workspace,
        )),
        5 => Box::pin(execute_5(host, frame, arrived)),
        6 => Box::pin(execute_6(host, frame, arrived)),
        7 => Box::pin(execute_7(host, frame, arrived)),
        8 => Box::pin(execute_8(host, frame, arrived, restrict_workspace)),
        9 => Box::pin(execute_9(host, frame, arrived)),
        11 => Box::pin(execute_11(host, frame)),
        12 => Box::pin(execute_12(host, frame)),
        13 => Box::pin(execute_13(host, frame)),
        14 => Box::pin(execute_14(host, frame)),
        15 => Box::pin(async move {
            crate::forge::ws::pr_writes::execute_write(host, host.inner.forge.host(), frame)
                .await
                .map_err(Into::into)
        }),
        16 => Box::pin(execute_16(host, frame)),
        _ => Box::pin(execute_10(host, frame, arrived)),
    }
}
