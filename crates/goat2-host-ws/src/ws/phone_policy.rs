//! Paired-phone frame authorization policy.

use super::*;

#[path = "phone_policy_temporary_web.rs"]
mod temporary_web;
pub use temporary_web::temporary_web_frame_allowed;
#[path = "phone_policy_artifacts.rs"]
mod artifacts;
use artifacts::artifact_policy;
#[path = "phone_policy_routines.rs"]
mod routines;
pub use routines::ROUTINE_WRITE_SCOPES;
#[path = "phone_policy_bot_ops.rs"]
mod bot_ops;
pub use bot_ops::{bot_api_policy, slack_channel_policy};

#[path = "phone_policy_rules.rs"]
mod rules;
pub(in crate::ws) use rules::needs_owner_trust;
use rules::vault_policy;
pub use rules::{
    PhoneFramePolicy, phone_frame_allowed, phone_frame_allowed_for_grant,
    phone_frame_allowed_for_scopes,
};

#[path = "phone_policy_bot_channel.rs"]
mod bot_channel;
pub use bot_channel::bot_channel_policy;

#[path = "phone_policy/projects_and_vcs.rs"]
mod projects_and_vcs;
#[path = "phone_policy/settings.rs"]
mod settings;

/// Exhaustive frame -> required scope / policy mapping for every [ClientFrame] variant.
///
/// Intentionally has NO wildcard arm so any newly added [ClientFrame] requires an explicit
/// authorization decision before it can compile. Matches GOAT 1 `RpcAuthorization.ts` for all
/// scope-gated operations while preserving Verdict 49 and explicit local-UI-only boundaries.
pub fn phone_frame_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
        // Before the arms that admit these frames for this machine.
        frame if routines::names_another_machine(frame) => PhoneFramePolicy::LocalUiOnly,
        // Fleet checks on phones may never pivot through this host to a peer.
        ClientFrame::FleetUpdateCheck { hosts, .. } => {
            if matches!(hosts.as_deref(), Some([host]) if host == "local") {
                PhoneFramePolicy::Scope("orchestration:read")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        ClientFrame::ReadAppearance { .. } => PhoneFramePolicy::Scope("orchestration:read"),
        ClientFrame::UpdateAppearance { .. } => settings::update_appearance_policy(frame),
        // Protocol housekeeping allowed for any authenticated Pen session.
        // The connection's own push policy (lane goat2_perf_host_push): no data, only pacing.
        ClientFrame::Pong { .. }
        | ClientFrame::ClientPing { .. }
        | ClientFrame::Unsubscribe { .. }
        | ClientFrame::UnsubscribeBoard { .. }
        | ClientFrame::SetPush { .. }
        | ClientFrame::SetClientPresence { .. } => PhoneFramePolicy::SessionControl,
        // Local and remote thread boards (board_ws/1): a phone watches and reads them with the
        // scope it reads threads with, and posts, edits the plan or enrols a thread with operate scope.
        // The phone acts as the person, never as a thread.
        ClientFrame::SubscribeBoard { .. } => PhoneFramePolicy::Scope("orchestration:read"),
        ClientFrame::BoardAction { action, .. } => {
            if action.is_mutation() {
                PhoneFramePolicy::Scope("orchestration:operate")
            } else {
                PhoneFramePolicy::Scope("orchestration:read")
            }
        }
        // Another machine's own git and forge CLIs (Settings > Source Control, no thread) are
        // desktop-only: a phone reaches every machine itself (1-hop) and never pivots through a
        // host to another. A thread's forge check on another machine stays a panel read below.
        ClientFrame::ForgeProviders {
            machine: Some(_),
            thread_id: None,
            ..
        } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's computer-use permissions (Settings > Computer use) are desktop-only: a
        // phone reaches every machine itself (1-hop) and never pivots through a host to another.
        ClientFrame::ComputerUsePermissions {
            machine: Some(_), ..
        }
        | ClientFrame::ListComputerUseApps {
            machine: Some(_), ..
        }
        | ClientFrame::RevokeComputerUseApp {
            machine: Some(_), ..
        }
        // Settings > Devices is desktop-only, here and for another machine.
        | ClientFrame::DeviceSettings { .. }
        // Fleet > Routing's Remote MCP Connect for another machine is desktop-only.
        | ClientFrame::FleetRouting { .. } => PhoneFramePolicy::LocalUiOnly,
        // Cloud agents: a phone reaches every machine itself (1-hop). Every answer names accounts and repositories,
        // so a temporary web session gets none of them.
        ClientFrame::CloudAgent {
            machine: Some(_), ..
        } => PhoneFramePolicy::LocalUiOnly,
        ClientFrame::CloudAgent { request, .. } => {
            PhoneFramePolicy::OwnerScopes(if request.needs_operate() {
                &["orchestration:operate"]
            } else {
                &["orchestration:read"]
            })
        }
        ClientFrame::SubscribeArtifacts { .. }
        | ClientFrame::ArtifactList { .. }
        | ClientFrame::ArtifactGet { .. }
        | ClientFrame::ArtifactReadText { .. }
        | ClientFrame::ArtifactRenderOpen { .. }
        | ClientFrame::ArtifactSaveToWorkspace { .. }
        | ClientFrame::ArtifactSetPinned { .. }
        | ClientFrame::ArtifactDelete { .. }
        | ClientFrame::ArtifactRename { .. }
        | ClientFrame::ArtifactRestore { .. }
        | ClientFrame::ArtifactUpdate { .. }
        | ClientFrame::ArtifactSetStarred { .. }
        | ClientFrame::ArtifactCreate { .. }
        | ClientFrame::ArtifactPromote { .. }
        | ClientFrame::ArtifactQuery { .. }
        | ClientFrame::ArtifactFacets { .. }
        | ClientFrame::ArtifactPreviews { .. }
        | ClientFrame::ArtifactSetArchived { .. }
        | ClientFrame::ArtifactSetPurpose { .. }
        | ClientFrame::ArtifactMarkOpened { .. }
        | ClientFrame::ArtifactShare { .. } => artifact_policy(frame),
        // Hub-pivoted project feed (`subscribe_projects` with `machine: Some(_)`) requires Owner +
        // `orchestration:read`; remote MCP app execution stays desktop-only.
        ClientFrame::SubscribeProjects { machine: Some(_), .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:read"])
        }
        ClientFrame::McpAppRequest { machine: Some(_), .. } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's memory (`machine: Some(_)`) stays desktop-only (`LocalUiOnly`):
        // phones connect 1-hop directly to the target host for memory reads/writes and never
        // Hub-pivot through an intermediary host (enforced by `remote_memory.rs`).
        ClientFrame::SubscribeMemory { machine: Some(_), .. }
        | ClientFrame::MemoryListFiles { machine: Some(_), .. }
        | ClientFrame::MemoryReadFile { machine: Some(_), .. }
        | ClientFrame::MemoryWriteFile { machine: Some(_), .. }
        | ClientFrame::MemorySearch { machine: Some(_), .. }
        | ClientFrame::MemoryForget { machine: Some(_), .. }
        | ClientFrame::MemorySyncNow { machine: Some(_), .. }
        | ClientFrame::MemoryCompact { machine: Some(_), .. }
        | ClientFrame::MemoryRebuildIndex { machine: Some(_), .. }
        | ClientFrame::MemoryExternalSources { machine: Some(_), .. }
        | ClientFrame::MemoryExternalSourceAdd { machine: Some(_), .. }
        | ClientFrame::MemoryExternalSourceRefresh { machine: Some(_), .. }
        | ClientFrame::MemoryExternalSourceRemove { machine: Some(_), .. }
        | ClientFrame::MemoryDreamNow { machine: Some(_), .. }
        | ClientFrame::MemoryCancelDream { machine: Some(_), .. }
        | ClientFrame::MemoryDreamPending { machine: Some(_), .. }
        | ClientFrame::MemoryDreamResolve { machine: Some(_), .. }
        | ClientFrame::MemoryListHistoryRuns { machine: Some(_), .. }
        | ClientFrame::MemoryRevertRun { machine: Some(_), .. }
        | ClientFrame::MemoryRemoveFile { machine: Some(_), .. }
        | ClientFrame::MemorySemanticAction { machine: Some(_), .. }
        | ClientFrame::MemoryEffectivePrompt { machine: Some(_), .. } => {
            PhoneFramePolicy::LocalUiOnly
        }
        // Generic Bots & Channels settings remain desktop-only. The paired reader's Hub roster,
        // an owner phone's model-only change of a Pool-mapped Hub bot, and relayed Hub bot actions
        // (BotChatTab, ResetBotMemory, ClearSession) are admitted separately
        // (PhoneSession::frame_allowed via roster::is_hub_relay_frame / hub_relay_admitted) and
        // served in phone_roster.rs with live authority.
        ClientFrame::ListBots { .. }
        | ClientFrame::BotChatTab { machine: Some(_), .. }
        | ClientFrame::CreateBot {
            machine: Some(_), ..
        }
        | ClientFrame::UpdateBot {
            machine: Some(_), ..
        }
        | ClientFrame::ArchiveBot {
            machine: Some(_), ..
        }
        | ClientFrame::RestoreBot {
            machine: Some(_), ..
        }
        | ClientFrame::DeleteBot {
            machine: Some(_), ..
        }
        | ClientFrame::ResetBotMemory {
            machine: Some(_), ..
        }
        | ClientFrame::ClearSession {
            machine: Some(_), ..
        }
        | ClientFrame::SlackChannel {
            machine: Some(_), ..
        }
        | ClientFrame::BotChannel {
            machine: Some(_), ..
        } => PhoneFramePolicy::LocalUiOnly,

        ClientFrame::RewindBranch { .. }
        | ClientFrame::SwitchBranch { .. }
        | ClientFrame::CheckpointRestore { .. } => {
            projects_and_vcs::branch_checkpoint_policy(frame)
        }

        // orchestration:read (includes remote-thread reads routed to bound peers)
        ClientFrame::SubscribeThread { .. }
        | ClientFrame::ReadPage { .. }
        | ClientFrame::HistoryBackfill { .. }
        | ClientFrame::FindInThread { .. }
        | ClientFrame::ResyncItem { .. }
        | ClientFrame::SubscribeCards { .. }
        | ClientFrame::SubscribeProjects { .. }
        | ClientFrame::SubscribeThreadGroups { .. }
        | ClientFrame::SubscribeExternalJobs { .. }
        | ClientFrame::ExternalJobList { .. }
        | ClientFrame::ExternalJobDetail { .. }
        | ClientFrame::SubscribeInbox { .. }
        | ClientFrame::SubscribeAttention { .. }
        | ClientFrame::SubscribeHostStatus { .. }
        | ClientFrame::SubscribeFleet { .. }
        | ClientFrame::SubscribeFleetSummary { .. }
        | ClientFrame::SubscribeFleetUsage { .. }
        | ClientFrame::OpenMachine { .. }
        | ClientFrame::GetMachineNewThreadOptions { .. }
        | ClientFrame::SetMachineInterest { .. }
        | ClientFrame::ComputerUsePermissions { .. }
        | ClientFrame::ListComputerUseApps { .. }
        | ClientFrame::ListDesktopApps { .. }
        | ClientFrame::SubscribePreviewFrames { .. }
        | ClientFrame::GetTurnItem { .. }
        | ClientFrame::VcsCommits { .. }
        | ClientFrame::VcsDiff { .. }
        | ClientFrame::VcsPatch { .. }
        | ClientFrame::VcsDiffFileContents { .. }
        | ClientFrame::ListRefs { .. }
        | ClientFrame::GitStatus { .. }
        | ClientFrame::VcsRefreshUpstream { .. }
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestList { .. }
        | ClientFrame::PullRequestSearch { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::PullRequestCapabilities { .. }
        | ClientFrame::PullRequestReviewerCandidates { .. }
        | ClientFrame::PullRequestLabelCandidates { .. }
        | ClientFrame::PullRequestBaseCandidates { .. }
        | ClientFrame::PullRequestMilestoneCandidates { .. }
        | ClientFrame::PullRequestAssigneeCandidates { .. }
        | ClientFrame::PullRequestCheckLog { .. }
        | ClientFrame::IssueGet { .. }
        | ClientFrame::IssueComments { .. }
        | ClientFrame::IssueSearch { .. }
        | ClientFrame::PullRequestWorkflowRuns { .. }
        | ClientFrame::PullRequestDeployments { .. }
        | ClientFrame::PullRequestTimeline { .. }
        | ClientFrame::PullRequestViewedFiles { .. }
        | ClientFrame::PullRequestDiff { .. }
        | ClientFrame::PullRequestDiffFileContents { .. }
        | ClientFrame::PullRequestLinkedThreads { .. }
        | ClientFrame::ThreadPullRequest { .. }
        | ClientFrame::SubscribePullRequest { .. }
        | ClientFrame::SubscribeVcsStatus { .. }
        | ClientFrame::SubscribeVcsBranch { .. }
        | ClientFrame::SubscribePullRequestRefreshes { .. }
        | ClientFrame::SearchThreads { .. }
        | ClientFrame::ListWorktrees { .. }
        | ClientFrame::GetThreadWorkspaceStatus { .. }
        | ClientFrame::ListScheduledTasks { .. }
        | ClientFrame::ListBotProposals { .. }
        | ClientFrame::ListBotWork { .. }
        | ClientFrame::ListQueued { .. }
        | ClientFrame::PushSealKey { .. }
        | ClientFrame::SurfaceIconUrl { .. } => PhoneFramePolicy::Scope("orchestration:read"),

        ClientFrame::UpdateProject { .. } => projects_and_vcs::update_project_policy(frame),

        // orchestration:operate (includes remote-thread writes routed to bound peers)
        ClientFrame::SendInput { .. }
        | ClientFrame::StartThread { .. }
        | ClientFrame::StopThread { .. }
        | ClientFrame::OrchestrationChange { .. }
        | ClientFrame::ExternalJobMarkRead { .. }
        | ClientFrame::ExternalJobStopRunning { .. }
        | ClientFrame::ExternalJobArchive { .. }
        | ClientFrame::WorkStallWait { .. }
        | ClientFrame::WorkStallStop { .. }
        | ClientFrame::StopHeldTurn { .. }
        | ClientFrame::PersistenceControl { .. }
        | ClientFrame::GoalControl { .. }
        | ClientFrame::ResolveRequest { .. }
        // Lane W2-B12: the connection also requires owner trust for it (PhoneSession::may_answer_chat_approval).
        | ClientFrame::SendChatApproval { .. }
        | ClientFrame::StopAgents { .. }
        | ClientFrame::ResumeQueue { .. }
        | ClientFrame::HoldQueue { .. }
        | ClientFrame::CreateSideChat { .. }
        | ClientFrame::PreCompactFork { .. }
        | ClientFrame::RetryThread { .. }
        | ClientFrame::ClearSession { machine: None, .. }
        | ClientFrame::ForkThread { .. }
        | ClientFrame::MergeBack { .. }
        | ClientFrame::ArchiveThread { .. }
        | ClientFrame::RenameThread { .. }
        | ClientFrame::RegenerateThreadTitle { .. }
        | ClientFrame::ChangeThread { .. }
        | ClientFrame::HandoffWorktree { .. }
        | ClientFrame::HandoffTakeOver { .. }
        | ClientFrame::SettleThread { .. }
        | ClientFrame::UnsettleThread { .. }
        | ClientFrame::SnoozeThread { .. }
        | ClientFrame::UnsnoozeThread { .. }
        | ClientFrame::SetAutoSettle { .. }
        | ClientFrame::SetThreadParent { .. }
        | ClientFrame::SetThreadProject { .. }
        | ClientFrame::PinThread { .. }
        | ClientFrame::UnpinThread { .. }
        | ClientFrame::ReorderPinnedThread { .. }
        | ClientFrame::DeleteThread { .. }
        // Allowed on owner-paired devices per GOAT 1 RpcAuthorization.ts @ 916b5ccc1b2:
        // - ListDeleteReceipts: AuthOrchestrationReadScope (`orchestration:read`, RpcAuthorization.ts:95)
        // - RestoreDeletedThread, PurgeDeleteReceipt: AuthOrchestrationOperateScope (`orchestration:operate`, RpcAuthorization.ts:69)
        // Both are in AuthStandardClientScopes (packages/contracts/src/auth.ts:182-201); narrowing is by pairing trust level.
        | ClientFrame::ListDeleteReceipts { .. }
        | ClientFrame::RestoreDeletedThread { .. }
        | ClientFrame::PurgeDeleteReceipt { .. }
        | ClientFrame::EditQueued { .. }
        | ClientFrame::CancelQueued { .. }
        | ClientFrame::ReorderQueued { .. }
        | ClientFrame::PromoteToSteer { .. }
        | ClientFrame::MarkRead { .. }
        | ClientFrame::MarkGroupRead { .. }
        | ClientFrame::MarkReadMany { .. }
        | ClientFrame::CreateBot { .. }
        | ClientFrame::ResolveBotProposal { .. }
        | ClientFrame::UpdateBot { .. }
        | ClientFrame::ArchiveBot { .. }
        | ClientFrame::RestoreBot { .. }
        | ClientFrame::BotChatTab { .. }
        | ClientFrame::CreateAssetUrl { .. }
        | ClientFrame::CreateAttachmentUploadUrl { .. }
        | ClientFrame::DeleteAttachmentUpload { .. }
        | ClientFrame::AnswerSecretRequest { .. }
        | ClientFrame::OpenSecretIntake { .. }
        | ClientFrame::AnswerSecretEnvelope { .. }
        | ClientFrame::RemoteVault { .. }
        | ClientFrame::DeleteProject { .. }
        | ClientFrame::RemoveWorktree { .. }
        | ClientFrame::RestoreThreadWorkspace { .. }
        | ClientFrame::McpAppRequest { .. }
        | ClientFrame::WatchThreadPullRequest { .. }
        | ClientFrame::RunScheduledTask { .. }
        | ClientFrame::PauseThreadAutomations { .. }
        // Allowed: emergency computer-use stop from a paired phone (resume stays desktop-only)
        | ClientFrame::StopComputerUse { .. }
        // Paired-person live-view takeover, input and browser navigation (MobileLiveView admits
        // them by default; GOAT2_MOBILE_LIVE_VIEW and remoteLiveAccess narrow it)
        | ClientFrame::LiveViewTakeControl { .. }
        | ClientFrame::LiveViewReleaseControl { .. }
        | ClientFrame::LiveViewInput { .. }
        | ClientFrame::LiveViewNavigate { .. }
        // Closing a browser tab from the phone's live view (dispatch admits live control first)
        | ClientFrame::LiveViewCloseTab { .. } => PhoneFramePolicy::Scope("orchestration:operate"),
        // The person at this machine pauses or cuts remote viewers here; a phone is a remote viewer.
        ClientFrame::LiveViewRemoteGuard { .. } => PhoneFramePolicy::LocalUiOnly,
        // A move stops and archives the thread and starts one on another machine under this
        // machine's trust there: from the desktop only.
        ClientFrame::OffloadThread { .. } => PhoneFramePolicy::LocalUiOnly,
        // Deletes many threads after a list the phone apps do not show yet.
        ClientFrame::DeleteFinishedThreads { .. } => PhoneFramePolicy::LocalUiOnly,

        // Routine create, edit, delete and signing-secret rotation (W2-B09): owner scopes, with gate
        // scripts, team-routine prompts, thread bindings and webhook schedules local-UI only.
        ClientFrame::UpdateScheduledTask { .. }
        | ClientFrame::CreateScheduledTask { .. }
        | ClientFrame::DeleteScheduledTask { .. }
        | ClientFrame::RotateScheduledTaskWebhookToken { .. } => {
            routines::routine_write_policy(frame)
        }

        // diagnostics:read
        ClientFrame::SubscribeUsage { .. } | ClientFrame::QueryUsage { .. } => {
            PhoneFramePolicy::Scope("diagnostics:read")
        }

        // filesystem:read / filesystem:write
        ClientFrame::WorkspaceListEntries { .. }
        | ClientFrame::WorkspaceReadFile { .. }
        | ClientFrame::WorkspaceAssetUrl { .. }
        | ClientFrame::WorkspaceGitStatus { .. }
        | ClientFrame::WorkspaceSearchEntries { .. }
        | ClientFrame::WorkspaceSearchContents { .. }
        | ClientFrame::SubscribeWorkspace { .. } => PhoneFramePolicy::Scope("filesystem:read"),
        ClientFrame::WorkspaceWriteFile { .. } | ClientFrame::WorkspaceCreateDirectory { .. } => {
            PhoneFramePolicy::Scope("filesystem:write")
        }

        // terminal:read / terminal:operate
        ClientFrame::TerminalList { .. } | ClientFrame::SubscribeTerminal { .. } => {
            PhoneFramePolicy::Scope("terminal:read")
        }
        ClientFrame::TerminalOpen { .. }
        | ClientFrame::TerminalOpenTui { .. }
        | ClientFrame::TerminalClose { .. }
        | ClientFrame::TerminalClear { .. }
        | ClientFrame::TerminalRestart { .. }
        | ClientFrame::TerminalInput { .. }
        | ClientFrame::TerminalResize { .. } => PhoneFramePolicy::Scope("terminal:operate"),

        // source-control:write
        ClientFrame::GitPreparePullRequestThread {
            mode: goat2_contracts::GitPreparePullRequestThreadMode::Worktree,
            thread_id: Some(_),
            ..
        } => PhoneFramePolicy::Scopes(&["source-control:write", "orchestration:operate"]),
        ClientFrame::GitPreparePullRequestThread { .. }
        | ClientFrame::GitRunAction { .. }
        | ClientFrame::GitPull { .. }
        | ClientFrame::GitInit { .. }
        | ClientFrame::GitApplyPatch { .. }
        | ClientFrame::PublishRepository { .. }
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::ChangeThreadWorkspace { .. }
        | ClientFrame::IssueWrite { .. }
        | ClientFrame::PullRequestRunAction { .. }
        | ClientFrame::PullRequestUpdate { .. }
        | ClientFrame::PullRequestComment { .. }
        | ClientFrame::PullRequestUpdateComment { .. }
        | ClientFrame::PullRequestSubmitReview { .. }
        | ClientFrame::PullRequestReplyThread { .. }
        | ClientFrame::PullRequestSetThreadResolution { .. }
        | ClientFrame::PullRequestSetReaction { .. }
        | ClientFrame::PullRequestSetFileViewed { .. }
        | ClientFrame::PullRequestRequestReviewers { .. }
        | ClientFrame::PullRequestSetMilestone { .. }
        | ClientFrame::PullRequestSetAssignees { .. }
        | ClientFrame::PullRequestSetLabels { .. } => PhoneFramePolicy::Scope("source-control:write"),

        // memory:read / memory:write
        ClientFrame::SubscribeMemory { .. }
        | ClientFrame::MemoryListFiles { .. }
        | ClientFrame::MemoryExternalSources { .. }
        | ClientFrame::MemoryReadFile { .. }
        | ClientFrame::MemorySearch { .. }
        | ClientFrame::MemoryListHistoryRuns { .. }
        | ClientFrame::MemoryEffectivePrompt { .. }
        | ClientFrame::ListBotNotes { .. } => PhoneFramePolicy::Scope("memory:read"),
        ClientFrame::MemoryWriteFile { .. }
        | ClientFrame::MemoryForget { .. }
        | ClientFrame::MemoryRemoveFile { .. }
        | ClientFrame::ResetBotMemory { machine: None, .. }
        | ClientFrame::WriteBotNotes { .. } => PhoneFramePolicy::Scope("memory:write"),

        // settings:write (matches GOAT 1 GLOBAL_SKILLS_WS_METHODS.globalRescan -> settings:write
        // and owner-paired dev import / dismiss; apps/server/src/auth/RpcAuthorization.ts:157)
        // Another machine's own skills inventory (no thread) is desktop-only: a phone reaches every
        // machine itself (1-hop) and never pivots through a host to another.
        ClientFrame::RescanGlobalSkills {
            machine: Some(_),
            thread_id: None,
            ..
        } => PhoneFramePolicy::LocalUiOnly,
        // The GOAT 1 import reads a GOAT 1 data folder on this computer (#5518): desktop only.
        ClientFrame::ImportGoat1Threads { .. } => PhoneFramePolicy::LocalUiOnly,
        // Import from Codex reads the person's Codex folder: desktop only too (#7315).
        ClientFrame::ListCodexThreads { .. } | ClientFrame::ImportCodexThreads { .. } => {
            PhoneFramePolicy::LocalUiOnly
        }
        ClientFrame::RescanGlobalSkills { .. }
        | ClientFrame::ImportFromDev { .. }
        | ClientFrame::DismissDevImportOffer { .. }
        // The Pool's primary computer is an owner setting of the Pool (W2-Pool Step 3).
        | ClientFrame::PoolPrimarySet { .. } => PhoneFramePolicy::Scope("settings:write"),

        ClientFrame::BrowseDirectory { .. }
        | ClientFrame::CreateProject { .. }
        | ClientFrame::CreateDirectory { .. }
        | ClientFrame::OpenProjectFolder { .. } => {
            projects_and_vcs::directory_and_create_project_policy(frame)
        }

        // Conditionally allowed on paired phones: local reads stay allowed (`orchestration:read`),
        // while remote-machine reads (`machine: Some(_)`) stay desktop-only (`LocalUiOnly`) so a
        // phone connects 1-hop directly and never pivots settings/providers via a hub (enforced by
        // `remote_settings.rs`).
        ClientFrame::SubscribeProviders { machine, .. }
        | ClientFrame::RefreshProviders { machine, .. }
        | ClientFrame::SubscribeSettings { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("orchestration:read")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        ClientFrame::CodexHooks {
            machine, request, ..
        } => settings::codex_hooks_policy(machine.is_some(), request),

        ClientFrame::ProactiveAction { action, .. } => settings::proactive_action_policy(action),
        ClientFrame::UpdateSettings { .. } => settings::update_settings_policy(frame),

        // The check with six digits is about the phone's own connection. A browser that is signed in to the account has
        // owner trust as well, so PhoneSession::frame_allowed refuses it for both frames.
        ClientFrame::MachineCheck { .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate"])
        }
        ClientFrame::UpdateSecretMetadata { .. }
        | ClientFrame::RevealSecretField { .. }
        | ClientFrame::VaultTotpCode { .. }
        | ClientFrame::HoldComposerSecret { .. }
        | ClientFrame::ListVaultAudit { .. }
        | ClientFrame::LockVault { .. }
        | ClientFrame::UnlockVault { .. }
        | ClientFrame::CreateVaultItem { .. }
        | ClientFrame::ChangeVaultPassword { .. }
        | ClientFrame::SaveVaultLogin { .. }
        | ClientFrame::CheckVaultLogin { .. }
        | ClientFrame::ScrubThreadSecret { .. } => vault_policy(frame),
        // Names of 1Password accounts, never a value.
        ClientFrame::SecretProviders { .. } => PhoneFramePolicy::OwnerScopes(&["settings:write"]),

        // Servers of projects: the person does from the own phone what the window can do. Output and commands can name
        // anything, so a temporary web session gets none of them. Keeping one running is a setting as well.
        ClientFrame::ProjectServerList { .. } | ClientFrame::ProjectServerLogs { .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:read"])
        }
        ClientFrame::ProjectServerAction { .. } | ClientFrame::ProjectServerStopAll { .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate"])
        }
        ClientFrame::ProjectServerSetKeepRunning { .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate", "settings:write"])
        }

        // LocalUiOnly: explicit product & security boundaries preserved from existing policy.
        // - Desktop screen relay
        ClientFrame::DesktopScreenAttach { .. }
        | ClientFrame::SetMachineEnabled { .. }
        | ClientFrame::RetryMachine { .. }
        | ClientFrame::ScreenTabReply { .. }
        | ClientFrame::PermissionGuideReply { .. }
        | ClientFrame::ScreenTabEvent { .. }
        | ClientFrame::ScreenTabFavicon { .. }
        // - Phone pairing & management (local UI only; invites hold QR secrets)
        | ClientFrame::SubscribePhones { .. }
        | ClientFrame::CreatePhoneInvite { .. }
        | ClientFrame::AnswerPhonePairing { .. }
        | ClientFrame::CancelPhoneInvite { .. }
        | ClientFrame::RemovePhones { .. }
        // - Host-local native app icon URL minting (desktop-only)
        | ClientFrame::NativeAppIconUrl { .. }
        // - This machine's keyboard shortcuts (desktop Settings > Shortcuts; phones have none, PRD part9)
        | ClientFrame::ClientSettingsGet { .. }
        | ClientFrame::ClientSettingsUpdate { .. }
        | ClientFrame::KeybindingsGet { .. }
        | ClientFrame::MeasureStorage { .. }
        | ClientFrame::CompactStorage { .. }
        | ClientFrame::KeybindingsSave { .. }
        | ClientFrame::UpsertMcpServer { .. }
        | ClientFrame::PatchMcpServer { .. }
        | ClientFrame::RemoveMcpServer { .. }
        | ClientFrame::RemoveGlobalSkill { .. }
        | ClientFrame::ListSecrets { .. }
        | ClientFrame::CreateSecret { .. }
        | ClientFrame::RotateSecret { .. }
        | ClientFrame::RevokeSecret { .. }
        // - Provider install, auth, and instance management
        | ClientFrame::ProviderInstallStart { .. }
        | ClientFrame::ProviderInstallCancel { .. }
        | ClientFrame::ProviderAuthStart { .. }
        | ClientFrame::ProviderAuthRespond { .. }
        | ClientFrame::ProviderAuthCancel { .. }
        | ClientFrame::ProviderAuthLogout { .. }
        | ClientFrame::ProviderAuthComplete { .. }
        | ClientFrame::UpdateProvider { .. }
        | ClientFrame::ProviderInstallRemove { .. }
        | ClientFrame::UninstallAcpRegistryManagedBinary { .. }
        | ClientFrame::AcceptAcpRegistryUrlAuth { .. }
        | ClientFrame::SearchAcpRegistry { .. }
        | ClientFrame::PrepareAcpRegistryAgent { .. }
        | ClientFrame::ListAcpRegistrySessions { .. }
        | ClientFrame::SetProviderInstance { .. }
        | ClientFrame::PatchProviderAccounts { .. }
        | ClientFrame::ProviderConsumeResetCredit { .. }
        | ClientFrame::DeleteProviderInstance { .. }
        // - Storage cleanup, machine trust/admin, CUA app revocation & resume (StopComputerUse is allowed above)
        | ClientFrame::RunStorageCleanup { .. }
        | ClientFrame::RespondWorktreeCleanupPreview { .. }
        | ClientFrame::CleanWorktreeBuildArtifacts { .. }
        | ClientFrame::SubscribeStorageCleanup { .. }
        | ClientFrame::ForgetMachine { .. }
        | ClientFrame::TrustMachine { .. }
        | ClientFrame::RevokeComputerUseApp { .. }
        // Installing the computer use driver is a Settings step at a desktop, here or for another machine.
        | ClientFrame::ComputerUseInstallDriver { .. }
        | ClientFrame::ResumeComputerUse { .. }
        // - Host-local memory subsystem maintenance
        | ClientFrame::MemorySyncNow { .. }
        | ClientFrame::MemoryCompact { .. }
        | ClientFrame::MemoryRebuildIndex { .. }
        // Registering, refreshing and removing external read-only folders (Memory v3) is a
        // person's action at a desktop; the phone may list them (read arm above).
        | ClientFrame::MemoryExternalSourceAdd { .. }
        | ClientFrame::MemoryExternalSourceRefresh { .. }
        | ClientFrame::MemoryExternalSourceRemove { .. }
        | ClientFrame::MemoryDreamNow { .. }
        | ClientFrame::MemoryCancelDream { .. }
        | ClientFrame::MemoryDreamPending { .. }
        | ClientFrame::MemoryDreamResolve { .. }
        | ClientFrame::MemoryTurnReceipt { .. }
        | ClientFrame::MemoryApprovePendingL1 { .. }
        | ClientFrame::MemoryRejectPendingL1 { .. }
        | ClientFrame::MemoryRevertRun { .. }
        | ClientFrame::MemorySemanticAction { .. }
        // - Git branch delete & checkpoint file revert
        | ClientFrame::GitDeleteBranch { .. }
        | ClientFrame::RevertCheckpoint { .. }
        | ClientFrame::CheckpointRedo { .. }
        // - Verdict 49: bot waits and the team routine catalog stay desktop-only (routine create and
        //   delete moved to owner phones with ROUTINE_WRITE_SCOPES, W2-B09)
        // - Webhook routine request history (payloads), test, replay and URL token rotation (W1-A);
        //   an owner phone rotates only a signed routine's signing secret
        //   (rotate_scheduled_task_webhook_token, W2-B09)
        | ClientFrame::ListWebhookDeliveries { .. }
        | ClientFrame::TestWebhookTask { .. }
        | ClientFrame::TestGateScript { .. }
        | ClientFrame::ReplayWebhookDelivery { .. }
        | ClientFrame::RotateWebhookToken { .. }
        // - App event routine catalog (connections), test events and attempt history
        | ClientFrame::ListAppEventCatalog { .. }
        | ClientFrame::TestAppEventTask { .. }
        | ClientFrame::ListAppEventAttempts { .. }
        | ClientFrame::ListBotWaits { .. }
        | ClientFrame::CancelBotWait { .. }
        | ClientFrame::ListTeamRoutines { .. }
        // - Permanent bot deletion stays local-UI-only (reversible archive_bot / restore_bot allowed)
        | ClientFrame::DeleteBot { .. }
        // - SSH host bootstrap, fleet updates, project clones, OpenCodex sync, manual PR links
        | ClientFrame::SshHostPrepare { .. }
        // Add a machine over SSH reads ~/.ssh, pins host keys and mints a Pen invite: this computer only.
        | ClientFrame::SshHostsList { .. }
        | ClientFrame::SshConnect { .. }
        | ClientFrame::SshForget { .. }
        // The owner name and this machine's name are set at this computer (first run, Settings).
        | ClientFrame::IdentityRead { .. }
        | ClientFrame::IdentitySet { .. }
        // Which tailnet devices could join is asked at this computer (Add a machine, first run).
        | ClientFrame::TailnetPeersList { .. }
        // Joining a fleet with a code, and letting a machine in, happen at the two computers (J2-J4).
        | ClientFrame::CodeJoinStart { .. }
        | ClientFrame::CodeJoinFinish { .. }
        | ClientFrame::CodeJoinAnswer { .. }
        // Approving or denying a machine joining this account's locked mesh stays on a local desktop UI.
        | ClientFrame::AccountJoinAnswer { .. }
        // Minting or redeeming a desktop-to-desktop Pen 2 invite token happens at this computer only.
        | ClientFrame::MachineInviteCreate { .. }
        | ClientFrame::MachineJoinInvite { .. }
        // Connections on this network open for an Add a machine dialog at this computer (pen-lan-off rule 4 B).
        | ClientFrame::LanLease { .. }
        | ClientFrame::FleetUpdateApply { .. }
        | ClientFrame::SubscribeProjectClones { .. }
        | ClientFrame::CloneProject { .. }
        | ClientFrame::CancelProjectClone { .. }
        | ClientFrame::OpencodexSync { .. }
        | ClientFrame::LinkThreadPullRequest { .. }
        | ClientFrame::UnlinkThreadPullRequest { .. }
        // GitHub App sign-in writes this host's forge credentials (forge lane L2).
        | ClientFrame::ForgeGithubApp { .. }
        | ClientFrame::LocateThread { .. }
        // Approving a setup script or Git hook runs repository code on this computer: the person
        // reviews the file here, so a paired phone never approves (R1-L1b).
        | ClientFrame::ApproveWorktreeScript { .. } => PhoneFramePolicy::LocalUiOnly,

        ClientFrame::SlackChannel { request, .. } => slack_channel_policy(request),
        ClientFrame::BotChannel { request, .. } => bot_channel_policy(request),
        ClientFrame::BotApi { request, .. } => bot_api_policy(request),
    }
}

#[cfg(test)]
#[path = "phone_policy_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "phone_policy_hub_tests.rs"]
mod hub_tests;
