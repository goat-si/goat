//! Paired-phone frame authorization policy.

use super::*;

/// Scope/policy requirement for one [ClientFrame] on a Pen phone/device WebSocket connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneFramePolicy {
    /// Connection-level protocol control (`pong`, `unsubscribe`) allowed for any live pairing.
    SessionControl,
    /// Requires this GOAT 1 scope (`AuthEnvironmentScope`) in the pairing record's scopes.
    Scope(&'static str),
    /// Requires every listed scope.
    Scopes(&'static [&'static str]),
    /// Requires an owner-lineage pairing (`PhoneTrustLevel::Owner`: a phone on this host's phone
    /// list or verified against the mesh's bound account) holding every listed scope. A temporary
    /// web session never passes, whatever scopes it holds.
    OwnerScopes(&'static [&'static str]),
    /// Strictly local-UI-only by explicit product or security decision (never allowed over Pen).
    LocalUiOnly,
}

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

#[path = "phone_policy_bot_channel.rs"]
mod bot_channel;
pub use bot_channel::bot_channel_policy;

/// Whether a phone needs owner trust for this frame, on top of its scopes: a chat approval, and the click that approves
/// a change to GOAT itself.
pub(in crate::ws) fn needs_owner_trust(frame: &ClientFrame) -> bool {
    match frame {
        ClientFrame::SendChatApproval { .. } => true,
        ClientFrame::ResolveRequest { request_id, .. } => {
            goat2_contracts::is_control_approval(request_id)
        }
        _ => false,
    }
}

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
        // This machine's appearance (devlog 2026-12-11 prompt themes, D8): a phone follows the theme
        // with the scope it reads threads with, and answers an agent theme review (Keep / Undo /
        // Restore / Reset) with settings:write. The palette, theme list and mode stay with the
        // desktop's Settings > Appearance: any other update_appearance field is local-UI only.
        ClientFrame::ReadAppearance { .. } => PhoneFramePolicy::Scope("orchestration:read"),
        ClientFrame::UpdateAppearance {
            theme_mode: None,
            theme_id: None,
            custom_themes: None,
            theme_action: Some(_),
            layout: None,
            ..
        } => PhoneFramePolicy::Scope("settings:write"),
        ClientFrame::UpdateAppearance { .. } => PhoneFramePolicy::LocalUiOnly,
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

        // A rewind that restores files (here or on another machine) also needs `filesystem:write`, and the
        // owning machine applies only the plan hash it previewed. Another machine's thread needs an owner phone.
        ClientFrame::RewindBranch {
            restore_checkpoint_turn: Some(_),
            ..
        } => PhoneFramePolicy::OwnerScopes(&["orchestration:operate", "filesystem:write"]),
        ClientFrame::RewindBranch { machine: Some(_), .. }
        | ClientFrame::SwitchBranch {
            machine: Some(_), ..
        } => PhoneFramePolicy::OwnerScopes(&["orchestration:operate"]),
        // The dry run reads changed paths and their diff and writes nothing: the plan a file-bearing rewind
        // names. Applying a restore alone and undoing one stay desktop-only.
        ClientFrame::CheckpointRestore { dry_run: true, .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate", "filesystem:read"])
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

        // A project script edit sets commands this machine runs: `settings:write` beside operate, as
        // GOAT 1 gates script settings (`requiredScopesForServerSettingsPatch`, contracts auth.ts).
        // Task folder members (their own scripts) and project secrets (what scripts get read into their
        // environment, P15-PR5) are the same kind of edit. Edits that leave all three alone stay in the
        // operate group below.
        ClientFrame::UpdateProject {
            scripts: Some(_), ..
        }
        | ClientFrame::UpdateProject {
            member_roots: Some(_),
            ..
        }
        | ClientFrame::UpdateProject {
            secrets: Some(_), ..
        } => PhoneFramePolicy::Scopes(PROJECT_SCRIPT_EDIT_SCOPES),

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
        | ClientFrame::RewindBranch {
            machine: None,
            restore_checkpoint_turn: None,
            ..
        }
        | ClientFrame::SwitchBranch { machine: None, .. }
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
        | ClientFrame::UpdateProject { .. }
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
        ClientFrame::GitPreparePullRequestThread { mode: goat2_contracts::GitPreparePullRequestThreadMode::Worktree, thread_id: Some(_), .. } => PhoneFramePolicy::Scopes(&["source-control:write", "orchestration:operate"]),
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

        // Add project (lane RP): on the phone's own host as before; on another machine of the fleet
        // (`machine: Some(_)`) desktop-only, as a phone reaches every machine itself (1-hop) and never
        // pivots through a host to another.
        ClientFrame::BrowseDirectory { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("filesystem:read")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        ClientFrame::CreateProject {
            machine, scripts, ..
        } => {
            if machine.is_some() {
                PhoneFramePolicy::LocalUiOnly
            } else if scripts.is_some() {
                // Any scripts value, `[]` included, is a script save (it can revoke setup-script
                // approvals for the root), as GOAT 1 `requiredScopesForProjectMutation` gates it.
                PhoneFramePolicy::Scopes(PROJECT_SCRIPT_EDIT_SCOPES)
            } else {
                PhoneFramePolicy::Scope("orchestration:operate")
            }
        }
        // New folder in a browsed folder: a write on the phone's own host, desktop-only elsewhere.
        ClientFrame::CreateDirectory { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("filesystem:write")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        ClientFrame::OpenProjectFolder { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("orchestration:operate")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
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
        // Codex hooks: remote-machine requests, arbitrary folder probes (`cwd`), and all
        // trust/enablement writes stay LocalUiOnly; local global/thread list stays orchestration:read.
        ClientFrame::CodexHooks {
            machine, request, ..
        } => {
            if machine.is_some() {
                PhoneFramePolicy::LocalUiOnly
            } else {
                match request {
                    goat2_contracts::CodexHooksRequest::List { cwd: Some(_), .. }
                    | goat2_contracts::CodexHooksRequest::Update { .. } => {
                        PhoneFramePolicy::LocalUiOnly
                    }
                    goat2_contracts::CodexHooksRequest::List { cwd: None, .. } => {
                        PhoneFramePolicy::Scope("orchestration:read")
                    }
                }
            }
        }

        // Host-local settings: paired phones may ONLY update the phone-safe fields listed in the
        // UpdateSettings arm below for this host (`machine: None`) under `settings:write`. Every field
        // is destructured exhaustively (no `..`) so any future setting fails to compile until classified.
        ClientFrame::ProactiveAction { action, .. } => match action.as_ref() {
            goat2_contracts::ProactiveAction::GetStatus
            | goat2_contracts::ProactiveAction::ListBriefings { .. }
            | goat2_contracts::ProactiveAction::ListAudit { .. } => {
                PhoneFramePolicy::Scope("orchestration:read")
            }
            goat2_contracts::ProactiveAction::RunNow { .. }
            | goat2_contracts::ProactiveAction::DismissBriefing { .. }
            | goat2_contracts::ProactiveAction::MarkBriefingRead { .. }
            | goat2_contracts::ProactiveAction::SnoozeItem { .. }
            | goat2_contracts::ProactiveAction::MuteSource { .. }
            | goat2_contracts::ProactiveAction::DiscardDraft { .. } => {
                PhoneFramePolicy::Scope("orchestration:operate")
            }
            goat2_contracts::ProactiveAction::PrepareDraftSend { .. }
            | goat2_contracts::ProactiveAction::SendDraft { .. }
            // Like the settings they are part of.
            | goat2_contracts::ProactiveAction::AddWatch { .. }
            | goat2_contracts::ProactiveAction::SetWatchMuted { .. }
            | goat2_contracts::ProactiveAction::RemoveWatch { .. }
            | goat2_contracts::ProactiveAction::UpdateDiscordToken { .. } => {
                PhoneFramePolicy::Scope("settings:write")
            }
        },
        ClientFrame::UpdateSettings {
            req_id: _,
            client_request_id: _,
            goat_bot_alerts,
            notifications,
            proactive_bot,
            allowed_model_providers,
            driver_default_accounts,
            provider_account_order,
            paused_accounts,
            automatic_account_switching,
            exclude_api_keys_from_auto_switch,
            codex_allow_extra_credits,
            running_session_switch_policy,
            claude_oauth_usage_checks,
            storage_cleanup,
            worktree_cleanup,
            snooze_presets,
            snooze_limited_threads,
            auto_resume_limited_threads,
            keep_awake_while_agents_work,
            keep_awake_display,
            artifact_storage_limit_gib,
            project_server_idle_minutes,
            project_server_max_per_project,
            project_server_max_global,
            project_server_memory_cap_mib,
            hub_standby_replication,
            hub_standby_machines,
            lan_connections,
            public_webhook_base_url,
            direct_mode,
            automatic_runtime_updates,
            automatic_server_updates,
            automatic_update_window,
            computer_use_enabled,
            enable_computer_screen_capture,
            cua_strict_input_guards,
            final_confirm,
            vault_fence_enabled,
            enforce_workspace_transfer_in_full_access,
            default_execution_machine,
            prompt_suggestions,
            enable_agent_browser_access,
            blocked_browser_hosts,
            browser_capture_redaction,
            show_agent_cursor,
            cursor_name_label,
            cursor_window_border,
            memory_enabled,
            memory_sync_enabled,
            memory_episodic_retention,
            memory_dream_enabled,
            memory_dream_require_l1_approval,
            memory_dream_model,
            memory_dream_authorized_providers,
            memory_semantic_enabled,
            automatic_git_fetch_interval,
            sidebar_auto_settle_on_merge,
            sidebar_auto_settle_keep_pull_requests,
            new_worktrees_start_from_origin,
            text_generation_model_selection,
            source_control_writing_style,
            github_account_choices,
            github_account_choice_patch,
            source_control_custom_instructions,
            follow_change_request_templates,
            thread_title_instructions,
            disabled_global_skills,
            agent_tool_listing,
            enable_agent_theme_writes,
            mcp_lazy_start_servers,
            mcp_eager_servers,
            disabled_built_in_skills,
            provider_order,
            set_model_favorites,
            remote_live_access,
            pull_request_watch_policy,
            machine,
        } => {
            // A phone may change, on this machine only, what reaches it (notifications), its own
            // composer's prompt suggestions, whether agents run behind the Vault fence (SV-6B), the
            // default execution machine and the person's memory and Dreaming choices (#5921:
            // memory on/off, retention, L1 approval, automatic Dreaming and which providers may
            // receive memory for Dreaming, so consent can be revoked from the phone) and the models
            // the person starred in the model picker (#6330). The Dreaming model, sync and semantic
            // index, and every other host setting stay on a local UI.
            let has_phone_patch = goat_bot_alerts.is_some()
                || notifications.is_some()
                || proactive_bot.is_some()
                || default_execution_machine.is_some()
                || prompt_suggestions.is_some()
                || vault_fence_enabled.is_some()
                || set_model_favorites.is_some()
                || memory_enabled.is_some()
                || memory_episodic_retention.is_some()
                || memory_dream_enabled.is_some()
                || memory_dream_require_l1_approval.is_some()
                || memory_dream_authorized_providers.is_some();
            let only_phone_fields = machine.is_none()
                && storage_cleanup.is_none()
                && worktree_cleanup.is_none()
                && snooze_presets.is_none()
                && snooze_limited_threads.is_none()
                && auto_resume_limited_threads.is_none()
                && keep_awake_while_agents_work.is_none()
                && keep_awake_display.is_none()
                && artifact_storage_limit_gib.is_none()
                && project_server_idle_minutes.is_none()
                && project_server_max_per_project.is_none()
                && project_server_max_global.is_none()
                && project_server_memory_cap_mib.is_none()
                && hub_standby_replication.is_none()
                && hub_standby_machines.is_none()
                && lan_connections.is_none()
                && public_webhook_base_url.is_none()
                && direct_mode.is_none()
                && automatic_runtime_updates.is_none()
                && automatic_server_updates.is_none()
                && automatic_update_window.is_none()
                && computer_use_enabled.is_none()
                && enable_computer_screen_capture.is_none()
                && cua_strict_input_guards.is_none()
                && enforce_workspace_transfer_in_full_access.is_none()
                && final_confirm.is_none()
                && enable_agent_browser_access.is_none()
                && blocked_browser_hosts.is_none()
                && browser_capture_redaction.is_none()
                && show_agent_cursor.is_none()
                && cursor_name_label.is_none()
                && cursor_window_border.is_none()
                && memory_sync_enabled.is_none()
                && memory_dream_model.is_none()
                && memory_semantic_enabled.is_none()
                && automatic_git_fetch_interval.is_none()
                && sidebar_auto_settle_on_merge.is_none()
                && sidebar_auto_settle_keep_pull_requests.is_none()
                && new_worktrees_start_from_origin.is_none()
                && text_generation_model_selection.is_none()
                && source_control_writing_style.is_none()
                && github_account_choices.is_none()
                && github_account_choice_patch.is_none()
                && source_control_custom_instructions.is_none()
                && follow_change_request_templates.is_none()
                && thread_title_instructions.is_none()
                && disabled_global_skills.is_none()
                && agent_tool_listing.is_none()
                && enable_agent_theme_writes.is_none()
                && mcp_lazy_start_servers.is_none()
                && mcp_eager_servers.is_none()
                && disabled_built_in_skills.is_none()
                && provider_order.is_none()
                && remote_live_access.is_none()
                && pull_request_watch_policy.is_none()
                && allowed_model_providers.is_none()
                && driver_default_accounts.is_none()
                && provider_account_order.is_none()
                && paused_accounts.is_none()
                && automatic_account_switching.is_none()
                && exclude_api_keys_from_auto_switch.is_none()
                && codex_allow_extra_credits.is_none()
                && running_session_switch_policy.is_none()
                && claude_oauth_usage_checks.is_none();
            if has_phone_patch && only_phone_fields {
                PhoneFramePolicy::Scope("settings:write")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }

        // The check with six digits is about the phone's own connection. A browser that is signed in to the account has
        // owner trust as well, so PhoneSession::frame_allowed refuses it for both frames.
        ClientFrame::MachineCheck { .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate"])
        }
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
        | ClientFrame::CheckpointRestore { dry_run: false, .. }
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

/// Checks whether `frame` is authorized for an owner-paired Pen session holding `scopes`.
pub fn phone_frame_allowed_for_scopes<S: AsRef<str>>(frame: &ClientFrame, scopes: &[S]) -> bool {
    phone_frame_allowed_for_grant(frame, goat2_contracts::PhoneTrustLevel::Owner, scopes)
}

/// Checks whether `frame` is authorized for a paired Pen session with this live trust level and
/// `scopes` (the pairing's current grant).
pub fn phone_frame_allowed_for_grant<S: AsRef<str>>(
    frame: &ClientFrame,
    trust: goat2_contracts::PhoneTrustLevel,
    scopes: &[S],
) -> bool {
    let holds_all = |required: &[&str]| {
        required
            .iter()
            .all(|scope| scopes.iter().any(|s| s.as_ref() == *scope))
    };
    match phone_frame_policy(frame) {
        PhoneFramePolicy::SessionControl => true,
        PhoneFramePolicy::Scope(required) => scopes.iter().any(|s| s.as_ref() == required),
        PhoneFramePolicy::Scopes(required) => holds_all(required),
        PhoneFramePolicy::OwnerScopes(required) => {
            trust == goat2_contracts::PhoneTrustLevel::Owner && holds_all(required)
        }
        PhoneFramePolicy::LocalUiOnly => false,
    }
}

/// Checks whether `frame` is authorized for a standard owner-paired Pen session
/// (`AUTH_STANDARD_CLIENT_SCOPES`).
pub fn phone_frame_allowed(frame: &ClientFrame) -> bool {
    phone_frame_allowed_for_scopes(frame, goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES)
}

#[cfg(test)]
#[path = "phone_policy_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "phone_policy_hub_tests.rs"]
mod hub_tests;
