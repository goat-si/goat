//! Serializes host commands and exposes a payload-free snapshot of the current holder.
use std::sync::Mutex;

use crate::api::Command;

#[derive(Default)]
pub struct CommandLock {
    lock: tokio::sync::Mutex<()>,
    holder: Mutex<Option<(&'static str, std::time::Instant)>>,
}

pub struct CommandGuard<'a> {
    owner: &'a CommandLock,
    guard: Option<tokio::sync::MutexGuard<'a, ()>>,
}

impl CommandLock {
    pub async fn lock(&self, label: &'static str) -> CommandGuard<'_> {
        let guard = self.lock.lock().await;
        *self.holder.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((label, std::time::Instant::now()));
        CommandGuard {
            owner: self,
            guard: Some(guard),
        }
    }

    /// A point-in-time observation, not a claim about the full duration of a wait.
    pub fn holder(&self) -> Option<&'static str> {
        self.holder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|(label, _)| label)
    }

    /// Holder and its age at the time this snapshot is taken.
    pub fn holder_snapshot(&self) -> Option<(&'static str, u64)> {
        self.holder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|(label, since)| {
                (
                    label,
                    since.elapsed().as_millis().min(u64::MAX as u128) as u64,
                )
            })
    }
}

impl Drop for CommandGuard<'_> {
    fn drop(&mut self) {
        // Keep the metadata lock through unlock so an old guard cannot clear a new holder.
        let mut holder = self.owner.holder.lock().unwrap_or_else(|e| e.into_inner());
        *holder = None;
        drop(self.guard.take());
    }
}

