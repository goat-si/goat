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

// Keep the payload-free lock label and the exhaustive handler partition in sync.
macro_rules! command_parts {
    ($($part:literal => [$($variant:ident),+ $(,)?]),+ $(,)?) => {
        pub fn execute_part(frame: &Command) -> u8 {
            match frame {
                $($(Command::$variant { .. })|+ => $part,)+
            }
        }

        pub(super) fn variant_name(frame: &Command) -> &'static str {
            match frame {
                $($(Command::$variant { .. } => stringify!($variant),)+)+
            }
        }
    };
}

command_parts! {
    0 => [
        ForgetMachine, ForkThread, TrustMachine, WorkspaceWriteFile, WorkspaceCreateDirectory,
        CreateDirectory,
    ],
    1 => [
        OpenMachine, RetryMachine, LocateThread, GetMachineNewThreadOptions, SetMachineInterest,
        SetMachineEnabled, StartThread,
    ],
    2 => [
        AnswerPhonePairing, BrowseDirectory, CancelPhoneInvite, ComputerUsePermissions,
        ListComputerUseApps, DeviceSettings, CloudAgent, FleetRouting, ListBots,
        ListDesktopApps, RevokeComputerUseApp, StopComputerUse, ResumeComputerUse,
        ComputerUseInstallDriver, CreateAttachmentUploadUrl, DeleteAttachmentUpload,
        CreatePhoneInvite, GetThreadWorkspaceStatus, ListWorktrees, RemoveWorktree,
        CleanWorktreeBuildArtifacts, RemovePhones, RespondWorktreeCleanupPreview,
        RestoreThreadWorkspace, RevertCheckpoint, RunStorageCleanup, TerminalOpenTui,
    ],
    3 => [
        ResumeQueue, SendInput, StopAgents, StopThread, StopHeldTurn, PersistenceControl,
        GoalControl,
    ],
    4 => [
        ArchiveThread, DeleteThread, ListDeleteReceipts, RestoreDeletedThread,
        PurgeDeleteReceipt, SetThreadParent, SetThreadProject, PinThread, RegenerateThreadTitle,
        ReorderPinnedThread, ResolveRequest, SendChatApproval, SetAutoSettle, SettleThread,
        SnoozeThread, UnpinThread, UnsettleThread, UnsnoozeThread,
    ],
    5 => [
        CancelQueued, ChangeThread, EditQueued, HoldQueue, ListQueued, CreateSideChat,
        PreCompactFork, PromoteToSteer, RenameThread, ReorderQueued,
    ],
    6 => [
        ArchiveBot, CreateBot, DeleteBot, ResetBotMemory, DeleteProviderInstance, ListBotNotes,
        ListBotProposals, ResolveBotProposal, RefreshProviders, RestoreBot, BotChatTab,
        SetProviderInstance, UpdateBot, WorkStallWait, WorkStallStop, ListBotWork,
        WriteBotNotes,
    ],
    7 => [
        AcceptAcpRegistryUrlAuth, PrepareAcpRegistryAgent, ListAcpRegistrySessions,
        ProviderAuthCancel, ProviderAuthLogout, ProviderAuthRespond, ProviderAuthStart,
        ProviderInstallCancel, ProviderInstallStart, ProviderAuthComplete,
        ProviderInstallRemove, UpdateProvider, UninstallAcpRegistryManagedBinary,
        SearchAcpRegistry,
    ],
    8 => [
        ChangeThreadWorkspace, CreateAssetUrl, ArtifactList, ArtifactGet, ArtifactQuery,
        ArtifactFacets, ArtifactPreviews, ArtifactSetArchived, ArtifactSetPurpose,
        ArtifactMarkOpened, ArtifactShare, ArtifactReadText, ArtifactCreate, ArtifactPromote,
        ArtifactRestore, ArtifactDelete, ArtifactRename, ArtifactUpdate, ArtifactSetStarred,
        ArtifactSaveToWorkspace, ArtifactSetPinned, ArtifactRenderOpen, NativeAppIconUrl,
        SurfaceIconUrl, CreateProject, CloneProject, CancelProjectClone, DeleteProject,
        GetTurnItem, HandoffWorktree, OffloadThread, DeleteFinishedThreads, MarkRead,
        MarkReadMany, OpenProjectFolder, RetryThread, ClearSession, RewindBranch, SwitchBranch,
        ApproveWorktreeScript, UpdateProject,
    ],
    9 => [
        ClientSettingsUpdate, RemoveMcpServer, PatchMcpServer, PatchProviderAccounts,
        ProviderConsumeResetCredit, RescanGlobalSkills, UpdateSettings, UpsertMcpServer,
    ],
    14 => [
        GitRunAction,
    ],
    15 => [
        IssueWrite, PullRequestRunAction, PullRequestUpdate, PullRequestComment,
        PullRequestUpdateComment, PullRequestSubmitReview, PullRequestReplyThread,
        PullRequestSetThreadResolution, PullRequestSetReaction, PullRequestSetFileViewed,
        PullRequestRequestReviewers, PullRequestSetMilestone, PullRequestSetAssignees,
        PullRequestSetLabels,
    ],
    10 => [
        RemoveGlobalSkill, SubscribeFleet, SubscribeFleetSummary, SubscribeFleetUsage,
        SubscribePhones, SubscribeStorageCleanup, SubscribeArtifacts, SubscribeProviders,
        SubscribeInbox, SubscribeAttention, SubscribeSettings, SubscribeUsage,
        SubscribePreviewFrames, LiveViewTakeControl, LiveViewReleaseControl, LiveViewInput,
        LiveViewNavigate, LiveViewCloseTab, LiveViewRemoteGuard, QueryUsage, ClientSettingsGet,
        KeybindingsGet, MeasureStorage, CompactStorage, KeybindingsSave, ReadAppearance,
        UpdateAppearance, SubscribeProjectClones, SubscribeProjects, SubscribeHostStatus,
        SubscribeMemory, AnswerSecretRequest, OpenSecretIntake, AnswerSecretEnvelope,
        RemoteVault, MachineCheck, SecretProviders, ProjectServerList, ProjectServerLogs,
        ProjectServerAction, ProjectServerSetKeepRunning, ProjectServerStopAll, ListSecrets,
        CreateSecret, RotateSecret, RevokeSecret, SlackChannel, BotChannel, BotApi,
        // The connection sends the Vault commands to WsHost::vault_command or sealed_secret_command.
        UpdateSecretMetadata, RevealSecretField, VaultTotpCode, HoldComposerSecret,
        ListVaultAudit, LockVault, UnlockVault, ScrubThreadSecret,
        CreateVaultItem, ChangeVaultPassword, SaveVaultLogin, CheckVaultLogin,
        ProactiveAction, McpAppRequest, SubscribeCards,
        // The connection answers MarkGroupRead without executing a command.
        MarkGroupRead, SetPush, SubscribeThread, Unsubscribe, ReadPage, PushSealKey,
        HistoryBackfill, FindInThread, ResyncItem, VcsCommits, VcsDiff, VcsPatch,
        VcsDiffFileContents, CheckpointRestore, CheckpointRedo, TerminalOpen, TerminalList,
        TerminalClose, TerminalClear, TerminalRestart, ListRefs, GitStatus, GitPull,
        GitCreateBranch, GitCheckoutBranch, GitPreparePullRequestThread, GitInit, GitApplyPatch,
        PublishRepository, GitDeleteBranch, ForgeProviders, ForgeGithubApp, PullRequestList,
        PullRequestSearch, PullRequestGet, PullRequestCapabilities,
        PullRequestReviewerCandidates, PullRequestLabelCandidates, PullRequestBaseCandidates,
        PullRequestMilestoneCandidates, PullRequestAssigneeCandidates, PullRequestCheckLog,
        IssueGet, IssueComments, IssueSearch, PullRequestWorkflowRuns, PullRequestDeployments,
        PullRequestTimeline, PullRequestViewedFiles, PullRequestDiff,
        PullRequestDiffFileContents, PullRequestLinkedThreads, ThreadPullRequest,
        SubscribePullRequestRefreshes, SubscribePullRequest, SubscribeVcsStatus,
        SubscribeVcsBranch, VcsRefreshUpstream, SearchThreads, SubscribeTerminal, TerminalInput,
        TerminalResize, WorkspaceListEntries, WorkspaceReadFile, WorkspaceAssetUrl,
        WorkspaceGitStatus, WorkspaceSearchEntries, WorkspaceSearchContents, SubscribeWorkspace,
        Pong, ClientPing, MergeBack, HandoffTakeOver, DesktopScreenAttach, ScreenTabReply,
        PermissionGuideReply, ScreenTabEvent, ScreenTabFavicon, SubscribeThreadGroups,
        OrchestrationChange, SubscribeExternalJobs, ExternalJobList, ExternalJobDetail,
        ExternalJobMarkRead, ExternalJobStopRunning, ExternalJobArchive, CodexHooks,
        SubscribeBoard, UnsubscribeBoard, BoardAction,
    ],
    11 => [
        MemoryListFiles, MemoryReadFile, MemoryWriteFile, MemorySearch, MemoryForget,
        MemorySyncNow, MemoryCompact, MemoryRebuildIndex, MemoryExternalSources,
        MemoryExternalSourceAdd, MemoryExternalSourceRefresh, MemoryExternalSourceRemove,
        MemoryDreamNow, MemoryCancelDream, MemoryDreamPending, MemoryDreamResolve,
        MemoryTurnReceipt, MemoryApprovePendingL1, MemoryRejectPendingL1, MemoryListHistoryRuns,
        MemoryRevertRun, MemoryRemoveFile, MemorySemanticAction, MemoryEffectivePrompt,
    ],
    12 => [
        ListScheduledTasks, CreateScheduledTask, UpdateScheduledTask, DeleteScheduledTask,
        RunScheduledTask, RotateScheduledTaskWebhookToken, ListWebhookDeliveries,
        TestWebhookTask, ReplayWebhookDelivery, TestGateScript, PauseThreadAutomations,
        RotateWebhookToken, ListAppEventCatalog, TestAppEventTask, ListAppEventAttempts,
        ListBotWaits, CancelBotWait, ListTeamRoutines,
    ],
    13 => [
        SshHostPrepare, SshHostsList, SshConnect, SshForget, CodeJoinStart, CodeJoinFinish,
        CodeJoinAnswer, AccountJoinAnswer, MachineInviteCreate, MachineJoinInvite, LanLease,
        TailnetPeersList, IdentityRead, IdentitySet, PoolPrimarySet, FleetUpdateCheck,
        FleetUpdateApply, OpencodexSync, ImportFromDev, ImportGoat1Threads, ListCodexThreads,
        ImportCodexThreads, DismissDevImportOffer,
    ],
    16 => [
        LinkThreadPullRequest, UnlinkThreadPullRequest, WatchThreadPullRequest,
        SetClientPresence,
    ],
}
