//! `impl ClientFrame`: the idempotency key of each command frame.

use super::*;

impl ClientFrame {
    /// One of the commands for the local servers of projects.
    pub fn is_project_server(&self) -> bool {
        self.is_project_server_read()
            || self.changes_project_servers()
            || matches!(self, Self::ProjectServerSetKeepRunning { .. })
    }

    /// It answers afresh each time.
    pub fn is_project_server_read(&self) -> bool {
        matches!(
            self,
            Self::ProjectServerList { .. } | Self::ProjectServerLogs { .. }
        )
    }

    /// It starts or ends processes, which takes a while.
    pub fn changes_project_servers(&self) -> bool {
        matches!(
            self,
            Self::ProjectServerAction { .. } | Self::ProjectServerStopAll { .. }
        )
    }

    /// The command's `clientRequestId`, the idempotency key. `None` for subscription frames.
    pub fn client_request_id(&self) -> Option<&str> {
        match self {
            Self::GetMachineNewThreadOptions {
                client_request_id, ..
            }
            | Self::LocateThread {
                client_request_id, ..
            }
            | Self::OpenMachine {
                client_request_id, ..
            }
            | Self::SetMachineInterest {
                client_request_id, ..
            }
            | Self::RetryMachine {
                client_request_id, ..
            }
            | Self::SetMachineEnabled {
                client_request_id, ..
            }
            | Self::SendInput {
                client_request_id, ..
            }
            | Self::RunStorageCleanup {
                client_request_id, ..
            }
            | Self::RespondWorktreeCleanupPreview {
                client_request_id, ..
            }
            | Self::GetThreadWorkspaceStatus {
                client_request_id, ..
            }
            | Self::ListWorktrees {
                client_request_id, ..
            }
            | Self::RemoveWorktree {
                client_request_id, ..
            }
            | Self::CleanWorktreeBuildArtifacts {
                client_request_id, ..
            }
            | Self::RestoreThreadWorkspace {
                client_request_id, ..
            }
            | Self::RevertCheckpoint {
                client_request_id, ..
            }
            | Self::UpdateSettings {
                client_request_id, ..
            }
            | Self::ClientSettingsUpdate {
                client_request_id, ..
            }
            | Self::UpsertMcpServer {
                client_request_id, ..
            }
            | Self::RemoveMcpServer {
                client_request_id, ..
            }
            | Self::PatchMcpServer {
                client_request_id, ..
            }
            | Self::PatchProviderAccounts {
                client_request_id, ..
            }
            | Self::ProviderConsumeResetCredit {
                client_request_id, ..
            }
            | Self::RescanGlobalSkills {
                client_request_id, ..
            }
            | Self::RemoveGlobalSkill {
                client_request_id, ..
            }
            | Self::CloneProject {
                client_request_id, ..
            }
            | Self::CancelProjectClone {
                client_request_id, ..
            }
            | Self::CreateProject {
                client_request_id, ..
            }
            | Self::UpdateProject {
                client_request_id, ..
            }
            | Self::DeleteProject {
                client_request_id, ..
            }
            | Self::OpenProjectFolder {
                client_request_id, ..
            }
            | Self::AnswerSecretRequest {
                client_request_id, ..
            }
            | Self::OpenSecretIntake {
                client_request_id, ..
            }
            | Self::AnswerSecretEnvelope {
                client_request_id, ..
            }
            | Self::RemoteVault {
                client_request_id, ..
            }
            | Self::MachineCheck {
                client_request_id, ..
            }
            | Self::SecretProviders {
                client_request_id, ..
            }
            | Self::ProjectServerList {
                client_request_id, ..
            }
            | Self::ProjectServerLogs {
                client_request_id, ..
            }
            | Self::ProjectServerAction {
                client_request_id, ..
            }
            | Self::ProjectServerSetKeepRunning {
                client_request_id, ..
            }
            | Self::ProjectServerStopAll {
                client_request_id, ..
            }
            | Self::ListSecrets {
                client_request_id, ..
            }
            | Self::CreateSecret {
                client_request_id, ..
            }
            | Self::RotateSecret {
                client_request_id, ..
            }
            | Self::RevokeSecret {
                client_request_id, ..
            }
            | Self::SlackChannel {
                client_request_id, ..
            }
            | Self::BotChannel {
                client_request_id, ..
            }
            | Self::BotApi {
                client_request_id, ..
            }
            | Self::ProactiveAction {
                client_request_id, ..
            }
            | Self::StartThread {
                client_request_id, ..
            }
            | Self::ForkThread {
                client_request_id, ..
            }
            | Self::MergeBack {
                client_request_id, ..
            }
            | Self::RetryThread {
                client_request_id, ..
            }
            | Self::ClearSession {
                client_request_id, ..
            }
            | Self::RewindBranch {
                client_request_id, ..
            }
            | Self::SwitchBranch {
                client_request_id, ..
            }
            | Self::ApproveWorktreeScript {
                client_request_id, ..
            }
            | Self::StopThread {
                client_request_id, ..
            }
            | Self::StopHeldTurn {
                client_request_id, ..
            }
            | Self::PersistenceControl {
                client_request_id, ..
            }
            | Self::GoalControl {
                client_request_id, ..
            }
            | Self::StopAgents {
                client_request_id, ..
            }
            | Self::ResumeQueue {
                client_request_id, ..
            }
            | Self::HoldQueue {
                client_request_id, ..
            }
            | Self::ListQueued {
                client_request_id, ..
            }
            | Self::CreateSideChat {
                client_request_id, ..
            }
            | Self::PreCompactFork {
                client_request_id, ..
            }
            | Self::ResolveRequest {
                client_request_id, ..
            }
            | Self::SendChatApproval {
                client_request_id, ..
            }
            | Self::ArchiveThread {
                client_request_id, ..
            }
            | Self::SettleThread {
                client_request_id, ..
            }
            | Self::UnsettleThread {
                client_request_id, ..
            }
            | Self::HandoffTakeOver {
                client_request_id, ..
            }
            | Self::SnoozeThread {
                client_request_id, ..
            }
            | Self::UnsnoozeThread {
                client_request_id, ..
            }
            | Self::SetAutoSettle {
                client_request_id, ..
            }
            | Self::PinThread {
                client_request_id, ..
            }
            | Self::UnpinThread {
                client_request_id, ..
            }
            | Self::ReorderPinnedThread {
                client_request_id, ..
            }
            | Self::DeleteThread {
                client_request_id, ..
            }
            | Self::ListDeleteReceipts {
                client_request_id, ..
            }
            | Self::RestoreDeletedThread {
                client_request_id, ..
            }
            | Self::PurgeDeleteReceipt {
                client_request_id, ..
            }
            | Self::ForgetMachine {
                client_request_id, ..
            }
            | Self::TrustMachine {
                client_request_id, ..
            }
            | Self::CreatePhoneInvite {
                client_request_id, ..
            }
            | Self::ListComputerUseApps {
                client_request_id, ..
            }
            | Self::DeviceSettings {
                client_request_id, ..
            }
            | Self::FleetRouting {
                client_request_id, ..
            }
            | Self::CloudAgent {
                client_request_id, ..
            }
            | Self::ListBots {
                client_request_id, ..
            }
            | Self::PoolPrimarySet {
                client_request_id, ..
            }
            | Self::ListDesktopApps {
                client_request_id, ..
            }
            | Self::RevokeComputerUseApp {
                client_request_id, ..
            }
            | Self::StopComputerUse {
                client_request_id, ..
            }
            | Self::ResumeComputerUse {
                client_request_id, ..
            }
            | Self::ComputerUsePermissions {
                client_request_id, ..
            }
            | Self::ComputerUseInstallDriver {
                client_request_id, ..
            }
            | Self::AnswerPhonePairing {
                client_request_id, ..
            }
            | Self::CancelPhoneInvite {
                client_request_id, ..
            }
            | Self::CreateAttachmentUploadUrl {
                client_request_id, ..
            }
            | Self::DeleteAttachmentUpload {
                client_request_id, ..
            }
            | Self::RemovePhones {
                client_request_id, ..
            }
            | Self::SetThreadParent {
                client_request_id, ..
            }
            | Self::SetThreadProject {
                client_request_id, ..
            }
            | Self::RenameThread {
                client_request_id, ..
            }
            | Self::RegenerateThreadTitle {
                client_request_id, ..
            }
            | Self::ChangeThread {
                client_request_id, ..
            }
            | Self::ChangeThreadWorkspace {
                client_request_id, ..
            }
            | Self::HandoffWorktree {
                client_request_id, ..
            }
            | Self::DeleteFinishedThreads {
                client_request_id, ..
            }
            | Self::OffloadThread {
                client_request_id, ..
            }
            | Self::EditQueued {
                client_request_id, ..
            }
            | Self::CancelQueued {
                client_request_id, ..
            }
            | Self::ReorderQueued {
                client_request_id, ..
            }
            | Self::PromoteToSteer {
                client_request_id, ..
            }
            | Self::CreateBot {
                client_request_id, ..
            }
            | Self::UpdateBot {
                client_request_id, ..
            }
            | Self::ArchiveBot {
                client_request_id, ..
            }
            | Self::RestoreBot {
                client_request_id, ..
            }
            | Self::BotChatTab {
                client_request_id, ..
            }
            | Self::DeleteBot {
                client_request_id, ..
            }
            | Self::ResetBotMemory {
                client_request_id, ..
            }
            | Self::ListBotNotes {
                client_request_id, ..
            }
            | Self::ListBotProposals {
                client_request_id, ..
            }
            | Self::ResolveBotProposal {
                client_request_id, ..
            }
            | Self::ListBotWork {
                client_request_id, ..
            }
            | Self::WorkStallWait {
                client_request_id, ..
            }
            | Self::WorkStallStop {
                client_request_id, ..
            }
            | Self::WriteBotNotes {
                client_request_id, ..
            }
            | Self::MarkRead {
                client_request_id, ..
            }
            | Self::MarkGroupRead {
                client_request_id, ..
            }
            | Self::MarkReadMany {
                client_request_id, ..
            }
            | Self::GetTurnItem {
                client_request_id, ..
            }
            | Self::CreateAssetUrl {
                client_request_id, ..
            }
            | Self::ArtifactList {
                client_request_id, ..
            }
            | Self::ArtifactGet {
                client_request_id, ..
            }
            | Self::ArtifactReadText {
                client_request_id, ..
            }
            | Self::ArtifactCreate {
                client_request_id, ..
            }
            | Self::ArtifactPromote {
                client_request_id, ..
            }
            | Self::ArtifactSetPinned {
                client_request_id, ..
            }
            | Self::ArtifactRestore {
                client_request_id, ..
            }
            | Self::ArtifactDelete {
                client_request_id, ..
            }
            | Self::ArtifactRename {
                client_request_id, ..
            }
            | Self::ArtifactUpdate {
                client_request_id, ..
            }
            | Self::ArtifactSetStarred {
                client_request_id, ..
            }
            | Self::ArtifactSaveToWorkspace {
                client_request_id, ..
            }
            | Self::ArtifactQuery {
                client_request_id, ..
            }
            | Self::ArtifactFacets {
                client_request_id, ..
            }
            | Self::ArtifactSetArchived {
                client_request_id, ..
            }
            | Self::ArtifactSetPurpose {
                client_request_id, ..
            }
            | Self::ArtifactMarkOpened {
                client_request_id, ..
            }
            | Self::ArtifactShare {
                client_request_id, ..
            }
            | Self::ArtifactPreviews {
                client_request_id, ..
            }
            | Self::ArtifactRenderOpen {
                client_request_id, ..
            }
            | Self::McpAppRequest {
                client_request_id, ..
            }
            | Self::TerminalOpen {
                client_request_id, ..
            }
            | Self::TerminalOpenTui {
                client_request_id, ..
            }
            | Self::TerminalList {
                client_request_id, ..
            }
            | Self::TerminalClose {
                client_request_id, ..
            }
            | Self::TerminalClear {
                client_request_id, ..
            }
            | Self::TerminalRestart {
                client_request_id, ..
            }
            | Self::ListRefs {
                client_request_id, ..
            }
            | Self::GitStatus {
                client_request_id, ..
            }
            | Self::VcsRefreshUpstream {
                client_request_id, ..
            }
            | Self::GitRunAction {
                client_request_id, ..
            }
            | Self::GitPull {
                client_request_id, ..
            }
            | Self::GitCreateBranch {
                client_request_id, ..
            }
            | Self::GitCheckoutBranch {
                client_request_id, ..
            }
            | Self::GitPreparePullRequestThread {
                client_request_id, ..
            }
            | Self::GitInit {
                client_request_id, ..
            }
            | Self::GitApplyPatch {
                client_request_id, ..
            }
            | Self::PublishRepository {
                client_request_id, ..
            }
            | Self::GitDeleteBranch {
                client_request_id, ..
            }
            | Self::ForgeProviders {
                client_request_id, ..
            }
            | Self::ForgeGithubApp {
                client_request_id, ..
            }
            | Self::PullRequestList {
                client_request_id, ..
            }
            | Self::PullRequestSearch {
                client_request_id, ..
            }
            | Self::PullRequestGet {
                client_request_id, ..
            }
            | Self::IssueGet {
                client_request_id, ..
            }
            | Self::IssueComments {
                client_request_id, ..
            }
            | Self::IssueSearch {
                client_request_id, ..
            }
            | Self::IssueWrite {
                client_request_id, ..
            }
            | Self::PullRequestRunAction {
                client_request_id, ..
            }
            | Self::PullRequestUpdate {
                client_request_id, ..
            }
            | Self::PullRequestComment {
                client_request_id, ..
            }
            | Self::PullRequestUpdateComment {
                client_request_id, ..
            }
            | Self::PullRequestSubmitReview {
                client_request_id, ..
            }
            | Self::PullRequestReplyThread {
                client_request_id, ..
            }
            | Self::PullRequestSetThreadResolution {
                client_request_id, ..
            }
            | Self::PullRequestSetReaction {
                client_request_id, ..
            }
            | Self::PullRequestSetFileViewed {
                client_request_id, ..
            }
            | Self::PullRequestRequestReviewers {
                client_request_id, ..
            }
            | Self::PullRequestSetLabels {
                client_request_id, ..
            }
            | Self::PullRequestReviewerCandidates {
                client_request_id, ..
            }
            | Self::PullRequestLabelCandidates {
                client_request_id, ..
            }
            | Self::PullRequestBaseCandidates {
                client_request_id, ..
            }
            | Self::PullRequestMilestoneCandidates {
                client_request_id, ..
            }
            | Self::PullRequestSetMilestone {
                client_request_id, ..
            }
            | Self::PullRequestAssigneeCandidates {
                client_request_id, ..
            }
            | Self::PullRequestSetAssignees {
                client_request_id, ..
            }
            | Self::PullRequestCapabilities {
                client_request_id, ..
            }
            | Self::PullRequestWorkflowRuns {
                client_request_id, ..
            }
            | Self::PullRequestDeployments {
                client_request_id, ..
            }
            | Self::PullRequestCheckLog {
                client_request_id, ..
            }
            | Self::PullRequestTimeline {
                client_request_id, ..
            }
            | Self::PullRequestViewedFiles {
                client_request_id, ..
            }
            | Self::PullRequestDiff {
                client_request_id, ..
            }
            | Self::PullRequestDiffFileContents {
                client_request_id, ..
            }
            | Self::PullRequestLinkedThreads {
                client_request_id, ..
            }
            | Self::ThreadPullRequest {
                client_request_id, ..
            }
            | Self::LinkThreadPullRequest {
                client_request_id, ..
            }
            | Self::UnlinkThreadPullRequest {
                client_request_id, ..
            }
            | Self::WatchThreadPullRequest {
                client_request_id, ..
            }
            | Self::SearchThreads {
                client_request_id, ..
            }
            | Self::WorkspaceListEntries {
                client_request_id, ..
            }
            | Self::BrowseDirectory {
                client_request_id, ..
            }
            | Self::WorkspaceReadFile {
                client_request_id, ..
            }
            | Self::WorkspaceWriteFile {
                client_request_id, ..
            }
            | Self::WorkspaceCreateDirectory {
                client_request_id, ..
            }
            | Self::CreateDirectory {
                client_request_id, ..
            }
            | Self::WorkspaceAssetUrl {
                client_request_id, ..
            }
            | Self::NativeAppIconUrl {
                client_request_id, ..
            }
            | Self::SurfaceIconUrl {
                client_request_id, ..
            }
            | Self::WorkspaceGitStatus {
                client_request_id, ..
            }
            | Self::WorkspaceSearchEntries {
                client_request_id, ..
            }
            | Self::WorkspaceSearchContents {
                client_request_id, ..
            }
            | Self::RefreshProviders {
                client_request_id, ..
            }
            | Self::ProviderInstallStart {
                client_request_id, ..
            }
            | Self::ProviderInstallCancel {
                client_request_id, ..
            }
            | Self::ProviderAuthStart {
                client_request_id, ..
            }
            | Self::ProviderAuthRespond {
                client_request_id, ..
            }
            | Self::ProviderAuthCancel {
                client_request_id, ..
            }
            | Self::ProviderAuthLogout {
                client_request_id, ..
            }
            | Self::ProviderInstallRemove {
                client_request_id, ..
            }
            | Self::UpdateProvider {
                client_request_id, ..
            }
            | Self::ProviderAuthComplete {
                client_request_id, ..
            }
            | Self::UninstallAcpRegistryManagedBinary {
                client_request_id, ..
            }
            | Self::AcceptAcpRegistryUrlAuth {
                client_request_id, ..
            }
            | Self::SearchAcpRegistry {
                client_request_id, ..
            }
            | Self::PrepareAcpRegistryAgent {
                client_request_id, ..
            }
            | Self::ListAcpRegistrySessions {
                client_request_id, ..
            }
            | Self::SetProviderInstance {
                client_request_id, ..
            }
            | Self::DeleteProviderInstance {
                client_request_id, ..
            }
            | Self::MemoryListFiles {
                client_request_id, ..
            }
            | Self::MemoryReadFile {
                client_request_id, ..
            }
            | Self::MemoryWriteFile {
                client_request_id, ..
            }
            | Self::MemorySearch {
                client_request_id, ..
            }
            | Self::MemoryForget {
                client_request_id, ..
            }
            | Self::MemorySyncNow {
                client_request_id, ..
            }
            | Self::MemoryCompact {
                client_request_id, ..
            }
            | Self::MemoryRebuildIndex {
                client_request_id, ..
            }
            | Self::MemoryExternalSources {
                client_request_id, ..
            }
            | Self::MemoryExternalSourceAdd {
                client_request_id, ..
            }
            | Self::MemoryExternalSourceRefresh {
                client_request_id, ..
            }
            | Self::MemoryExternalSourceRemove {
                client_request_id, ..
            }
            | Self::MemoryDreamNow {
                client_request_id, ..
            }
            | Self::MemoryCancelDream {
                client_request_id, ..
            }
            | Self::MemoryDreamPending {
                client_request_id, ..
            }
            | Self::MemoryDreamResolve {
                client_request_id, ..
            }
            | Self::MemoryTurnReceipt {
                client_request_id, ..
            }
            | Self::MemoryApprovePendingL1 {
                client_request_id, ..
            }
            | Self::MemoryRejectPendingL1 {
                client_request_id, ..
            }
            | Self::MemoryListHistoryRuns {
                client_request_id, ..
            }
            | Self::MemoryRevertRun {
                client_request_id, ..
            }
            | Self::MemoryRemoveFile {
                client_request_id, ..
            }
            | Self::MemorySemanticAction {
                client_request_id, ..
            }
            | Self::MemoryEffectivePrompt {
                client_request_id, ..
            }
            | Self::ListScheduledTasks {
                client_request_id, ..
            }
            | Self::CreateScheduledTask {
                client_request_id, ..
            }
            | Self::UpdateScheduledTask {
                client_request_id, ..
            }
            | Self::DeleteScheduledTask {
                client_request_id, ..
            }
            | Self::RunScheduledTask {
                client_request_id, ..
            }
            | Self::RotateScheduledTaskWebhookToken {
                client_request_id, ..
            }
            | Self::ListWebhookDeliveries {
                client_request_id, ..
            }
            | Self::TestWebhookTask {
                client_request_id, ..
            }
            | Self::TestGateScript {
                client_request_id, ..
            }
            | Self::PauseThreadAutomations {
                client_request_id, ..
            }
            | Self::ReplayWebhookDelivery {
                client_request_id, ..
            }
            | Self::RotateWebhookToken {
                client_request_id, ..
            }
            | Self::ListAppEventCatalog {
                client_request_id, ..
            }
            | Self::TestAppEventTask {
                client_request_id, ..
            }
            | Self::ListAppEventAttempts {
                client_request_id, ..
            }
            | Self::ListBotWaits {
                client_request_id, ..
            }
            | Self::CancelBotWait {
                client_request_id, ..
            }
            | Self::ListTeamRoutines {
                client_request_id, ..
            }
            | Self::SshHostPrepare {
                client_request_id, ..
            }
            | Self::SshHostsList {
                client_request_id, ..
            }
            | Self::SshConnect {
                client_request_id, ..
            }
            | Self::SshForget {
                client_request_id, ..
            }
            | Self::TailnetPeersList {
                client_request_id, ..
            }
            | Self::CodeJoinStart {
                client_request_id, ..
            }
            | Self::CodeJoinFinish {
                client_request_id, ..
            }
            | Self::LanLease {
                client_request_id, ..
            }
            | Self::CodeJoinAnswer {
                client_request_id, ..
            }
            | Self::AccountJoinAnswer {
                client_request_id, ..
            }
            | Self::MachineInviteCreate {
                client_request_id, ..
            }
            | Self::MachineJoinInvite {
                client_request_id, ..
            }
            | Self::IdentityRead {
                client_request_id, ..
            }
            | Self::IdentitySet {
                client_request_id, ..
            }
            | Self::FleetUpdateCheck {
                client_request_id, ..
            }
            | Self::FleetUpdateApply {
                client_request_id, ..
            }
            | Self::OpencodexSync {
                client_request_id, ..
            }
            | Self::ImportFromDev {
                client_request_id, ..
            }
            | Self::DismissDevImportOffer {
                client_request_id, ..
            }
            | Self::ImportGoat1Threads {
                client_request_id, ..
            }
            | Self::ListCodexThreads {
                client_request_id, ..
            }
            | Self::ImportCodexThreads {
                client_request_id, ..
            }
            | Self::OrchestrationChange {
                client_request_id, ..
            }
            | Self::ExternalJobMarkRead {
                client_request_id, ..
            }
            | Self::ExternalJobStopRunning {
                client_request_id, ..
            }
            | Self::ExternalJobArchive {
                client_request_id, ..
            }
            | Self::CodexHooks {
                client_request_id, ..
            }
            | Self::BoardAction {
                client_request_id, ..
            } => Some(client_request_id),
            _ => None,
        }
    }
}