/// Match variants without formatting or serializing their arguments.
pub fn command_label(frame: &crate::api::Command) -> &'static str {
    match frame {
        crate::api::Command::GetMachineNewThreadOptions { .. } => "GetMachineNewThreadOptions",
        crate::api::Command::OpenMachine { .. } => "OpenMachine",
        crate::api::Command::RetryMachine { .. } => "RetryMachine",
        crate::api::Command::LocateThread { .. } => "LocateThread",
        crate::api::Command::SetMachineInterest { .. } => "SetMachineInterest",
        crate::api::Command::SetMachineEnabled { .. } => "SetMachineEnabled",
        crate::api::Command::SubscribeFleet { .. } => "SubscribeFleet",
        crate::api::Command::SubscribeFleetSummary { .. } => "SubscribeFleetSummary",
        crate::api::Command::SubscribeFleetUsage { .. } => "SubscribeFleetUsage",
        crate::api::Command::SubscribePhones { .. } => "SubscribePhones",
        crate::api::Command::SubscribeStorageCleanup { .. } => "SubscribeStorageCleanup",
        crate::api::Command::SubscribeArtifacts { .. } => "SubscribeArtifacts",
        crate::api::Command::RunStorageCleanup { .. } => "RunStorageCleanup",
        crate::api::Command::RespondWorktreeCleanupPreview { .. } => {
            "RespondWorktreeCleanupPreview"
        }
        crate::api::Command::ListWorktrees { .. } => "ListWorktrees",
        crate::api::Command::RemoveWorktree { .. } => "RemoveWorktree",
        crate::api::Command::CleanWorktreeBuildArtifacts { .. } => "CleanWorktreeBuildArtifacts",
        crate::api::Command::GetThreadWorkspaceStatus { .. } => "GetThreadWorkspaceStatus",
        crate::api::Command::RestoreThreadWorkspace { .. } => "RestoreThreadWorkspace",
        crate::api::Command::RevertCheckpoint { .. } => "RevertCheckpoint",
        crate::api::Command::CheckpointRestore { .. } => "CheckpointRestore",
        crate::api::Command::CheckpointRedo { .. } => "CheckpointRedo",
        crate::api::Command::SubscribeProviders { .. } => "SubscribeProviders",
        crate::api::Command::SubscribeInbox { .. } => "SubscribeInbox",
        crate::api::Command::SubscribeAttention { .. } => "SubscribeAttention",
        crate::api::Command::SubscribeSettings { .. } => "SubscribeSettings",
        crate::api::Command::SubscribeUsage { .. } => "SubscribeUsage",
        crate::api::Command::SubscribePreviewFrames { .. } => "SubscribePreviewFrames",
        crate::api::Command::LiveViewTakeControl { .. } => "LiveViewTakeControl",
        crate::api::Command::LiveViewReleaseControl { .. } => "LiveViewReleaseControl",
        crate::api::Command::LiveViewInput { .. } => "LiveViewInput",
        crate::api::Command::LiveViewNavigate { .. } => "LiveViewNavigate",
        crate::api::Command::LiveViewCloseTab { .. } => "LiveViewCloseTab",
        crate::api::Command::LiveViewRemoteGuard { .. } => "LiveViewRemoteGuard",
        crate::api::Command::QueryUsage { .. } => "QueryUsage",
        crate::api::Command::SubscribeThreadGroups { .. } => "SubscribeThreadGroups",
        crate::api::Command::OrchestrationChange { .. } => "OrchestrationChange",
        crate::api::Command::SubscribeExternalJobs { .. } => "SubscribeExternalJobs",
        crate::api::Command::ExternalJobList { .. } => "ExternalJobList",
        crate::api::Command::ExternalJobDetail { .. } => "ExternalJobDetail",
        crate::api::Command::ExternalJobMarkRead { .. } => "ExternalJobMarkRead",
        crate::api::Command::ExternalJobStopRunning { .. } => "ExternalJobStopRunning",
        crate::api::Command::ExternalJobArchive { .. } => "ExternalJobArchive",
        crate::api::Command::CodexHooks { .. } => "CodexHooks",
        crate::api::Command::SubscribeBoard { .. } => "SubscribeBoard",
        crate::api::Command::UnsubscribeBoard { .. } => "UnsubscribeBoard",
        crate::api::Command::BoardAction { .. } => "BoardAction",
        crate::api::Command::ClientSettingsGet { .. } => "ClientSettingsGet",
        crate::api::Command::ClientSettingsUpdate { .. } => "ClientSettingsUpdate",
        crate::api::Command::KeybindingsGet { .. } => "KeybindingsGet",
        crate::api::Command::MeasureStorage { .. } => "MeasureStorage",
        crate::api::Command::CompactStorage { .. } => "CompactStorage",
        crate::api::Command::KeybindingsSave { .. } => "KeybindingsSave",
        crate::api::Command::ReadAppearance { .. } => "ReadAppearance",
        crate::api::Command::UpdateAppearance { .. } => "UpdateAppearance",
        crate::api::Command::SubscribeProjects { .. } => "SubscribeProjects",
        crate::api::Command::SubscribeProjectClones { .. } => "SubscribeProjectClones",
        crate::api::Command::CloneProject { .. } => "CloneProject",
        crate::api::Command::CancelProjectClone { .. } => "CancelProjectClone",
        crate::api::Command::CreateProject { .. } => "CreateProject",
        crate::api::Command::UpdateProject { .. } => "UpdateProject",
        crate::api::Command::DeleteProject { .. } => "DeleteProject",
        crate::api::Command::OpenProjectFolder { .. } => "OpenProjectFolder",
        crate::api::Command::SubscribeHostStatus { .. } => "SubscribeHostStatus",
        crate::api::Command::UpdateSettings { .. } => "UpdateSettings",
        crate::api::Command::UpsertMcpServer { .. } => "UpsertMcpServer",
        crate::api::Command::RemoveMcpServer { .. } => "RemoveMcpServer",
        crate::api::Command::PatchMcpServer { .. } => "PatchMcpServer",
        crate::api::Command::PatchProviderAccounts { .. } => "PatchProviderAccounts",
        crate::api::Command::ProviderConsumeResetCredit { .. } => "ProviderConsumeResetCredit",
        crate::api::Command::RescanGlobalSkills { .. } => "RescanGlobalSkills",
        crate::api::Command::RemoveGlobalSkill { .. } => "RemoveGlobalSkill",
        crate::api::Command::AnswerSecretRequest { .. } => "AnswerSecretRequest",
        crate::api::Command::OpenSecretIntake { .. } => "OpenSecretIntake",
        crate::api::Command::AnswerSecretEnvelope { .. } => "AnswerSecretEnvelope",
        crate::api::Command::RemoteVault { .. } => "RemoteVault",
        crate::api::Command::MachineCheck { .. } => "MachineCheck",
        crate::api::Command::SecretProviders { .. } => "SecretProviders",
        crate::api::Command::ProjectServerList { .. } => "ProjectServerList",
        crate::api::Command::ProjectServerLogs { .. } => "ProjectServerLogs",
        crate::api::Command::ProjectServerAction { .. } => "ProjectServerAction",
        crate::api::Command::ProjectServerSetKeepRunning { .. } => "ProjectServerSetKeepRunning",
        crate::api::Command::ProjectServerStopAll { .. } => "ProjectServerStopAll",
        crate::api::Command::ListSecrets { .. } => "ListSecrets",
        crate::api::Command::CreateSecret { .. } => "CreateSecret",
        crate::api::Command::RotateSecret { .. } => "RotateSecret",
        crate::api::Command::RevokeSecret { .. } => "RevokeSecret",
        crate::api::Command::SlackChannel { .. } => "SlackChannel",
        crate::api::Command::BotChannel { .. } => "BotChannel",
        crate::api::Command::BotApi { .. } => "BotApi",
        crate::api::Command::UpdateBot { .. } => "UpdateBot",
        crate::api::Command::ArchiveBot { .. } => "ArchiveBot",
        crate::api::Command::RestoreBot { .. } => "RestoreBot",
        crate::api::Command::BotChatTab { .. } => "BotChatTab",
        crate::api::Command::DeleteBot { .. } => "DeleteBot",
        crate::api::Command::ListBotNotes { .. } => "ListBotNotes",
        crate::api::Command::ListBotProposals { .. } => "ListBotProposals",
        crate::api::Command::ResolveBotProposal { .. } => "ResolveBotProposal",
        crate::api::Command::WriteBotNotes { .. } => "WriteBotNotes",
        crate::api::Command::MarkRead { .. } => "MarkRead",
        crate::api::Command::MarkGroupRead { .. } => "MarkGroupRead",
        crate::api::Command::MarkReadMany { .. } => "MarkReadMany",
        crate::api::Command::GetTurnItem { .. } => "GetTurnItem",
        crate::api::Command::CreateAssetUrl { .. } => "CreateAssetUrl",
        crate::api::Command::ArtifactList { .. } => "ArtifactList",
        crate::api::Command::ArtifactGet { .. } => "ArtifactGet",
        crate::api::Command::ArtifactQuery { .. } => "ArtifactQuery",
        crate::api::Command::ArtifactFacets { .. } => "ArtifactFacets",
        crate::api::Command::ArtifactPreviews { .. } => "ArtifactPreviews",
        crate::api::Command::ArtifactSetArchived { .. } => "ArtifactSetArchived",
        crate::api::Command::ArtifactSetPurpose { .. } => "ArtifactSetPurpose",
        crate::api::Command::ArtifactMarkOpened { .. } => "ArtifactMarkOpened",
        crate::api::Command::ArtifactShare { .. } => "ArtifactShare",
        crate::api::Command::ArtifactReadText { .. } => "ArtifactReadText",
        crate::api::Command::ArtifactCreate { .. } => "ArtifactCreate",
        crate::api::Command::ArtifactPromote { .. } => "ArtifactPromote",
        crate::api::Command::ArtifactRestore { .. } => "ArtifactRestore",
        crate::api::Command::ArtifactDelete { .. } => "ArtifactDelete",
        crate::api::Command::ArtifactRename { .. } => "ArtifactRename",
        crate::api::Command::ArtifactUpdate { .. } => "ArtifactUpdate",
        crate::api::Command::ArtifactSetStarred { .. } => "ArtifactSetStarred",
        crate::api::Command::ArtifactSaveToWorkspace { .. } => "ArtifactSaveToWorkspace",
        crate::api::Command::ArtifactSetPinned { .. } => "ArtifactSetPinned",
        crate::api::Command::ArtifactRenderOpen { .. } => "ArtifactRenderOpen",
        crate::api::Command::CreateAttachmentUploadUrl { .. } => "CreateAttachmentUploadUrl",
        crate::api::Command::DeleteAttachmentUpload { .. } => "DeleteAttachmentUpload",
        crate::api::Command::McpAppRequest { .. } => "McpAppRequest",
        crate::api::Command::RefreshProviders { .. } => "RefreshProviders",
        crate::api::Command::ProviderInstallStart { .. } => "ProviderInstallStart",
        crate::api::Command::ProviderInstallCancel { .. } => "ProviderInstallCancel",
        crate::api::Command::ProviderAuthStart { .. } => "ProviderAuthStart",
        crate::api::Command::ProviderAuthRespond { .. } => "ProviderAuthRespond",
        crate::api::Command::ProviderAuthCancel { .. } => "ProviderAuthCancel",
        crate::api::Command::ProviderAuthLogout { .. } => "ProviderAuthLogout",
        crate::api::Command::ProviderAuthComplete { .. } => "ProviderAuthComplete",
        crate::api::Command::UpdateProvider { .. } => "UpdateProvider",
        crate::api::Command::ProviderInstallRemove { .. } => "ProviderInstallRemove",
        crate::api::Command::UninstallAcpRegistryManagedBinary { .. } => {
            "UninstallAcpRegistryManagedBinary"
        }
        crate::api::Command::AcceptAcpRegistryUrlAuth { .. } => "AcceptAcpRegistryUrlAuth",
        crate::api::Command::SearchAcpRegistry { .. } => "SearchAcpRegistry",
        crate::api::Command::PrepareAcpRegistryAgent { .. } => "PrepareAcpRegistryAgent",
        crate::api::Command::ListAcpRegistrySessions { .. } => "ListAcpRegistrySessions",
        crate::api::Command::SetProviderInstance { .. } => "SetProviderInstance",
        crate::api::Command::DeleteProviderInstance { .. } => "DeleteProviderInstance",
        crate::api::Command::SubscribeCards { .. } => "SubscribeCards",
        crate::api::Command::SetPush { .. } => "SetPush",
        crate::api::Command::SubscribeThread { .. } => "SubscribeThread",
        crate::api::Command::Unsubscribe { .. } => "Unsubscribe",
        crate::api::Command::ReadPage { .. } => "ReadPage",
        crate::api::Command::HistoryBackfill { .. } => "HistoryBackfill",
        crate::api::Command::FindInThread { .. } => "FindInThread",
        crate::api::Command::ResyncItem { .. } => "ResyncItem",
        crate::api::Command::VcsCommits { .. } => "VcsCommits",
        crate::api::Command::VcsDiff { .. } => "VcsDiff",
        crate::api::Command::VcsPatch { .. } => "VcsPatch",
        crate::api::Command::VcsDiffFileContents { .. } => "VcsDiffFileContents",
        crate::api::Command::TerminalOpen { .. } => "TerminalOpen",
        crate::api::Command::TerminalOpenTui { .. } => "TerminalOpenTui",
        crate::api::Command::TerminalList { .. } => "TerminalList",
        crate::api::Command::TerminalClose { .. } => "TerminalClose",
        crate::api::Command::TerminalClear { .. } => "TerminalClear",
        crate::api::Command::TerminalRestart { .. } => "TerminalRestart",
        crate::api::Command::ListRefs { .. } => "ListRefs",
        crate::api::Command::GitStatus { .. } => "GitStatus",
        crate::api::Command::GitRunAction { .. } => "GitRunAction",
        crate::api::Command::GitPull { .. } => "GitPull",
        crate::api::Command::GitCreateBranch { .. } => "GitCreateBranch",
        crate::api::Command::GitCheckoutBranch { .. } => "GitCheckoutBranch",
        crate::api::Command::GitPreparePullRequestThread { .. } => "GitPreparePullRequestThread",
        crate::api::Command::GitInit { .. } => "GitInit",
        crate::api::Command::GitApplyPatch { .. } => "GitApplyPatch",
        crate::api::Command::PublishRepository { .. } => "PublishRepository",
        crate::api::Command::GitDeleteBranch { .. } => "GitDeleteBranch",
        crate::api::Command::ForgeProviders { .. } => "ForgeProviders",
        crate::api::Command::ForgeGithubApp { .. } => "ForgeGithubApp",
        crate::api::Command::PullRequestList { .. } => "PullRequestList",
        crate::api::Command::PullRequestSearch { .. } => "PullRequestSearch",
        crate::api::Command::PullRequestGet { .. } => "PullRequestGet",
        crate::api::Command::PullRequestRunAction { .. } => "PullRequestRunAction",
        crate::api::Command::IssueWrite { .. } => "IssueWrite",
        crate::api::Command::PullRequestUpdate { .. } => "PullRequestUpdate",
        crate::api::Command::PullRequestComment { .. } => "PullRequestComment",
        crate::api::Command::PullRequestUpdateComment { .. } => "PullRequestUpdateComment",
        crate::api::Command::PullRequestSubmitReview { .. } => "PullRequestSubmitReview",
        crate::api::Command::PullRequestReplyThread { .. } => "PullRequestReplyThread",
        crate::api::Command::PullRequestSetThreadResolution { .. } => {
            "PullRequestSetThreadResolution"
        }
        crate::api::Command::PullRequestSetReaction { .. } => "PullRequestSetReaction",
        crate::api::Command::PullRequestSetFileViewed { .. } => "PullRequestSetFileViewed",
        crate::api::Command::PullRequestRequestReviewers { .. } => "PullRequestRequestReviewers",
        crate::api::Command::PullRequestSetLabels { .. } => "PullRequestSetLabels",
        crate::api::Command::PullRequestSetAssignees { .. } => "PullRequestSetAssignees",
        crate::api::Command::PullRequestSetMilestone { .. } => "PullRequestSetMilestone",
        crate::api::Command::PullRequestMilestoneCandidates { .. } => {
            "PullRequestMilestoneCandidates"
        }
        crate::api::Command::PullRequestReviewerCandidates { .. } => {
            "PullRequestReviewerCandidates"
        }
        crate::api::Command::PullRequestLabelCandidates { .. } => "PullRequestLabelCandidates",
        crate::api::Command::PullRequestBaseCandidates { .. } => "PullRequestBaseCandidates",
        crate::api::Command::PullRequestAssigneeCandidates { .. } => {
            "PullRequestAssigneeCandidates"
        }
        crate::api::Command::PullRequestCapabilities { .. } => "PullRequestCapabilities",
        crate::api::Command::IssueGet { .. } => "IssueGet",
        crate::api::Command::IssueComments { .. } => "IssueComments",
        crate::api::Command::IssueSearch { .. } => "IssueSearch",
        crate::api::Command::PullRequestWorkflowRuns { .. } => "PullRequestWorkflowRuns",
        crate::api::Command::PullRequestDeployments { .. } => "PullRequestDeployments",
        crate::api::Command::PullRequestCheckLog { .. } => "PullRequestCheckLog",
        crate::api::Command::PullRequestTimeline { .. } => "PullRequestTimeline",
        crate::api::Command::PullRequestViewedFiles { .. } => "PullRequestViewedFiles",
        crate::api::Command::PullRequestDiff { .. } => "PullRequestDiff",
        crate::api::Command::PullRequestDiffFileContents { .. } => "PullRequestDiffFileContents",
        crate::api::Command::PullRequestLinkedThreads { .. } => "PullRequestLinkedThreads",
        crate::api::Command::ThreadPullRequest { .. } => "ThreadPullRequest",
        crate::api::Command::LinkThreadPullRequest { .. } => "LinkThreadPullRequest",
        crate::api::Command::UnlinkThreadPullRequest { .. } => "UnlinkThreadPullRequest",
        crate::api::Command::WatchThreadPullRequest { .. } => "WatchThreadPullRequest",
        crate::api::Command::SubscribePullRequestRefreshes { .. } => {
            "SubscribePullRequestRefreshes"
        }
        crate::api::Command::SubscribePullRequest { .. } => "SubscribePullRequest",
        crate::api::Command::SubscribeVcsStatus { .. } => "SubscribeVcsStatus",
        crate::api::Command::SubscribeVcsBranch { .. } => "SubscribeVcsBranch",
        crate::api::Command::VcsRefreshUpstream { .. } => "VcsRefreshUpstream",
        crate::api::Command::SearchThreads { .. } => "SearchThreads",
        crate::api::Command::SubscribeTerminal { .. } => "SubscribeTerminal",
        crate::api::Command::TerminalInput { .. } => "TerminalInput",
        crate::api::Command::TerminalResize { .. } => "TerminalResize",
        crate::api::Command::WorkspaceListEntries { .. } => "WorkspaceListEntries",
        crate::api::Command::BrowseDirectory { .. } => "BrowseDirectory",
        crate::api::Command::WorkspaceReadFile { .. } => "WorkspaceReadFile",
        crate::api::Command::WorkspaceWriteFile { .. } => "WorkspaceWriteFile",
        crate::api::Command::WorkspaceCreateDirectory { .. } => "WorkspaceCreateDirectory",
        crate::api::Command::CreateDirectory { .. } => "CreateDirectory",
        crate::api::Command::NativeAppIconUrl { .. } => "NativeAppIconUrl",
        crate::api::Command::SurfaceIconUrl { .. } => "SurfaceIconUrl",
        crate::api::Command::WorkspaceAssetUrl { .. } => "WorkspaceAssetUrl",
        crate::api::Command::WorkspaceGitStatus { .. } => "WorkspaceGitStatus",
        crate::api::Command::WorkspaceSearchEntries { .. } => "WorkspaceSearchEntries",
        crate::api::Command::WorkspaceSearchContents { .. } => "WorkspaceSearchContents",
        crate::api::Command::SubscribeWorkspace { .. } => "SubscribeWorkspace",
        crate::api::Command::Pong { .. } => "Pong",
        crate::api::Command::ClientPing { .. } => "ClientPing",
        crate::api::Command::SendInput { .. } => "SendInput",
        crate::api::Command::ForkThread { .. } => "ForkThread",
        crate::api::Command::MergeBack { .. } => "MergeBack",
        crate::api::Command::StartThread { .. } => "StartThread",
        crate::api::Command::StopThread { .. } => "StopThread",
        crate::api::Command::WorkStallWait { .. } => "WorkStallWait",
        crate::api::Command::WorkStallStop { .. } => "WorkStallStop",
        crate::api::Command::ListBotWork { .. } => "ListBotWork",
        crate::api::Command::StopHeldTurn { .. } => "StopHeldTurn",
        crate::api::Command::PersistenceControl { .. } => "PersistenceControl",
        crate::api::Command::GoalControl { .. } => "GoalControl",
        crate::api::Command::StopAgents { .. } => "StopAgents",
        crate::api::Command::ResumeQueue { .. } => "ResumeQueue",
        crate::api::Command::ResolveRequest { .. } => "ResolveRequest",
        crate::api::Command::SendChatApproval { .. } => "SendChatApproval",
        crate::api::Command::RetryThread { .. } => "RetryThread",
        crate::api::Command::ApproveWorktreeScript { .. } => "ApproveWorktreeScript",
        crate::api::Command::SettleThread { .. } => "SettleThread",
        crate::api::Command::UnsettleThread { .. } => "UnsettleThread",
        crate::api::Command::HandoffTakeOver { .. } => "HandoffTakeOver",
        crate::api::Command::SnoozeThread { .. } => "SnoozeThread",
        crate::api::Command::UnsnoozeThread { .. } => "UnsnoozeThread",
        crate::api::Command::SetAutoSettle { .. } => "SetAutoSettle",
        crate::api::Command::SetThreadParent { .. } => "SetThreadParent",
        crate::api::Command::SetThreadProject { .. } => "SetThreadProject",
        crate::api::Command::PinThread { .. } => "PinThread",
        crate::api::Command::UnpinThread { .. } => "UnpinThread",
        crate::api::Command::ReorderPinnedThread { .. } => "ReorderPinnedThread",
        crate::api::Command::DeleteThread { .. } => "DeleteThread",
        crate::api::Command::ListDeleteReceipts { .. } => "ListDeleteReceipts",
        crate::api::Command::RestoreDeletedThread { .. } => "RestoreDeletedThread",
        crate::api::Command::PurgeDeleteReceipt { .. } => "PurgeDeleteReceipt",
        crate::api::Command::ForgetMachine { .. } => "ForgetMachine",
        crate::api::Command::TrustMachine { .. } => "TrustMachine",
        crate::api::Command::ComputerUsePermissions { .. } => "ComputerUsePermissions",
        crate::api::Command::ListComputerUseApps { .. } => "ListComputerUseApps",
        crate::api::Command::DeviceSettings { .. } => "DeviceSettings",
        crate::api::Command::CloudAgent { .. } => "CloudAgent",
        crate::api::Command::FleetRouting { .. } => "FleetRouting",
        crate::api::Command::ListBots { .. } => "ListBots",
        crate::api::Command::ListDesktopApps { .. } => "ListDesktopApps",
        crate::api::Command::RevokeComputerUseApp { .. } => "RevokeComputerUseApp",
        crate::api::Command::ComputerUseInstallDriver { .. } => "ComputerUseInstallDriver",
        crate::api::Command::StopComputerUse { .. } => "StopComputerUse",
        crate::api::Command::ResumeComputerUse { .. } => "ResumeComputerUse",
        crate::api::Command::CreatePhoneInvite { .. } => "CreatePhoneInvite",
        crate::api::Command::AnswerPhonePairing { .. } => "AnswerPhonePairing",
        crate::api::Command::CancelPhoneInvite { .. } => "CancelPhoneInvite",
        crate::api::Command::RemovePhones { .. } => "RemovePhones",
        crate::api::Command::ArchiveThread { .. } => "ArchiveThread",
        crate::api::Command::RegenerateThreadTitle { .. } => "RegenerateThreadTitle",
        crate::api::Command::RenameThread { .. } => "RenameThread",
        crate::api::Command::ChangeThread { .. } => "ChangeThread",
        crate::api::Command::ChangeThreadWorkspace { .. } => "ChangeThreadWorkspace",
        crate::api::Command::HandoffWorktree { .. } => "HandoffWorktree",
        crate::api::Command::OffloadThread { .. } => "OffloadThread",
        crate::api::Command::DeleteFinishedThreads { .. } => "DeleteFinishedThreads",
        crate::api::Command::EditQueued { .. } => "EditQueued",
        crate::api::Command::CancelQueued { .. } => "CancelQueued",
        crate::api::Command::ReorderQueued { .. } => "ReorderQueued",
        crate::api::Command::PromoteToSteer { .. } => "PromoteToSteer",
        crate::api::Command::CreateBot { .. } => "CreateBot",
        crate::api::Command::DesktopScreenAttach { .. } => "DesktopScreenAttach",
        crate::api::Command::ScreenTabReply { .. } => "ScreenTabReply",
        crate::api::Command::PermissionGuideReply { .. } => "PermissionGuideReply",
        crate::api::Command::ScreenTabEvent { .. } => "ScreenTabEvent",
        crate::api::Command::ScreenTabFavicon { .. } => "ScreenTabFavicon",
        crate::api::Command::SubscribeMemory { .. } => "SubscribeMemory",
        crate::api::Command::MemoryListFiles { .. } => "MemoryListFiles",
        crate::api::Command::MemoryReadFile { .. } => "MemoryReadFile",
        crate::api::Command::MemoryWriteFile { .. } => "MemoryWriteFile",
        crate::api::Command::MemorySearch { .. } => "MemorySearch",
        crate::api::Command::MemoryForget { .. } => "MemoryForget",
        crate::api::Command::MemorySyncNow { .. } => "MemorySyncNow",
        crate::api::Command::MemoryCompact { .. } => "MemoryCompact",
        crate::api::Command::MemoryRebuildIndex { .. } => "MemoryRebuildIndex",
        crate::api::Command::MemoryExternalSources { .. } => "MemoryExternalSources",
        crate::api::Command::MemoryExternalSourceAdd { .. } => "MemoryExternalSourceAdd",
        crate::api::Command::MemoryExternalSourceRefresh { .. } => "MemoryExternalSourceRefresh",
        crate::api::Command::MemoryExternalSourceRemove { .. } => "MemoryExternalSourceRemove",
        crate::api::Command::MemoryDreamNow { .. } => "MemoryDreamNow",
        crate::api::Command::MemoryCancelDream { .. } => "MemoryCancelDream",
        crate::api::Command::MemoryDreamPending { .. } => "MemoryDreamPending",
        crate::api::Command::MemoryDreamResolve { .. } => "MemoryDreamResolve",
        crate::api::Command::MemoryTurnReceipt { .. } => "MemoryTurnReceipt",
        crate::api::Command::MemoryApprovePendingL1 { .. } => "MemoryApprovePendingL1",
        crate::api::Command::MemoryRejectPendingL1 { .. } => "MemoryRejectPendingL1",
        crate::api::Command::MemoryListHistoryRuns { .. } => "MemoryListHistoryRuns",
        crate::api::Command::MemoryRevertRun { .. } => "MemoryRevertRun",
        crate::api::Command::MemoryRemoveFile { .. } => "MemoryRemoveFile",
        crate::api::Command::MemorySemanticAction { .. } => "MemorySemanticAction",
        crate::api::Command::MemoryEffectivePrompt { .. } => "MemoryEffectivePrompt",
        crate::api::Command::ListScheduledTasks { .. } => "ListScheduledTasks",
        crate::api::Command::CreateScheduledTask { .. } => "CreateScheduledTask",
        crate::api::Command::UpdateScheduledTask { .. } => "UpdateScheduledTask",
        crate::api::Command::DeleteScheduledTask { .. } => "DeleteScheduledTask",
        crate::api::Command::RunScheduledTask { .. } => "RunScheduledTask",
        crate::api::Command::RotateScheduledTaskWebhookToken { .. } => {
            "RotateScheduledTaskWebhookToken"
        }
        crate::api::Command::ListWebhookDeliveries { .. } => "ListWebhookDeliveries",
        crate::api::Command::TestWebhookTask { .. } => "TestWebhookTask",
        crate::api::Command::TestGateScript { .. } => "TestGateScript",
        crate::api::Command::PauseThreadAutomations { .. } => "PauseThreadAutomations",
        crate::api::Command::ReplayWebhookDelivery { .. } => "ReplayWebhookDelivery",
        crate::api::Command::RotateWebhookToken { .. } => "RotateWebhookToken",
        crate::api::Command::ListAppEventCatalog { .. } => "ListAppEventCatalog",
        crate::api::Command::TestAppEventTask { .. } => "TestAppEventTask",
        crate::api::Command::ListAppEventAttempts { .. } => "ListAppEventAttempts",
        crate::api::Command::ListBotWaits { .. } => "ListBotWaits",
        crate::api::Command::CancelBotWait { .. } => "CancelBotWait",
        crate::api::Command::ListTeamRoutines { .. } => "ListTeamRoutines",
        crate::api::Command::SshHostPrepare { .. } => "SshHostPrepare",
        crate::api::Command::SshHostsList { .. } => "SshHostsList",
        crate::api::Command::SshConnect { .. } => "SshConnect",
        crate::api::Command::SshForget { .. } => "SshForget",
        crate::api::Command::IdentityRead { .. } => "IdentityRead",
        crate::api::Command::TailnetPeersList { .. } => "TailnetPeersList",
        crate::api::Command::CodeJoinStart { .. } => "CodeJoinStart",
        crate::api::Command::CodeJoinFinish { .. } => "CodeJoinFinish",
        crate::api::Command::LanLease { .. } => "LanLease",
        crate::api::Command::CodeJoinAnswer { .. } => "CodeJoinAnswer",
        crate::api::Command::AccountJoinAnswer { .. } => "AccountJoinAnswer",
        crate::api::Command::MachineInviteCreate { .. } => "MachineInviteCreate",
        crate::api::Command::MachineJoinInvite { .. } => "MachineJoinInvite",
        crate::api::Command::IdentitySet { .. } => "IdentitySet",
        crate::api::Command::PoolPrimarySet { .. } => "PoolPrimarySet",
        crate::api::Command::FleetUpdateCheck { .. } => "FleetUpdateCheck",
        crate::api::Command::FleetUpdateApply { .. } => "FleetUpdateApply",
        crate::api::Command::OpencodexSync { .. } => "OpencodexSync",
        crate::api::Command::ImportFromDev { .. } => "ImportFromDev",
        crate::api::Command::ImportGoat1Threads { .. } => "ImportGoat1Threads",
        crate::api::Command::ListCodexThreads { .. } => "ListCodexThreads",
        crate::api::Command::ImportCodexThreads { .. } => "ImportCodexThreads",
        crate::api::Command::DismissDevImportOffer { .. } => "DismissDevImportOffer",
        crate::api::Command::SetClientPresence { .. } => "SetClientPresence",
        crate::api::Command::PushSealKey { .. } => "PushSealKey",
        crate::api::Command::ClearSession { .. } => "ClearSession",
        crate::api::Command::RewindBranch { .. } => "RewindBranch",
        crate::api::Command::SwitchBranch { .. } => "SwitchBranch",
        crate::api::Command::ResetBotMemory { .. } => "ResetBotMemory",
        crate::api::Command::ProactiveAction { .. } => "ProactiveAction",
        crate::api::Command::HoldQueue { .. } => "HoldQueue",
        crate::api::Command::ListQueued { .. } => "ListQueued",
        crate::api::Command::CreateSideChat { .. } => "CreateSideChat",
        crate::api::Command::PreCompactFork { .. } => "PreCompactFork",
    }
}

