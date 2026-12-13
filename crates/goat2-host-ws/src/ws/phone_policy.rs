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
    /// Strictly local-UI-only by explicit product or security decision (never allowed over Pen).
    LocalUiOnly,
}

/// Exhaustive frame -> required scope / policy mapping for every [ClientFrame] variant.
///
/// Intentionally has NO wildcard arm so any newly added [ClientFrame] requires an explicit
/// authorization decision before it can compile. Matches GOAT 1 `RpcAuthorization.ts` for all
/// scope-gated operations while preserving Verdict 49 and explicit local-UI-only boundaries.
pub fn phone_frame_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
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
            ..
        } => PhoneFramePolicy::Scope("settings:write"),
        ClientFrame::UpdateAppearance { .. } => PhoneFramePolicy::LocalUiOnly,
        // Protocol housekeeping allowed for any authenticated Pen session.
        // The connection's own push policy (lane goat2_perf_host_push): no data, only pacing.
        ClientFrame::Pong { .. }
        | ClientFrame::Unsubscribe { .. }
        | ClientFrame::SetPush { .. }
        | ClientFrame::SetClientPresence { .. } => PhoneFramePolicy::SessionControl,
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
        // Durable artifacts (ART-UX, owner 2026-12-08): a phone or the owner's hosted web views this
        // host's artifacts (list, versions, text, a render and its storage bridge) through the same
        // Pen session it reads threads with; another machine's artifacts it reads from that machine
        // itself (1-hop), never through this host. Local artifact changes require operate scope.
        ClientFrame::SubscribeArtifacts { machine: None, .. }
        | ClientFrame::ArtifactList { machine: None, .. }
        | ClientFrame::ArtifactGet { machine: None, .. }
        | ClientFrame::ArtifactReadText { machine: None, .. }
        | ClientFrame::ArtifactRenderOpen { machine: None, .. } => {
            PhoneFramePolicy::Scope("orchestration:read")
        }
        ClientFrame::ArtifactSaveToWorkspace { .. } => PhoneFramePolicy::LocalUiOnly,
        // Pinning a version on this host (mobile Artifacts, 2026-12-10) holds it from retention: a
        // write, so it needs the operate scope a read-only pairing lacks. The text never changes.
        ClientFrame::ArtifactSetPinned { machine: None, .. }
        | ClientFrame::ArtifactDelete { machine: None, .. }
        | ClientFrame::ArtifactRename { machine: None, .. }
        | ClientFrame::ArtifactRestore { machine: None, .. }
        | ClientFrame::ArtifactUpdate { machine: None, .. }
        | ClientFrame::ArtifactSetStarred { machine: None, .. } => {
            PhoneFramePolicy::Scope("orchestration:operate")
        }
        ClientFrame::SubscribeArtifacts {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactList {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactGet {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactSetPinned {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactDelete { machine: Some(_), .. }
        | ClientFrame::ArtifactRename { machine: Some(_), .. }
        | ClientFrame::ArtifactRestore { machine: Some(_), .. }
        | ClientFrame::ArtifactUpdate { machine: Some(_), .. }
        | ClientFrame::ArtifactSetStarred { machine: Some(_), .. }
        | ClientFrame::ArtifactReadText {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactRenderOpen {
            machine: Some(_), ..
        } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's project list (ui_remote_panels.projects/1) and a remote thread's MCP app request
        // (ui_thread_control.mcp_apps/1) are desktop-only: a phone reaches every machine itself (1-hop) and never
        // pivots through a host to another.
        ClientFrame::SubscribeProjects {
            machine: Some(_), ..
        }
        | ClientFrame::McpAppRequest {
            machine: Some(_), ..
        } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's memory (Settings > Memory) is desktop-only: a phone reaches every machine
        // itself (1-hop) and never pivots through a host to another.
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
        | ClientFrame::MemoryEffectivePrompt { machine: Some(_), .. } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's bots and channels (Settings > Bots & Channels) are desktop-only: a phone
        // reaches every machine itself (1-hop) and never pivots through a host to another.
        ClientFrame::ListBots { .. }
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

        // orchestration:read (includes remote-thread reads routed to bound peers)
        ClientFrame::SubscribeThread { .. }
        | ClientFrame::ReadPage { .. }
        | ClientFrame::FindInThread { .. }
        | ClientFrame::ResyncItem { .. }
        | ClientFrame::SubscribeCards { .. }
        | ClientFrame::SubscribeProjects { .. }
        | ClientFrame::SubscribeThreadGroups { .. }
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
        | ClientFrame::WorkStallWait { .. }
        | ClientFrame::WorkStallStop { .. }
        | ClientFrame::StopHeldTurn { .. }
        | ClientFrame::GoalControl { .. }
        | ClientFrame::ResolveRequest { .. }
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
        | ClientFrame::CreateBot { .. }
        | ClientFrame::ResolveBotProposal { .. }
        | ClientFrame::UpdateBot { .. }
        | ClientFrame::ArchiveBot { .. }
        | ClientFrame::RestoreBot { .. }
        | ClientFrame::BotChatTab { .. }
        | ClientFrame::CreateAssetUrl { .. }
        | ClientFrame::CreateAttachmentUploadUrl { .. }
        | ClientFrame::AnswerSecretRequest { .. }
        | ClientFrame::UpdateProject { .. }
        | ClientFrame::DeleteProject { .. }
        | ClientFrame::RemoveWorktree { .. }
        | ClientFrame::RestoreThreadWorkspace { .. }
        | ClientFrame::McpAppRequest { .. }
        | ClientFrame::WatchThreadPullRequest { .. }
        | ClientFrame::RunScheduledTask { .. }
        // Allowed: emergency computer-use stop from a paired phone (resume stays desktop-only)
        | ClientFrame::StopComputerUse { .. }
        // Allowed when GOAT2_MOBILE_LIVE_VIEW is enabled: paired-person live-view takeover & input
        | ClientFrame::LiveViewTakeControl { .. }
        | ClientFrame::LiveViewReleaseControl { .. }
        | ClientFrame::LiveViewInput { .. }
        | ClientFrame::LiveViewNavigate { .. } => PhoneFramePolicy::Scope("orchestration:operate"),
        // The person at this machine pauses or cuts remote viewers here; a phone is a remote viewer.
        ClientFrame::LiveViewRemoteGuard { .. } => PhoneFramePolicy::LocalUiOnly,

        // Verdict 49: allowed on phone socket ONLY when toggling `enabled` and leaving every other
        // mutable field omitted. Destructure every field explicitly (no `..`) so any newly added
        // field requires an explicit security decision before compiling.
        ClientFrame::UpdateScheduledTask {
            req_id: _,
            client_request_id: _,
            scheduled_task_id: _,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
        } => {
            if enabled.is_some()
                && title.is_none()
                && prompt.is_none()
                && schedule.is_none()
                && notification_policy.is_none()
                && bound_thread_id.is_none()
                && fresh_session.is_none()
            {
                PhoneFramePolicy::Scope("orchestration:operate")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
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
        // while remote-machine reads (`machine: Some(_)`) stay desktop-only so a phone never pivots via a hub.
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

        // Host-local settings: paired phones may ONLY update notification preferences (`notifications`
        // and/or `goat_bot_alerts`) for this host (`machine: None`) under `settings:write`. Every field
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
            storage_cleanup,
            worktree_cleanup,
            snooze_presets,
            snooze_limited_threads,
            auto_resume_limited_threads,
            keep_awake_while_agents_work,
            lan_connections,
            direct_mode,
            automatic_runtime_updates,
            automatic_server_updates,
            computer_use_enabled,
            cua_strict_input_guards,
            final_confirm,
            prompt_suggestions,
            enable_agent_browser_access,
            blocked_browser_hosts,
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
            remote_live_access,
            pull_request_watch_policy,
            machine,
        } => {
            // A phone may change, on this machine only, what reaches it (notifications) and its
            // own composer's prompt suggestions; every other host setting stays on a local UI.
            let has_phone_patch = goat_bot_alerts.is_some()
                || notifications.is_some()
                || proactive_bot.is_some()
                || prompt_suggestions.is_some();
            let only_notifications = machine.is_none()
                && storage_cleanup.is_none()
                && worktree_cleanup.is_none()
                && snooze_presets.is_none()
                && snooze_limited_threads.is_none()
                && auto_resume_limited_threads.is_none()
                && keep_awake_while_agents_work.is_none()
                && lan_connections.is_none()
                && direct_mode.is_none()
                && automatic_runtime_updates.is_none()
                && automatic_server_updates.is_none()
                && computer_use_enabled.is_none()
                && cua_strict_input_guards.is_none()
                && final_confirm.is_none()
                && enable_agent_browser_access.is_none()
                && blocked_browser_hosts.is_none()
                && show_agent_cursor.is_none()
                && cursor_name_label.is_none()
                && cursor_window_border.is_none()
                && memory_enabled.is_none()
                && memory_sync_enabled.is_none()
                && memory_episodic_retention.is_none()
                && memory_dream_enabled.is_none()
                && memory_dream_require_l1_approval.is_none()
                && memory_dream_model.is_none()
                && memory_dream_authorized_providers.is_none()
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
                && allowed_model_providers.is_none();
            if has_phone_patch && only_notifications {
                PhoneFramePolicy::Scope("settings:write")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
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
        | ClientFrame::DeleteProviderInstance { .. }
        // - Storage cleanup, machine trust/admin, CUA app revocation & resume (StopComputerUse is allowed above)
        | ClientFrame::RunStorageCleanup { .. }
        | ClientFrame::RespondWorktreeCleanupPreview { .. }
        | ClientFrame::CleanWorktreeBuildArtifacts { .. }
        | ClientFrame::SubscribeStorageCleanup { .. }
        // - Durable artifact writes stay with the local UI (ART-UX 2026-12-08: the hosted web and phones
        //   view artifacts and manage retention pins, see the read arm above)
        | ClientFrame::ArtifactCreate { .. }
        | ClientFrame::ArtifactPromote { .. }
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
        | ClientFrame::CheckpointRestore { .. }
        | ClientFrame::CheckpointRedo { .. }
        // - Verdict 49: scheduled task creation and permanent deletion stay desktop-only
        | ClientFrame::CreateScheduledTask { .. }
        | ClientFrame::DeleteScheduledTask { .. }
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
    }
}

/// The `slack_channel` ops a paired phone may run: none that carries or changes a Slack token.
/// Reads take `orchestration:read` (v1 RpcAuthorization.ts:88 `slackChannel.getSettings`); the
/// ops that act on the connection or its linked people take `settings:write`. `configure` (which
/// carries the write-only `xapp-`/`xoxb-` tokens) and `disconnect` stay on this computer, as v1
/// kept `slackChannel.configure`/`disconnect` off its phone table. No wildcard arm: a new op
/// needs its own decision before it compiles.
pub fn slack_channel_policy(op: &goat2_contracts::SlackChannelOp) -> PhoneFramePolicy {
    use goat2_contracts::SlackChannelOp as Op;
    match op {
        Op::GetSettings | Op::ListChannels { .. } => PhoneFramePolicy::Scope("orchestration:read"),
        Op::TestPing { .. }
        | Op::Reconnect { .. }
        | Op::IssueLinkCode { .. }
        | Op::UnlinkUser { .. }
        | Op::SetToolOptIns { .. } => PhoneFramePolicy::Scope("settings:write"),
        Op::Configure { .. } | Op::Disconnect { .. } => PhoneFramePolicy::LocalUiOnly,
    }
}

/// Exhaustive paired-phone policy for every [goat2_contracts::BotChannelOp] variant (no wildcard).
/// Reads require `orchestration:read`, routing/OAuth/ping/link/BYOB config ops require
/// `settings:write`, and destructive disconnect/connection removal stay strictly `LocalUiOnly`.
pub fn bot_channel_policy(op: &goat2_contracts::BotChannelOp) -> PhoneFramePolicy {
    use goat2_contracts::BotChannelOp as Op;
    match op {
        Op::ListConnections { .. } | Op::GetConnection { .. } | Op::ListScopes { .. } => {
            PhoneFramePolicy::Scope("orchestration:read")
        }
        Op::StartOAuth { .. }
        | Op::CompleteOAuth { .. }
        | Op::ConfigureByob { .. }
        | Op::TestPing { .. }
        | Op::Reconnect { .. }
        | Op::IssueLinkCode { .. }
        | Op::UnlinkUser { .. }
        | Op::UpdateRouting { .. } => PhoneFramePolicy::Scope("settings:write"),
        Op::Disconnect { .. } | Op::RemoveConnection { .. } => PhoneFramePolicy::LocalUiOnly,
    }
}

/// Checks whether `frame` is authorized for a paired Pen session holding `scopes`.
pub fn phone_frame_allowed_for_scopes<S: AsRef<str>>(frame: &ClientFrame, scopes: &[S]) -> bool {
    match phone_frame_policy(frame) {
        PhoneFramePolicy::SessionControl => true,
        PhoneFramePolicy::Scope(required) => scopes.iter().any(|s| s.as_ref() == required),
        PhoneFramePolicy::Scopes(required) => required
            .iter()
            .all(|scope| scopes.iter().any(|s| s.as_ref() == *scope)),
        PhoneFramePolicy::LocalUiOnly => false,
    }
}

/// Checks whether `frame` is authorized for a standard owner-paired Pen session
/// (`AUTH_STANDARD_CLIENT_SCOPES`).
pub fn phone_frame_allowed(frame: &ClientFrame) -> bool {
    phone_frame_allowed_for_scopes(frame, goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES)
}

/// Checks whether `frame` is authorized for an ephemeral QR-approved temporary web session
/// (`PhoneTrustLevel::TemporaryWeb`).
///
/// Enforces BOTH the strict read-only scope ceiling (`TEMPORARY_WEB_SESSION_SCOPES`: zero
/// `orchestration:operate`, zero `settings:write`, zero `terminal:*`, zero `filesystem:write`,
/// zero `source-control:write`, zero `memory:write`) AND an explicit deny-list for sensitive
/// host-inspection read frames (`SubscribePreviewFrames`, `ComputerUsePermissions`,
/// `ListComputerUseApps`, `ListDesktopApps`).
pub fn temporary_web_frame_allowed(frame: &ClientFrame) -> bool {
    if matches!(
        frame,
        ClientFrame::SubscribePreviewFrames { .. }
            | ClientFrame::ComputerUsePermissions { .. }
            | ClientFrame::ListComputerUseApps { .. }
            | ClientFrame::ListDesktopApps { .. }
    ) {
        return false;
    }
    phone_frame_allowed_for_scopes(frame, goat2_contracts::TEMPORARY_WEB_SESSION_SCOPES)
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{ProactiveAction, ProactiveBotSettings, ProactiveSourceKind};

    use super::*;

    fn proactive_frame(action: ProactiveAction) -> ClientFrame {
        ClientFrame::ProactiveAction {
            req_id: "req-1".into(),
            client_request_id: "cid-1".into(),
            action: Box::new(action),
        }
    }

    #[test]
    fn proactive_read_actions_require_orchestration_read() {
        let frames = [
            proactive_frame(ProactiveAction::GetStatus),
            proactive_frame(ProactiveAction::ListBriefings { limit: Some(10) }),
            proactive_frame(ProactiveAction::ListAudit { limit: Some(20) }),
        ];
        for frame in &frames {
            assert_eq!(
                phone_frame_policy(frame),
                PhoneFramePolicy::Scope("orchestration:read")
            );
            assert!(phone_frame_allowed_for_scopes(
                frame,
                &["orchestration:read"]
            ));
            assert!(!phone_frame_allowed_for_scopes(frame, &["settings:write"]));
            assert!(phone_frame_allowed(frame));
        }
    }

    #[test]
    fn proactive_operational_actions_require_orchestration_operate() {
        let frames = [
            proactive_frame(ProactiveAction::RunNow {
                force_include_recent: Some(false),
            }),
            proactive_frame(ProactiveAction::DismissBriefing {
                briefing_id: "brf_1".into(),
            }),
            proactive_frame(ProactiveAction::MarkBriefingRead {
                briefing_id: "brf_1".into(),
            }),
            proactive_frame(ProactiveAction::SnoozeItem {
                cause_key: "thread_needs_you:t1:abc".into(),
                until_ms: 1_900_000_000_000,
            }),
            proactive_frame(ProactiveAction::MuteSource {
                kind: ProactiveSourceKind::Github,
                source_id: "goat-si/goat".into(),
                muted: true,
            }),
            proactive_frame(ProactiveAction::DiscardDraft {
                draft_id: "drf_1".into(),
            }),
        ];
        for frame in &frames {
            assert_eq!(
                phone_frame_policy(frame),
                PhoneFramePolicy::Scope("orchestration:operate")
            );
            assert!(phone_frame_allowed_for_scopes(
                frame,
                &["orchestration:operate"]
            ));
            assert!(!phone_frame_allowed_for_scopes(
                frame,
                &["orchestration:read"]
            ));
            assert!(phone_frame_allowed(frame));
        }
    }

    #[test]
    fn proactive_privileged_actions_and_settings_require_settings_write() {
        let privileged = [
            proactive_frame(ProactiveAction::PrepareDraftSend {
                draft_id: "drf_1".into(),
            }),
            proactive_frame(ProactiveAction::SendDraft {
                draft_id: "drf_1".into(),
                approval_nonce: "nonce".into(),
                expected_channel_id: "C123".into(),
                expected_thread_ts: Some("1700.1".into()),
                text: "Confirmed reply".into(),
                approved_text_sha256: "abc".into(),
            }),
            proactive_frame(ProactiveAction::UpdateDiscordToken {
                token: Some("secret".into()),
            }),
        ];
        let without_settings_write = ["orchestration:read", "orchestration:operate"];
        for frame in &privileged {
            assert_eq!(
                phone_frame_policy(frame),
                PhoneFramePolicy::Scope("settings:write")
            );
            assert!(!phone_frame_allowed_for_scopes(
                frame,
                &without_settings_write
            ));
            assert!(phone_frame_allowed_for_scopes(frame, &["settings:write"]));
            assert!(phone_frame_allowed(frame));
        }

        // Local `UpdateSettings { proactive_bot: Some(_) }` requires `settings:write`.
        let local_update: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "req-s1",
            "clientRequestId": "cid-s1",
            "proactiveBot": ProactiveBotSettings::default(),
        }))
        .expect("decode local proactiveBot update_settings");
        assert_eq!(
            phone_frame_policy(&local_update),
            PhoneFramePolicy::Scope("settings:write")
        );
        assert!(!phone_frame_allowed_for_scopes(
            &local_update,
            &without_settings_write
        ));
        assert!(phone_frame_allowed_for_scopes(
            &local_update,
            &["settings:write"]
        ));
        assert!(phone_frame_allowed(&local_update));

        // Remote-machine `UpdateSettings { proactive_bot: Some(_), machine: Some(_) }` is desktop-only.
        let remote_update: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "req-s2",
            "clientRequestId": "cid-s2",
            "proactiveBot": ProactiveBotSettings::default(),
            "machine": { "nodeId": "peer-device-1", "name": "Peer Mac" },
        }))
        .expect("decode remote proactiveBot update_settings");
        assert_eq!(
            phone_frame_policy(&remote_update),
            PhoneFramePolicy::LocalUiOnly
        );
        assert!(!phone_frame_allowed(&remote_update));
    }

    #[test]
    fn codex_hooks_phone_policy_blocks_remote_pivot_and_mutations() {
        let local_list: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "codex_hooks",
            "reqId": "req-ch1",
            "clientRequestId": "cid-ch1",
            "request": { "op": "list", "instanceId": "codex" },
        }))
        .expect("decode local codex_hooks list");
        assert_eq!(
            phone_frame_policy(&local_list),
            PhoneFramePolicy::Scope("orchestration:read")
        );
        assert!(phone_frame_allowed_for_scopes(
            &local_list,
            &["orchestration:read"]
        ));
        assert!(!phone_frame_allowed_for_scopes::<&str>(&local_list, &[]));

        let remote_list: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "codex_hooks",
            "reqId": "req-ch2",
            "clientRequestId": "cid-ch2",
            "request": { "op": "list", "instanceId": "codex" },
            "machine": { "nodeId": "peer-device-1", "name": "Peer Mac" },
        }))
        .expect("decode remote codex_hooks list");
        assert_eq!(
            phone_frame_policy(&remote_list),
            PhoneFramePolicy::LocalUiOnly
        );
        assert!(!phone_frame_allowed(&remote_list));

        let local_update: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "codex_hooks",
            "reqId": "req-ch3",
            "clientRequestId": "cid-ch3",
            "request": {
                "op": "update",
                "instanceId": "codex",
                "updates": [{ "hookId": "codex_hook_0123456789abcdef0123456789abcdef", "trustedHash": "abc/def" }]
            },
        }))
        .expect("decode local codex_hooks update");
        assert_eq!(
            phone_frame_policy(&local_update),
            PhoneFramePolicy::LocalUiOnly
        );
        assert!(!phone_frame_allowed(&local_update));

        let local_cwd_list: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "codex_hooks",
            "reqId": "req-ch4",
            "clientRequestId": "cid-ch4",
            "request": { "op": "list", "cwd": "/Users/owner/secret-repo" },
        }))
        .expect("decode local codex_hooks list with cwd");
        assert_eq!(
            phone_frame_policy(&local_cwd_list),
            PhoneFramePolicy::LocalUiOnly
        );
        assert!(!phone_frame_allowed(&local_cwd_list));
    }
}