/// A command that runs without the command lock: it waits on work outside this host (a peer, git,
/// a download, a person) or serializes itself, so other commands proceed meanwhile.
pub fn runs_off_the_command_lock(frame: &Command) -> bool {
    matches!(
        frame,
        Command::FleetUpdateCheck { .. }
        // The thread actor serializes pause/resume. A native interrupt may wait on the engine.
        | Command::PersistenceControl { .. }
        // Marks only move forward and the attention lock orders them; a cold unread scan reads logs.
        | Command::MarkReadMany { .. }
        | Command::IdentityRead { .. }
        | Command::IdentitySet { .. }
        // Commits through the Pool record's leader (a quorum round trip): never under the command lock.
        | Command::PoolPrimarySet { .. }
        // Reads Tailscale, Pen (up to 5 s) and probes devices (1.5 s each): never under the command lock.
        | Command::TailnetPeersList { .. }
        // A code join waits on another machine and its person (up to 10 minutes): never under the command lock.
        | Command::CodeJoinStart { .. }
        | Command::CodeJoinFinish { .. }
        | Command::CodeJoinAnswer { .. }
        | Command::AccountJoinAnswer { .. }
        | Command::MachineJoinInvite { .. }
        // Waits minutes on OpenCodex Children (P1-03.1); FleetUpdater runs one sync at a time itself.
        // lan_lease changes the in-memory switch only (docs/design/pen-lan-off.md rule 4 B).
        | Command::LanLease { .. }
        | Command::OpencodexSync { .. }
        | Command::SearchAcpRegistry { .. }
        | Command::PrepareAcpRegistryAgent { .. }
        // Starts the agent and waits up to 25 s for its session/list: never under the command lock.
        | Command::ListAcpRegistrySessions { .. }
        // Starts the provider and waits on its service; the driver runs one per account at a time.
        | Command::ProviderConsumeResetCredit { .. }
        | Command::RescanGlobalSkills { .. }
        // Reads a Codex home of any size; imports run one at a time under their own lock.
        | Command::ListCodexThreads { .. }
        | Command::ImportCodexThreads { .. }
        // Orders itself per thread (reservations, then each thread's fence).
        | Command::SetThreadProject { .. }
        | Command::TerminalOpenTui { .. }
        | Command::WorkspaceWriteFile { .. }
        | Command::WorkspaceCreateDirectory { .. }
        | Command::CreateDirectory { .. }
        | Command::GetTurnItem { .. }
        | Command::CreateAssetUrl { .. }
        // Runs a person's script for up to two minutes; the scheduler takes one per routine.
        | Command::TestGateScript { .. }
        // Waits up to stop_agents_wait for runs to end: never under the command lock.
        | Command::StopAgents { .. }
        | Command::CloudAgent { .. } // waits on a provider
        // git, a snapshot and a folder move (P5-W): never under the command lock.
        | Command::RemoveWorktree { .. }
        | Command::CleanWorktreeBuildArtifacts { .. }
        | Command::RestoreThreadWorkspace { .. }
        | Command::HandoffWorktree { .. }
        | Command::ChangeThreadWorkspace { .. }
        | Command::RevertCheckpoint { .. }
        // A provider fork and a file restore; the thread's actor serializes them per thread.
        | Command::RewindBranch { .. }
        | Command::SwitchBranch { .. }
        // Local Git commit/push/create-PR & branch ops (P3-G): serialized per-repo, never under the command lock.
        | Command::GitRunAction { .. }
        | Command::GitPull { .. }
        | Command::IssueWrite { .. }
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
        | Command::PullRequestSetLabels { .. }
        | Command::PullRequestSetMilestone { .. }
        | Command::PullRequestSetAssignees { .. }
        | Command::GitCreateBranch { .. }
        | Command::GitCheckoutBranch { .. }
        | Command::GitPreparePullRequestThread { .. }
        | Command::GitInit { .. }
        | Command::GitApplyPatch { .. }
        | Command::PublishRepository { .. }
        | Command::GitDeleteBranch { .. }
        | Command::LinkThreadPullRequest { .. }
        | Command::UnlinkThreadPullRequest { .. }
        | Command::WatchThreadPullRequest { .. }
        | Command::RunStorageCleanup { .. }
        | Command::RespondWorktreeCleanupPreview { .. }
        // Downloads and verifies the pinned driver (up to minutes on a slow link); the install
        // runs one at a time on its own lock, never under the command lock.
        | Command::ComputerUseInstallDriver { .. }
        // Pen 2 remote machine open/interest may dial a remote peer: never under the command lock.
        | Command::OpenMachine { .. }
        | Command::RetryMachine { .. }
        | Command::SetMachineInterest { .. }
        | Command::SetMachineEnabled { .. }
        | Command::StartThread { machine: Some(_), .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn holder_tracks_handoffs_and_cancelled_waiters() {
        let lock = std::sync::Arc::new(CommandLock::default());
        assert_eq!(lock.holder(), None);
        let first = lock.lock("first").await;
        assert_eq!(lock.holder(), Some("first"));
        let other = lock.clone();
        let waiting = tokio::spawn(async move {
            other.lock("cancelled").await;
        });
        tokio::task::yield_now().await;
        waiting.abort();
        let _ = waiting.await;
        assert_eq!(lock.holder(), Some("first"));
        drop(first);
        assert_eq!(lock.holder(), None);
        let second = lock.lock("second").await;
        assert_eq!(lock.holder(), Some("second"));
        drop(second);
        assert_eq!(lock.holder(), None);
    }

    #[tokio::test]
    async fn cancellation_of_holder_clears_the_label() {
        let lock = std::sync::Arc::new(CommandLock::default());
        let other = lock.clone();
        let (ready, received) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _guard = other.lock("StopThread").await;
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        received.await.unwrap();
        assert_eq!(lock.holder(), Some("StopThread"));
        task.abort();
        let _ = task.await;
        assert_eq!(lock.holder(), None);
        let _next = lock.lock("SendInput").await;
        assert_eq!(lock.holder(), Some("SendInput"));
    }

    #[tokio::test]
    async fn holder_snapshot_reports_monotonic_age() {
        let lock = CommandLock::default();
        let _guard = lock.lock("ChangeThread").await;
        {
            let mut holder = lock.holder.lock().unwrap();
            *holder = Some((
                "ChangeThread",
                std::time::Instant::now() - std::time::Duration::from_millis(650),
            ));
        }
        let (label, age_ms) = lock.holder_snapshot().unwrap();
        assert_eq!(label, "ChangeThread");
        assert!(age_ms >= 650);
    }

    #[test]
    fn command_label_ignores_payload() {
        let frame = crate::api::Command::StopThread {
            req_id: "private-request".into(),
            client_request_id: "private-key".into(),
            thread_id: goat2_contracts::ThreadId::new("private-thread"),
            machine: None,
            expected_run_id: None,
        };
        assert_eq!(command_label(&frame), "StopThread");
    }
}
